//! Server mode with real accounts: the port service, `vmlab server allow` and
//! a link daemon in each account, where the kernel says who is who (U1 to U6 of
//! `docs/plans/server-mode/DESIGN.md`).
//!
//! It makes accounts and needs root, so it runs only in a container that is
//! thrown away: `just ci::server-accounts-test`.

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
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
    let service = command("vmlab-port", &port_program(), &[]).spawn().unwrap();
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

/// What the client with this key gets: the answer to `status`, or why not.
fn status(server: PublicKey, pair: &KeyPair) -> Result<serde_json::Value, String> {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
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
        let connection = Connection::start(stream, Side::Client);
        let mut channel = connection.open(Kind::Status, b"").await.unwrap();
        channel.shutdown().await.unwrap();
        let text = channel.read_message().await.unwrap().unwrap();
        Ok(serde_json::from_slice(&text).unwrap())
    })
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
    for user in ["vmlab-port", "alice", "bob", "mallory"] {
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

    // The clients: pairing does not exist yet, so the list is written by hand.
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
    drop(bob);
}
