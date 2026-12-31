//! The port forwards of a lab that a client has started, at the lab daemon (PF1
//! to PF9 in section 6.8 of `docs/plans/server-mode/DESIGN.md`, PRD §23.8).
//!
//! Each forward is a private socket here and opens as a port on the client. This
//! has the list of them, gives it to the link daemon over one more socket beside
//! them, and keeps what the client answers.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use tracing::{debug, warn};
use vmlab_link::conn::{read_message, send_message};

use super::events::EventLog;
use crate::client_paths::Client;
use crate::client_ports::link::{LIST, file_name};
use crate::client_ports::{Opened, Port, State, Wanted};
use crate::net::accept::AcceptErrors;
use crate::status::{AtClient, ClientPortState};

/// How long a command waits for the client to open the ports. A client in WSL
/// asks Windows about each one, which takes some seconds.
const ANSWER: Duration = Duration::from_secs(10);

/// The client is not connected after this long, so nothing more is waited for.
const CONNECT: Duration = Duration::from_secs(3);

pub(crate) struct ClientPorts {
    client: Client,
    folder: PathBuf,
    now: watch::Sender<Now>,
}

#[derive(Default)]
struct Now {
    /// Those of the lab file, and those that scripts have opened.
    declared: Vec<Wanted>,
    scripts: Vec<Wanted>,
    /// The connection of the link daemon for the client, while there is one, and
    /// how many there were.
    caller: Option<u64>,
    callers: u64,
    answers: HashMap<u64, State>,
    /// The last port of each forward that takes any, for the next start of its
    /// machine.
    held: HashMap<(String, u16, Port), u16>,
}

impl Now {
    fn all(&self) -> impl Iterator<Item = &Wanted> {
        self.declared.iter().chain(&self.scripts)
    }

    fn list(&self) -> Vec<Wanted> {
        let held = |one: &Wanted| self.held.get(&key(one)).copied();
        let list = self.all().map(|one| Wanted {
            held: held(one),
            ..one.clone()
        });
        list.collect()
    }

    fn is_answered(&self, id: u64) -> bool {
        self.caller.is_some() && self.answers.contains_key(&id)
    }
}

fn key(one: &Wanted) -> (String, u16, Port) {
    (one.machine.clone(), one.guest_port, one.port)
}

impl ClientPorts {
    /// `None` for a lab of this host.
    pub fn of(root: &Path, lab: &str) -> Option<Arc<Self>> {
        let client = Client::of(root)?;
        let folder = crate::paths::lab_ports_dir_in(&crate::paths::runtime_dir(), lab);
        Some(Arc::new(Self::at(client, folder)))
    }

    pub fn at(client: Client, folder: PathBuf) -> Self {
        Self {
            client,
            folder,
            now: watch::Sender::default(),
        }
    }

    /// The socket of the forward with this number.
    pub fn socket(&self, id: u64) -> PathBuf {
        self.folder.join(file_name(id))
    }

    /// The forwards of the lab file that are installed now.
    pub fn set(&self, declared: Vec<Wanted>) {
        self.change(|now| now.declared = declared);
    }

    /// Check and publish under the caller's lab network lock. A port held
    /// outside this lab is still for the client to retry.
    pub fn add_script(
        &self,
        one: Wanted,
        listen: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        if let Some(number) = one.port.port {
            let now = self.now.borrow();
            let taken = now.all().any(|other| {
                other.port.transport == one.port.transport
                    && (other.port.bind == one.port.bind || other.port.bind.is_unspecified())
                    && other
                        .port
                        .port
                        .or_else(|| now.held.get(&key(other)).copied())
                        == Some(number)
            });
            if taken {
                return Err(super::netservices::listen_error(
                    (one.port.bind, number).into(),
                    &io::Error::from_raw_os_error(nix::libc::EADDRINUSE),
                ));
            }
        }
        listen()?;
        self.change(|now| now.scripts.push(one));
        Ok(())
    }

    fn change(&self, change: impl FnOnce(&mut Now)) {
        self.now.send_modify(|now| {
            change(now);
            let ids: Vec<u64> = now.all().map(|one| one.id).collect();
            now.answers.retain(|id, _| ids.contains(id));
        });
    }

    /// Where this forward is open, and its port when that is known.
    pub fn state(&self, id: u64) -> (AtClient, Option<u16>) {
        let now = self.now.borrow();
        let wanted = now.all().find(|one| one.id == id);
        let known = wanted.and_then(|one| {
            let held = now.held.get(&key(one)).copied();
            one.port.port.or(held)
        });
        let (state, reason, port) = match now.answers.get(&id) {
            _ if now.caller.is_none() => (ClientPortState::Away, None, known),
            None => (ClientPortState::Opening, None, known),
            Some(State::Open { port }) => (ClientPortState::Open, None, Some(*port)),
            Some(State::Closed { why }) => (ClientPortState::Closed, Some(why.clone()), known),
        };
        drop(now);
        let name = self.client.name();
        let at_client = AtClient {
            name,
            state,
            reason,
        };
        (at_client, port)
    }

    /// Waits until the client has opened these, or has said why not. It gives up
    /// after a while, and soon when the client is away.
    pub async fn settle(&self, ids: &[u64]) {
        let mut now = self.now.subscribe();
        let connected = now.wait_for(|now| now.caller.is_some());
        if !matches!(tokio::time::timeout(CONNECT, connected).await, Ok(Ok(_))) {
            return;
        }
        let is_done = |now: &Now| {
            let is_there = |id: &u64| now.all().any(|one| one.id == *id);
            now.caller.is_none() || ids.iter().all(|id| now.is_answered(*id) || !is_there(id))
        };
        let _ = tokio::time::timeout(ANSWER, now.wait_for(is_done)).await;
    }

    /// What the user has to know about the forwards to these machines: each one
    /// that is not open.
    pub async fn report(&self, is_asked: impl Fn(&str) -> bool) -> Vec<String> {
        let asked: Vec<Wanted> = {
            let now = self.now.borrow();
            let asked = now.declared.iter().filter(|one| is_asked(&one.machine));
            asked.cloned().collect()
        };
        if asked.is_empty() {
            return Vec::new();
        }
        let ids: Vec<u64> = asked.iter().map(|one| one.id).collect();
        self.settle(&ids).await;
        let lines = asked.iter().filter_map(|one| {
            let (at_client, _) = self.state(one.id);
            let why = at_client.why_not()?;
            Some(format!(
                "the forward to \"{}\" port {} {why}. The lab runs on",
                one.machine, one.guest_port
            ))
        });
        lines.collect()
    }

    /// Gives the list to the link daemon, until `cancel`.
    pub async fn serve(
        self: Arc<Self>,
        events: Arc<EventLog>,
        cancel: CancellationToken,
    ) -> anyhow::Result<()> {
        // What a daemon that was killed has left.
        match std::fs::remove_dir_all(&self.folder) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error.into()),
            _ => {}
        }
        crate::paths::ensure_private_dir(&self.folder)?;
        let listener = super::one_shot::bind_private(&self.folder.join(LIST))?;
        tokio::spawn(async move {
            tokio::select! {
                () = cancel.cancelled() => {}
                () = self.accept(listener, events) => {}
            }
        });
        Ok(())
    }

    async fn accept(self: &Arc<Self>, listener: UnixListener, events: Arc<EventLog>) {
        let mut errors = AcceptErrors::default();
        loop {
            match listener.accept().await {
                Ok((stream, _)) => {
                    errors.accepted();
                    let (ports, events) = (self.clone(), events.clone());
                    tokio::spawn(async move {
                        let mut number = 0;
                        ports.now.send_modify(|now| {
                            now.callers += 1;
                            number = now.callers;
                            // This client program may have none of them open.
                            now.answers.clear();
                            now.caller = Some(number);
                        });
                        if let Err(error) = ports.talk(stream, number, &events).await {
                            debug!("the list of forwards has ended: {error:#}");
                        }
                        ports.now.send_if_modified(|now| {
                            let is_last = now.caller == Some(number);
                            if is_last {
                                now.caller = None;
                            }
                            is_last
                        });
                    });
                }
                Err(error) => errors.failed("the list of forwards", &error).await,
            }
        }
    }

    async fn talk(&self, stream: UnixStream, number: u64, events: &EventLog) -> anyhow::Result<()> {
        let (mut from_client, mut to_client) = stream.into_split();
        let tell = async {
            let mut now = self.now.subscribe();
            let mut last = None;
            loop {
                let list = now.borrow_and_update().list();
                if last.as_ref() != Some(&list) {
                    send_message(&mut to_client, &serde_json::to_vec(&list)?).await?;
                    last = Some(list);
                }
                now.changed().await?;
            }
        };
        let hear = async {
            while let Some(message) = read_message(&mut from_client).await? {
                self.take(number, serde_json::from_slice(&message)?, events);
            }
            anyhow::Ok(())
        };
        tokio::select! {
            result = tell => result,
            result = hear => result,
        }
    }

    /// Keeps the answers of this caller, and says what is new.
    fn take(&self, number: u64, opened: Vec<Opened>, events: &EventLog) {
        let mut new = Vec::new();
        self.now.send_if_modified(|now| {
            if now.caller != Some(number) {
                return false;
            }
            for Opened { id, state } in opened {
                let Some(one) = now.all().find(|one| one.id == id).cloned() else {
                    continue;
                };
                if now.answers.get(&id) == Some(&state) {
                    continue;
                }
                if let State::Open { port } = state
                    && one.port.port.is_none()
                {
                    now.held.insert(key(&one), port);
                }
                now.answers.insert(id, state.clone());
                new.push((one, state));
            }
            !new.is_empty()
        });
        let client = if new.is_empty() {
            return;
        } else {
            self.client.name()
        };
        for (one, state) in new {
            let what = format!("\"{}\": forward to port {}", one.machine, one.guest_port);
            match state {
                State::Open { port } => events.emit(
                    "forward.installed",
                    json!({
                        "what": what,
                        "bind": one.port.bind.to_string(),
                        "host_port": port,
                        "auto": one.port.port.is_none(),
                        "guest_port": one.guest_port,
                        "client": client,
                    }),
                ),
                State::Closed { why } => {
                    let reason = format!("not open on the client \"{client}\": {why}");
                    warn!("{what}: {reason}");
                    events.emit("forward.skipped", json!({"what": what, "reason": reason}));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use super::*;
    use crate::client_ports::Transport;

    fn wanted(id: u64, port: Option<u16>) -> Wanted {
        Wanted {
            id,
            machine: "web".into(),
            guest_port: 80,
            port: Port {
                bind: Ipv4Addr::LOCALHOST,
                port,
                transport: Transport::Tcp,
            },
            held: None,
        }
    }

    #[test]
    fn duplicate_fixed_ports_fail_before_listening_but_auto_ports_can_repeat() {
        let folder = tempfile::tempdir().unwrap();
        let client = Client::new(folder.path().join("laptop"));
        let ports = ClientPorts::at(client, folder.path().join("ports"));
        ports.add_script(wanted(1, Some(8080)), || Ok(())).unwrap();
        let error = ports.add_script(wanted(2, Some(8080)), || panic!());
        assert!(
            error
                .unwrap_err()
                .contains("cannot listen on host 127.0.0.1:8080")
        );
        ports.add_script(wanted(3, None), || Ok(())).unwrap();
        ports.add_script(wanted(4, None), || Ok(())).unwrap();
        assert_eq!(ports.now.borrow().list().len(), 3);
    }

    async fn list(stream: &mut UnixStream) -> Vec<Wanted> {
        serde_json::from_slice(&read_message(stream).await.unwrap().unwrap()).unwrap()
    }

    async fn answer(stream: &mut UnixStream, id: u64, state: State) {
        let answer = serde_json::to_vec(&[Opened { id, state }]).unwrap();
        send_message(stream, &answer).await.unwrap();
    }

    #[tokio::test]
    async fn pf5_the_lab_knows_where_each_port_is_open() {
        let folder = tempfile::tempdir().unwrap();
        let client = Client::new(folder.path().join("laptop"));
        let ports = Arc::new(ClientPorts::at(client, folder.path().join("ports")));
        let (send, mut events) = tokio::sync::broadcast::channel(16);
        let log = Arc::new(EventLog::new("demo", send).unwrap());
        let cancel = CancellationToken::new();
        ports.clone().serve(log, cancel.clone()).await.unwrap();
        ports.set(vec![wanted(1, Some(8080)), wanted(2, None)]);
        let state = |id| {
            let (at_client, port) = ports.state(id);
            (at_client.state, port)
        };
        // Nobody is there yet.
        assert_eq!(state(1), (ClientPortState::Away, Some(8080)));
        assert_eq!(state(2), (ClientPortState::Away, None));

        let connect = || UnixStream::connect(folder.path().join("ports").join(LIST));
        let mut stream = connect().await.unwrap();
        assert_eq!(list(&mut stream).await.len(), 2);
        assert_eq!(state(1), (ClientPortState::Opening, Some(8080)));
        let why = "port 8080 is taken by another program".to_owned();
        answer(&mut stream, 1, State::Closed { why: why.clone() }).await;
        answer(&mut stream, 2, State::Open { port: 40_000 }).await;
        let lines = ports.report(|machine| machine == "web").await;
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains(&why) && lines[0].contains("laptop"));
        assert_eq!(state(1), (ClientPortState::Closed, Some(8080)));
        assert_eq!(state(2), (ClientPortState::Open, Some(40_000)));
        assert_eq!(events.recv().await.unwrap().event, "forward.skipped");
        assert_eq!(events.recv().await.unwrap().event, "forward.installed");

        // The machine starts again. The free port stays the same.
        ports.set(vec![wanted(3, None)]);
        while list(&mut stream).await.iter().all(|one| one.id != 3) {}
        assert_eq!(state(3), (ClientPortState::Opening, Some(40_000)));

        // The client goes, and comes back.
        drop(stream);
        let mut now = ports.now.subscribe();
        now.wait_for(|now| now.caller.is_none()).await.unwrap();
        assert_eq!(state(3), (ClientPortState::Away, Some(40_000)));
        let mut stream = connect().await.unwrap();
        let last = list(&mut stream).await;
        assert_eq!((last[0].id, last[0].held), (3, Some(40_000)));
        cancel.cancel();
    }
}
