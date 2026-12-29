//! One vmlab command over the connection of server mode (PRD §23.2, section 8
//! of `docs/plans/server-mode/DESIGN.md`). Unfinished, and in no release.
//!
//! The client sends the words of the command and never a command line. The link
//! daemon reads them with the parser of its own build, looks the command up in
//! [`crate::cli::place`], and starts its own `vmlab` with them. The output and
//! the exit code come back.

use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use clap::Parser as _;
use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio::process::{Child, Command};
use tokio::sync::Mutex;
use vmlab_link::conn::{Channel, read_message, send_message};

use crate::cli::{Cli, Place, place};

/// What comes from the environment of the client (X4), and the most bytes of
/// one value.
const VARIABLES: [&str; 6] = [
    "TERM",
    "COLORTERM",
    "NO_COLOR",
    "LANG",
    "LC_ALL",
    "VMLAB_DEV_MACHINE",
];
const VARIABLE: usize = 256;

/// Settings of the account on the server that would change which lab or which
/// server the command means. The client has decided that.
const NOT_FROM_THE_ACCOUNT: [&str; 2] = ["VMLAB_SERVER", crate::instance::ENV];

/// Time that a command has after `SIGHUP` (W6).
const HANG_UP: Duration = Duration::from_secs(10);

/// Bytes of output in one message.
const PIECE: usize = 16 * 1024;

/// The first message in a channel of the kind `command`, as JSON.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Request {
    /// The words after `vmlab`, without `--server`.
    pub words: Vec<String>,
    /// The present folder of the client.
    pub folder: PathBuf,
    /// The name of the lab around it, with its instance. The server cannot read
    /// the lab file of the client yet, so it finds the lab by this name.
    pub lab: Option<String>,
    #[serde(default)]
    pub variables: BTreeMap<String, String>,
}

impl Request {
    /// Of this process.
    pub fn new(words: Vec<String>, lab: Option<String>) -> Result<Self> {
        let value = |name: &str| std::env::var(name).ok().filter(|v| v.len() <= VARIABLE);
        Ok(Self {
            words,
            folder: std::env::current_dir()?,
            lab,
            variables: VARIABLES
                .into_iter()
                .filter_map(|name| Some((name.to_owned(), value(name)?)))
                .collect(),
        })
    }

    /// The words for the program of the server, or why it does not run them.
    fn check(&self) -> Result<Vec<String>, Refused> {
        let words = std::iter::once("vmlab").chain(self.words.iter().map(String::as_str));
        let cli = Cli::try_parse_from(words).map_err(|error| Refused {
            text: error.to_string(),
            code: error.exit_code() as u8,
        })?;
        let refused = |text: String| Refused { text, code: 1 };
        if cli.server().is_some() {
            return Err(refused(
                "A server does not pass a command on to another one.".into(),
            ));
        }
        match place(cli.command()) {
            Place::Server => {}
            Place::NotYet(name) => return Err(refused(not_yet(name))),
            Place::Client => {
                return Err(refused(
                    "This command does not run over the connection to a server.".into(),
                ));
            }
        }
        let known = |name: &String| VARIABLES.contains(&name.as_str());
        let fits = |(name, value): (&String, &String)| known(name) && value.len() <= VARIABLE;
        if !self.variables.iter().all(fits) {
            return Err(refused(
                "The client sent a variable that is not allowed.".into(),
            ));
        }
        let lab = self.lab.as_ref();
        // It becomes a part of paths.
        let lab = lab.filter(|lab| crate::config::validate::is_dns_label(lab));
        let lab = lab.ok_or_else(|| refused("The client named no lab.".into()))?;
        // This command runs here, whatever the account has chosen.
        let mut words = vec!["--server=".to_owned()];
        words.extend(self.words.iter().cloned());
        words.push(format!("--lab={lab}"));
        Ok(words)
    }
}

pub(crate) fn not_yet(name: &str) -> String {
    format!("`{name}` does not work with a server yet.")
}

struct Refused {
    text: String,
    code: u8,
}

/// How a command ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Exit {
    Code(u8),
    Signal(i32),
}

impl Exit {
    fn of(status: std::process::ExitStatus) -> Self {
        use std::os::unix::process::ExitStatusExt as _;

        match (status.code(), status.signal()) {
            (Some(code), _) => Exit::Code(code as u8),
            (None, signal) => Exit::Signal(signal.unwrap_or_default()),
        }
    }

    /// As a shell reports it.
    pub fn code(self) -> u8 {
        match self {
            Exit::Code(code) => code,
            Exit::Signal(signal) => (128 + signal) as u8,
        }
    }
}

/// What the server sends: a kind and the content.
#[derive(Debug, PartialEq, Eq)]
enum Answer<'a> {
    Output(&'a [u8]),
    Errors(&'a [u8]),
    /// The last one.
    Exit(Exit),
}

const OUTPUT: u8 = 1;
const ERRORS: u8 = 2;
const EXIT: u8 = 3;

impl<'a> Answer<'a> {
    fn encode(&self) -> Vec<u8> {
        let (kind, content) = match self {
            Answer::Output(bytes) => (OUTPUT, bytes.to_vec()),
            Answer::Errors(bytes) => (ERRORS, bytes.to_vec()),
            Answer::Exit(exit) => (EXIT, serde_json::to_vec(exit).expect("it has a JSON form")),
        };
        [vec![kind], content].concat()
    }

    fn decode(message: &'a [u8]) -> Option<Self> {
        let (kind, content) = message.split_first()?;
        Some(match *kind {
            OUTPUT => Answer::Output(content),
            ERRORS => Answer::Errors(content),
            EXIT => Answer::Exit(serde_json::from_slice(content).ok()?),
            _ => return None,
        })
    }
}

// ---- The client ----------------------------------------------------------

/// The connection went away before the command had ended.
#[derive(Debug, thiserror::Error)]
#[error("the connection was lost")]
pub(crate) struct Lost;

/// Sends a command on a channel, writes what comes back, and gives its end.
/// A failure to write is an [`io::Error`], as for a local command.
pub(crate) async fn run(
    stream: &mut (impl AsyncRead + AsyncWrite + Unpin),
    request: &Request,
    output: &mut impl Write,
    errors: &mut impl Write,
) -> Result<Exit> {
    let sent = send_message(stream, &serde_json::to_vec(request)?).await;
    // Why it was not taken is there to be read, or nothing is.
    let _ = sent;
    loop {
        let Ok(Some(message)) = read_message(stream).await else {
            bail!(Lost);
        };
        match Answer::decode(&message) {
            Some(Answer::Output(bytes)) => {
                output.write_all(bytes)?;
                output.flush()?;
            }
            Some(Answer::Errors(bytes)) => {
                errors.write_all(bytes)?;
                errors.flush()?;
            }
            Some(Answer::Exit(exit)) => return Ok(exit),
            None => bail!(
                "This vmlab does not know the answer of the server. Update vmlab on this machine."
            ),
        }
    }
}

/// Writes the output of a server to a terminal, where it must not be able to
/// steer it: the server is not trusted that far (H8). Other targets get the
/// bytes as they are, like those of a local command.
pub(crate) struct Shown<W> {
    to: W,
    is_terminal: bool,
    /// The begin of a character whose rest has not come yet.
    rest: Vec<u8>,
}

impl<W: Write + io::IsTerminal> Shown<W> {
    pub fn new(to: W) -> Self {
        Self {
            is_terminal: to.is_terminal(),
            to,
            rest: Vec::new(),
        }
    }
}

impl<W: Write> Write for Shown<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if !self.is_terminal {
            return self.to.write(bytes);
        }
        let mut all = std::mem::take(&mut self.rest);
        all.extend_from_slice(bytes);
        let whole = match std::str::from_utf8(&all) {
            // Only its end is missing.
            Err(error) if error.error_len().is_none() => error.valid_up_to(),
            _ => all.len(),
        };
        self.rest = all.split_off(whole);
        let text = String::from_utf8_lossy(&all);
        self.to
            .write_all(crate::cli::text::report(&text).as_bytes())?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.to.flush()
    }
}

// ---- The server ----------------------------------------------------------

/// Does what the client asks for on this channel. `program` is the `vmlab` of
/// this account.
pub(crate) async fn serve(channel: Channel, program: &Path) {
    let (mut from, to) = tokio::io::split(channel);
    let to = Mutex::new(to);
    let request = match read_message(&mut from).await {
        Ok(Some(message)) => serde_json::from_slice::<Request>(&message),
        // The client went away, or the message was broken.
        _ => return,
    };
    let checked = match &request {
        Ok(request) => request.check(),
        Err(_) => Err(Refused {
            text: "The vmlab on the server does not understand this command. Update vmlab on both \
                   sides."
                .into(),
            code: 1,
        }),
    };
    let variables = request.map(|request| request.variables).unwrap_or_default();
    let exit = match checked {
        Ok(words) => execute(program, &words, &variables, &mut from, &to).await,
        Err(Refused { text, code }) => {
            let text = format!("{}\n", text.trim_end());
            send(&to, Answer::Errors(text.as_bytes()))
                .await
                .map(|()| Exit::Code(code))
        }
    };
    // Without an exit the client is gone.
    if let Ok(exit) = exit
        && send(&to, Answer::Exit(exit)).await.is_ok()
    {
        let _ = to.lock().await.shutdown().await;
    }
}

async fn send(to: &Mutex<impl AsyncWrite + Unpin>, answer: Answer<'_>) -> io::Result<()> {
    send_message(&mut *to.lock().await, &answer.encode()).await
}

/// Runs the program and sends its output. An error means that the client is
/// gone and the program with it.
async fn execute(
    program: &Path,
    words: &[String],
    variables: &BTreeMap<String, String>,
    from: &mut (impl AsyncRead + Unpin),
    to: &Mutex<impl AsyncWrite + Unpin>,
) -> io::Result<Exit> {
    let mut command = Command::new(program);
    for name in VARIABLES.iter().chain(&NOT_FROM_THE_ACCOUNT) {
        command.env_remove(name);
    }
    let spawned = command
        .args(words)
        .envs(variables)
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true)
        .spawn();
    let mut child = match spawned {
        Ok(child) => child,
        Err(error) => {
            let text = format!("Cannot start vmlab on the server: {error}\n");
            send(to, Answer::Errors(text.as_bytes())).await?;
            return Ok(Exit::Code(1));
        }
    };
    let output = child.stdout.take().expect("it is a pipe");
    let errors = child.stderr.take().expect("it is a pipe");
    let work = async {
        tokio::try_join!(
            copy(output, to, |bytes| Answer::Output(bytes)),
            copy(errors, to, |bytes| Answer::Errors(bytes)),
        )?;
        child.wait().await
    };
    let gone = async {
        // The client sends nothing more. Its end shows here.
        while let Ok(Some(_)) = read_message(from).await {}
    };
    let result = tokio::select! {
        status = work => status.map(Exit::of),
        () = gone => Err(io::ErrorKind::BrokenPipe.into()),
    };
    if result.is_err() {
        end(&mut child).await;
    }
    result
}

async fn copy(
    mut from: impl AsyncRead + Unpin,
    to: &Mutex<impl AsyncWrite + Unpin>,
    answer: impl Fn(&[u8]) -> Answer<'_>,
) -> io::Result<()> {
    let mut piece = vec![0; PIECE];
    loop {
        match from.read(&mut piece).await? {
            0 => return Ok(()),
            count => send(to, answer(&piece[..count])).await?,
        }
    }
}

/// `SIGHUP`, and after a while `SIGKILL` (W6).
async fn end(child: &mut Child) {
    let Some(pid) = child.id().and_then(|pid| i32::try_from(pid).ok()) else {
        return;
    };
    let _ = killpg(Pid::from_raw(pid), Signal::SIGHUP);
    if tokio::time::timeout(HANG_UP, child.wait()).await.is_err() {
        let _ = killpg(Pid::from_raw(pid), Signal::SIGKILL);
        let _ = child.wait().await;
    }
}

/// The words of this process without `--server`, which only the client needs.
pub(crate) fn own_words() -> Result<Vec<String>> {
    let words = std::env::args_os().skip(1).map(|word| {
        word.into_string()
            .ok()
            .context("an argument for a server must be valid UTF-8")
    });
    Ok(without_server(words.collect::<Result<_>>()?))
}

fn without_server(words: Vec<String>) -> Vec<String> {
    let mut kept = Vec::new();
    let mut words = words.into_iter();
    while let Some(word) = words.next() {
        match word.as_str() {
            "--server" => {
                words.next();
            }
            // Behind it are the words of another program.
            "--" => {
                kept.push(word);
                kept.extend(words.by_ref());
            }
            _ if word.starts_with("--server=") => {}
            _ => kept.push(word),
        }
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(words: &[&str]) -> Request {
        Request {
            words: words.iter().map(|word| (*word).to_owned()).collect(),
            folder: "/home/ann/lab".into(),
            lab: Some("demo".into()),
            variables: BTreeMap::new(),
        }
    }

    fn refusal(request: &Request) -> String {
        request.check().expect_err("it was refused").text
    }

    #[test]
    fn only_allowed_commands_run_on_the_server() {
        let words = request(&["status", "-v"]).check().ok().unwrap();
        assert_eq!(words, ["--server=", "status", "-v", "--lab=demo"]);
        for (words, why) in [
            (&["up"][..], "`up` does not work with a server yet"),
            (&["exec", "a", "--", "id"], "`exec` does not work"),
            (&["server", "pair"], "does not run over the connection"),
            (&["server", "clients"], "does not run over the connection"),
            (&["__supervisord"], "does not run over the connection"),
            (&["__linkd"], "does not run over the connection"),
            (&["daemon", "stop"], "does not run over the connection"),
            (&["--server", "other", "status"], "to another one"),
            (&["status", "--server="], "to another one"),
            (&["status", "--no-such-option"], "--no-such-option"),
            (&["no-such-command"], "no-such-command"),
        ] {
            let text = refusal(&request(words));
            assert!(text.contains(why), "{words:?}: {text}");
        }
    }

    #[test]
    fn a_lab_and_the_variables_are_checked_on_the_server() {
        for lab in [None, Some("../../x"), Some(""), Some("a/b"), Some("-")] {
            let mut request = request(&["status"]);
            request.lab = lab.map(str::to_owned);
            assert!(refusal(&request).contains("named no lab"), "{lab:?}");
        }
        for (name, value) in [
            ("LD_PRELOAD", "/x".to_owned()),
            ("VMLAB_SERVER", "other".to_owned()),
            ("TERM", "x".repeat(VARIABLE + 1)),
        ] {
            let mut request = request(&["status"]);
            request.variables.insert(name.into(), value);
            assert!(refusal(&request).contains("not allowed"), "{name}");
        }
    }

    #[test]
    fn the_choice_of_the_server_stays_on_the_client() {
        for (words, kept) in [
            (
                &["--server", "lab", "status", "-v"][..],
                &["status", "-v"][..],
            ),
            (&["status", "--server=lab"], &["status"]),
            (
                &["exec", "a", "--", "tool", "--server", "x"],
                &["exec", "a", "--", "tool", "--server", "x"],
            ),
        ] {
            let words = words.iter().map(|word| (*word).to_owned()).collect();
            assert_eq!(without_server(words), kept);
        }
    }

    #[test]
    fn each_answer_comes_back_as_it_was() {
        for answer in [
            Answer::Output(b"a\xff"),
            Answer::Errors(b""),
            Answer::Exit(Exit::Code(3)),
            Answer::Exit(Exit::Signal(9)),
        ] {
            assert_eq!(Answer::decode(&answer.encode()).unwrap(), answer);
        }
        assert_eq!(Answer::decode(b""), None);
        assert_eq!(Answer::decode(&[9, 1]), None);
        assert_eq!(Answer::decode(&[EXIT, b'x']), None);
        assert_eq!(Exit::Signal(9).code(), 137);
    }

    #[test]
    fn a_server_cannot_steer_the_terminal_of_the_client() {
        let shown = |is_terminal, pieces: &[&[u8]]| {
            let mut shown = Shown {
                to: Vec::new(),
                is_terminal,
                rest: Vec::new(),
            };
            for piece in pieces {
                shown.write_all(piece).unwrap();
            }
            String::from_utf8_lossy(&shown.to).into_owned()
        };
        // A character in two pieces stays whole.
        let pieces: &[&[u8]] = &[b"lab \xc3", b"\xa9\n\x1b]0;x\x07"];
        assert_eq!(shown(true, pieces), "lab é\n\\u{1b}]0;x\\u{7}");
        assert_eq!(shown(false, pieces), "lab é\n\x1b]0;x\x07");
        assert_eq!(shown(true, &[b"\xff\xff\n"]), "\u{fffd}\u{fffd}\n");
    }
}
