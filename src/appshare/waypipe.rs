//! The waypipe host end (PRD §20.3): `waypipe client`, listening on a private
//! socket, and one connection to it per connection the guest's
//! `waypipe server` makes.
//!
//! The waypipe client listens and the server connects, once per Wayland
//! client connection (`research.md` §A1), so the guest's connections arrive
//! as `pending` records and each is spliced to a fresh connection here. The
//! client sees only the selected compositor socket from the desktop session.

use std::os::unix::fs::FileTypeExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use tokio::net::UnixStream;

use super::Adopt;

/// How long the client gets to create its socket before the session gives up.
const SOCKET_TIMEOUT: Duration = Duration::from_secs(10);

/// The client's arguments. Compression is pinned to the agent's, because a
/// client and server that disagree on it refuse each other (`research.md`
/// §A2).
pub fn client_args(socket: &Path) -> Vec<String> {
    vec![
        "--no-gpu".into(),
        "--compress".into(),
        "lz4".into(),
        "--socket".into(),
        socket.display().to_string(),
        "client".into(),
    ]
}

/// A running `waypipe client` in its own private directory. Dropping it
/// kills the client and removes the directory.
pub struct Client {
    child: tokio::process::Child,
    socket: PathBuf,
    _dir: tempfile::TempDir,
}

impl Client {
    /// Start the client and wait for its socket to appear.
    pub async fn start(bin: &Path, verbose: bool) -> Result<Self> {
        let mut display = PathBuf::from(
            std::env::var_os("WAYLAND_DISPLAY").context("WAYLAND_DISPLAY is not set")?,
        );
        if display.is_relative() {
            let runtime = std::env::var_os("XDG_RUNTIME_DIR")
                .context("a relative WAYLAND_DISPLAY needs XDG_RUNTIME_DIR")?;
            display = Path::new(&runtime).join(display);
        }
        Self::start_on(bin, verbose, &display).await
    }

    async fn start_on(bin: &Path, verbose: bool, display: &Path) -> Result<Self> {
        if !display.metadata()?.file_type().is_socket() {
            bail!("{} is not a Wayland socket", display.display());
        }
        let dir = super::private_dir()?;
        let socket = dir.path().join("wp.sock");
        // The guest controls the input to this parser. Give it system runtime
        // files, the executable, and two endpoints, never the whole runtime
        // directory (which also holds the session bus and other agents).
        let mut child = tokio::process::Command::new("bwrap")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("XDG_RUNTIME_DIR", "/session")
            .env("WAYLAND_DISPLAY", "/display")
            .args([
                "--unshare-all",
                "--new-session",
                "--die-with-parent",
                "--cap-drop",
                "ALL",
                "--chdir",
                "/",
                "--dev",
                "/dev",
                "--proc",
                "/proc",
                "--tmpfs",
                "/tmp",
                "--ro-bind",
                "/usr",
                "/usr",
                "--ro-bind-try",
                "/bin",
                "/bin",
                "--ro-bind-try",
                "/lib",
                "/lib",
                "--ro-bind-try",
                "/lib64",
                "/lib64",
                "--ro-bind-try",
                "/etc/ld.so.cache",
                "/etc/ld.so.cache",
                "--ro-bind",
            ])
            .arg(bin.canonicalize().context("locating host waypipe")?)
            .args(["/waypipe", "--ro-bind"])
            .arg(display)
            .args(["/display", "--bind"])
            .arg(dir.path())
            .args(["/session", "--", "/waypipe"])
            .args(client_args(Path::new("/session/wp.sock")))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(if verbose {
                Stdio::inherit()
            } else {
                Stdio::null()
            })
            .kill_on_drop(true)
            .spawn()
            .context("starting the waypipe sandbox (bubblewrap required)")?;
        let deadline = tokio::time::Instant::now() + SOCKET_TIMEOUT;
        while !socket.exists() {
            if let Some(status) = child.try_wait()? {
                bail!("waypipe sandbox exited before listening ({status}), try --verbose");
            }
            if tokio::time::Instant::now() >= deadline {
                bail!(
                    "the host's waypipe client did not create {} within {}s",
                    socket.display(),
                    SOCKET_TIMEOUT.as_secs()
                );
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        Ok(Self {
            child,
            socket,
            _dir: dir,
        })
    }

    /// Wait for the client to exit, and return its exit code (`-1` for a
    /// signal).
    pub async fn wait(&mut self) -> Result<i32> {
        Ok(self.child.wait().await?.code().unwrap_or(-1))
    }

    /// Splice each adopted guest connection to a new connection to the
    /// client's socket.
    pub fn adopter(&self) -> Adopt {
        let socket = self.socket.clone();
        Arc::new(move |mut guest: UnixStream| {
            let socket = socket.clone();
            Box::pin(async move {
                let mut host = UnixStream::connect(&socket)
                    .await
                    .with_context(|| format!("connecting to {}", socket.display()))?;
                tokio::io::copy_bidirectional(&mut guest, &mut host).await?;
                Ok(())
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn start_fake_client(bin: &Path, verbose: bool) -> Client {
        let runtime = tempfile::tempdir().unwrap();
        let display = runtime.path().join("display");
        let _listener = std::os::unix::net::UnixListener::bind(&display).unwrap();
        // A parallel test's fork can inherit fs::write's handle until exec
        // or exit, even though our writer is already closed. Retry only
        // ETXTBSY, and keep both the attempts and their delay bounded.
        for attempt in 0..50 {
            match Client::start_on(bin, verbose, &display).await {
                Ok(client) => return client,
                Err(error)
                    if attempt < 49
                        && error.downcast_ref::<std::io::Error>().is_some_and(|e| {
                            e.kind() == std::io::ErrorKind::ExecutableFileBusy
                        }) =>
                {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                Err(error) => panic!("starting fake waypipe: {error:#}"),
            }
        }
        unreachable!("the last attempt returns or panics")
    }

    #[tokio::test]
    async fn stderr_probe() {
        let Some(bin) = std::env::var_os("VMLAB_TEST_WAYPIPE_BIN") else {
            return;
        };
        let verbose = std::env::var_os("VMLAB_TEST_WAYPIPE_VERBOSE").is_some();
        let _client = start_fake_client(Path::new(&bin), verbose).await;
    }

    #[test]
    fn host_diagnostics_are_quiet_unless_verbose() {
        use std::os::unix::fs::PermissionsExt;
        let scratch = tempfile::tempdir().unwrap();
        let fake = scratch.path().join("waypipe");
        std::fs::write(
            &fake,
            "#!/usr/bin/env python3\nimport socket, sys, time\nprint('host-waypipe-diagnostic', file=sys.stderr, flush=True)\ns = socket.socket(socket.AF_UNIX); s.bind(sys.argv[sys.argv.index('--socket') + 1]); s.listen(1)\ntime.sleep(60)\n",
        ).unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        for verbose in [false, true] {
            let mut command = std::process::Command::new(std::env::current_exe().unwrap());
            command
                .args([
                    "appshare::waypipe::tests::stderr_probe",
                    "--exact",
                    "--nocapture",
                ])
                .env("VMLAB_TEST_WAYPIPE_BIN", &fake)
                .env_remove("VMLAB_TEST_WAYPIPE_VERBOSE");
            if verbose {
                command.env("VMLAB_TEST_WAYPIPE_VERBOSE", "1");
            }
            let output = command.output().unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(
                String::from_utf8_lossy(&output.stderr).contains("host-waypipe-diagnostic"),
                verbose
            );
        }
    }

    /// The client listens on the session's private socket, with the
    /// compression the agent's server is started with.
    #[test]
    fn the_client_listens_on_the_private_socket_with_lz4() {
        assert_eq!(
            client_args(Path::new("/run/user/1000/vmlab-app-x/wp.sock")),
            [
                "--no-gpu",
                "--compress",
                "lz4",
                "--socket",
                "/run/user/1000/vmlab-app-x/wp.sock",
                "client"
            ]
        );
    }

    /// A stand-in client that listens where it is told: `start` waits for the
    /// socket, every adopted connection reaches it, and dropping the client
    /// removes its directory.
    #[tokio::test]
    async fn adopted_connections_reach_the_clients_socket() {
        let scratch = tempfile::tempdir().unwrap();
        let fake = scratch.path().join("waypipe");
        // Connect to the compositor, then check whether the original host
        // path of the executable is visible outside its read-only mount.
        std::fs::write(
            &fake,
            "#!/usr/bin/env python3\n\
             import os, socket, sys\n\
             assert '--no-gpu' in sys.argv\n\
             assert 'HOME' not in os.environ and 'DISPLAY' not in os.environ\n\
             assert not os.path.exists('/dev/dri')\n\
             compositor = socket.socket(socket.AF_UNIX)\n\
             compositor.connect(os.environ['WAYLAND_DISPLAY'])\n\
             path = sys.argv[sys.argv.index('--socket') + 1]\n\
             s = socket.socket(socket.AF_UNIX); s.bind(path); s.listen(1)\n\
             c, _ = s.accept()\n\
             probe = c.recv(4096)\n\
             c.sendall(b'leak!' if os.path.exists(probe) else b'hello'); c.close()\n",
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();

        let client = start_fake_client(&fake, false).await;
        let dir = client.socket.parent().unwrap().to_path_buf();
        let mode = std::fs::metadata(&dir).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);

        let (mut ours, theirs) = UnixStream::pair().unwrap();
        let splice = tokio::spawn(client.adopter()(theirs));
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let probe = fake.as_os_str().as_encoded_bytes();
        ours.write_all(probe).await.unwrap();
        let mut back = [0u8; 5];
        ours.read_exact(&mut back).await.unwrap();
        assert_eq!(&back, b"hello");
        drop(ours);
        splice.await.unwrap().unwrap();

        drop(client);
        assert!(!dir.exists());
    }
}
