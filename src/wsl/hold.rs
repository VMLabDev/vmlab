//! Keeps the distribution alive while a machine runs (H1 to H5 of
//! `docs/plans/windows-install/DESIGN.md`).
//!
//! Each machine that runs has a [`Lease`]: a connection of its lab daemon to the
//! supervisor, so the end of either of them is the end of the lease. While there is
//! one, the supervisor's [`Hold`] keeps `vmlab __wsl-hold` running through
//! `wslg.exe`. That program has a connection to the supervisor too, and ends with
//! it. So it outlives no supervisor.

use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use anyhow::{Context as _, Result};
use tokio::process::{Child, Command};
use tokio::sync::{oneshot, watch};
use tokio::time::{sleep, timeout};
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

use crate::proto::SupRequest;
use crate::proto::client::SupClient;
use crate::sync::LockRecover as _;

/// Time for one way to start the program until it is connected.
const START: Duration = Duration::from_secs(10);

/// Time for the program to end, when it is asked to.
const END: Duration = Duration::from_secs(5);

/// The pause before the next try, when no way worked or the program went away.
const AGAIN: Duration = Duration::from_secs(60);
const AFTER_END: Duration = Duration::from_secs(1);

/// How long the start of a machine waits for the hold: two ways, and a little.
pub(crate) const LEASE: Duration = Duration::from_secs(25);

// ---- The supervisor ------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
enum State {
    Starting,
    Held,
    /// With the reason, as a part of a sentence.
    Failed(String),
}

type Ways = Pin<Box<dyn Future<Output = Result<Vec<Command>, String>> + Send>>;

/// The hold of a supervisor on its distribution.
pub(crate) struct Hold {
    /// How to start the program. `None` when this is not WSL.
    ways: Option<Box<dyn Fn() -> Ways + Send + Sync>>,
    leases: watch::Sender<usize>,
    /// Programs that are connected.
    programs: watch::Sender<usize>,
    /// A new number ends the programs that are connected.
    release: watch::Sender<u64>,
    state: watch::Sender<State>,
    task: OnceLock<()>,
    told: AtomicBool,
    /// Other things that the user has to know.
    warnings: Mutex<Vec<String>>,
}

impl Hold {
    /// For the supervisor of this account.
    pub fn here() -> Arc<Self> {
        let ways = || -> Ways { Box::pin(ways(crate::paths::supervisor_socket())) };
        Self::new(super::is_wsl().then(|| Box::new(ways) as _))
    }

    fn new(ways: Option<Box<dyn Fn() -> Ways + Send + Sync>>) -> Arc<Self> {
        Arc::new(Self {
            ways,
            leases: watch::Sender::new(0),
            programs: watch::Sender::new(0),
            release: watch::Sender::new(0),
            state: watch::Sender::new(State::Starting),
            task: OnceLock::new(),
            told: AtomicBool::new(false),
            warnings: Mutex::default(),
        })
    }

    /// A machine runs until `end`. Returns when the distribution is held, or when
    /// it is known that it cannot be.
    pub async fn lease(self: &Arc<Self>, end: CancellationToken) {
        if self.ways.is_none() {
            return;
        }
        self.leases.send_modify(|count| *count += 1);
        tokio::spawn({
            let hold = self.clone();
            async move {
                end.cancelled().await;
                hold.leases.send_modify(|count| *count -= 1);
            }
        });
        self.task.get_or_init(|| {
            tokio::spawn(self.clone().run());
        });
        let mut state = self.state.subscribe();
        let _ = state.wait_for(|state| *state != State::Starting).await;
    }

    /// The program is connected until `end`. Returns when it has to end.
    pub async fn program(&self, end: CancellationToken) {
        let mut release = self.release.subscribe();
        self.programs.send_modify(|count| *count += 1);
        tokio::select! {
            _ = release.changed() => {}
            () = end.cancelled() => {}
        }
        self.programs.send_modify(|count| *count -= 1);
    }

    /// What the user has to know, one time, when a machine runs and the
    /// distribution is not held (H3).
    pub async fn warning(&self) -> Option<String> {
        if *self.leases.borrow() == 0 {
            return None;
        }
        let mut state = self.state.subscribe();
        let known = state.wait_for(|state| *state != State::Starting).await;
        let State::Failed(why) = &*known.ok()? else {
            return None;
        };
        (!self.told.swap(true, Ordering::Relaxed)).then(|| {
            format!(
                "WSL stops this lab about 15 seconds after the last window of WSL is closed, \
                 because vmlab cannot keep WSL running: {why}"
            )
        })
    }

    /// The next command that starts a machine prints this.
    pub fn warn(&self, warning: String) {
        self.warnings.lock_recover().push(warning);
    }

    /// Each warning one time.
    pub async fn warnings(&self) -> Vec<String> {
        let mut warnings: Vec<String> = self.warning().await.into_iter().collect();
        warnings.append(&mut self.warnings.lock_recover());
        warnings
    }

    async fn run(self: Arc<Self>) {
        let mut leases = self.leases.subscribe();
        loop {
            let _ = leases.wait_for(|count| *count > 0).await;
            self.state.send_replace(State::Starting);
            match self.start().await {
                Ok(mut child) => {
                    info!("WSL keeps this distribution while a machine runs");
                    self.state.send_replace(State::Held);
                    let mut programs = self.programs.subscribe();
                    let is_over = tokio::select! {
                        _ = leases.wait_for(|count| *count == 0) => true,
                        _ = programs.wait_for(|count| *count == 0) => false,
                    };
                    self.state.send_replace(State::Starting);
                    self.end(&mut child).await;
                    if is_over {
                        info!("no machine runs, so WSL can stop this distribution");
                    } else {
                        warn!("the program that keeps WSL running has ended, starting it again");
                        sleep(AFTER_END).await;
                    }
                }
                Err(why) => {
                    warn!("vmlab cannot keep WSL running: {why}");
                    self.state.send_replace(State::Failed(why));
                    tokio::select! {
                        _ = leases.wait_for(|count| *count == 0) => {}
                        () = sleep(AGAIN) => {}
                    }
                }
            }
        }
    }

    /// Starts the program, one way after the other.
    async fn start(&self) -> Result<Child, String> {
        let ways = self.ways.as_ref().ok_or("this is not WSL")?;
        let mut last = String::new();
        for (number, mut way) in ways().await?.into_iter().enumerate() {
            let child = way
                .current_dir("/")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .spawn();
            let mut child = match child {
                Ok(child) => child,
                Err(error) => {
                    last = format!("`wslg.exe` did not start: {error}");
                    continue;
                }
            };
            let mut programs = self.programs.subscribe();
            last = format!(
                "`wslg.exe` did not start vmlab in {} seconds",
                START.as_secs()
            );
            let is_connected = tokio::select! {
                connected = timeout(START, programs.wait_for(|count| *count > 0)) => {
                    connected.is_ok()
                }
                status = child.wait() => {
                    last = match status {
                        Ok(status) => format!("`wslg.exe` ended at once ({status})"),
                        Err(error) => format!("`wslg.exe` is lost: {error}"),
                    };
                    false
                }
            };
            if is_connected {
                return Ok(child);
            }
            self.end(&mut child).await;
            info!(way = number + 1, "WSL is not kept yet: {last}");
        }
        Err(last)
    }

    /// Ends the program, and waits for it.
    async fn end(&self, child: &mut Child) {
        self.release.send_modify(|number| *number += 1);
        if timeout(END, child.wait()).await.is_err() {
            let _ = child.kill().await;
        }
    }
}

async fn ways(socket: PathBuf) -> Result<Vec<Command>, String> {
    use std::os::unix::ffi::OsStrExt as _;

    let exe = crate::paths::vmlab_exe().map_err(|error| format!("{error:#}"))?;
    let socket = super::hex(socket.as_os_str().as_bytes());
    super::programs(&exe, &["__wsl-hold", &socket]).await
}

// ---- The program ---------------------------------------------------------

/// `vmlab __wsl-hold`: runs as long as its connection to the supervisor at this
/// socket, whose path is in hexadecimal digits.
pub fn run(socket: &str) -> Result<()> {
    use std::os::unix::ffi::OsStringExt as _;

    let socket = hex::decode(socket).context("the path of the socket is no hexadecimal text")?;
    let socket = PathBuf::from(std::ffi::OsString::from_vec(socket));
    crate::supervisor::start_session();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let supervisor = SupClient::connect(&socket).await?;
        // It answers when no machine runs any more.
        let _ = supervisor.send(SupRequest::WslProgram {}).await;
        Ok(())
    })
}

// ---- A lab daemon --------------------------------------------------------

/// A machine that runs. The distribution is held until this is dropped.
pub(crate) struct Lease(tokio::task::AbortHandle);

impl Drop for Lease {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl Lease {
    /// For a machine that starts. `None` when this is not WSL. Returns when the
    /// distribution is held, or when that does not work.
    pub async fn take() -> Option<Self> {
        if !super::is_wsl() {
            return None;
        }
        Some(Self::take_at(crate::paths::supervisor_socket()).await)
    }

    async fn take_at(supervisor: PathBuf) -> Self {
        let (answered, answer) = oneshot::channel();
        let task = tokio::spawn(async move {
            let mut answered = Some(answered);
            // A supervisor that ends leaves the lab running, and the next one has
            // to know about it.
            loop {
                let _ = hold_at(&supervisor, &mut answered).await;
                sleep(Duration::from_secs(1)).await;
            }
        });
        let lease = Self(task.abort_handle());
        if timeout(LEASE, answer).await.is_err() {
            warn!("the supervisor did not say whether WSL keeps running");
        }
        lease
    }
}

/// Returns when the supervisor has ended.
async fn hold_at(supervisor: &Path, answered: &mut Option<oneshot::Sender<()>>) -> Result<()> {
    let client = SupClient::connect(supervisor).await?;
    client.send(SupRequest::WslLease {}).await?;
    if let Some(answered) = answered.take() {
        let _ = answered.send(());
    }
    // The events themselves are not needed: their end is that of the connection.
    let mut events = client.subscribe().await?;
    while events.recv().await.is_some() {}
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A hold whose programs are these shell commands, and how often it asked for
    /// them.
    fn hold(scripts: &'static [&'static str]) -> (Arc<Hold>, Arc<Mutex<usize>>) {
        let asked = Arc::new(Mutex::new(0));
        let count = asked.clone();
        let ways = move || -> Ways {
            *count.lock().unwrap() += 1;
            let ways = scripts.iter().map(|script| {
                let mut way = Command::new("sh");
                way.args(["-c", script]);
                way
            });
            let ways = ways.collect();
            Box::pin(async { Ok(ways) })
        };
        (Hold::new(Some(Box::new(ways))), asked)
    }

    /// Does what the program does: it is connected until it is released.
    async fn connect(hold: &Arc<Hold>) -> (tokio::task::JoinHandle<()>, CancellationToken) {
        let end = CancellationToken::new();
        let task = tokio::spawn({
            let (hold, end) = (hold.clone(), end.clone());
            async move { hold.program(end).await }
        });
        let mut programs = hold.programs.subscribe();
        programs.wait_for(|count| *count == 1).await.unwrap();
        (task, end)
    }

    async fn wait(hold: &Hold, state: State) {
        let mut now = hold.state.subscribe();
        let reached = now.wait_for(|now| *now == state);
        timeout(Duration::from_secs(20), reached)
            .await
            .unwrap_or_else(|_| panic!("never {state:?}"))
            .unwrap();
    }

    #[tokio::test]
    async fn h1_the_program_runs_from_the_first_machine_to_the_last() {
        let (hold, asked) = hold(&["sleep 30"]);
        let ends = [CancellationToken::new(), CancellationToken::new()];
        let leases = ends.each_ref().map(|end| {
            let (hold, end) = (hold.clone(), end.clone());
            tokio::spawn(async move { hold.lease(end).await })
        });
        let (program, _end) = connect(&hold).await;
        for lease in leases {
            lease.await.unwrap();
        }
        assert_eq!(*hold.state.borrow(), State::Held);
        assert_eq!(hold.warning().await, None);

        ends[0].cancel();
        sleep(Duration::from_millis(200)).await;
        assert!(!program.is_finished(), "a machine still runs");
        ends[1].cancel();
        program.await.unwrap();
        assert_eq!(*asked.lock().unwrap(), 1);
    }

    #[tokio::test]
    async fn h1_the_second_way_is_tried_when_the_first_ends_with_an_error() {
        let (hold, asked) = hold(&["exit 3", "sleep 30"]);
        let lease = tokio::spawn({
            let hold = hold.clone();
            async move { hold.lease(CancellationToken::new()).await }
        });
        // The first one is over when this connects.
        sleep(Duration::from_millis(500)).await;
        let _program = connect(&hold).await;
        lease.await.unwrap();
        assert_eq!(*hold.state.borrow(), State::Held);
        assert_eq!(*asked.lock().unwrap(), 1);
    }

    #[tokio::test]
    async fn h3_a_hold_that_cannot_begin_is_said_one_time() {
        let (hold, _) = hold(&["exit 3", "exit 4"]);
        let end = CancellationToken::new();
        hold.lease(end.clone()).await;
        let warning = hold.warning().await.unwrap();
        assert!(warning.contains("15 seconds"), "{warning}");
        assert!(warning.contains("exit status: 4"), "{warning}");
        assert_eq!(hold.warning().await, None);
    }

    #[tokio::test]
    async fn h1_a_program_that_went_away_is_started_again() {
        let (hold, asked) = hold(&["sleep 30"]);
        let lease = tokio::spawn({
            let hold = hold.clone();
            async move { hold.lease(CancellationToken::new()).await }
        });
        let (_, gone) = connect(&hold).await;
        lease.await.unwrap();
        gone.cancel();
        wait(&hold, State::Starting).await;
        let _program = connect(&hold).await;
        wait(&hold, State::Held).await;
        assert_eq!(*asked.lock().unwrap(), 2);
    }

    #[tokio::test]
    async fn without_wsl_nothing_is_started() {
        let hold = Hold::new(None);
        hold.lease(CancellationToken::new()).await;
        assert_eq!(*hold.leases.borrow(), 0);
        assert_eq!(hold.warning().await, None);
    }

    /// A lab daemon goes on when its supervisor ends, and the next one counts its
    /// machines again.
    #[tokio::test]
    async fn h2_a_lease_follows_the_supervisor_and_ends_with_its_machine() {
        use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
        use tokio::net::{UnixListener, UnixStream};

        /// Answers the two requests of a lease.
        async fn answer(listener: &UnixListener) -> BufReader<UnixStream> {
            let (stream, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(stream);
            for command in ["wsl.lease", "subscribe"] {
                let mut line = String::new();
                stream.read_line(&mut line).await.unwrap();
                let request: serde_json::Value = serde_json::from_str(&line).unwrap();
                assert_eq!(request["cmd"], command);
                let answer = format!(
                    "{{\"type\":\"resp\",\"id\":{},\"ok\":true}}\n",
                    request["id"]
                );
                stream.write_all(answer.as_bytes()).await.unwrap();
            }
            stream
        }
        let folder = tempfile::tempdir().unwrap();
        let socket = folder.path().join("vmlabd.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let (lease, first) = tokio::join!(Lease::take_at(socket.clone()), answer(&listener));
        // The supervisor ends.
        drop(first);
        let mut second = answer(&listener).await;
        drop(lease);
        let mut rest = String::new();
        // The end of the connection, or an error when an answer was still on its way.
        assert_eq!(second.read_line(&mut rest).await.unwrap_or(0), 0, "{rest}");
    }
}
