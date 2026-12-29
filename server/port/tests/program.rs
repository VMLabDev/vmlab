//! The program itself: what it refuses at its start, and its memory when all
//! limits for unknown connections are used up (C22).

use std::io::{BufRead, BufReader, Read as _, Write as _};
use std::net::{SocketAddr, TcpStream};
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use vmlab_link::accounts::ClientNumber;
use vmlab_link::hello::{Answer, Purpose};
use vmlab_link::key::KeyPair;
use vmlab_link::tls::{Client, ServerKey};
use vmlab_port::limits;
use vmlab_port::list::{Account, Client as Paired, List};

/// A folder that no other account can open, as the service wants it.
fn private_folder() -> tempfile::TempDir {
    use std::os::unix::fs::PermissionsExt as _;

    tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap()
}

fn program(folder: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_vmlab-port"));
    command.args(["--listen", "127.0.0.1:0"]);
    command.arg("--state").arg(folder);
    command.arg("--run").arg(folder);
    command.stderr(Stdio::piped());
    command
}

struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The program, its address, and the rest of its log.
fn start_with_log(folder: &Path) -> (Running, SocketAddr, impl BufRead + Send + 'static) {
    let mut child = Running(program(folder).spawn().unwrap());
    let mut line = String::new();
    let mut lines = BufReader::new(child.0.stderr.take().unwrap());
    lines.read_line(&mut line).unwrap();
    let address = line
        .strip_prefix("listening on ")
        .and_then(|rest| rest.split(',').next()?.parse().ok());
    (child, address.unwrap_or_else(|| panic!("{line}")), lines)
}

fn start(folder: &Path) -> (Running, SocketAddr) {
    let (child, address, mut lines) = start_with_log(folder);
    // The rest of its log must not fill the pipe.
    std::thread::spawn(move || std::io::copy(&mut lines, &mut std::io::sink()));
    (child, address)
}

fn fails(folder: &Path) -> String {
    let output = program(folder).output().unwrap();
    assert!(!output.status.success());
    String::from_utf8(output.stderr).unwrap()
}

#[test]
fn it_does_not_start_with_a_list_or_a_folder_that_it_cannot_trust() {
    if nix::unistd::geteuid().is_root() {
        let folder = private_folder();
        let error = fails(folder.path());
        assert!(error.contains("does not run as root"), "{error}");
        return;
    }
    let folder = private_folder();
    let list = folder.path().join("clients.json");
    std::fs::write(&list, "{\"version\":1").unwrap();
    std::fs::set_permissions(&list, std::fs::Permissions::from_mode(0o600)).unwrap();
    let error = fails(folder.path());
    assert!(error.contains("is not a list of clients"), "{error}");
    std::fs::remove_file(&list).unwrap();

    std::fs::set_permissions(folder.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
    let error = fails(folder.path());
    assert!(error.contains("no other account may open it"), "{error}");
}

#[tokio::test]
async fn each_refusal_of_a_client_has_one_line_for_its_address() {
    let user = nix::unistd::User::from_uid(nix::unistd::geteuid()).unwrap();
    let Some(user) = user.filter(|user| !user.uid.is_root()) else {
        return;
    };
    let folder = private_folder();
    let pair = KeyPair::load_or_create(&folder.path().join("client")).unwrap();
    let account = Account {
        uid: user.uid.as_raw(),
        name: user.name.clone(),
    };
    let client = Paired {
        number: ClientNumber([7; 16]),
        // A name that looks like the end of the line.
        name: r#"laptop", from 192.0.2.1"#.into(),
        account: account.uid,
        key: pair.public(),
    };
    List::new(vec![account], vec![client])
        .save(folder.path())
        .unwrap();
    let (child, address, lines) = start_with_log(folder.path());
    let server = KeyPair::load(&folder.path().join("server.key")).unwrap();
    let client = Client::new(&pair, ServerKey::Key(server.public()));
    for (purpose, expected) in [
        (Purpose::Connect, Answer::NoLinkDaemon),
        (Purpose::Other(9), Answer::UnknownPurpose),
    ] {
        for _ in 0..3 {
            let stream = tokio::net::TcpStream::connect(address).await.unwrap();
            let (_, answer) = client.connect(stream, purpose, b"").await.unwrap();
            assert_eq!(answer, expected);
        }
    }
    drop(child);
    let log: Vec<_> = lines.lines().map(Result::unwrap).collect();
    let [daemon, purpose] = &log[..] else {
        panic!("{log:?}");
    };
    assert!(daemon.contains("the link daemon of the account does not run"));
    assert!(purpose.contains("does not know"), "{purpose}");
    for line in [daemon, purpose] {
        let who = format!(
            r#"account {}, client {} "laptop\", from 192.0.2.1", from 127.0.0.1"#,
            user.name,
            "07".repeat(16)
        );
        assert!(
            line.starts_with("refused: ") && line.ends_with(&who),
            "{line}"
        );
    }
}

/// The start of a hello whose message is longer than what will come, in records
/// of the longest size: the service has to keep it all.
fn endless_hello() -> Vec<u8> {
    let mut message = vec![1, 0, 0xff, 0xff];
    message.resize(60_000, 0);
    let mut bytes = Vec::new();
    for part in message.chunks(16_384) {
        bytes.extend([22, 3, 1]);
        bytes.extend((part.len() as u16).to_be_bytes());
        bytes.extend(part);
    }
    bytes
}

#[test]
fn its_memory_stays_below_64_mib_when_strangers_use_all_limits() {
    if nix::unistd::geteuid().is_root() {
        return;
    }
    let folder = private_folder();
    let (child, address) = start(folder.path());
    let hello = endless_hello();
    let begin = Instant::now();
    let mut open = Vec::new();
    // All places are taken over and over, from many addresses. This program may
    // have only 1,024 open files.
    for n in 0..600u32 {
        let socket = socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::STREAM, None);
        let socket = socket.unwrap();
        let from = SocketAddr::from(([127, 1, (n / 200) as u8, (n % 200) as u8 + 1], 0));
        socket.bind(&from.into()).unwrap();
        socket.connect(&address.into()).unwrap();
        let mut stream = TcpStream::from(socket);
        let time = Some(Duration::from_secs(1));
        stream.set_write_timeout(time).unwrap();
        // The service may have closed it already.
        let _ = stream.write_all(&hello);
        open.push(stream);
    }
    std::thread::sleep(Duration::from_millis(500));
    let held = open.iter_mut().filter_map(|stream| {
        stream.set_nonblocking(true).unwrap();
        let error = stream.read(&mut [0; 16]).err()?;
        (error.kind() == std::io::ErrorKind::WouldBlock).then_some(())
    });
    let held = held.count();
    let status = std::fs::read_to_string(format!("/proc/{}/status", child.0.id())).unwrap();
    let most = status.lines().find_map(|line| {
        let value = line.strip_prefix("VmHWM:")?.trim().strip_suffix(" kB")?;
        value.parse::<u64>().ok()
    });
    let most = most.unwrap();
    println!(
        "{held} connections held after {:?}, at most {} MiB",
        begin.elapsed(),
        most / 1024
    );
    assert!(held <= limits::UNKNOWN);
    // After 10 s without a handshake they go, so a very slow run proves less.
    if begin.elapsed() < Duration::from_secs(8) {
        assert!(held >= limits::UNKNOWN / 2, "only {held} are held");
    }
    assert!(most < 64 * 1024, "{most} kB");
}
