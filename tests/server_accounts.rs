//! Server mode with real accounts: the port service, `vmlab server allow` and
//! a link daemon in each account, where the kernel says who is who (U1 to U6 of
//! `docs/plans/server-mode/DESIGN.md`).
//!
//! It makes accounts and needs root, so it runs only in a container that is
//! thrown away: `just ci::server-accounts-test`.

use std::io::{BufRead as _, BufReader, Read as _};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Output, Stdio};
use std::time::{Duration, Instant};

use tokio::io::AsyncWriteExt as _;
use tokio::net::TcpStream;
use vmlab_link::accounts::ClientNumber;
use vmlab_link::conn::Connection;
use vmlab_link::hello::{self, Answer, Hello, Purpose};
use vmlab_link::key::{KeyPair, PublicKey};
use vmlab_link::mux::{Kind, Side};
use vmlab_link::tls::{Client, ServerKey, TlsError};
use vmlab_port::list::{Client as Paired, List};

const STATE: &str = "/var/lib/vmlab-port";
const RUN: &str = "/run/vmlab-port";
const ADDRESS: &str = "127.0.0.1:8655";

struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn command(user: &str, program: &Path, words: &[&str]) -> Command {
    let mut command = Command::new("setpriv");
    command.args(["--reuid", user, "--regid", user, "--init-groups"]);
    command.env("HOME", format!("/home/{user}"));
    command.arg(program).args(words);
    command.stdin(Stdio::null());
    command
}

fn vmlab() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_vmlab"))
}

fn port_program() -> PathBuf {
    std::env::var_os("VMLAB_PORT_BIN")
        .expect("VMLAB_PORT_BIN names the port service")
        .into()
}

fn must(program: &str, words: &[&str]) {
    let status = Command::new(program).args(words).status().unwrap();
    assert!(status.success(), "{program} {words:?}");
}

fn text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned() + &String::from_utf8_lossy(&output.stderr)
}

fn allow(caller: &str, user: &str) -> Output {
    let words = ["server", "allow", user];
    command(caller, vmlab(), &words).output().unwrap()
}

fn start_service() -> Running {
    let service = command("vmlab-port", &port_program(), &["--address", "127.0.0.1"])
        .spawn()
        .unwrap();
    wait_for("the port service", || {
        std::net::TcpStream::connect(ADDRESS).is_ok()
            && Path::new(RUN).join("accounts.sock").exists()
    });
    Running(service)
}

fn link_daemon(user: &str) -> Running {
    Running(command(user, vmlab(), &["__linkd"]).spawn().unwrap())
}

fn wait_for(what: &str, mut ready: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !ready() {
        assert!(Instant::now() < end, "{what} did not come");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// `vmlab server` with these words, as this user.
fn run_server(user: &str, words: &[&str]) -> Output {
    let words = [&["server"], words].concat();
    command(user, vmlab(), &words).output().unwrap()
}

/// Opens a pairing, and gives the command that it prints after `vmlab server`.
fn open_pairing(user: &str) -> (Running, BufReader<ChildStdout>, Vec<String>) {
    open_pairing_with(user, &[])
}

fn open_pairing_with(user: &str, more: &[&str]) -> (Running, BufReader<ChildStdout>, Vec<String>) {
    let words = [&["server", "pair"], more].concat();
    let mut waiting = command(user, vmlab(), &words);
    let mut waiting = Running(waiting.stdout(Stdio::piped()).spawn().unwrap());
    let mut lines = BufReader::new(waiting.0.stdout.take().unwrap());
    loop {
        let mut line = String::new();
        assert!(lines.read_line(&mut line).unwrap() > 0, "no command came");
        if let Some(words) = line.trim().strip_prefix("vmlab server ") {
            let words = words.split(' ').map(str::to_owned).collect();
            return (waiting, lines, words);
        }
    }
}

/// The whole way of a client: pair, connect, be listed, be removed. `laptop`
/// and `phone` are accounts that stand for other machines.
fn pair_and_remove() {
    let run = |user: &str, words: &[String]| {
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        run_server(user, &words)
    };
    let (_waiting, mut lines, mut words) = open_pairing("alice");
    assert_eq!(words[..2], ["add", "127.0.0.1:8655"]);
    words.extend(["--name", "laptop", "--as", "lab"].map(String::from));
    let output = run("laptop", &words);
    assert!(output.status.success(), "{}", text(&output));
    let shown = text(&output);
    assert!(
        shown.contains("Paired with the server \"lab\" as the account alice"),
        "{shown}"
    );
    let mut rest = String::new();
    lines.read_to_string(&mut rest).unwrap();
    assert!(rest.contains("Paired: \"laptop\""), "{rest}");
    // One use only.
    let output = run("phone", &words);
    assert!(!output.status.success());
    let shown = text(&output);
    assert!(shown.contains("wrong, too old or used"), "{shown}");
    assert!(!shown.contains(&words[5]), "the code is in the output");
    let (_waiting, _lines, words) = open_pairing("bob");
    let output = run(
        "phone",
        &[words, vec!["--name".into(), "phone".into()]].concat(),
    );
    assert!(output.status.success(), "{}", text(&output));

    // Each one sees its own clients, and root sees all.
    for (user, seen) in [
        ("alice", [true, false]),
        ("bob", [false, true]),
        ("root", [true, true]),
    ] {
        let shown = text(&run_server(user, &["clients"]));
        let found = ["laptop", "phone"].map(|name| shown.contains(name));
        assert_eq!(found, seen, "{user}: {shown}");
    }
    let output = run_server("mallory", &["clients"]);
    assert!(text(&output).contains("may not use"), "{}", text(&output));

    // Bob cannot touch the client of alice, and she can.
    let output = run_server("bob", &["remove", "laptop"]);
    assert!(!output.status.success());
    let shown = text(&output);
    assert!(shown.contains("has no client \"laptop\""), "{shown}");
    let output = run_server("alice", &["disallow", "bob"]);
    assert!(
        text(&output).contains("Run it as root"),
        "{}",
        text(&output)
    );

    // The files of the client hold what it needs, and only it can read them.
    let folder = Path::new("/home/laptop/.config/vmlab/servers");
    let entry = std::fs::read(folder.join("lab/server.json")).unwrap();
    let entry: serde_json::Value = serde_json::from_slice(&entry).unwrap();
    assert_eq!(entry["account"], "alice");
    let key: PublicKey = entry["key"].as_str().unwrap().parse().unwrap();
    must(
        "cp",
        &["/home/laptop/.config/vmlab/servers/lab/key", "/root/key"],
    );
    must("chown", &["root", "/root/key"]);
    let pair = KeyPair::load(Path::new("/root/key")).unwrap();
    // Her link daemon may still be starting.
    wait_for_status(key, &pair, "alice");
    assert_eq!(status(key, &pair).unwrap()["client"], "laptop");

    // The same client through its own commands, two of them at the same time.
    let lab = Path::new("/home/laptop/lab");
    std::fs::create_dir(lab).unwrap();
    std::fs::write(
        lab.join("vmlab.wcl"),
        "import <vmlab.wcl>\nlab \"web\" {}\n",
    )
    .unwrap();
    must("chown", &["-R", "laptop", "/home/laptop/lab"]);
    let laptop = |words: &[&str]| {
        let mut command = command("laptop", vmlab(), words);
        command.current_dir(lab);
        command.output().unwrap()
    };
    std::thread::scope(|scope| {
        let status = || laptop(&["--server", "lab", "status"]);
        for output in [scope.spawn(status), scope.spawn(status)] {
            let output = output.join().unwrap();
            assert!(output.status.success(), "{}", text(&output));
            let shown = String::from_utf8_lossy(&output.stdout);
            assert_eq!(shown, "lab \"web\": not running\n");
        }
    });
    let output = laptop(&["server", "use", "lab"]);
    assert!(output.status.success(), "{}", text(&output));
    let output = laptop(&["status", "--json"]);
    let shown: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(shown["running"], false);
    // A command that has no way to the server yet does not run here instead.
    let output = laptop(&["vm", "restart", "box"]);
    assert!(!output.status.success());
    let shown = text(&output);
    assert!(
        shown.contains("`vm restart` does not work with a server yet"),
        "{shown}"
    );
    let output = laptop(&["server", "status"]);
    let shown = text(&output);
    assert!(
        shown.contains("alice") && shown.contains("up, vmlab"),
        "{shown}"
    );
    assert!(
        shown.contains("The lab in this folder uses \"lab\""),
        "{shown}"
    );

    others_at_the_client_program();
    commands(&laptop);

    // A client that is connected is cut off at once.
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let connection = runtime.block_on(connect(key, &pair)).unwrap();
    let start = Instant::now();
    let output = run_server("alice", &["remove", "laptop"]);
    assert!(output.status.success(), "{}", text(&output));
    assert!(text(&output).contains("was cut"), "{}", text(&output));
    runtime.block_on(connection.ended());
    assert!(start.elapsed() < Duration::from_secs(5), "it took too long");
    assert_eq!(status(key, &pair), Err("not known".into()));
    let output = laptop(&["status"]);
    assert!(!output.status.success());
    let shown = text(&output);
    assert!(shown.contains("does not know this machine"), "{shown}");
    let output = laptop(&["server", "forget", "lab"]);
    assert!(
        text(&output).contains("/home/laptop/lab"),
        "{}",
        text(&output)
    );
    let output = laptop(&["status"]);
    assert!(text(&output).contains("not paired"), "{}", text(&output));
    let output = laptop(&["server", "use", "--local"]);
    assert!(output.status.success(), "{}", text(&output));

    // A name that was paired again leads to the new account at once, also while
    // the client program still has the connection to the old one.
    for account in ["alice", "bob"] {
        let (_waiting, _lines, words) = open_pairing(account);
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        let words = [
            &["server"],
            &words[..],
            &["--name", "laptop", "--as", "lab"],
        ]
        .concat();
        let output = laptop(&words);
        assert!(output.status.success(), "{}", text(&output));
        let output = laptop(&["--server", "lab", "status"]);
        assert!(output.status.success(), "{}", text(&output));
        let shown = text(&run_server(account, &["clients"]));
        assert!(shown.contains(", up"), "{account}: {shown}");
        let output = laptop(&["server", "forget", "lab"]);
        assert!(output.status.success(), "{}", text(&output));
    }
    wait_for("the end of the forgotten connections", || {
        !text(&run_server("root", &["clients"])).contains(", up")
    });
    for account in ["alice", "bob"] {
        let output = run_server(account, &["remove", "laptop"]);
        assert!(output.status.success(), "{}", text(&output));
    }
    let output = run_server("root", &["remove", "phone"]);
    assert!(output.status.success(), "{}", text(&output));
}

/// P5: the client program works only for its own account. The folder of its socket
/// keeps the others out, and it refuses root by the uid.
fn others_at_the_client_program() {
    use std::os::unix::fs::MetadataExt as _;
    use std::os::unix::net::UnixStream;

    let uid = std::fs::metadata("/home/laptop").unwrap().uid();
    let folder = format!("/tmp/vmlab-{uid}");
    let socket = Path::new(&folder).join("client.sock");
    let output = command("phone", Path::new("ls"), &[&folder])
        .output()
        .unwrap();
    assert!(text(&output).contains("Permission denied"), "{output:?}");
    let mut stream = UnixStream::connect(&socket).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    // Its own callers get a greeting first.
    assert_eq!(stream.read(&mut [0; 1]).unwrap(), 0);
}

/// `vmlab` in the folder of the lab, on the server or at the client.
type Vmlab<'a> = &'a dyn Fn(&[&str]) -> Output;

/// Exit code, output and errors, without the place of the mount in them.
fn all(output: &Output, mount: &str) -> (Option<i32>, String, String) {
    // The client reads its own paths.
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).replace(mount, "");
    (
        output.status.code(),
        text(&output.stdout),
        text(&output.stderr),
    )
}

/// The same command on the server, in the mount, and through the connection. A lab
/// without machines runs here, as nothing in this container can start one. The scenario
/// `server_commands` of the e2e suite has machines.
fn commands(laptop: Vmlab) {
    let folder = "/home/laptop/lab";
    let write = |machines: &str| {
        let lan = "segment \"lan\" { subnet = \"10.5.0.0/24\" }";
        let lab = format!("import <vmlab.wcl>\nlab \"web\" {{\n{lan}\n{machines}\n}}\n");
        std::fs::write(Path::new(folder).join("vmlab.wcl"), lab).unwrap();
    };
    write("");
    let up = || {
        let output = laptop(&["up"]);
        assert!(output.status.success(), "{}", text(&output));
    };
    up();
    let clients = std::fs::read_dir("/home/alice/.local/state/vmlab/clients").unwrap();
    let clients = clients.map(|entry| entry.unwrap().path());
    let clients: Vec<PathBuf> = clients.filter(|path| path.is_dir()).collect();
    let [client] = &clients[..] else {
        panic!("{clients:?}");
    };
    let mount = client.join("root").display().to_string();
    // Only her programs may look into the mount.
    let there = format!("{mount}{folder}");
    let alice = |words: &[&str]| {
        let words = [&["-C", &there, vmlab().to_str().unwrap()], words].concat();
        command("alice", Path::new("env"), &words).output().unwrap()
    };
    let all = |output: &Output| all(output, &mount);
    // F1: the kernel lets nobody else in, also not root, who may look into her home.
    let lab_file = format!("{there}/vmlab.wcl");
    for (user, is_let_in) in [
        ("alice", true),
        ("bob", false),
        ("mallory", false),
        ("root", false),
    ] {
        for (program, path) in [("cat", &lab_file), ("ls", &mount), ("stat", &lab_file)] {
            let output = command(user, Path::new(program), &[path]).output().unwrap();
            let shown = text(&output);
            assert_eq!(output.status.success(), is_let_in, "{user}: {shown}");
            assert!(is_let_in || shown.contains("Permission denied"), "{shown}");
        }
    }
    // A machine that ran before: the lab file has it, and its log is there.
    write("container \"box\" { image = \"alpine\" profile = \"container\" }");
    let logs = Path::new("/home/alice/.local/state/vmlab/labs/web/containers/box");
    std::fs::create_dir_all(logs).unwrap();
    let lines: String = (0..500).map(|n| format!("line {n}\n")).collect();
    std::fs::write(logs.join("console.log"), lines).unwrap();
    must(
        "chown",
        &["-R", "alice", "/home/alice/.local/state/vmlab/labs"],
    );

    let same = |words: &[&str]| {
        let (there, here) = (all(&alice(words)), all(&laptop(words)));
        assert_eq!(here, there, "{words:?}");
        here
    };
    for words in [
        &["status"][..],
        &["status", "-v"],
        &["status", "--json"],
        &["lab", "list"],
        &["lab", "list", "--json"],
        &["lab", "info", "web"],
        &["lab", "info", "web", "-v"],
        &["logs"],
        &["logs", "web"],
        &["logs", "box"],
        &["logs", "web/box", "-n", "7"],
        &["logs", "-o", "jsonl"],
    ] {
        let (code, output, _) = same(words);
        assert_eq!(code, Some(0), "{words:?}");
        assert!(!output.is_empty(), "{words:?}");
    }
    // What fails there or has nothing to do says so here, in the same words.
    for words in [
        &["exec", "box", "--", "id"][..],
        &["exec", "web/box", "--", "id"],
        &["exec", "other/box", "--", "id"],
        &["shell", "box"],
        &["snapshot", "list", "box"],
        &["snapshot", "create", "one", "--vm", "box"],
        &["snapshot", "restore", "one", "--vm", "box"],
        &["snapshot", "delete", "box", "one"],
        &["vm", "stop", "box"],
        &["down", "box"],
        // There is no network.
        &["pull"],
        &["pull", "box"],
        &["pull", "other"],
        &["logs", "other"],
        &["logs", "web/other"],
        &["lab", "info", "other"],
        &["lab", "stop", "other"],
        &["lab", "destroy", "other"],
        &["lab", "info"],
        &["logs", "-n", "many"],
    ] {
        let (_, output, errors) = same(words);
        assert!(!output.is_empty() || !errors.is_empty(), "{words:?}");
    }

    // In a terminal it has the colours and the lines of one.
    let in_terminal = |user: &str, folder: &str, words: &str| {
        let line = format!("stty cols 91 rows 33; {} {words}", vmlab().display());
        let words = ["-C", folder, "script", "-qec", &line, "/dev/null"];
        all(&command(user, Path::new("env"), &words).output().unwrap())
    };
    for words in ["logs -n 3", "status", "lab info other"] {
        let there = in_terminal("alice", &there, words);
        let here = in_terminal("laptop", folder, words);
        assert_eq!(here, there, "{words}");
        assert_eq!(
            here.1.contains("\u{1b}["),
            words.starts_with("logs"),
            "{here:?}"
        );
    }

    // No word of a client becomes a command of a shell on the server.
    let evil = "$(touch /tmp/evil); `touch /tmp/evil`; touch /tmp/evil | touch /tmp/evil";
    for words in [
        &["exec", "box", "--", evil][..],
        &["exec", "box", "--", "sh", "-c", evil],
        &["exec", "box", "--user", evil, "--password", evil],
        &["snapshot", "create", evil],
        &["snapshot", "delete", "box", evil],
        &["logs", "-n", evil],
    ] {
        same(words);
    }
    // One that is a path does not get to the place where it would be used.
    for words in [
        &["logs", evil][..],
        &["logs", "../../../../../etc"],
        &["lab", "info", evil],
        &["down", evil],
    ] {
        let (code, _, errors) = all(&laptop(words));
        assert_eq!(code, Some(1), "{words:?}");
        assert!(errors.contains("no name of a lab"), "{errors}");
    }
    assert!(!Path::new("/tmp/evil").exists());

    write("");
    // What changes something, each time from the same state.
    for words in [
        &["down"][..],
        &["destroy"],
        &["lab", "stop", "web"],
        &["lab", "stop", "web", "--force"],
        &["lab", "destroy", "web"],
    ] {
        let there = all(&alice(words));
        up();
        assert_eq!(all(&laptop(words)), there, "{words:?}");
        assert_eq!(there.0, Some(0), "{words:?}: {there:?}");
        let (_, output, _) = same(&["status"]);
        assert!(output.contains("not running"), "{words:?}: {output}");
        up();
    }
    let output = laptop(&["down"]);
    assert!(output.status.success(), "{}", text(&output));
}

/// Starts a command of the client that ends only when somebody ends it, and
/// waits for its first line.
fn follow(folder: &str) -> (Running, BufReader<ChildStdout>) {
    let mut logs = command("laptop", vmlab(), &["logs", "-f"]);
    logs.current_dir(folder);
    logs.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut logs = Running(logs.spawn().unwrap());
    let mut lines = BufReader::new(logs.0.stdout.take().unwrap());
    let mut line = String::new();
    assert!(lines.read_line(&mut line).unwrap() > 0, "no line came");
    (logs, lines)
}

/// The end of the command: its exit code and its errors.
fn end_of(mut running: Running) -> (Option<i32>, String) {
    wait_for("the end of the command", || {
        running.0.try_wait().unwrap().is_some()
    });
    let mut errors = String::new();
    let from = running.0.stderr.as_mut().unwrap();
    from.read_to_string(&mut errors).unwrap();
    (running.0.wait().unwrap().code(), errors)
}

/// Ctrl-C, a connection that is cut, and a new key of the server.
fn cut_and_new_key(service: Running) -> Running {
    const FOLDER: &str = "/home/laptop/lab";
    let laptop = |words: &[&str]| {
        let mut command = command("laptop", vmlab(), words);
        command.current_dir(FOLDER).output().unwrap()
    };
    let pair = |more: &[&str]| {
        let (_waiting, _lines, words) = open_pairing_with("alice", more);
        let mut words: Vec<&str> = words.iter().map(String::as_str).collect();
        words.insert(0, "server");
        words.extend(["--name", "laptop"]);
        if more.is_empty() {
            words.extend(["--as", "lab"]);
        }
        let output = laptop(&words);
        assert!(output.status.success(), "{}", text(&output));
    };
    let is_running = || {
        let output = laptop(&["status"]);
        let shown = text(&output);
        assert!(output.status.success(), "{shown}");
        assert!(shown.contains("SEGMENT"), "{shown}");
    };
    let programs = || {
        let words = ["-u", "alice", "-f", "__command"];
        let output = Command::new("pgrep").args(words).output().unwrap();
        output.stdout.len()
    };
    pair(&[]);
    for words in [&["server", "use", "lab"][..], &["up"]] {
        let output = laptop(words);
        assert!(output.status.success(), "{}", text(&output));
    }
    is_running();

    let (logs, _lines) = follow(FOLDER);
    assert_ne!(programs(), 0);
    must("kill", &["-INT", &logs.0.id().to_string()]);
    assert_eq!(end_of(logs).0, Some(130));
    wait_for("the end of the command on the server", || programs() == 0);

    let (logs, _lines) = follow(FOLDER);
    drop(service);
    let (code, errors) = end_of(logs);
    assert_eq!(code, Some(1), "{errors}");
    assert!(errors.contains("was lost"), "{errors}");
    assert!(errors.contains("Running machines go on"), "{errors}");
    wait_for("the end of the command on the server", || programs() == 0);
    let service = start_service();
    wait_for("the connection", || laptop(&["status"]).status.success());
    is_running();

    // Only root changes the key, and it ends each connection.
    let output = run_server("alice", &["new-key", "--yes"]);
    assert!(!output.status.success());
    assert!(
        text(&output).contains("Run it as root"),
        "{}",
        text(&output)
    );
    let output = run_server("root", &["new-key"]);
    assert!(!output.status.success(), "it did not wait for a yes");
    is_running();
    let (logs, _lines) = follow(FOLDER);
    let output = run_server("root", &["new-key", "--yes"]);
    assert!(output.status.success(), "{}", text(&output));
    let (_, errors) = end_of(logs);
    assert!(errors.contains("was lost"), "{errors}");
    let output = laptop(&["status"]);
    assert!(!output.status.success());
    let shown = text(&output);
    assert!(shown.contains("another key"), "{shown}");
    assert!(shown.contains("pair --replace <client>"), "{shown}");

    // The folder still uses the server, and finds its lab there.
    pair(&["--replace", "laptop"]);
    is_running();
    let output = laptop(&["down"]);
    assert!(output.status.success(), "{}", text(&output));
    let output = run_server("alice", &["remove", "laptop"]);
    assert!(output.status.success(), "{}", text(&output));
    service
}

/// What the client with this key gets: the answer to `status`, or why not.
fn status(server: PublicKey, pair: &KeyPair) -> Result<serde_json::Value, String> {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        let connection = connect(server, pair).await?;
        let mut channel = connection.open(Kind::Status, b"").await.unwrap();
        channel.shutdown().await.unwrap();
        let text = channel.read_message().await.unwrap().unwrap();
        Ok(serde_json::from_slice(&text).unwrap())
    })
}

async fn connect(server: PublicKey, pair: &KeyPair) -> Result<Connection, String> {
    let tcp = TcpStream::connect(ADDRESS).await.unwrap();
    let client = Client::new(pair, ServerKey::Key(server));
    let (mut stream, answer) = match client.connect(tcp, Purpose::Connect, b"").await {
        Err(TlsError::NotKnown) => return Err("not known".into()),
        result => result.unwrap(),
    };
    if answer != Answer::Yes {
        return Err(format!("{answer:?}"));
    }
    let own = Hello::new("test", Some([1; 16]));
    hello::exchange(&mut stream, Side::Client, &own)
        .await
        .unwrap();
    Ok(Connection::start(stream, Side::Client))
}

fn wait_for_status(server: PublicKey, pair: &KeyPair, account: &str) {
    wait_for(account, || {
        let answer = status(server, pair);
        if let Ok(answer) = &answer {
            assert_eq!(answer["account"], account);
        }
        answer.is_ok()
    });
}

fn own(path: &str, mode: u32) {
    std::fs::create_dir_all(path).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    must("chown", &["vmlab-port:vmlab-port", path]);
}

#[test]
#[ignore = "makes accounts as root: just ci::server-accounts-test"]
fn accounts_are_who_the_kernel_says() {
    assert!(nix::unistd::geteuid().is_root());
    assert!(
        Path::new("/.dockerenv").exists(),
        "only in a container that is thrown away"
    );
    for user in ["vmlab-port", "alice", "bob", "mallory", "laptop", "phone"] {
        must("useradd", &["-m", user]);
    }
    own(STATE, 0o700);
    own(RUN, 0o755);

    // Nothing runs yet.
    let output = allow("root", "alice");
    assert!(!output.status.success());
    assert!(text(&output).contains("not turned on"), "{}", text(&output));
    let output = Command::new(port_program()).output().unwrap();
    assert!(text(&output).contains("does not run as root"));

    let service = start_service();
    for user in ["alice", "bob"] {
        let output = allow("root", user);
        assert!(output.status.success(), "{}", text(&output));
    }
    // Only root allows, also when the caller is allowed itself.
    for (caller, why) in [("alice", "Run it as root"), ("mallory", "may not use")] {
        let output = allow(caller, "mallory");
        assert!(!output.status.success());
        assert!(text(&output).contains(why), "{}", text(&output));
    }
    // An account that is not allowed gets no link daemon.
    let output = command("mallory", vmlab(), &["__linkd"]).output().unwrap();
    assert!(!output.status.success());
    assert!(text(&output).contains("may not use"), "{}", text(&output));
    // Key and list are for the service alone, and so is the place of the socket.
    for script in [
        "ls /var/lib/vmlab-port",
        "cat /var/lib/vmlab-port/server.key",
        "rm -f /run/vmlab-port/accounts.sock && test ! -e /run/vmlab-port/accounts.sock",
    ] {
        let shell = Path::new("/bin/sh");
        let output = command("alice", shell, &["-c", script]).output().unwrap();
        assert!(!output.status.success(), "{script}: {}", text(&output));
    }

    let mut alice = link_daemon("alice");
    let bob = link_daemon("bob");

    pair_and_remove();
    let service = cut_and_new_key(service);

    // Clients that the list has when the service starts.
    let keys = tempfile::tempdir().unwrap();
    let key = |name: &str| KeyPair::load_or_create(&keys.path().join(name)).unwrap();
    let [of_alice, of_bob, stranger] = ["alice", "bob", "stranger"].map(key);
    drop(service);
    let list = Path::new(STATE).join("clients.json");
    let mut clients: List = serde_json::from_slice(&std::fs::read(&list).unwrap()).unwrap();
    for (n, pair) in [(0, &of_alice), (1, &of_bob)] {
        clients.clients.push(Paired {
            number: ClientNumber([n as u8 + 1; 16]),
            name: format!("laptop {n}"),
            account: clients.accounts[n].uid,
            key: pair.public(),
        });
    }
    std::fs::write(&list, serde_json::to_vec(&clients).unwrap()).unwrap();
    must(
        "cp",
        &["/var/lib/vmlab-port/server.key", "/root/server.key"],
    );
    let server = KeyPair::load(Path::new("/root/server.key"))
        .unwrap()
        .public();
    let _service = start_service();

    // Both link daemons come back by themselves.
    wait_for_status(server, &of_alice, "alice");
    wait_for_status(server, &of_bob, "bob");
    assert_eq!(status(server, &stranger), Err("not known".into()));
    // A second one of the same account ends, and the first one stays.
    let output = command("alice", vmlab(), &["__linkd"]).output().unwrap();
    assert!(text(&output).contains("runs already"), "{}", text(&output));

    // Without the one of alice, nobody else gets her client.
    alice.0.kill().unwrap();
    alice.0.wait().unwrap();
    wait_for("the end of the registration", || {
        status(server, &of_alice) == Err("NoLinkDaemon".into())
    });
    assert_eq!(status(server, &of_bob).unwrap()["account"], "bob");

    // The uid of alice goes to carol, who does not get the client with it.
    let uid = clients.accounts[0].uid.to_string();
    must("userdel", &["alice"]);
    must("useradd", &["-m", "-u", &uid, "carol"]);
    assert_eq!(status(server, &of_alice), Err("UnknownKey".into()));
    let output = command("carol", vmlab(), &["__linkd"]).output().unwrap();
    assert!(text(&output).contains("may not use"), "{}", text(&output));
    assert!(allow("root", "carol").status.success());
    let _carol = link_daemon("carol");
    assert_eq!(status(server, &of_alice), Err("not known".into()));
    assert_eq!(status(server, &of_bob).unwrap()["account"], "bob");

    // The administrator takes the right of bob back.
    let output = run_server("root", &["disallow", "bob"]);
    assert!(output.status.success(), "{}", text(&output));
    assert_eq!(status(server, &of_bob), Err("not known".into()));
    drop(bob);
}
