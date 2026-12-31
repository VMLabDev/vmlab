//! One vmlab command over the connection of server mode (PRD §23.2, section 8
//! of `docs/plans/server-mode/DESIGN.md`). Unfinished, and in no release.
//!
//! The client sends the words of the command and never a command line. The link
//! daemon reads them with the parser of its own build, looks the command up in
//! [`crate::cli::place`], and starts its own `vmlab`. That process gets the
//! words on a pipe and not as its arguments, which each account of the server
//! can read. Input, output, the size of the terminal, Ctrl-C and the exit code
//! go over the channel.

use std::collections::BTreeMap;
use std::io::{self, Write};
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use clap::Parser as _;
use nix::sys::signal::{Signal, kill, killpg};
use nix::unistd::Pid;
use rustix::fs::{Mode, OFlags};
use rustix::termios::{LocalModes, OptionalActions, OutputModes, Winsize};
use serde::{Deserialize, Serialize};
use tokio::io::unix::AsyncFd;
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _, Interest};
use tokio::process::{ChildStdin, Command};
use tokio::sync::{Mutex, Semaphore, mpsc};
use vmlab_link::conn::{Channel, read_message, send_message};

use crate::cli::lab::LabOfClient;
use crate::cli::{Cli, LabOf, Place, bad_reference, place};
use crate::client_paths::{self, About};
use crate::linkd::{InUse, Owner};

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

/// The one argument of the `vmlab` that the link daemon starts.
const HANDED_OVER: &str = "__command";

/// Time that a command has after `SIGHUP` (W6).
const HANG_UP: Duration = Duration::from_secs(10);

/// Bytes of input or output in one message.
const PIECE: usize = 16 * 1024;

/// Input that the client may have on the way, and that the command has not
/// taken yet. So input that nobody reads does not hold up Ctrl-C.
const INPUT: usize = 64 * 1024;

/// The first message in a channel of the kind `command`, as JSON.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Request {
    /// The words after `vmlab`, without `--server`.
    pub words: Vec<String>,
    /// The present folder of the client.
    pub folder: PathBuf,
    /// The name of the lab that the command is for, with its instance. The words
    /// can name another one. A lab that runs is found by this name, also when the
    /// client cannot give the lab file (F20).
    pub lab: Option<String>,
    /// The folder of the lab file of this lab.
    #[serde(default)]
    pub root: Option<PathBuf>,
    /// What `~` is at the client.
    #[serde(default)]
    pub home: PathBuf,
    #[serde(default)]
    pub variables: BTreeMap<String, String>,
    /// Input follows.
    #[serde(default)]
    pub input: bool,
    /// The command ran in a terminal.
    #[serde(default)]
    pub terminal: Option<Terminal>,
}

/// The terminal at the client.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Terminal {
    /// Which of the three are the terminal. The others are files or pipes, and
    /// stay apart from it.
    pub input: bool,
    pub output: bool,
    pub errors: bool,
    /// Each key comes as it is pressed, also Ctrl-C, and the terminal on the
    /// server does what a terminal does with it. Else the one at the client does
    /// that, and the one on the server changes nothing.
    pub keys: bool,
    pub size: Size,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Size {
    pub columns: u16,
    pub rows: u16,
}

/// A command that may run.
struct Checked {
    handed: HandedOver,
    goes_on: bool,
    /// The lab folder at the client.
    root: Option<PathBuf>,
}

impl Request {
    /// Of this process.
    pub fn new(
        words: Vec<String>,
        lab: Option<(String, PathBuf)>,
        input: bool,
        terminal: Option<Terminal>,
    ) -> Result<Self> {
        let value = |name: &str| std::env::var(name).ok().filter(|v| v.len() <= VARIABLE);
        let (lab, root) = lab.unzip();
        Ok(Self {
            words,
            folder: std::env::current_dir()?,
            lab,
            root,
            home: crate::paths::home(),
            variables: VARIABLES
                .into_iter()
                .filter_map(|name| Some((name.to_owned(), value(name)?)))
                .collect(),
            input,
            terminal,
        })
    }

    /// What the program of the server gets, or why it does not run.
    fn check(&self) -> Result<Checked, Refused> {
        let cli = parse(&self.words).map_err(|error| Refused {
            text: error.to_string(),
            code: error.exit_code() as u8,
        })?;
        let refused = |text: String| Refused { text, code: 1 };
        if cli.server().is_some() {
            return Err(refused(
                "A server does not pass a command on to another one.".into(),
            ));
        }
        let rule = match place(cli.command()) {
            Place::Server(rule) => rule,
            place => return Err(refused(place.refusal().unwrap_or_default())),
        };
        if let Some(word) = bad_reference(cli.command()) {
            return Err(refused(format!(
                "\"{word}\" is no name of a lab or a machine."
            )));
        }
        let known = |name: &String| VARIABLES.contains(&name.as_str());
        let fits = |(name, value): (&String, &String)| known(name) && value.len() <= VARIABLE;
        if !self.variables.iter().all(fits) {
            return Err(refused(
                "The client sent a variable that is not allowed.".into(),
            ));
        }
        // It becomes a part of paths.
        let is_name = |lab: &String| crate::config::validate::is_dns_label(lab);
        let is_missing = self.lab.is_none() && rule.lab == LabOf::Folder;
        if is_missing || !self.lab.iter().all(is_name) {
            return Err(refused("The client named no lab.".into()));
        }
        if self.lab.is_some() != self.root.is_some()
            || !self.root.iter().all(|it| is_plain(it))
            || !is_plain(&self.folder)
        {
            return Err(refused(
                "The folder of the lab is not a full path in UTF-8.".into(),
            ));
        }
        Ok(Checked {
            handed: HandedOver {
                folder: self.folder.clone(),
                words: self.words.clone(),
                lab: self.lab.clone(),
                root: None,
                has_files: rule.files && self.root.is_some(),
                client: PathBuf::new(),
                terminal: None,
            },
            goes_on: rule.goes_on,
            root: self.root.clone(),
        })
    }
}

/// An absolute path in its shortest form, as text. So it stays in the mount when
/// it is put behind it.
fn is_plain(path: &Path) -> bool {
    use std::path::Component;

    let parts = path.components();
    let is_short = parts.clone().collect::<PathBuf>().as_os_str() == path.as_os_str();
    let mut parts = parts.skip(1);
    path.is_absolute()
        && is_short
        && path.to_str().is_some()
        && parts.all(|part| matches!(part, Component::Normal(_)))
}

fn parse(words: &[String]) -> Result<Cli, clap::Error> {
    Cli::try_parse_from(std::iter::once("vmlab").chain(words.iter().map(String::as_str)))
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

fn json(content: &impl Serialize) -> Vec<u8> {
    serde_json::to_vec(content).expect("it has a JSON form")
}

/// What the server sends: a kind and the content.
#[derive(Debug, PartialEq, Eq)]
enum Answer<'a> {
    Output(&'a [u8]),
    Errors(&'a [u8]),
    /// The last one.
    Exit(Exit),
    /// The command runs. What it changes may happen from here on.
    Started,
    /// The command has taken this many bytes of input.
    Taken(u32),
}

const OUTPUT: u8 = 1;
const ERRORS: u8 = 2;
const EXIT: u8 = 3;
const STARTED: u8 = 4;
const TAKEN: u8 = 5;

impl<'a> Answer<'a> {
    fn encode(&self) -> Vec<u8> {
        let (kind, content) = match self {
            Answer::Output(bytes) => (OUTPUT, bytes.to_vec()),
            Answer::Errors(bytes) => (ERRORS, bytes.to_vec()),
            Answer::Exit(exit) => (EXIT, json(exit)),
            Answer::Started => (STARTED, Vec::new()),
            Answer::Taken(count) => (TAKEN, count.to_le_bytes().to_vec()),
        };
        [vec![kind], content].concat()
    }

    fn decode(message: &'a [u8]) -> Option<Self> {
        let (kind, content) = message.split_first()?;
        Some(match *kind {
            OUTPUT => Answer::Output(content),
            ERRORS => Answer::Errors(content),
            EXIT => Answer::Exit(serde_json::from_slice(content).ok()?),
            STARTED => Answer::Started,
            TAKEN => Answer::Taken(u32::from_le_bytes(content.try_into().ok()?)),
            _ => return None,
        })
    }
}

/// What the client sends after the request: a kind and the content.
#[derive(Debug, PartialEq, Eq)]
enum Sent<'a> {
    Input(&'a [u8]),
    InputEnd,
    Size(Size),
    /// Ctrl-C.
    Interrupt,
}

const INPUT_BYTES: u8 = 1;
const INPUT_END: u8 = 2;
const SIZE: u8 = 3;
const INTERRUPT: u8 = 4;

impl<'a> Sent<'a> {
    fn encode(&self) -> Vec<u8> {
        let (kind, content) = match self {
            Sent::Input(bytes) => (INPUT_BYTES, bytes.to_vec()),
            Sent::InputEnd => (INPUT_END, Vec::new()),
            Sent::Size(size) => (SIZE, json(size)),
            Sent::Interrupt => (INTERRUPT, Vec::new()),
        };
        [vec![kind], content].concat()
    }

    fn decode(message: &'a [u8]) -> Option<Self> {
        let (kind, content) = message.split_first()?;
        Some(match *kind {
            INPUT_BYTES => Sent::Input(content),
            INPUT_END => Sent::InputEnd,
            SIZE => Sent::Size(serde_json::from_slice(content).ok()?),
            INTERRUPT => Sent::Interrupt,
            _ => return None,
        })
    }
}

// ---- The client ----------------------------------------------------------

/// The connection went away before the command had ended.
#[derive(Debug, thiserror::Error)]
#[error("the connection was lost")]
pub(crate) struct Lost {
    /// The server has said that the command runs.
    pub started: bool,
}

/// What happens at this end while the command runs.
pub(crate) struct Here {
    /// The input in pieces. An empty one is its end.
    pub input: Option<mpsc::Receiver<io::Result<Vec<u8>>>>,
    pub events: mpsc::Receiver<Event>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum Event {
    Interrupt,
    Size(Size),
}

/// Sends a command on a channel, writes what comes back, and gives its end.
/// A failure to write is an [`io::Error`], as for a local command.
pub(crate) async fn run(
    stream: &mut (impl AsyncRead + AsyncWrite + Unpin),
    request: &Request,
    here: Here,
    output: &mut impl Write,
    errors: &mut impl Write,
) -> Result<Exit> {
    let sent = send_message(stream, &serde_json::to_vec(request)?).await;
    // Why it was not taken is there to be read, or nothing is.
    let _ = sent;
    let (mut from, to) = tokio::io::split(stream);
    let to = Mutex::new(to);
    let free = Semaphore::new(INPUT);
    let answers = async {
        let mut started = false;
        loop {
            let Ok(Some(message)) = read_message(&mut from).await else {
                bail!(Lost { started });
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
                Some(Answer::Started) => started = true,
                Some(Answer::Taken(count))
                    if count as usize <= INPUT - free.available_permits() =>
                {
                    free.add_permits(count as usize);
                }
                Some(Answer::Taken(_)) | None => bail!(
                    "This vmlab does not know the answer of the server. Update vmlab on this \
                     machine."
                ),
            }
        }
    };
    // Both end only with the answers: a connection that is lost shows there.
    let input = async {
        if let Some(input) = here.input {
            let _ = send_input(input, &to, &free).await;
        }
        std::future::pending().await
    };
    let mut events = here.events;
    let events = async {
        while let Some(event) = events.recv().await {
            let event = match event {
                Event::Interrupt => Sent::Interrupt,
                Event::Size(size) => Sent::Size(size),
            };
            let _ = say(&to, event).await;
        }
        std::future::pending().await
    };
    tokio::select! {
        end = answers => end,
        () = input => unreachable!("it never ends"),
        () = events => unreachable!("it never ends"),
    }
}

async fn send_input(
    mut input: mpsc::Receiver<io::Result<Vec<u8>>>,
    to: &Mutex<impl AsyncWrite + Unpin>,
    free: &Semaphore,
) -> io::Result<()> {
    // An input that cannot be read has ended.
    while let Some(Ok(bytes)) = input.recv().await
        && !bytes.is_empty()
    {
        for piece in bytes.chunks(PIECE) {
            let place = free.acquire_many(piece.len() as u32).await;
            // It is free again when the server says so.
            place.expect("it is never closed").forget();
            say(to, Sent::Input(piece)).await?;
        }
    }
    say(to, Sent::InputEnd).await
}

async fn say(to: &Mutex<impl AsyncWrite + Unpin>, message: Sent<'_>) -> io::Result<()> {
    send_message(&mut *to.lock().await, &message.encode()).await
}

/// Writes the output of a server to a terminal, where it must not be able to
/// steer it: the server is not trusted that far (H8). Only colours and styles
/// pass. Other targets get the bytes as they are, like those of a local command,
/// and so does the terminal of a `shell`, whose programs have to steer it.
pub(crate) struct Shown<W> {
    to: W,
    is_checked: bool,
    /// The begin of a character or of a colour whose rest has not come yet.
    rest: Vec<u8>,
}

/// More than any colour has.
const COLOUR: usize = 32;

impl<W: Write + io::IsTerminal> Shown<W> {
    pub fn new(to: W, is_checked: bool) -> Self {
        Self {
            is_checked: is_checked && to.is_terminal(),
            to,
            rest: Vec::new(),
        }
    }
}

impl<W: Write> Shown<W> {
    /// Writes what still waits for its rest.
    pub fn finish(&mut self) -> io::Result<()> {
        let rest = std::mem::take(&mut self.rest);
        self.show(&String::from_utf8_lossy(&rest))?;
        self.to.flush()
    }

    fn show(&mut self, mut text: &str) -> io::Result<()> {
        while let Some(start) = text.find("\u{1b}[") {
            let (before, from) = text.split_at(start);
            let end = colour(from).unwrap_or(1);
            self.escaped(before)?;
            match end {
                1 => self.escaped(&from[..1])?,
                end => self.to.write_all(&from.as_bytes()[..end])?,
            }
            text = &from[end..];
        }
        self.escaped(text)
    }

    fn escaped(&mut self, text: &str) -> io::Result<()> {
        self.to.write_all(crate::cli::text::report(text).as_bytes())
    }
}

/// The length of the colour or style that this text begins with.
fn colour(text: &str) -> Option<usize> {
    let words = text.strip_prefix("\u{1b}[")?;
    let len = words.find(|c: char| !c.is_ascii_digit() && c != ';')?;
    (words[len..].starts_with('m') && len <= COLOUR).then_some(len + 3)
}

/// Whether the text can be the begin of a colour.
fn is_open(text: &str) -> bool {
    let words = text.strip_prefix('\u{1b}').unwrap_or("x");
    let words = words.strip_prefix('[').unwrap_or(words);
    words.len() <= COLOUR && words.chars().all(|c| c.is_ascii_digit() || c == ';')
}

impl<W: Write> Write for Shown<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if !self.is_checked {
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
        let open = text
            .rfind('\u{1b}')
            .filter(|start| is_open(&text[*start..]));
        let (text, open) = text.split_at(open.unwrap_or(text.len()));
        self.rest.splice(..0, open.bytes());
        self.show(text)?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.to.flush()
    }
}

// ---- The program on the server -------------------------------------------

/// What the link daemon hands to the `vmlab` that it starts, as one line on its
/// standard input. The input of the command follows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct HandedOver {
    words: Vec<String>,
    /// The lab of the command at the client.
    lab: Option<String>,
    /// The directory from which the command was run on the client.
    folder: PathBuf,
    /// Its folder in the mount.
    root: Option<PathBuf>,
    /// The client gives its files to this command.
    has_files: bool,
    /// The folder that the link daemon has for this client.
    client: PathBuf,
    terminal: Option<HandedTerminal>,
}

/// The pseudo-terminal, and which of the three it becomes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct HandedTerminal {
    path: String,
    input: bool,
    output: bool,
    errors: bool,
}

/// Makes this process the command that the link daemon has handed over.
pub(crate) fn take_over() -> Result<Cli> {
    let handed: HandedOver =
        serde_json::from_slice(&first_line()?).context("only the link daemon starts this")?;
    if let Some(terminal) = handed.terminal {
        // The first terminal that a new session opens is its own one, so Ctrl-C
        // in it reaches this process.
        nix::unistd::setsid().context("starting a session")?;
        let tty = rustix::fs::open(&terminal.path, OFlags::RDWR, Mode::empty())
            .context("opening the terminal")?;
        if terminal.input {
            rustix::stdio::dup2_stdin(&tty)?;
        }
        if terminal.output {
            rustix::stdio::dup2_stdout(&tty)?;
        }
        if terminal.errors {
            rustix::stdio::dup2_stderr(&tty)?;
        }
    }
    let client = client_paths::Client::new(handed.client);
    client_paths::serve(client.clone());
    let mut cli = parse(&handed.words)?;
    cli.mount_paths(&client, &handed.folder, handed.has_files)?;
    if let (Some(name), Some(root)) = (handed.lab, handed.root) {
        crate::cli::lab::set_lab_of_client(LabOfClient {
            name,
            root,
            has_files: handed.has_files,
        });
    }
    Ok(cli)
}

/// Reads no byte after the line: those belong to the command.
fn first_line() -> io::Result<Vec<u8>> {
    let mut line = Vec::new();
    let mut byte = [0];
    loop {
        match rustix::io::read(rustix::stdio::stdin(), &mut byte) {
            Ok(1) if byte[0] != b'\n' => line.push(byte[0]),
            Ok(_) => return Ok(line),
            Err(rustix::io::Errno::INTR) => {}
            Err(error) => return Err(error.into()),
        }
    }
}

// ---- The server ----------------------------------------------------------

/// Does what the client asks for on this channel. `program` is the `vmlab` of
/// this account. It comes back when the command has ended, which can be long
/// after the client has gone.
pub(crate) async fn serve(channel: Channel, program: &Path, owner: &Owner) {
    let (mut from, to) = tokio::io::split(channel);
    let to = Mutex::new(to);
    let request = match read_message(&mut from).await {
        Ok(Some(message)) => serde_json::from_slice::<Request>(&message),
        // The client went away, or the message was broken.
        _ => return,
    };
    let checked = match &request {
        Ok(request) => request.check().map(|checked| (request, checked)),
        Err(_) => Err(Refused {
            text: "The vmlab on the server does not understand this command. Update vmlab on both \
                   sides."
                .into(),
            code: 1,
        }),
    };
    // The lab counts as in use from here to the end of the command.
    let (checked, _in_use) = match checked {
        Ok((request, mut checked)) => match prepare(request, &mut checked, owner).await {
            Ok(in_use) => (Ok((request, checked)), in_use),
            Err(refused) => (Err(refused), None),
        },
        Err(refused) => (Err(refused), None),
    };
    let exit = match checked {
        Ok((request, checked)) => match Running::start(program, request, checked).await {
            Ok(running) => {
                let _ = send(&to, Answer::Started).await;
                running.run(&mut from, &to).await
            }
            Err(error) => {
                let text = format!("Cannot start vmlab on the server: {error}\n");
                let _ = send(&to, Answer::Errors(text.as_bytes())).await;
                Some(Exit::Code(1))
            }
        },
        Err(Refused { text, code }) => {
            let text = format!("{}\n", text.trim_end());
            let _ = send(&to, Answer::Errors(text.as_bytes())).await;
            Some(Exit::Code(code))
        }
    };
    if let Some(exit) = exit
        && send(&to, Answer::Exit(exit)).await.is_ok()
    {
        let _ = to.lock().await.shutdown().await;
    }
}

/// Puts the paths of the client into its mount, and makes sure that there is one
/// when the command needs files.
async fn prepare(
    request: &Request,
    checked: &mut Checked,
    owner: &Owner,
) -> Result<Option<InUse>, Refused> {
    let refused = |error: anyhow::Error| Refused {
        text: format!("The server cannot use the files of this machine: {error:#}"),
        code: 1,
    };
    let handed = &mut checked.handed;
    let client = owner.client().map_err(refused)?;
    handed.client = client.folder().to_owned();
    let Some(root) = &checked.root else {
        return Ok(None);
    };
    handed.root = Some(client.place(root));
    if !handed.has_files {
        return Ok(None);
    }
    let in_use = owner.uses(root);
    owner.mount().await.map_err(refused)?;
    let about = About {
        name: owner.name().to_owned(),
        home: request.home.clone(),
    };
    client.keep(&about).map_err(refused)?;
    Ok(Some(in_use))
}

async fn send(to: &Mutex<impl AsyncWrite + Unpin>, answer: Answer<'_>) -> io::Result<()> {
    send_message(&mut *to.lock().await, &answer.encode()).await
}

/// The near end of a pseudo-terminal.
struct Pty {
    near: AsyncFd<OwnedFd>,
    /// Without it the output would end before the program has opened it.
    far: OwnedFd,
    path: String,
}

impl Pty {
    fn open(terminal: &Terminal) -> io::Result<Self> {
        use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};

        let near = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC)?;
        grantpt(&near)?;
        unlockpt(&near)?;
        let path = ptsname(&near, Vec::new())?;
        let path = path.into_string().map_err(io::Error::other)?;
        let flags = OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC;
        let far = rustix::fs::open(&path, flags, Mode::empty())?;
        set_size(&near, terminal.size);
        if !terminal.keys {
            // The terminal at the client does both.
            let mut modes = rustix::termios::tcgetattr(&far)?;
            modes.local_modes.remove(LocalModes::ECHO);
            modes.output_modes.remove(OutputModes::OPOST);
            rustix::termios::tcsetattr(&far, OptionalActions::Now, &modes)?;
        }
        rustix::io::ioctl_fionbio(&near, true)?;
        Ok(Self {
            near: AsyncFd::new(near)?,
            far,
            path,
        })
    }
}

fn set_size(terminal: &OwnedFd, size: Size) {
    let size = Winsize {
        ws_row: size.rows,
        ws_col: size.columns,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    let _ = rustix::termios::tcsetwinsize(terminal, size);
}

async fn read_pty(near: &AsyncFd<OwnedFd>, piece: &mut [u8]) -> io::Result<usize> {
    let read = near
        .async_io(Interest::READABLE, |near| {
            Ok(rustix::io::read(near, &mut *piece)?)
        })
        .await;
    match read {
        // So a terminal says that nobody has it open any more.
        Err(error) if error.raw_os_error() == Some(rustix::io::Errno::IO.raw_os_error()) => Ok(0),
        read => read,
    }
}

async fn write_pty(near: &AsyncFd<OwnedFd>, mut bytes: &[u8]) -> io::Result<()> {
    while !bytes.is_empty() {
        let write = |near: &OwnedFd| Ok(rustix::io::write(near, bytes)?);
        let count = near.async_io(Interest::WRITABLE, write).await?;
        bytes = &bytes[count..];
    }
    Ok(())
}

/// A command that has started.
struct Running {
    child: tokio::process::Child,
    pid: Pid,
    /// The input of the command when it is no terminal.
    input: Option<ChildStdin>,
    pty: Option<(Pty, Terminal)>,
    goes_on: bool,
}

impl Running {
    async fn start(program: &Path, request: &Request, checked: Checked) -> io::Result<Self> {
        let Checked {
            mut handed,
            goes_on,
            ..
        } = checked;
        let terminal = request.terminal.unwrap_or_default();
        let pty = match request.terminal {
            Some(terminal) => Some((Pty::open(&terminal)?, terminal)),
            None => None,
        };
        handed.terminal = pty.as_ref().map(|(pty, terminal)| HandedTerminal {
            path: pty.path.clone(),
            input: terminal.input,
            output: terminal.output,
            errors: terminal.errors,
        });
        let pipe_unless = |is_terminal| match is_terminal {
            true => Stdio::null(),
            false => Stdio::piped(),
        };
        let mut command = Command::new(program);
        for name in VARIABLES.iter().chain(&NOT_FROM_THE_ACCOUNT) {
            command.env_remove(name);
        }
        command
            .arg(HANDED_OVER)
            .envs(&request.variables)
            .current_dir("/")
            .stdin(Stdio::piped())
            .stdout(pipe_unless(terminal.output))
            .stderr(pipe_unless(terminal.errors))
            .kill_on_drop(true);
        if pty.is_none() {
            command.process_group(0);
        }
        let mut child = command.spawn()?;
        let mut input = child.stdin.take();
        let line = [json(&handed), vec![b'\n']].concat();
        if let Some(input) = &mut input {
            // One that ends without reading it says why with its exit code.
            let _ = input.write_all(&line).await;
        }
        let pid = child.id().and_then(|pid| i32::try_from(pid).ok());
        Ok(Self {
            pid: Pid::from_raw(pid.expect("it was not waited for")),
            child,
            input: input.filter(|_| request.input && !terminal.input),
            pty,
            goes_on,
        })
    }

    /// Carries input and output until the command has ended. `None` when the
    /// client went away before that.
    async fn run(
        self,
        from: &mut (impl AsyncRead + Unpin),
        to: &Mutex<impl AsyncWrite + Unpin>,
    ) -> Option<Exit> {
        let Self {
            mut child,
            pid,
            input,
            pty,
            goes_on,
        } = self;
        let (pty, far, terminal) = match pty {
            Some((Pty { near, far, .. }, terminal)) => (Some(near), Some(far), terminal),
            None => (None, None, Terminal::default()),
        };
        let pty = pty.as_ref();
        let (output, errors) = (child.stdout.take(), child.stderr.take());
        let is_alive = AtomicBool::new(true);
        let signal = |signal| {
            // Its number can belong to somebody else after its end. Before it has
            // its own session, it is in no group of its own.
            if is_alive.load(Ordering::Relaxed) && killpg(pid, signal).is_err() {
                let _ = kill(pid, signal);
            }
        };

        let status = async {
            let status = child.wait().await;
            is_alive.store(false, Ordering::Relaxed);
            // Now the output of the terminal ends when all that uses it is gone.
            drop(far);
            status
        };
        let screen = async {
            let Some(near) = pty else { return };
            let mut piece = vec![0; PIECE];
            while let Ok(count @ 1..) = read_pty(near, &mut piece).await {
                let bytes = &piece[..count];
                // Without both it is only the terminal of the input.
                let answer = match terminal {
                    Terminal { output: true, .. } => Answer::Output(bytes),
                    Terminal { errors: true, .. } => Answer::Errors(bytes),
                    _ => continue,
                };
                let _ = send(to, answer).await;
            }
        };
        let (keep, mut waiting) = mpsc::unbounded_channel();
        let held = AtomicUsize::new(0);
        let feed = async {
            feed(
                &mut waiting,
                input,
                pty.filter(|_| terminal.input),
                &held,
                to,
            )
            .await;
            std::future::pending().await
        };
        let work = async {
            let all = async {
                let copies = async {
                    tokio::join!(
                        copy(output, to, |bytes| Answer::Output(bytes)),
                        copy(errors, to, |bytes| Answer::Errors(bytes)),
                        screen,
                    )
                };
                tokio::join!(status, copies).0
            };
            tokio::select! {
                status = all => status,
                () = feed => unreachable!("it never ends"),
            }
        };
        let mut work = std::pin::pin!(work);
        // It ends when the client is gone, or breaks a rule.
        let client = async {
            while let Ok(Some(message)) = read_message(from).await {
                match Sent::decode(&message) {
                    Some(Sent::Input(bytes)) => {
                        if held.fetch_add(bytes.len(), Ordering::Relaxed) + bytes.len() > INPUT {
                            return;
                        }
                        let _ = keep.send(Some(bytes.to_vec()));
                    }
                    Some(Sent::InputEnd) => {
                        let _ = keep.send(None);
                    }
                    Some(Sent::Size(size)) => {
                        if let Some(near) = pty {
                            set_size(near.get_ref(), size);
                        }
                    }
                    Some(Sent::Interrupt) => signal(Signal::SIGINT),
                    None => return,
                }
            }
        };
        tokio::select! {
            status = &mut work => return Some(status.map_or(Exit::Code(1), Exit::of)),
            () = client => {}
        }
        if goes_on {
            // No input comes any more.
            let _ = keep.send(None);
            let _ = work.await;
            return None;
        }
        // It does not see an end of its input: it would take a part of a password or
        // of a text for all of it.
        signal(Signal::SIGHUP);
        if tokio::time::timeout(HANG_UP, &mut work).await.is_err() {
            signal(Signal::SIGKILL);
            // Something else can have the pipes still.
            let _ = tokio::time::timeout(HANG_UP, &mut work).await;
        }
        None
    }
}

/// Gives the input to the command. Input that it does not take any more counts as
/// taken, as the client must not wait for that.
async fn feed(
    waiting: &mut mpsc::UnboundedReceiver<Option<Vec<u8>>>,
    mut pipe: Option<ChildStdin>,
    terminal: Option<&AsyncFd<OwnedFd>>,
    held: &AtomicUsize,
    to: &Mutex<impl AsyncWrite + Unpin>,
) {
    /// Ctrl-D, the end of the input of a terminal.
    const END: u8 = 4;

    while let Some(piece) = waiting.recv().await {
        let is_end = piece.is_none();
        let bytes = piece.unwrap_or_else(|| vec![END]);
        if let Some(terminal) = terminal {
            let _ = write_pty(terminal, &bytes).await;
        } else if is_end {
            pipe = None;
        } else if let Some(open) = &mut pipe
            && open.write_all(&bytes).await.is_err()
        {
            pipe = None;
        }
        if !is_end {
            held.fetch_sub(bytes.len(), Ordering::Relaxed);
            let _ = send(to, Answer::Taken(bytes.len() as u32)).await;
        }
    }
}

/// Sends what the command writes. Without the client it goes nowhere, so that a
/// command that goes on does not wait for somebody to read it.
async fn copy(
    from: Option<impl AsyncRead + Unpin>,
    to: &Mutex<impl AsyncWrite + Unpin>,
    answer: impl Fn(&[u8]) -> Answer<'_>,
) {
    let Some(mut from) = from else { return };
    let mut piece = vec![0; PIECE];
    while let Ok(count @ 1..) = from.read(&mut piece).await {
        let _ = send(to, answer(&piece[..count])).await;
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

/// Adds an option to the words of a command, before those that are for another
/// program.
pub(crate) fn add_option(words: &mut Vec<String>, option: String) {
    let end = words.iter().position(|word| word == "--");
    words.insert(end.unwrap_or(words.len()), option);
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
            root: Some("/home/ann/lab".into()),
            home: "/home/ann".into(),
            variables: BTreeMap::new(),
            input: false,
            terminal: None,
        }
    }

    fn refusal(request: &Request) -> String {
        let refused = request.check().err().expect("it was refused");
        refused.text
    }

    #[test]
    fn only_allowed_commands_run_on_the_server() {
        for (words, goes_on) in [
            (&["status", "-v"][..], false),
            (&["up", "a"], true),
            (&["validate"], false),
            (&["down", "a"], true),
            (&["destroy"], true),
            (&["pull"], true),
            (&["exec", "a", "--", "rm", "-rf", "$(id)"], false),
            (&["shell", "web/a"], false),
            (&["console", "web/a"], false),
            (&["logs", "-f", "web"], false),
            (&["vm", "start", "a"], true),
            (&["vm", "stop", "web/a", "--force"], true),
            (&["snapshot", "create", "s"], true),
            (&["snapshot", "restore", "s", "--vm", "web/a"], true),
            (&["snapshot", "list", "a"], false),
            (&["snapshot", "delete", "a", "s"], true),
            (&["lab", "list", "--json"], false),
            (&["lab", "info", "web"], false),
            (&["lab", "stop", "web"], true),
            (&["lab", "destroy", "web"], true),
            (&["vm", "ip", "a"], false),
            (&["vm", "sendkeys", "a", "ret"], true),
            (&["container", "logs", "a", "-f"], false),
            (&["playbook", "apply", "a"], true),
            (&["doctor"], false),
            (&["usb", "list"], false),
            (&["template", "pull", "ghcr.io/a/b:1"], true),
            // Half of the input must not be taken for all of it.
            (
                &["template", "login", "r", "-u", "u", "--password-stdin"],
                false,
            ),
            (&["clipboard", "set", "a"], false),
            (&["clipboard", "set", "a", "text"], true),
        ] {
            let checked = request(words).check().ok().expect("it may run");
            assert_eq!(checked.handed.words, words);
            assert_eq!(checked.handed.lab.as_deref(), Some("demo"));
            assert_eq!(checked.goes_on, goes_on, "{words:?}");
            assert_eq!(checked.root.as_deref(), Some(Path::new("/home/ann/lab")));
        }
        for (words, why) in [
            (
                &["dev", "sync", "status"][..],
                "`dev` does not work with a server yet",
            ),
            (
                &["lab", "move", "web"],
                "`lab move` does not work with a server. The disks",
            ),
            (
                &["debug", "a", "gdb"],
                "`debug gdb` does not work with a server. It opens a port",
            ),
            (
                &["vm", "sendkeys", "../a", "ret"],
                "is no name of a lab or a machine",
            ),
            (
                &["console", "a", "--clipboard"],
                "`console --clipboard` does not work",
            ),
            (&["server", "pair"], "does not run over the connection"),
            (&["server", "clients"], "does not run over the connection"),
            (&["server", "new-key"], "does not run over the connection"),
            (&["__supervisord"], "does not run over the connection"),
            (&["__linkd"], "does not run over the connection"),
            (&["__command"], "does not run over the connection"),
            (&["__deliver", "/tmp"], "does not run over the connection"),
            (&["daemon", "stop"], "does not run over the connection"),
            (&["--server", "other", "status"], "to another one"),
            (&["status", "--server="], "to another one"),
            (&["status", "--no-such-option"], "--no-such-option"),
            (&["no-such-command"], "no-such-command"),
            (&["logs", "../../x"], "is no name of a lab or a machine"),
            (&["lab", "info", "a;id"], "is no name of a lab or a machine"),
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
            request.root = lab.map(|_| "/home/ann/lab".into());
            // One that names its lab needs none, but a wrong one is wrong.
            request.words = vec!["lab".into(), "list".into()];
            assert_eq!(request.check().is_ok(), lab.is_none(), "{lab:?}");
        }
        for root in [
            None,
            Some(""),
            Some("lab"),
            Some("/home/../../etc"),
            Some("/home/./ann"),
            Some("/home//ann"),
            Some("/home/ann/"),
        ] {
            let mut request = request(&["status"]);
            request.root = root.map(PathBuf::from);
            assert!(refusal(&request).contains("not a full path"), "{root:?}");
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
    fn an_option_goes_before_the_words_of_another_program() {
        for (words, all) in [
            (
                &["template", "push", "a"][..],
                &["template", "push", "a", "--x=1"][..],
            ),
            (
                &["template", "push", "--", "a"],
                &["template", "push", "--x=1", "--", "a"],
            ),
        ] {
            let mut words: Vec<_> = words.iter().map(|word| (*word).to_owned()).collect();
            add_option(&mut words, "--x=1".into());
            assert_eq!(words, all);
        }
    }

    #[test]
    fn each_message_comes_back_as_it_was() {
        for answer in [
            Answer::Output(b"a\xff"),
            Answer::Errors(b""),
            Answer::Exit(Exit::Code(3)),
            Answer::Exit(Exit::Signal(9)),
            Answer::Started,
            Answer::Taken(70_000),
        ] {
            assert_eq!(Answer::decode(&answer.encode()).unwrap(), answer);
        }
        for broken in [&b""[..], &[9, 1], &[EXIT, b'x'], &[TAKEN, 1]] {
            assert_eq!(Answer::decode(broken), None);
        }
        assert_eq!(Exit::Signal(9).code(), 137);
        let size = Size {
            columns: 132,
            rows: 43,
        };
        for sent in [
            Sent::Input(b"a\xff"),
            Sent::InputEnd,
            Sent::Size(size),
            Sent::Interrupt,
        ] {
            assert_eq!(Sent::decode(&sent.encode()).unwrap(), sent);
        }
        for broken in [&b""[..], &[9, 1], &[SIZE, b'x']] {
            assert_eq!(Sent::decode(broken), None);
        }
    }

    fn shown(is_checked: bool, pieces: &[&[u8]]) -> String {
        let mut shown = Shown {
            to: Vec::new(),
            is_checked,
            rest: Vec::new(),
        };
        for piece in pieces {
            shown.write_all(piece).unwrap();
        }
        shown.finish().unwrap();
        String::from_utf8_lossy(&shown.to).into_owned()
    }

    #[test]
    fn a_server_cannot_steer_the_terminal_of_the_client() {
        // A character in two pieces stays whole.
        let pieces: &[&[u8]] = &[b"lab \xc3", b"\xa9\n\x1b]0;x\x07"];
        assert_eq!(shown(true, pieces), "lab é\n\\u{1b}]0;x\\u{7}");
        assert_eq!(shown(false, pieces), "lab é\n\x1b]0;x\x07");
        assert_eq!(shown(true, &[b"\xff\xff\n"]), "\u{fffd}\u{fffd}\n");
        for steers in ["\x1b[2J", "\x1b[1;1H", "\x1b[?25l", "\x1b[5n", "\x1bc"] {
            let text = shown(true, &[steers.as_bytes()]);
            assert!(!text.contains('\x1b'), "{steers:?}: {text:?}");
        }
    }

    #[test]
    fn colours_pass_also_in_pieces() {
        let text = "\x1b[2m10:00\x1b[0m  \x1b[36mvm.ready\x1b[0m é\n\x1b[m";
        for at in 0..text.len() {
            let (one, other) = text.as_bytes().split_at(at);
            assert_eq!(shown(true, &[one, other]), text, "{at}");
        }
        // What never becomes a colour is shown at the end.
        assert_eq!(shown(true, &[b"a\x1b[3"]), "a\\u{1b}[3");
        let long = format!("\x1b[{}m", "1;".repeat(COLOUR));
        assert!(!shown(true, &[long.as_bytes()]).contains('\x1b'));
    }
}
