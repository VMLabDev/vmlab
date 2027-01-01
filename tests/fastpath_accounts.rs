//! The fast-path helper and the device rights with real accounts: `alice` and
//! `bob` are in the group `vmlab`, and `carol` is not (section 8 of
//! `docs/plans/machine-install/DESIGN.md`, G1, G2 and G4).
//!
//! It makes accounts and needs root, so it runs only in a container or a
//! virtual machine that is thrown away: `just ci::fastpath-accounts-test`.
#![cfg(feature = "ebpf")]

use std::fs::{Permissions, set_permissions};
use std::io::{BufRead as _, BufReader, Read as _};
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// The helper where a machine-wide install has it.
const MACHINE: &str = "/usr/local/lib/vmlab/test/bin/vmlab-fastpath";
/// The helper where the install of one account has it.
const PRIVATE: &str = "/home/alice/.local/bin/vmlab-fastpath";
const CAPABILITIES: &str = "cap_bpf,cap_net_admin+ep";
/// Set for a copy of this program that runs as one of the accounts.
const ROLE: &str = "VMLAB_TEST_TAPS";

fn must(program: &str, words: &[&str]) {
    let status = Command::new(program).args(words).status().unwrap();
    assert!(status.success(), "{program} {words:?}");
}

fn command(user: &str, program: &Path) -> Command {
    // Not setpriv: it runs the program with the rights of root on files.
    let mut command = Command::new("runuser");
    command.args(["-u", user, "--"]);
    command.env("HOME", format!("/home/{user}"));
    command.arg(program);
    command
}

fn text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned() + &String::from_utf8_lossy(&output.stderr)
}

fn uid(user: &str) -> String {
    let output = Command::new("id").args(["-u", user]).output().unwrap();
    text(&output).trim().into()
}

fn install(path: &str, owner: &str, mode: u32) {
    let path = Path::new(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    if owner != "root:vmlab" {
        must("chown", &["-R", owner, "/home/alice"]);
    }
    let _ = std::fs::remove_file(path);
    std::fs::copy(env!("CARGO_BIN_EXE_vmlab-fastpath"), path).unwrap();
    let path = path.to_str().unwrap();
    must("chown", &[owner, path]);
    set_permissions(path, Permissions::from_mode(mode)).unwrap();
    must("setcap", &[CAPABILITIES, path]);
}

/// A helper that one account started, with this test as its daemon.
struct Helper {
    sock: OwnedFd,
    child: Child,
}

impl Helper {
    fn start(user: &str, path: &str) -> Helper {
        use rustix::net::{AddressFamily, SocketFlags, SocketType, socketpair, sockopt};
        let (sock, theirs) = socketpair(
            AddressFamily::UNIX,
            SocketType::SEQPACKET,
            SocketFlags::CLOEXEC,
            None,
        )
        .unwrap();
        let wait = Some(Duration::from_secs(10));
        sockopt::set_socket_timeout(&sock, sockopt::Timeout::Recv, wait).unwrap();
        let child = command(user, Path::new(path))
            .stdin(Stdio::from(theirs))
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        Helper { sock, child }
    }

    /// One request. The queues that ride an answer are closed unread, so a
    /// tap lives by the queue that the helper keeps. `None` when it ended.
    fn ask(&self, request: &Value) -> Option<Value> {
        self.ask_for_queues(request).map(|(answer, _)| answer)
    }

    fn ask_for_queues(&self, request: &Value) -> Option<(Value, Vec<OwnedFd>)> {
        use rustix::net::{RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags};
        let sent = rustix::net::send(
            &self.sock,
            request.to_string().as_bytes(),
            rustix::net::SendFlags::NOSIGNAL,
        );
        sent.ok()?;
        let mut answer = vec![0; 64 * 1024];
        let mut space = [std::mem::MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(32))];
        let mut control = RecvAncillaryBuffer::new(&mut space);
        let mut parts = [std::io::IoSliceMut::new(&mut answer)];
        let flags = RecvFlags::CMSG_CLOEXEC;
        let len = rustix::net::recvmsg(&self.sock, &mut parts, &mut control, flags);
        let len = len.ok()?.bytes;
        let mut queues = Vec::new();
        for message in control.drain() {
            if let RecvAncillaryMessage::ScmRights(sent) = message {
                queues.extend(sent);
            }
        }
        (len > 0).then(|| (serde_json::from_slice(&answer[..len]).unwrap(), queues))
    }

    fn load(&self) -> u64 {
        let answer = self.ask(&json!({"op": "xdp_load"})).expect("no answer");
        answer["engine"]
            .as_u64()
            .unwrap_or_else(|| panic!("{answer}"))
    }

    fn tap(&self, engine: u64, pairs: Option<u16>) -> Value {
        self.ask(&json!({"op": "xdp_tap", "engine": engine, "queue_pairs": pairs}))
            .expect("no answer")
    }

    /// Why it did not serve.
    fn refusal(mut self) -> String {
        assert_eq!(self.ask(&json!({"op": "xdp_load"})), None);
        assert!(!self.child.wait().unwrap().success());
        let mut text = String::new();
        let mut stderr = self.child.stderr.take().unwrap();
        stderr.read_to_string(&mut text).unwrap();
        text
    }
}

fn who_may_start_the_helper() {
    install(MACHINE, "root:vmlab", 0o750);
    for member in ["alice", "bob"] {
        Helper::start(member, MACHINE).load();
    }
    let refusal = Helper::start("carol", MACHINE).refusal();
    assert!(refusal.contains("Permission denied"), "{refusal}");

    // The modes of an install of one account, and the widest ones.
    for mode in [0o700, 0o755] {
        install(PRIVATE, "alice:alice", mode);
        Helper::start("alice", PRIVATE).load();
        for other in ["bob", "carol"] {
            let refusal = Helper::start(other, PRIVATE).refusal();
            let want = match mode {
                0o700 => "Permission denied".into(),
                _ => format!("for uid {} only", uid("alice")),
            };
            assert!(refusal.contains(&want), "{other} {mode:o}: {refusal}");
        }
    }
}

/// Takes a queue of a tap by its name, as any program can try to.
fn take_queue(name: &str, flags: i32) -> std::io::Result<std::fs::File> {
    use nix::libc;
    const TUNSETIFF: libc::c_ulong = 0x4004_54ca;
    let tun = std::fs::File::options()
        .read(true)
        .write(true)
        .open("/dev/net/tun")?;
    // struct ifreq: the name, then the flags.
    let mut request = [0u8; 40];
    request[..name.len()].copy_from_slice(name.as_bytes());
    let flags = (libc::IFF_TAP | libc::IFF_NO_PI | flags) as u16;
    request[16..18].copy_from_slice(&flags.to_ne_bytes());
    // SAFETY: the file is open, and the kernel reads and writes the 40 bytes
    // of a struct ifreq, which live through the call.
    #[allow(unsafe_code)]
    let result = unsafe { libc::ioctl(tun.as_raw_fd(), TUNSETIFF, request.as_mut_ptr()) };
    match result {
        0 => Ok(tun),
        _ => Err(std::io::Error::last_os_error()),
    }
}

/// Calls that set something of a tap, for who holds a queue of it.
const TUNSETPERSIST: nix::libc::c_ulong = 0x4004_54cb;
const TUNSETOWNER: nix::libc::c_ulong = 0x4004_54cc;

fn set(queue: &impl AsRawFd, what: nix::libc::c_ulong, value: u32) -> bool {
    // SAFETY: the file is open, and both calls take a number, not a pointer.
    #[allow(unsafe_code)]
    let result = unsafe { nix::libc::ioctl(queue.as_raw_fd(), what, u64::from(value)) };
    result == 0
}

/// The same for a call that takes the address of `value`, or fills it.
fn exchange<T>(queue: &impl AsRawFd, what: nix::libc::c_ulong, value: &mut T) -> bool {
    // SAFETY: the file is open, and each caller gives the type of its call.
    #[allow(unsafe_code)]
    let result = unsafe { nix::libc::ioctl(queue.as_raw_fd(), what, std::ptr::from_mut(value)) };
    // TUNSETTXFILTER answers with the number of its addresses.
    result >= 0
}

/// Leaves a classic packet filter on a tap that drops every frame.
fn drop_all(queue: &impl AsRawFd) -> bool {
    const TUNATTACHFILTER: nix::libc::c_ulong = 0x4010_54d5;
    let mut nothing = nix::libc::sock_filter {
        code: 0x06, // BPF_RET | BPF_K
        jt: 0,
        jf: 0,
        k: 0,
    };
    let mut program = nix::libc::sock_fprog {
        len: 1,
        filter: &mut nothing,
    };
    exchange(queue, TUNATTACHFILTER, &mut program)
}

/// Whether the tap had such a filter at any time. The kernel still gives the
/// length of the program after the filter is gone.
fn had_a_filter(queue: &impl AsRawFd) -> bool {
    const TUNGETFILTER: nix::libc::c_ulong = 0x8010_54db;
    let mut program = nix::libc::sock_fprog {
        len: 0,
        filter: std::ptr::null_mut(),
    };
    assert!(exchange(queue, TUNGETFILTER, &mut program));
    program.len != 0
}

const MULTI_QUEUE: i32 = nix::libc::IFF_MULTI_QUEUE | nix::libc::IFF_VNET_HDR;

/// What a copy of this program does as another account: one try for a named
/// tap, or tries for the first names until its input ends.
#[test]
#[ignore = "a part of the test below"]
fn role() {
    let Ok(what) = std::env::var(ROLE) else {
        return;
    };
    if what != "race" {
        for (kind, flags) in [("multi", MULTI_QUEUE), ("raw", 0)] {
            match take_queue(&what, flags) {
                Ok(_) => println!("\n{kind}: taken"),
                Err(error) => println!("\n{kind}: {error}"),
            }
        }
        return;
    }
    let end = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let seen = end.clone();
    std::thread::spawn(move || {
        let _ = std::io::stdin().read(&mut [0]);
        seen.store(true, std::sync::atomic::Ordering::Relaxed);
    });
    println!("\nready");
    let me = nix::unistd::getuid().as_raw();
    let mut held = std::collections::VecDeque::new();
    let (mut taken, mut left, mut filters) = (0u32, 0, 0);
    while !end.load(std::sync::atomic::Ordering::Relaxed) {
        for number in 0..4 {
            let Ok(queue) = take_queue(&format!("vmfp{number}"), MULTI_QUEUE) else {
                continue;
            };
            taken += 1;
            if taken.is_multiple_of(4) {
                held.push_back(queue);
                continue;
            }
            if taken % 4 == 1 {
                filters += u32::from(drop_all(&queue));
                continue;
            }
            // Let the helper set its owner, each time a little longer, then
            // set the own one and leave before the helper counts the queues.
            let wait = Duration::from_micros(u64::from(taken % 50) * 2);
            let start = Instant::now();
            while start.elapsed() < wait {
                std::hint::spin_loop();
            }
            let mut done = set(&queue, TUNSETOWNER, me);
            if taken.is_multiple_of(3) {
                done &= set(&queue, TUNSETPERSIST, 1);
            }
            left += u32::from(done);
        }
        // Keep one for a while, so that the other side sees what it means.
        if held.len() > 2 {
            held.pop_front();
        }
    }
    println!("\ntaken {taken}, {left} of them left with another owner, {filters} with a filter");
}

fn as_role(user: &str, program: &Path, what: &str) -> Command {
    let mut command = command(user, program);
    command.args(["--ignored", "--exact", "role", "--nocapture"]);
    command.env(ROLE, what);
    command
}

fn device(name: &str) -> PathBuf {
    Path::new("/sys/class/net").join(name)
}

fn taps_belong_to_who_asked(program: &Path) {
    let (alice, bob) = (
        Helper::start("alice", MACHINE),
        Helper::start("bob", MACHINE),
    );
    let (ours, theirs) = (alice.load(), bob.load());
    for pairs in [None, Some(2)] {
        let tap = alice.tap(ours, pairs);
        let name = tap["name"].as_str().unwrap_or_else(|| panic!("{tap}"));
        let owner = std::fs::read_to_string(device(name).join("owner")).unwrap();
        assert_eq!(owner.trim(), uid("alice"));
        let tried = |user: &str| text(&as_role(user, program, name).output().unwrap());
        for other in ["bob", "carol"] {
            let tried = tried(other);
            assert!(!tried.contains(": taken"), "{other} {pairs:?}: {tried}");
            let kind = if pairs.is_some() { "multi" } else { "raw" };
            let want = format!("{kind}: Operation not permitted");
            assert!(tried.contains(&want), "{other} {pairs:?}: {tried}");
        }
        // The same try works for the owner, so the refusal is about the owner.
        if pairs.is_some() {
            let tried = tried("alice");
            assert!(tried.contains("multi: taken"), "{tried}");
        }
        // The helper of another member does not know the tap either.
        for request in [
            json!({"op": "xdp_port", "engine": theirs, "ifindex": tap["ifindex"], "tag": 1, "flags": 0}),
            json!({"op": "xdp_release", "engine": theirs, "ifindex": tap["ifindex"]}),
        ] {
            let answer = bob.ask(&request).unwrap();
            assert_eq!(answer["reply"], "refused", "{answer}");
        }
    }
}

const IFF_PERSIST: u32 = 0x0800;

/// Removes the refused taps that the other account made permanent, or they
/// would take the few names that it tries.
fn remove_kept_taps() {
    for number in 0..4 {
        if let Ok(queue) = take_queue(&format!("vmfp{number}"), MULTI_QUEUE) {
            assert!(set(&queue, TUNSETPERSIST, 0));
        }
    }
}

const FRAMES: usize = 16;

/// Sends frames of different flows straight to a tap that is up, as the XDP
/// program does for the segment, and counts the ones that arrive whole in its queues.
fn frames_that_arrive(name: &str, queues: &[OwnedFd], wait: Duration) -> usize {
    use nix::libc;
    const TO: [u8; 6] = [2, 0, 0, 0, 0, 1];
    let sent: Vec<Vec<u8>> = (0..FRAMES as u8)
        .map(|flow| {
            let mut frame = [&TO[..], &[2, 0, 0, 0, 0, 2], &[8, 0]].concat();
            // IPv4 and UDP: the kernel picks the queue by the flow.
            frame.extend([0x45, 0, 0, 28, 0, 0, 0, 0, 64, 17, 0, 0]);
            frame.extend([10, 0, 0, flow, 10, 0, 0, 200, 9, flow, 9, 9, 0, 8, 0, 0]);
            frame.resize(60, flow);
            frame
        })
        .collect();
    let index = nix::net::if_::if_nametoindex(name).unwrap();
    // SAFETY: plain socket calls on an own descriptor. The address and the
    // frame live through the call that reads them.
    #[allow(unsafe_code)]
    unsafe {
        use std::os::fd::FromRawFd as _;
        let socket = libc::socket(libc::AF_PACKET, libc::SOCK_RAW | libc::SOCK_CLOEXEC, 0);
        assert!(socket >= 0, "{}", std::io::Error::last_os_error());
        let socket = OwnedFd::from_raw_fd(socket);
        // Around the qdisc of the helper, which drops what the host sends.
        let on = 1i32;
        let done = libc::setsockopt(
            socket.as_raw_fd(),
            libc::SOL_PACKET,
            libc::PACKET_QDISC_BYPASS,
            std::ptr::from_ref(&on).cast(),
            size_of_val(&on) as u32,
        );
        assert_eq!(done, 0, "{}", std::io::Error::last_os_error());
        let mut to: libc::sockaddr_ll = std::mem::zeroed();
        to.sll_family = libc::AF_PACKET as u16;
        to.sll_protocol = 0x0800u16.to_be();
        to.sll_ifindex = index as i32;
        for frame in &sent {
            // An error is a lost frame, which the count shows.
            libc::sendto(
                socket.as_raw_fd(),
                frame.as_ptr().cast(),
                frame.len(),
                0,
                std::ptr::from_ref(&to).cast(),
                size_of_val(&to) as u32,
            );
        }
    }
    let (mut arrived, end) = (0, Instant::now() + wait);
    while arrived < FRAMES && Instant::now() < end {
        for queue in queues {
            let mut buffer = [0u8; 2048];
            while let Ok(len) = rustix::io::read(queue, &mut buffer) {
                // The kernel sends frames of its own too.
                let frame = buffer[..len].get(12..).unwrap_or_default();
                arrived += usize::from(sent.iter().any(|sent| sent == frame));
            }
        }
        std::thread::sleep(Duration::from_micros(200));
    }
    arrived
}

fn raise(name: &str, up: bool) {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
    // struct ifreq: the name, then the flags.
    let mut request = [0u8; 40];
    request[..name.len()].copy_from_slice(name.as_bytes());
    let flags = if up { nix::libc::IFF_UP as u16 } else { 0 };
    request[16..18].copy_from_slice(&flags.to_ne_bytes());
    let done = exchange(&socket, nix::libc::SIOCSIFFLAGS as _, &mut request);
    assert!(done, "{}", std::io::Error::last_os_error());
}

/// An eBPF program that answers 0: no byte of the frame is kept.
fn empty_program() -> OwnedFd {
    use nix::libc;
    const BPF_PROG_LOAD: libc::c_long = 5;
    // r0 = 0, exit
    let code: [u64; 2] = [0xb7u64.to_le(), 0x95u64.to_le()];
    let license = c"GPL";
    // union bpf_attr: the type (a socket filter) and the count, then the
    // addresses of the code and the license.
    let attributes: [u64; 16] = {
        let mut attributes = [0; 16];
        attributes[0] = 1 | (2 << 32);
        attributes[1] = code.as_ptr() as u64;
        attributes[2] = license.as_ptr() as u64;
        attributes
    };
    // SAFETY: the attributes, the code and the license live through the call,
    // and the answer is a new descriptor.
    #[allow(unsafe_code)]
    unsafe {
        use std::os::fd::FromRawFd as _;
        let size = size_of_val(&attributes);
        let fd = libc::syscall(libc::SYS_bpf, BPF_PROG_LOAD, attributes.as_ptr(), size);
        assert!(fd >= 0, "{}", std::io::Error::last_os_error());
        OwnedFd::from_raw_fd(fd as i32)
    }
}

/// Each setting that loses frames and that the holder of a queue can leave on
/// a tap does so, and is gone after the reset.
fn the_reset_takes_back_what_a_queue_can_set() {
    const TUNSETTXFILTER: nix::libc::c_ulong = 0x4004_54d1;
    const TUNGETSNDBUF: nix::libc::c_ulong = 0x8004_54d3;
    const TUNSETSNDBUF: nix::libc::c_ulong = 0x4004_54d4;
    const TUNSETVNETHDRSZ: nix::libc::c_ulong = 0x4004_54d8;
    const TUNSETLINK: nix::libc::c_ulong = 0x4004_54cd;
    const TUNSETFILTEREBPF: nix::libc::c_ulong = 0x8004_54e1;
    const TUNSETCARRIER: nix::libc::c_ulong = 0x4004_54e2;
    type Leave = fn(&OwnedFd) -> bool;
    let settings: [(&str, Leave); 5] = [
        ("a packet filter", |queue| drop_all(queue)),
        ("an address filter", |queue| {
            // struct tun_filter: no flags, one address, and it is another one.
            let mut only = [0u8; 10];
            only[2..4].copy_from_slice(&1u16.to_ne_bytes());
            only[4..].copy_from_slice(&[2, 0, 0, 0, 0, 9]);
            exchange(queue, TUNSETTXFILTER, &mut only)
        }),
        ("an eBPF filter", |queue| {
            exchange(queue, TUNSETFILTEREBPF, &mut empty_program().as_raw_fd())
        }),
        ("a longer header", |queue| {
            exchange(queue, TUNSETVNETHDRSZ, &mut 20)
        }),
        ("no carrier", |queue| exchange(queue, TUNSETCARRIER, &mut 0)),
    ];
    let make = || vmlab_tap::create_vnet("vmts%d", 1500, 1, 0).unwrap();
    for (what, leave) in settings {
        let tap = make();
        assert!(leave(&tap.queues[0]), "{what}");
        raise(&tap.name, true);
        let arrived = frames_that_arrive(&tap.name, &tap.queues, Duration::from_millis(100));
        assert_eq!(arrived, 0, "{what} loses no frame");
        raise(&tap.name, false);
        vmlab_tap::reset_settings(&tap.queues[0]).unwrap();
        raise(&tap.name, true);
        let arrived = frames_that_arrive(&tap.name, &tap.queues, Duration::from_secs(1));
        assert_eq!(arrived, FRAMES, "{what} is still there");
    }

    let tap = make();
    let (queue, mut size) = (&tap.queues[0], 0);
    assert!(exchange(queue, TUNGETSNDBUF, &mut size));
    let before = size;
    assert!(exchange(queue, TUNSETSNDBUF, &mut 1));
    assert!(set(queue, TUNSETLINK, 772)); // ARPHRD_LOOPBACK
    vmlab_tap::reset_settings(queue).unwrap();
    assert!(exchange(queue, TUNGETSNDBUF, &mut size));
    assert_eq!(size, before);
    let kind = std::fs::read_to_string(device(&tap.name).join("type")).unwrap();
    assert_eq!(kind.trim(), "1");
}

/// Bob tries all the time to take a queue of each new tap of Alice. A tap that
/// the helper hands out must have none of his: it is gone once Alice has
/// released it, and a queue of his would keep it. He also makes himself the
/// owner or keeps the tap for ever, and leaves, so what is handed out must
/// belong to Alice and end with her. Or he leaves a filter that drops all, so
/// each frame that is sent to a tap handed out must arrive.
fn no_queue_is_taken_while_a_tap_is_made(program: &Path) {
    let mut racer = as_role("bob", program, "race")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(racer.stdout.take().unwrap()).lines();
    assert!(lines.any(|line| line.unwrap() == "ready"));

    let alice = Helper::start("alice", MACHINE);
    let engine = alice.load();
    let (mut made, mut refused, mut owned, mut kept, mut filtered) = (0, 0, 0, 0, 0);
    let (alices, bobs) = (uid("alice"), uid("bob"));
    let end = Instant::now() + Duration::from_secs(15);
    while Instant::now() < end {
        remove_kept_taps();
        let request = json!({"op": "xdp_tap", "engine": engine, "queue_pairs": 2});
        let (tap, queues) = alice.ask_for_queues(&request).expect("no answer");
        let Some(name) = tap["name"].as_str() else {
            let reason = tap["reason"].as_str().unwrap_or_default();
            assert!(reason.contains("another program opened it"), "{tap}");
            refused += 1;
            // Only the count of queues was wrong in the other ones.
            if reason.contains("attached: 2, detached: 0 }, not") {
                owned += u32::from(reason.contains(&format!("owner: Some({bobs})")));
                kept += u32::from(reason.contains("persistent: true"));
            }
            continue;
        };
        made += 1;
        let read = |what: &str| std::fs::read_to_string(device(name).join(what)).unwrap();
        assert_eq!(
            read("owner").trim(),
            alices,
            "{name} belongs to another one"
        );
        let flags = read("tun_flags");
        let flags = u32::from_str_radix(flags.trim().trim_start_matches("0x"), 16).unwrap();
        assert_eq!(flags & IFF_PERSIST, 0, "{name} stays for ever");
        assert_eq!(queues.len(), 2);
        filtered += u32::from(had_a_filter(&queues[0]));
        let arrived = frames_that_arrive(name, &queues, Duration::from_secs(1));
        assert_eq!(arrived, FRAMES, "{name} loses frames");
        drop(queues);
        let release = json!({"op": "xdp_release", "engine": engine, "ifindex": tap["ifindex"]});
        assert_eq!(alice.ask(&release).unwrap()["reply"], "done");
        let gone = Instant::now() + Duration::from_secs(1);
        while device(name).exists() {
            assert!(Instant::now() < gone, "somebody holds a queue of {name}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    drop(racer.stdin.take());
    let taken = lines
        .map(|line| line.unwrap())
        .find(|line| line.starts_with("taken"))
        .expect("the other account ended early");
    racer.wait().unwrap();
    println!(
        "taps made {made}, {filtered} of them after a filter of his was taken off, refused {refused}, of these with no strange queue but his owner \
         {owned}, his flag {kept}; the other account: {taken}"
    );
    assert!(made > 20, "only {made} taps");
    // Else the run says nothing about an account that came and left.
    assert!(filtered > 0, "he never left a filter on a tap");
    assert!(owned > 0, "he never left a tap with himself as the owner");
}

fn vmlab(user: &str, words: &[&str]) -> String {
    let output = command(user, Path::new(env!("CARGO_BIN_EXE_vmlab")))
        .args(words)
        .env("VMLAB_FASTPATH_HELPER", MACHINE)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    text(&output)
}

/// The daemon of a member has the fast path. The one of the account outside
/// the group runs without it and says why.
fn the_daemon_of_a_member_has_the_fast_path() {
    for member in ["alice", "bob"] {
        let shown = vmlab(member, &["fastpath"]);
        assert!(shown.contains("network fast path: afxdp"), "{shown}");
    }
    let shown = vmlab("carol", &["fastpath"]);
    assert!(shown.contains("network fast path: userspace"), "{shown}");
    assert!(shown.contains("Permission denied"), "{shown}");
    for user in ["alice", "bob", "carol"] {
        vmlab(user, &["daemon", "stop"]);
    }
}

/// `/dev/kvm` of this container is a node that nobody can use. The rights on
/// it come before that, and they are what is tested.
fn doctor_asks_the_daemon() {
    let kvm = |words: &[&str]| {
        let shown = vmlab("carol", words);
        let line = shown.lines().find(|line| line.contains(": /dev/kvm"));
        (line.unwrap_or_else(|| panic!("{shown}")).to_owned(), shown)
    };
    let join = "sudo usermod -aG kvm carol";
    let (line, shown) = kvm(&["doctor"]);
    assert!(line.contains(join), "{line}");
    assert!(shown.contains("the daemon does not run"), "{shown}");

    vmlab("carol", &["daemon", "start"]);
    let (line, shown) = kvm(&["doctor"]);
    assert!(line.contains(join), "{line}");
    assert!(!shown.contains("note: the daemon"), "{shown}");

    // The shell has the group from here on, and the daemon does not.
    must("usermod", &["-aG", "kvm", "carol"]);
    let (line, shown) = kvm(&["doctor"]);
    assert!(line.contains("older than that"), "{line}");
    assert!(shown.contains(&format!("user@{}.service", uid("carol"))));

    vmlab("carol", &["daemon", "stop"]);
    vmlab("carol", &["daemon", "start"]);
    let (line, _) = kvm(&["doctor"]);
    assert!(!line.contains("older than that"), "{line}");
    assert!(!line.contains("usermod"), "{line}");
    vmlab("carol", &["daemon", "stop"]);
}

#[test]
#[ignore = "needs root in a container — run via `just ci::fastpath-accounts-test`"]
fn the_helper_and_the_devices_with_real_accounts() {
    must("groupadd", &["--system", "--force", "vmlab"]);
    for user in ["alice", "bob", "carol"] {
        must("useradd", &["--create-home", "--user-group", user]);
        let home = format!("/home/{user}");
        set_permissions(home, Permissions::from_mode(0o755)).unwrap();
    }
    for member in ["alice", "bob"] {
        must("usermod", &["-aG", "vmlab", member]);
    }
    // The accounts may not reach the folder that this program is in.
    let program = Path::new("/usr/local/lib/vmlab/test/accounts");
    std::fs::create_dir_all(program.parent().unwrap()).unwrap();
    std::fs::copy(std::env::current_exe().unwrap(), program).unwrap();
    set_permissions(program, Permissions::from_mode(0o755)).unwrap();

    who_may_start_the_helper();
    println!("the helper serves members, and a private one its owner");
    taps_belong_to_who_asked(program);
    println!("a tap belongs to who asked for it");
    the_reset_takes_back_what_a_queue_can_set();
    println!("the reset takes back what the holder of a queue can set");
    no_queue_is_taken_while_a_tap_is_made(program);
    the_daemon_of_a_member_has_the_fast_path();
    println!("the daemons of the members have the fast path");

    if Path::new("/dev/kvm").exists() {
        println!("this machine has /dev/kvm: the test with a made-up one is left out");
        return;
    }
    must("groupadd", &["--system", "--force", "kvm"]);
    must("mknod", &["--mode=0660", "/dev/kvm", "c", "10", "232"]);
    must("chown", &["root:kvm", "/dev/kvm"]);
    doctor_asks_the_daemon();
    println!("doctor asks the daemon about the devices");
}
