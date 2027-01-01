//! Text clipboard bridge to the lab daemon's JSON-lines vocabulary.

use serde_json::{Value, json};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

pub trait HostClipboard {
    fn get(&mut self) -> anyhow::Result<String>;
    fn set(&mut self, text: String) -> anyhow::Result<()>;
}

impl HostClipboard for arboard::Clipboard {
    fn get(&mut self) -> anyhow::Result<String> {
        Ok(self.get_text()?)
    }
    fn set(&mut self, text: String) -> anyhow::Result<()> {
        Ok(self.set_text(text)?)
    }
}

/// How long one lab request may take: longer than the lab daemon's own wait
/// for the guest agent (10 s), so a slow guest's answer, or the daemon's
/// error naming why there is none, is what the bridge sees, not a timeout of
/// its own.
pub(crate) const LAB_TIMEOUT: Duration = Duration::from_secs(12);
/// The longest wait before the next try after a temporary failure (a
/// timeout, a busy clipboard): short, so a guest that was slow for one
/// request syncs again within seconds.
const TEMPORARY_RETRY_MAX: Duration = Duration::from_secs(2);
/// The longest wait before the next try after a failure that is reported.
const RETRY_MAX: Duration = Duration::from_secs(30);

pub struct LabClipboard {
    pub socket: PathBuf,
    pub machine: String,
    id: u64,
    timeout: Duration,
}

impl LabClipboard {
    fn from_options(options: &crate::Options) -> Option<(Mode, Self)> {
        let mut lab = Self::new(options.lab_socket.as_ref()?, options.machine.clone()?);
        lab.timeout = options.clipboard_timeout;
        Some((options.clipboard?, lab))
    }

    pub fn new(socket: impl AsRef<Path>, machine: String) -> Self {
        Self {
            socket: socket.as_ref().to_owned(),
            machine,
            id: 0,
            timeout: LAB_TIMEOUT,
        }
    }

    fn request(&mut self, command: &str, args: Value) -> anyhow::Result<Value> {
        self.id += 1;
        let mut stream = UnixStream::connect(&self.socket)?;
        stream.set_read_timeout(Some(self.timeout))?;
        stream.set_write_timeout(Some(self.timeout))?;
        serde_json::to_writer(
            &mut stream,
            &json!({"type":"req", "id":self.id, "cmd":command, "args":args}),
        )?;
        stream.write_all(b"\n")?;
        let mut reader = BufReader::new(stream);
        let deadline = Instant::now() + self.timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(io::Error::from(io::ErrorKind::TimedOut).into());
            }
            reader.get_ref().set_read_timeout(Some(remaining))?;
            let mut line = String::new();
            let count = reader
                .by_ref()
                .take(16 * 1024 * 1024 + 1)
                .read_line(&mut line)?;
            anyhow::ensure!(
                count > 0 && count <= 16 * 1024 * 1024 && line.ends_with('\n'),
                "invalid clipboard reply length"
            );
            let reply: Value = serde_json::from_str(&line)?;
            if reply["type"] != "resp" || reply["id"] != self.id {
                continue;
            }
            if let Some(error) = reply["err"].as_str() {
                anyhow::bail!("lab clipboard: {error}");
            }
            return Ok(reply["ok"].clone());
        }
    }

    pub fn get(&mut self) -> anyhow::Result<String> {
        let reply = self.request("machine.clipboard_get", json!({"machine":self.machine}))?;
        Ok(reply
            .as_str()
            .ok_or_else(|| crate::invalid("clipboard reply is not text"))?
            .to_owned())
    }

    pub fn set(&mut self, text: &str) -> anyhow::Result<()> {
        self.request(
            "machine.clipboard_set",
            json!({"machine":self.machine,"text":text}),
        )?;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Both,
    HostToGuest,
    GuestToHost,
}

#[derive(Default)]
pub struct Bridge {
    mode: Mode,
    focused: bool,
    last_host: Option<String>,
    last_guest: Option<String>,
    last_poll: Option<Instant>,
    retry_at: Option<Instant>,
    retry_delay: Duration,
    reported: bool,
    recovered: bool,
}

impl Bridge {
    pub fn focus(&mut self, focused: bool) {
        if focused && !self.focused {
            self.last_host = None;
            self.last_guest = None;
            self.last_poll = None;
        }
        self.focused = focused;
    }

    pub fn tick(
        &mut self,
        now: Instant,
        host: &mut impl HostClipboard,
        lab: &mut LabClipboard,
    ) -> anyhow::Result<()> {
        if !self.focused || self.retry_at.is_some_and(|when| now < when) {
            return Ok(());
        }
        let started = Instant::now();
        match self.synchronize(now, host, lab) {
            Ok(()) => {
                self.recovered |= self.reported;
                self.reported = false;
                self.retry_at = None;
                self.retry_delay = Duration::ZERO;
                Ok(())
            }
            Err(error) => {
                let temporary = temporary(&error);
                let max = if temporary {
                    TEMPORARY_RETRY_MAX
                } else {
                    RETRY_MAX
                };
                self.retry_delay = if self.retry_delay.is_zero() {
                    Duration::from_secs(1)
                } else {
                    (self.retry_delay * 2).min(max)
                };
                self.retry_at = Some(now + started.elapsed() + self.retry_delay);
                if !temporary && !self.reported {
                    self.reported = true;
                    Err(error)
                } else {
                    Ok(())
                }
            }
        }
    }

    pub fn take_recovery(&mut self) -> bool {
        std::mem::take(&mut self.recovered)
    }

    fn synchronize(
        &mut self,
        now: Instant,
        host: &mut impl HostClipboard,
        lab: &mut LabClipboard,
    ) -> anyhow::Result<()> {
        // Host changes win if both selections changed between polls. Remember remote
        // writes too, so the next host read does not echo the same text to the guest.
        if self.mode != Mode::GuestToHost
            && (self.send_host(host, lab)? || self.mode == Mode::HostToGuest)
        {
            return Ok(());
        }
        if self
            .last_poll
            .is_none_or(|when| now.saturating_duration_since(when) >= Duration::from_secs(1))
        {
            let text = lab.get()?;
            // The first sample after focus, a host write or loss of host text
            // is a baseline. A delayed or reformatted echo is not a new copy.
            if self.last_guest.as_ref().is_some_and(|last| last != &text)
                && self.last_host.as_ref() != Some(&text)
            {
                host.set(text.clone())?;
                self.last_host = Some(text.clone());
            }
            self.last_guest = Some(text);
            self.last_poll = Some(now);
        }
        Ok(())
    }

    fn send_host(
        &mut self,
        host: &mut impl HostClipboard,
        lab: &mut LabClipboard,
    ) -> anyhow::Result<bool> {
        match host.get() {
            Ok(text) => {
                if self.last_host.as_ref() != Some(&text) {
                    lab.set(&text)?;
                    self.last_host = Some(text);
                    self.last_guest = None;
                    self.last_poll = None;
                    return Ok(true);
                }
            }
            Err(error)
                if matches!(
                    error.downcast_ref::<arboard::Error>(),
                    Some(arboard::Error::ContentNotAvailable)
                ) =>
            {
                if self.last_host.take().is_some() {
                    self.last_guest = None;
                }
            }
            Err(error) => return Err(error),
        }
        Ok(false)
    }
}

fn temporary(error: &anyhow::Error) -> bool {
    error.chain().any(|error| {
        if let Some(error) = error.downcast_ref::<io::Error>() {
            return matches!(
                error.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted
            );
        }
        match error.downcast_ref::<arboard::Error>() {
            Some(arboard::Error::ClipboardOccupied) => true,
            // arboard's Wayland adapter erases the original Unix I/O error type.
            Some(arboard::Error::Unknown { description }) => {
                description == &io::Error::from_raw_os_error(libc::EAGAIN).to_string()
            }
            _ => false,
        }
    })
}

pub struct Worker {
    sender: Sender<bool>,
}

impl Worker {
    pub fn start(options: &crate::Options) -> io::Result<Option<Self>> {
        let Some((mode, mut lab)) = LabClipboard::from_options(options) else {
            return Ok(None);
        };
        Self::spawn(move |receiver| {
            let mut host = match arboard::Clipboard::new() {
                Ok(host) => host,
                Err(error) => {
                    eprintln!("host clipboard unavailable: {error}");
                    return;
                }
            };
            let mut bridge = Bridge {
                mode,
                ..Bridge::default()
            };
            loop {
                match receiver.recv_timeout(Duration::from_millis(100)) {
                    Ok(focused) => bridge.focus(focused),
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                }
                if let Err(error) = bridge.tick(Instant::now(), &mut host, &mut lab) {
                    eprintln!("clipboard: {error}");
                }
                if bridge.take_recovery() {
                    eprintln!("clipboard synchronization resumed");
                }
            }
        })
        .map(Some)
    }

    fn spawn(run: impl FnOnce(Receiver<bool>) + Send + 'static) -> io::Result<Self> {
        let (sender, receiver) = mpsc::channel();
        // Detach so closing the viewer only disconnects the focus channel,
        // even if the thread is waiting for a reply from the lab daemon.
        std::thread::Builder::new()
            .name("viewer-clipboard".into())
            .spawn(move || run(receiver))?;
        Ok(Self { sender })
    }

    pub fn focus(&self, focused: bool) {
        let _ = self.sender.send(focused);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    fn request(listener: &UnixListener, expected: &str) -> (UnixStream, Value) {
        listener.set_nonblocking(true).unwrap();
        let deadline = Instant::now() + LAB_TIMEOUT;
        let stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    assert!(
                        Instant::now() < deadline,
                        "missing clipboard connection for {expected}"
                    );
                    std::thread::sleep(Duration::from_millis(1));
                }
                Err(error) => panic!("accepting {expected}: {error}"),
            }
        };
        stream.set_nonblocking(false).unwrap();
        stream.set_read_timeout(Some(LAB_TIMEOUT)).unwrap();
        stream.set_write_timeout(Some(LAB_TIMEOUT)).unwrap();
        let mut line = String::new();
        BufReader::new(&stream)
            .read_line(&mut line)
            .unwrap_or_else(|error| panic!("reading {expected}: {error}"));
        let request = serde_json::from_str(&line)
            .unwrap_or_else(|error| panic!("invalid {expected} request: {error}"));
        (stream, request)
    }

    #[test]
    fn slow_server_accepts_a_long_clipboard_text_once() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("lab.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, request) = request(&listener, "long text upload");
            assert_eq!(request["args"]["text"].as_str().unwrap().len(), 3 << 20);
            // Model a 55 s upload and an 8 s guest reply at ten times speed.
            std::thread::sleep(Duration::from_millis(6300));
            writeln!(stream, "{}", json!({"type":"resp","id":1,"ok":true})).unwrap();
        });
        let mut args = vec![
            "--display",
            "display.sock",
            "--machine",
            "vm",
            "--lab-socket",
            path.to_str().unwrap(),
            "--clipboard",
        ];
        let parse = |args: &[&str]| {
            let options = crate::Options::parse(args.iter().map(|s| s.to_string())).unwrap();
            LabClipboard::from_options(&options).unwrap().1
        };
        assert_eq!(parse(&args).timeout, Duration::from_secs(12));
        args.extend(["--clipboard-timeout", "80"]);
        let mut lab = parse(&args);
        assert_eq!(lab.timeout, Duration::from_secs(80));
        lab.timeout /= 10;
        lab.set(&"x".repeat(3 << 20)).unwrap();
        server.join().unwrap();
    }

    #[test]
    fn dropping_worker_does_not_wait_for_an_open_lab_request() {
        let (request_started, request_open) = mpsc::channel();
        let (reply, wait_for_reply) = mpsc::channel();
        let (finished, worker_finished) = mpsc::channel();
        let worker = Worker::spawn(move |focus| {
            assert!(focus.recv_timeout(LAB_TIMEOUT).unwrap());
            request_started.send(()).unwrap();
            wait_for_reply.recv_timeout(LAB_TIMEOUT).unwrap();
            assert_eq!(
                focus.recv_timeout(LAB_TIMEOUT),
                Err(mpsc::RecvTimeoutError::Disconnected)
            );
            finished.send(()).unwrap();
        })
        .unwrap();

        worker.focus(true);
        request_open.recv_timeout(LAB_TIMEOUT).unwrap();
        drop(worker);
        reply.send(()).unwrap();
        worker_finished.recv_timeout(LAB_TIMEOUT).unwrap();
    }

    #[test]
    fn focus_does_not_replace_a_host_clipboard_without_text() {
        #[derive(Default)]
        struct NonTextHost(Vec<String>);

        impl HostClipboard for NonTextHost {
            fn get(&mut self) -> anyhow::Result<String> {
                Err(arboard::Error::ContentNotAvailable.into())
            }

            fn set(&mut self, text: String) -> anyhow::Result<()> {
                self.0.push(text);
                Ok(())
            }
        }

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("lab.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, request) = request(&listener, "guest text on focus");
            assert_eq!(request["cmd"], "machine.clipboard_get");
            writeln!(
                stream,
                "{}",
                json!({"type":"resp", "id":request["id"], "ok":"old guest text"})
            )
            .unwrap();
        });
        let mut host = NonTextHost::default();
        let mut lab = LabClipboard::new(path, "vm".into());
        let mut bridge = Bridge::default();
        bridge.focus(true);
        bridge.tick(Instant::now(), &mut host, &mut lab).unwrap();
        server.join().unwrap();
        assert!(host.0.is_empty(), "host clipboard writes: {:?}", host.0);
    }

    struct Host {
        text: String,
        blocked: bool,
    }
    impl HostClipboard for Host {
        fn get(&mut self) -> anyhow::Result<String> {
            if self.blocked {
                return Err(io::Error::from(io::ErrorKind::WouldBlock).into());
            }
            Ok(self.text.clone())
        }
        fn set(&mut self, text: String) -> anyhow::Result<()> {
            self.text = text;
            Ok(())
        }
    }

    #[test]
    fn one_way_modes_only_use_the_allowed_requests() {
        for mode in [Mode::HostToGuest, Mode::GuestToHost] {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("lab.sock");
            let listener = UnixListener::bind(&path).unwrap();
            let server = std::thread::spawn(move || {
                for text in ["old", "new"] {
                    let expected = format!("{mode:?} reply {text}");
                    let (mut stream, request) = request(&listener, &expected);
                    if mode == Mode::HostToGuest {
                        assert_eq!(request["cmd"], "machine.clipboard_set");
                        assert_eq!(request["args"]["text"], "host");
                    } else {
                        assert_eq!(request["cmd"], "machine.clipboard_get");
                    }
                    let reply = json!({"type":"resp", "id":request["id"], "ok":text});
                    writeln!(stream, "{reply}").unwrap();
                    if mode == Mode::HostToGuest {
                        break;
                    }
                }
            });
            let mut host = Host {
                text: "host".into(),
                blocked: mode == Mode::GuestToHost,
            };
            let mut lab = LabClipboard::new(path, "vm".into());
            let mut bridge = Bridge {
                mode,
                ..Bridge::default()
            };
            bridge.focus(true);
            let now = Instant::now();
            bridge.tick(now, &mut host, &mut lab).unwrap();
            assert_eq!(host.text, "host");
            assert_eq!(lab.id, 1);
            bridge
                .tick(now + Duration::from_secs(1), &mut host, &mut lab)
                .unwrap();
            if mode == Mode::GuestToHost {
                assert_eq!(host.text, "new");
            } else {
                assert_eq!(lab.id, 1);
                assert_eq!(host.text, "host");
            }
            server.join().unwrap();
        }
    }

    #[test]
    fn would_block_host_read_is_retried_quietly_before_touching_lab() {
        let directory = tempfile::tempdir().unwrap();
        let mut lab = LabClipboard::new(directory.path().join("absent.sock"), "vm".into());
        let mut host = Host {
            text: "host".into(),
            blocked: true,
        };
        let mut bridge = Bridge::default();
        bridge.focus(true);
        assert!(bridge.tick(Instant::now(), &mut host, &mut lab).is_ok());
    }

    #[test]
    fn lab_errors_back_off_and_alternating_messages_do_not_repeat_notices() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("lab.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            for error in [
                "no one is logged on to the desktop",
                "agent answered earlier but does not now",
            ] {
                let (mut stream, request) = request(&listener, error);
                writeln!(
                    stream,
                    "{}",
                    json!({"type":"resp", "id":request["id"], "err":error})
                )
                .unwrap();
            }
        });
        let mut lab = LabClipboard::new(path, "vm".into());
        let mut host = Host {
            text: "host".into(),
            blocked: false,
        };
        let mut bridge = Bridge::default();
        bridge.focus(true);
        let now = Instant::now();
        assert!(bridge.tick(now, &mut host, &mut lab).is_err());
        assert_eq!(bridge.retry_delay, Duration::from_secs(1));
        // The retry delay starts when the reply arrives, however long it took.
        let retry = bridge.retry_at.unwrap();
        bridge
            .tick(retry - Duration::from_millis(1), &mut host, &mut lab)
            .unwrap();
        assert_eq!(lab.id, 1);
        bridge.tick(retry, &mut host, &mut lab).unwrap();
        server.join().unwrap();
        assert_eq!(bridge.retry_delay, Duration::from_secs(2));
        for delay in [4, 8, 16, 30, 30] {
            let now = bridge.retry_at.unwrap() + Duration::from_millis(1);
            assert!(bridge.tick(now, &mut host, &mut lab).is_ok());
            assert_eq!(bridge.retry_delay, Duration::from_secs(delay));
        }
        bridge.focus(false);
        bridge.focus(true);
        assert!(bridge.tick(now, &mut host, &mut lab).is_ok());
        assert_eq!(bridge.retry_delay, Duration::from_secs(30));
    }

    #[test]
    fn lab_socket_timeout_is_quiet_and_success_reports_recovery_once() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("lab.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let mut lab = LabClipboard::new(path, "vm".into());
        lab.timeout = Duration::from_millis(100);
        let mut bridge = Bridge::default();
        bridge.focus(true);
        let mut host = Host {
            text: "host".into(),
            blocked: false,
        };
        // Leave the first request queued until the client times out.
        assert!(bridge.tick(Instant::now(), &mut host, &mut lab).is_ok());
        assert!(!bridge.reported);
        let (_, first) = request(&listener, "timed-out set");
        assert_eq!(first["cmd"], "machine.clipboard_set");
        lab.timeout = LAB_TIMEOUT;
        let server = std::thread::spawn(move || {
            for (expected, mut reply) in [
                (
                    "failed set",
                    json!({"err":"no one is logged on to the desktop"}),
                ),
                ("successful set", json!({"ok":null})),
                ("guest poll", json!({"ok":"host"})),
            ] {
                let (mut stream, request) = request(&listener, expected);
                reply["type"] = json!("resp");
                reply["id"] = request["id"].clone();
                writeln!(stream, "{reply}").unwrap();
            }
        });
        assert!(
            bridge
                .tick(
                    bridge.retry_at.unwrap() + Duration::from_millis(1),
                    &mut host,
                    &mut lab
                )
                .is_err()
        );
        let retry = bridge.retry_at.unwrap();
        bridge.tick(retry, &mut host, &mut lab).unwrap();
        assert!(bridge.take_recovery());
        assert!(!bridge.take_recovery());
        assert!(bridge.retry_at.is_none());
        assert_eq!(lab.id, 3, "a successful set must end the pass");
        bridge.tick(retry, &mut host, &mut lab).unwrap();
        server.join().unwrap();
        assert_eq!(bridge.last_guest.as_deref(), Some("host"));
        assert!(temporary(&anyhow::Error::from(arboard::Error::Unknown {
            description: io::Error::from_raw_os_error(libc::EAGAIN).to_string()
        })));
        assert!(temporary(&anyhow::Error::from(
            arboard::Error::ClipboardOccupied
        )));
    }

    #[test]
    fn temporary_failures_retry_within_two_seconds() {
        let directory = tempfile::tempdir().unwrap();
        // The host clipboard would block on every read: a temporary failure,
        // as a lab request that times out is.
        let mut lab = LabClipboard::new(directory.path().join("absent.sock"), "vm".into());
        let mut host = Host {
            text: "host".into(),
            blocked: true,
        };
        let mut bridge = Bridge::default();
        bridge.focus(true);
        let mut now = Instant::now();
        for _ in 0..8 {
            assert!(bridge.tick(now, &mut host, &mut lab).is_ok());
            assert!(bridge.retry_delay <= TEMPORARY_RETRY_MAX);
            now = bridge.retry_at.unwrap() + Duration::from_millis(1);
        }
        assert_eq!(bridge.retry_delay, TEMPORARY_RETRY_MAX);
        assert!(LAB_TIMEOUT > Duration::from_secs(10));
    }
}
