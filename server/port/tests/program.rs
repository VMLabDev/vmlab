//! The program itself: what it refuses at its start, and its memory when all
//! limits for unknown connections are used up (C22).

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{SocketAddr, TcpStream};
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use vmlab_port::limits;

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

fn start(folder: &Path) -> (Running, SocketAddr) {
    let mut child = Running(program(folder).spawn().unwrap());
    let mut line = String::new();
    let mut lines = BufReader::new(child.0.stderr.take().unwrap());
    lines.read_line(&mut line).unwrap();
    let address = line
        .strip_prefix("listening on ")
        .and_then(|rest| rest.split(',').next()?.parse().ok());
    // The rest of its log must not fill the pipe.
    std::thread::spawn(move || std::io::copy(&mut lines, &mut std::io::sink()));
    (child, address.unwrap_or_else(|| panic!("{line}")))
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
