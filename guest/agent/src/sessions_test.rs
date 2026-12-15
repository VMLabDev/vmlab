//! End-to-end session tests against real processes/files on the build host:
//! the same code paths a guest runs, minus the virtio port (frames land in a
//! capture channel instead).

#![cfg(test)]
#![cfg(unix)]

use vmlab_agent_proto::fileops::{ErrorCode, Op, OpenFlags, Reply};
use vmlab_agent_proto::watch::EntryKind;
use vmlab_agent_proto::{AgentMsg, HostMsg};

use crate::fileops::hex;
use crate::mux::{Input, Mux, Platform};
use crate::testutil::{ask, ask_with, capture_mux};

fn platform() -> impl Platform {
    crate::platform_impl::new_platform()
}

fn open(mux: &Mux, p: &impl Platform, msg: HostMsg) {
    // Route through the public dispatch surface like real frames do.
    let frame = vmlab_agent_proto::Frame {
        kind: vmlab_agent_proto::FrameKind::Ctrl,
        channel: 0,
        payload: serde_json::to_vec(&msg).unwrap(),
    };
    mux.handle_frame(frame, p);
}

#[test]
fn terminal_runs_an_interactive_shell() {
    let (mux, mut cap) = capture_mux();
    let p = platform();
    open(
        &mux,
        &p,
        HostMsg::OpenTerminal {
            id: 1,
            cols: 80,
            rows: 24,
            command: Some(vec![
                "/bin/sh".into(),
                "-c".into(),
                "echo ready; read x; echo got:$x; exit 7".into(),
            ]),
            env: vec![],
            logon: None,
        },
    );
    assert_eq!(cap.ctrl(), AgentMsg::Opened { id: 1 });
    // MOTD + our marker arrive over the PTY.
    cap.data_until(1, b"ready");
    mux.route_input(1, Input::Bytes(b"abc\n".to_vec()));
    let (_out, _err, code) = {
        cap.data_until(1, b"got:abc");
        cap.until_exited(1)
    };
    assert_eq!(code, 7);
}

/// A shell on a terminal starts with the signal state of a fresh process:
/// the agent's ignored SIGPIPE and whatever mask the spawning thread holds
/// survive `execve` unless the fork undoes them, and a shell with SIGPIPE
/// ignored cannot end `yes | head`.
#[test]
fn a_terminal_shell_starts_with_default_signals() {
    // Block a signal in the thread that forks the shell, as a library
    // the agent links could.
    // SAFETY: plain pthread_sigmask on this test thread with a local set.
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGUSR1);
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
    }
    let (mux, mut cap) = capture_mux();
    let p = platform();
    open(
        &mux,
        &p,
        HostMsg::OpenTerminal {
            id: 4,
            cols: 200,
            rows: 24,
            command: Some(vec![
                "/bin/sh".into(),
                "-c".into(),
                "exec grep -E '^Sig(Blk|Ign)' /proc/self/status".into(),
            ]),
            env: vec![],
            logon: None,
        },
    );
    // SAFETY: as above, undoing the block.
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGUSR1);
        libc::pthread_sigmask(libc::SIG_UNBLOCK, &set, std::ptr::null_mut());
    }
    assert_eq!(cap.ctrl(), AgentMsg::Opened { id: 4 });
    let (out, _err, code) = cap.until_exited(4);
    assert_eq!(code, 0);
    let text = String::from_utf8_lossy(&out);
    let mask = |field: &str| {
        let line = text
            .lines()
            .find(|l| l.starts_with(field))
            .unwrap_or_else(|| panic!("no {field} in {text}"));
        u64::from_str_radix(line.split_whitespace().nth(1).unwrap(), 16).unwrap()
    };
    assert_eq!(mask("SigBlk:"), 0, "the shell inherited a blocked mask");
    // Signal n is bit n-1. Only SIGPIPE is the agent's own doing: whatever
    // the agent was itself started ignoring is the guest's business.
    let sigpipe = 1u64 << (libc::SIGPIPE - 1);
    assert_eq!(
        mask("SigIgn:") & sigpipe,
        0,
        "the shell inherited SIGPIPE ignored"
    );
}

/// A background job keeps the terminal open after its shell has exited, and
/// the session must still end: the host hears `exited` with the shell's
/// code, not when the job finally lets go of the terminal.
#[test]
fn a_terminal_ends_while_a_background_job_holds_it() {
    let (mux, mut cap) = capture_mux();
    let p = platform();
    open(
        &mux,
        &p,
        HostMsg::OpenTerminal {
            id: 5,
            cols: 80,
            rows: 24,
            command: Some(vec![
                "/bin/sh".into(),
                "-c".into(),
                "sleep 60 & exit 3".into(),
            ]),
            env: vec![],
            logon: None,
        },
    );
    assert_eq!(cap.ctrl(), AgentMsg::Opened { id: 5 });
    let started = std::time::Instant::now();
    let (_out, _err, code) = cap.until_exited(5);
    assert_eq!(code, 3);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(9),
        "the session waited on the background job"
    );
}

#[test]
fn terminal_resize_reaches_the_pty() {
    let (mux, mut cap) = capture_mux();
    let p = platform();
    open(
        &mux,
        &p,
        HostMsg::OpenTerminal {
            id: 2,
            cols: 80,
            rows: 24,
            command: Some(vec![
                "/bin/sh".into(),
                "-c".into(),
                // stty reads the PTY size; print it after the host resizes.
                "read x; stty size; exit 0".into(),
            ]),
            env: vec![],
            logon: None,
        },
    );
    assert_eq!(cap.ctrl(), AgentMsg::Opened { id: 2 });
    mux.resize(2, 132, 43);
    mux.route_input(2, Input::Bytes(b"\n".to_vec()));
    let (out, _err, code) = cap.until_exited(2);
    assert_eq!(code, 0);
    let text = String::from_utf8_lossy(&out);
    assert!(text.contains("43 132"), "stty saw: {text}");
}

#[test]
fn terminal_close_kills_the_shell() {
    let (mux, mut cap) = capture_mux();
    let p = platform();
    open(
        &mux,
        &p,
        HostMsg::OpenTerminal {
            id: 3,
            cols: 80,
            rows: 24,
            command: Some(vec![
                "/bin/sh".into(),
                "-c".into(),
                "printf 'PID=%s END_PID\\n' $$; exec sleep 300".into(),
            ]),
            env: vec![],
            logon: None,
        },
    );
    assert_eq!(cap.ctrl(), AgentMsg::Opened { id: 3 });
    // Wait for the whole line, with the "\r\n" that the pty's ONLCR makes of
    // the "\n". The pty can hand the line end over in a later read, and the
    // frame of that read could still reach the port after the close below.
    // The shell writes nothing more after this line.
    let (out, _) = cap.data_until(3, b"END_PID\r\n");
    let pid = process_id(&out);
    open(&mux, &p, HostMsg::Close { id: 3 });
    assert_process_gone(pid);
    cap.assert_silent();
}

fn process_id(output: &[u8]) -> i32 {
    String::from_utf8_lossy(output)
        .split_once("PID=")
        .unwrap()
        .1
        .split_whitespace()
        .next()
        .unwrap()
        .parse()
        .unwrap()
}

fn assert_process_gone(pid: i32) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        // SAFETY: signal zero only checks whether the process exists.
        if unsafe { libc::kill(pid, 0) } == -1
            && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
        {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "process survived close"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

#[test]
fn exec_close_kills_the_process_and_stays_silent() {
    let (mux, mut cap) = capture_mux();
    let p = platform();
    open(
        &mux,
        &p,
        HostMsg::OpenExec {
            id: 3,
            argv: vec![
                "/bin/sh".into(),
                "-c".into(),
                "printf 'PID=%s END_PID\\n' $$; exec sleep 300".into(),
            ],
            env: vec![],
            cwd: None,
            logon: None,
            tree: None,
        },
    );
    assert_eq!(cap.ctrl(), AgentMsg::Opened { id: 3 });
    // The whole line, so that no read of it is left to arrive after the close.
    let (out, _) = cap.data_until(3, b"END_PID\n");
    let pid = process_id(&out);
    open(&mux, &p, HostMsg::Close { id: 3 });
    assert_process_gone(pid);
    cap.assert_silent();
}

#[test]
fn exec_close_kills_what_the_command_started() {
    use std::io::{Read, Write};

    let dir = tempfile::tempdir().unwrap();
    let result = dir.path().join("result");
    let go = dir.path().join("go");
    for path in [&result, &go] {
        nix::unistd::mkfifo(path, nix::sys::stat::Mode::S_IRWXU).unwrap();
    }
    let (mux, mut cap) = capture_mux();
    let p = platform();
    open(
        &mux,
        &p,
        HostMsg::OpenExec {
            id: 3,
            argv: vec![
                "/bin/sh".into(),
                "-c".into(),
                "(read -r line; printf survived) > result < go & wait".into(),
            ],
            env: vec![],
            cwd: Some(dir.path().to_str().unwrap().into()),
            logon: None,
            tree: None,
        },
    );
    assert_eq!(cap.ctrl(), AgentMsg::Opened { id: 3 });
    let mut result = std::fs::File::open(result).unwrap();
    let mut go = std::fs::OpenOptions::new().write(true).open(go).unwrap();
    open(&mux, &p, HostMsg::Close { id: 3 });
    let _ = go.write_all(b"go\n");
    drop(go);
    let mut output = String::new();
    result.read_to_string(&mut output).unwrap();
    assert_eq!(output, "", "the descendant ran after close");
}

#[test]
fn exec_streams_stdio_and_exit_code() {
    let (mux, mut cap) = capture_mux();
    let p = platform();
    open(
        &mux,
        &p,
        HostMsg::OpenExec {
            id: 4,
            argv: vec![
                "/bin/sh".into(),
                "-c".into(),
                "echo out-here; echo err-here >&2; cat; exit 3".into(),
            ],
            env: vec![("VMLAB_TEST".into(), "1".into())],
            cwd: None,
            logon: None,
            tree: None,
        },
    );
    assert_eq!(cap.ctrl(), AgentMsg::Opened { id: 4 });
    mux.route_input(4, Input::Bytes(b"piped-through".to_vec()));
    mux.route_input(4, Input::Eof);
    let (out, err, code) = cap.until_exited(4);
    let out = String::from_utf8_lossy(&out);
    let err = String::from_utf8_lossy(&err);
    assert!(out.contains("out-here"), "{out}");
    assert!(out.contains("piped-through"), "{out}");
    assert!(err.contains("err-here"), "{err}");
    assert!(!out.contains("err-here"), "stderr must ride DataErr: {out}");
    assert_eq!(code, 3);
}

#[test]
fn an_exec_reports_its_exit_while_a_background_child_holds_the_pipe() {
    let keep_running = tempfile::tempdir().unwrap();
    let (mux, mut cap) = capture_mux();
    let p = platform();
    open(
        &mux,
        &p,
        HostMsg::OpenExec {
            id: 4,
            argv: vec![
                "/bin/sh".into(),
                "-c".into(),
                "(while [ -d \"$1\" ]; do sleep 1; done) & \
                 printf stdout; printf stderr >&2; exit 3"
                    .into(),
                "sh".into(),
                keep_running.path().to_str().unwrap().into(),
            ],
            env: vec![],
            cwd: None,
            logon: None,
            tree: None,
        },
    );
    assert_eq!(cap.ctrl(), AgentMsg::Opened { id: 4 });
    // The background child keeps both pipes open until this directory drops.
    let (out, err, code) = cap.until_exited(4);
    assert_eq!(code, 3);
    assert_eq!(out, b"stdout");
    assert_eq!(err, b"stderr");
}

#[test]
fn a_background_child_survives_its_execs_drain() {
    let dir = tempfile::tempdir().unwrap();
    let result = dir.path().join("result");
    let go = dir.path().join("go");
    for path in [&result, &go] {
        nix::unistd::mkfifo(path, nix::sys::stat::Mode::S_IRWXU).unwrap();
    }
    let (mux, mut cap) = capture_mux();
    let p = platform();
    open(
        &mux,
        &p,
        HostMsg::OpenExec {
            id: 4,
            argv: vec![
                "/bin/sh".into(),
                "-c".into(),
                "(read -r line < go; head -c 1048576 /dev/zero && \
                 head -c 1048576 /dev/zero >&2; echo $? > result) & exit 0"
                    .into(),
            ],
            env: vec![],
            cwd: Some(dir.path().to_str().unwrap().into()),
            logon: None,
            tree: None,
        },
    );
    assert_eq!(cap.ctrl(), AgentMsg::Opened { id: 4 });
    assert_eq!(cap.until_exited(4), (vec![], vec![], 0));
    std::fs::write(go, b"go\n").unwrap();
    assert_eq!(std::fs::read_to_string(result).unwrap(), "0\n");
}

#[test]
fn stdin_after_the_child_closed_it_is_still_credited() {
    let (mux, mut cap) = capture_mux();
    let p = platform();
    open(
        &mux,
        &p,
        HostMsg::OpenExec {
            id: 4,
            argv: vec![
                "/bin/sh".into(),
                "-c".into(),
                "exec 0<&-; printf ready; exec sleep 15".into(),
            ],
            env: vec![],
            cwd: None,
            logon: None,
            tree: None,
        },
    );
    assert_eq!(cap.ctrl(), AgentMsg::Opened { id: 4 });
    cap.data_until(4, b"ready");
    // Send 600 KiB, replenishing the window after each 150 KiB batch.
    for _ in 0..4 {
        for _ in 0..3 {
            mux.route_input(4, Input::Bytes(vec![0; 50 * 1024]));
        }
        assert_eq!(
            cap.ctrl(),
            AgentMsg::WindowAdjust {
                id: 4,
                bytes: 150 * 1024,
            }
        );
    }
    open(&mux, &p, HostMsg::Close { id: 4 });
}

#[test]
fn exec_missing_binary_reports_error() {
    let (mux, mut cap) = capture_mux();
    let p = platform();
    open(
        &mux,
        &p,
        HostMsg::OpenExec {
            id: 5,
            argv: vec!["/no/such/binary".into()],
            env: vec![],
            cwd: None,
            logon: None,
            tree: None,
        },
    );
    match cap.ctrl() {
        AgentMsg::Error {
            id: Some(5), msg, ..
        } => assert!(msg.contains("/no/such/binary")),
        other => panic!("expected error, got {other:?}"),
    }
}

/// The whole push shape over the new vocabulary: open, write at offsets,
/// close, then ask the guest for its own digest of what landed — which is
/// the verification the retired whole-file transfer offered, kept (§19.5).
#[test]
fn fileops_writes_at_offsets_applies_the_mode_and_digests_what_landed() {
    use sha2::{Digest, Sha256};
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("sub/dir")).unwrap();
    let path = dir.path().join("sub/dir/pushed.bin");
    let (mux, mut cap) = capture_mux();
    let p = platform();
    let payload: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();

    open(&mux, &p, HostMsg::OpenFileOps { id: 6, logon: None });
    assert_eq!(cap.ctrl(), AgentMsg::Opened { id: 6 });

    ask(
        &mux,
        6,
        1,
        Op::Open {
            path: path.to_str().unwrap().into(),
            flags: OpenFlags::create_truncate(),
            mode: Some(0o750),
        },
    );
    let (reply, _) = cap.fileops(6);
    let Reply::Handle { handle } = reply.reply else {
        panic!("expected a handle, got {reply:?}");
    };
    assert_eq!(reply.id, 1);

    // Offset-addressed: the chunks go out back to back without waiting, and
    // the file is assembled from where each one says it belongs.
    let chunks: Vec<&[u8]> = payload
        .chunks(vmlab_agent_proto::fileops::MAX_DATA)
        .collect();
    for (i, chunk) in chunks.iter().enumerate() {
        ask_with(
            &mux,
            6,
            100 + i as u64,
            Op::Write {
                handle,
                offset: (i * vmlab_agent_proto::fileops::MAX_DATA) as u64,
            },
            chunk,
        );
    }
    let mut acked: Vec<u64> = Vec::new();
    while acked.len() < chunks.len() {
        let (reply, _) = cap.fileops(6);
        assert_eq!(reply.reply, Reply::Ok, "write {} failed", reply.id);
        acked.push(reply.id);
    }
    acked.sort_unstable();
    assert_eq!(acked, (100..100 + chunks.len() as u64).collect::<Vec<_>>());

    ask(&mux, 6, 2, Op::Close { handle });
    assert_eq!(cap.fileops(6).0.reply, Reply::Ok);

    ask(
        &mux,
        6,
        3,
        Op::Digest {
            path: path.to_str().unwrap().into(),
            no_follow: false,
        },
    );
    let (reply, _) = cap.fileops(6);
    assert_eq!(
        reply.reply,
        Reply::Digest {
            sha256: hex(&Sha256::digest(&payload)),
            len: payload.len() as u64,
        }
    );

    assert_eq!(std::fs::read(&path).unwrap(), payload);
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o750);
}

/// The pull shape: read at offsets until a short read says end-of-file, with
/// the bytes riding raw beside the metadata rather than inflated inside it.
#[test]
fn fileops_reads_at_offsets_until_a_short_read_ends_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pulled.bin");
    let payload: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(&path, &payload).unwrap();
    let (mux, mut cap) = capture_mux();
    let p = platform();

    open(&mux, &p, HostMsg::OpenFileOps { id: 7, logon: None });
    assert_eq!(cap.ctrl(), AgentMsg::Opened { id: 7 });
    // The payload exceeds the initial window: grant more while the reads run,
    // exercising the credit path a record is chunked into.
    let mux2 = mux.clone();
    let granter = std::thread::spawn(move || {
        for _ in 0..40 {
            std::thread::sleep(std::time::Duration::from_millis(25));
            mux2.grant(7, 64 * 1024);
        }
    });

    ask(
        &mux,
        7,
        1,
        Op::Open {
            path: path.to_str().unwrap().into(),
            flags: OpenFlags::read(),
            mode: None,
        },
    );
    let Reply::Handle { handle } = cap.fileops(7).0.reply else {
        panic!("expected a handle");
    };

    let mut got = Vec::new();
    let mut id = 2;
    loop {
        ask(
            &mux,
            7,
            id,
            Op::Read {
                handle,
                offset: got.len() as u64,
                len: 64 * 1024,
            },
        );
        let (reply, bytes) = cap.fileops(7);
        assert_eq!(reply.id, id);
        assert_eq!(reply.reply, Reply::Data);
        if bytes.is_empty() {
            break;
        }
        got.extend(bytes);
        id += 1;
    }
    granter.join().unwrap();
    assert_eq!(got, payload);
}

/// A failed operation is a reply, not a dead channel: the session that asked
/// for a file that is not there keeps going and its next request works.
#[test]
fn a_failed_operation_answers_a_coded_error_and_the_session_lives() {
    let dir = tempfile::tempdir().unwrap();
    let (mux, mut cap) = capture_mux();
    let p = platform();
    open(&mux, &p, HostMsg::OpenFileOps { id: 8, logon: None });
    assert_eq!(cap.ctrl(), AgentMsg::Opened { id: 8 });

    ask(
        &mux,
        8,
        1,
        Op::Open {
            path: "/no/such/file".into(),
            flags: OpenFlags::read(),
            mode: None,
        },
    );
    let (reply, _) = cap.fileops(8);
    assert_eq!(reply.id, 1);
    match reply.reply {
        Reply::Error { code, msg } => {
            assert_eq!(code, ErrorCode::NoSuchFile);
            assert!(msg.contains("/no/such/file"), "{msg}");
        }
        other => panic!("expected a coded error, got {other:?}"),
    }

    // A read past the record cap is refused rather than quietly cut short,
    // because a short answer is how end-of-file is spelled.
    std::fs::write(dir.path().join("f"), b"xyz").unwrap();
    ask(
        &mux,
        8,
        10,
        Op::Open {
            path: dir.path().join("f").to_str().unwrap().into(),
            flags: OpenFlags::read(),
            mode: None,
        },
    );
    let Reply::Handle { handle } = cap.fileops(8).0.reply else {
        panic!("expected a handle");
    };
    ask(
        &mux,
        8,
        11,
        Op::Read {
            handle,
            offset: 0,
            len: vmlab_agent_proto::fileops::MAX_DATA as u32 + 1,
        },
    );
    match cap.fileops(8).0.reply {
        Reply::Error { code, msg } => {
            assert_eq!(code, ErrorCode::Failure);
            assert!(msg.contains("record cap"), "{msg}");
        }
        other => panic!("expected a refusal, got {other:?}"),
    }

    // A handle this channel never handed out is refused the same way.
    ask(&mux, 8, 2, Op::Close { handle: 99 });
    let (reply, _) = cap.fileops(8);
    assert!(matches!(
        reply.reply,
        Reply::Error {
            code: ErrorCode::BadHandle,
            ..
        }
    ));

    // And the session is still good.
    ask(
        &mux,
        8,
        3,
        Op::Stat {
            path: dir.path().to_str().unwrap().into(),
        },
    );
    let (reply, _) = cap.fileops(8);
    match reply.reply {
        Reply::Attrs { attrs } => assert_eq!(attrs.kind, EntryKind::Dir),
        other => panic!("expected attrs, got {other:?}"),
    }
}

#[test]
fn setstat_updates_times_on_directories_and_read_only_files() {
    use std::time::{Duration, UNIX_EPOCH};
    use vmlab_agent_proto::fileops::SetAttrs;

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("file");
    std::fs::write(&file, b"contents").unwrap();
    let mut permissions = file.metadata().unwrap().permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(&file, permissions).unwrap();

    let (mux, mut cap) = capture_mux();
    let p = platform();
    open(&mux, &p, HostMsg::OpenFileOps { id: 9, logon: None });
    assert_eq!(cap.ctrl(), AgentMsg::Opened { id: 9 });
    for path in [dir.path(), file.as_path()] {
        let atime = path.metadata().unwrap().accessed().unwrap();
        ask(
            &mux,
            9,
            1,
            Op::Setstat {
                path: path.to_str().unwrap().into(),
                attrs: SetAttrs {
                    mtime_ns: Some(2_000_000_000),
                    ..Default::default()
                },
            },
        );
        assert_eq!(cap.fileops(9).0.reply, Reply::Ok);
        let meta = path.metadata().unwrap();
        assert_eq!(
            meta.modified().unwrap(),
            UNIX_EPOCH + Duration::from_secs(2)
        );
        assert_eq!(meta.accessed().unwrap(), atime);
    }
    assert!(file.metadata().unwrap().permissions().readonly());
    assert_eq!(std::fs::read(file).unwrap(), b"contents");
}

/// The directory half a tree push and the syncer both need: `mkdir` with its
/// case-sensitivity flag, `opendir`/`readdir`, `rename`, `remove`, `rmdir`
/// and `realpath`.
#[test]
fn fileops_serves_the_directory_vocabulary() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_str().unwrap().to_string();
    let (mux, mut cap) = capture_mux();
    let p = platform();
    open(&mux, &p, HostMsg::OpenFileOps { id: 9, logon: None });
    assert_eq!(cap.ctrl(), AgentMsg::Opened { id: 9 });

    // A Linux directory is case-sensitive by construction, so the flag is
    // satisfied rather than refused.
    ask(
        &mux,
        9,
        1,
        Op::Mkdir {
            path: format!("{root}/src"),
            mode: Some(0o755),
            case_sensitive: true,
        },
    );
    assert_eq!(cap.fileops(9).0.reply, Reply::Ok);
    std::fs::write(dir.path().join("src/a.rs"), "fn main() {}").unwrap();

    ask(
        &mux,
        9,
        2,
        Op::OpenDir {
            path: format!("{root}/src"),
        },
    );
    let Reply::Handle { handle } = cap.fileops(9).0.reply else {
        panic!("expected a handle");
    };
    ask(&mux, 9, 3, Op::ReadDir { handle });
    match cap.fileops(9).0.reply {
        Reply::Entries { entries, eof } => {
            assert!(eof);
            assert_eq!(entries.len(), 1);
            assert_eq!(entries[0].name, "a.rs");
            assert_eq!(entries[0].attrs.size, 12);
        }
        other => panic!("expected entries, got {other:?}"),
    }
    ask(&mux, 9, 4, Op::Close { handle });
    assert_eq!(cap.fileops(9).0.reply, Reply::Ok);

    ask(
        &mux,
        9,
        5,
        Op::Rename {
            from: format!("{root}/src/a.rs"),
            to: format!("{root}/src/b.rs"),
        },
    );
    assert_eq!(cap.fileops(9).0.reply, Reply::Ok);

    ask(
        &mux,
        9,
        6,
        Op::Realpath {
            path: format!("{root}/src/../src/b.rs"),
        },
    );
    match cap.fileops(9).0.reply {
        // The tempdir may itself sit behind a symlink, so what matters is
        // that the `..` is gone rather than the exact prefix.
        Reply::Name { path } => assert!(path.ends_with("/src/b.rs"), "{path}"),
        other => panic!("expected a name, got {other:?}"),
    }

    ask(
        &mux,
        9,
        7,
        Op::Remove {
            path: format!("{root}/src/b.rs"),
        },
    );
    assert_eq!(cap.fileops(9).0.reply, Reply::Ok);
    ask(
        &mux,
        9,
        8,
        Op::Rmdir {
            path: format!("{root}/src"),
        },
    );
    assert_eq!(cap.fileops(9).0.reply, Reply::Ok);
    assert!(!dir.path().join("src").exists());
}

#[cfg(target_os = "linux")]
#[test]
fn a_name_that_is_not_utf8_is_refused_or_round_trips() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_str().unwrap();
    std::fs::write(dir.path().join(OsStr::from_bytes(b"a\xffb")), b"").unwrap();

    let (mux, mut cap) = capture_mux();
    open(
        &mux,
        &platform(),
        HostMsg::OpenFileOps { id: 9, logon: None },
    );
    assert_eq!(cap.ctrl(), AgentMsg::Opened { id: 9 });
    ask(&mux, 9, 1, Op::OpenDir { path: root.into() });
    let Reply::Handle { handle } = cap.fileops(9).0.reply else {
        panic!("expected a directory handle");
    };
    ask(&mux, 9, 2, Op::ReadDir { handle });
    match cap.fileops(9).0.reply {
        Reply::Error { code, msg } => {
            assert!(msg.contains("UTF-8"), "{msg}");
            ask(&mux, 9, 3, Op::ReadDir { handle });
            assert_eq!(cap.fileops(9).0.reply, Reply::Error { code, msg });
        }
        Reply::Entries { entries, .. } => {
            assert_eq!(entries.len(), 1);
            ask(
                &mux,
                9,
                3,
                Op::Stat {
                    path: format!("{root}/{}", entries[0].name),
                },
            );
            let reply = cap.fileops(9).0.reply;
            assert!(matches!(reply, Reply::Attrs { .. }), "{reply:?}");
        }
        other => panic!("expected entries or an encoding error, got {other:?}"),
    }

    std::os::unix::fs::symlink(OsStr::from_bytes(b"a\xffb"), dir.path().join("link")).unwrap();
    ask(
        &mux,
        9,
        4,
        Op::Readlink {
            path: format!("{root}/link"),
        },
    );
    match cap.fileops(9).0.reply {
        Reply::Error { msg, .. } => assert!(msg.contains("UTF-8"), "{msg}"),
        other => panic!("expected a symlink target encoding error, got {other:?}"),
    }
}

/// Handles are scoped to the channel and die with it: after a `close` the
/// session's files are released, so a guest is never left holding handles a
/// host has forgotten.
#[test]
fn closing_the_channel_releases_every_handle() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("held.bin");
    std::fs::write(&path, b"held").unwrap();
    let (mux, mut cap) = capture_mux();
    let p = platform();
    open(
        &mux,
        &p,
        HostMsg::OpenFileOps {
            id: 10,
            logon: None,
        },
    );
    assert_eq!(cap.ctrl(), AgentMsg::Opened { id: 10 });
    ask(
        &mux,
        10,
        1,
        Op::Open {
            path: path.to_str().unwrap().into(),
            flags: OpenFlags::read(),
            mode: None,
        },
    );
    let Reply::Handle { handle } = cap.fileops(10).0.reply else {
        panic!("expected a handle");
    };

    mux.remove(10);

    // A second session starts its handle table from nothing, so the first
    // session's handle means nothing in it.
    open(
        &mux,
        &p,
        HostMsg::OpenFileOps {
            id: 11,
            logon: None,
        },
    );
    assert_eq!(cap.ctrl(), AgentMsg::Opened { id: 11 });
    ask(
        &mux,
        11,
        1,
        Op::Read {
            handle,
            offset: 0,
            len: 4,
        },
    );
    assert!(matches!(
        cap.fileops(11).0.reply,
        Reply::Error {
            code: ErrorCode::BadHandle,
            ..
        }
    ));
}

/// Code review F61d: one channel holds at most `MAX_HANDLES` handles, a
/// close makes room again, and an offset that would pass `u64::MAX` is an
/// error rather than a wrap (or a panic).
#[test]
fn fileops_caps_handles_and_refuses_an_overflowing_offset() {
    use crate::fileops::MAX_HANDLES;
    // Enough descriptors for the cap, where the hard limit allows it.
    let mut lim = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut lim) };
    let want = (MAX_HANDLES as libc::rlim_t) * 4;
    if lim.rlim_cur < want {
        if lim.rlim_max < want {
            eprintln!("skipped: RLIMIT_NOFILE hard limit {} too low", lim.rlim_max);
            return;
        }
        lim.rlim_cur = want;
        assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &lim) }, 0);
    }

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("f.bin");
    std::fs::write(&path, b"data").unwrap();
    let path = path.to_str().unwrap().to_string();
    let (mux, mut cap) = capture_mux();
    let p = platform();
    open(
        &mux,
        &p,
        HostMsg::OpenFileOps {
            id: 30,
            logon: None,
        },
    );
    assert_eq!(cap.ctrl(), AgentMsg::Opened { id: 30 });
    let open_one = |cap: &mut crate::testutil::Capture, req: u64| {
        ask(
            &mux,
            30,
            req,
            Op::Open {
                path: path.clone(),
                flags: OpenFlags::create_truncate(),
                mode: None,
            },
        );
        cap.fileops(30).0.reply
    };
    let mut first = None;
    for i in 0..MAX_HANDLES as u64 {
        match open_one(&mut cap, i + 1) {
            Reply::Handle { handle } => first = first.or(Some(handle)),
            other => panic!("open {i} failed: {other:?}"),
        }
    }
    match open_one(&mut cap, 5000) {
        Reply::Error { msg, .. } => assert!(msg.contains("open handles"), "{msg}"),
        other => panic!("expected the cap, got {other:?}"),
    }
    let handle = first.unwrap();

    ask_with(
        &mux,
        30,
        5001,
        Op::Write {
            handle,
            offset: u64::MAX - 1,
        },
        b"xyz",
    );
    assert!(matches!(cap.fileops(30).0.reply, Reply::Error { .. }));
    ask(
        &mux,
        30,
        5002,
        Op::Read {
            handle,
            offset: u64::MAX,
            len: 8,
        },
    );
    // Past the end: nothing to read, and no panic on the way.
    let (reply, bytes) = cap.fileops(30);
    assert!(matches!(reply.reply, Reply::Data | Reply::Error { .. }));
    assert!(bytes.is_empty());

    ask(&mux, 30, 5003, Op::Close { handle });
    assert_eq!(cap.fileops(30).0.reply, Reply::Ok);
    assert!(matches!(open_one(&mut cap, 5004), Reply::Handle { .. }));
    mux.remove(30);
}

#[cfg(unix)]
#[test]
fn fileops_digest_refuses_a_final_symlink() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("file"), b"abc").unwrap();
    let link = dir.path().join("link");
    std::os::unix::fs::symlink("file", &link).unwrap();
    let (mux, mut cap) = capture_mux();
    open(
        &mux,
        &platform(),
        HostMsg::OpenFileOps { id: 9, logon: None },
    );
    assert_eq!(cap.ctrl(), AgentMsg::Opened { id: 9 });
    ask(
        &mux,
        9,
        1,
        Op::Digest {
            path: link.to_str().unwrap().into(),
            no_follow: true,
        },
    );
    assert!(matches!(cap.fileops(9).0.reply, Reply::Error { .. }));
    mux.remove(9);
}

/// Review F8 (guest agents): the file session refuses what is not a file
/// with an end. A FIFO would hold a worker in `open(2)` until a peer came,
/// and a digest of `/dev/zero` would read for the life of the agent; a
/// worker has no cancel, so each such request used to cost the session a
/// thread for good.
#[cfg(unix)]
#[test]
fn a_digest_of_a_fifo_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let fifo = dir.path().join("pipe");
    nix::unistd::mkfifo(&fifo, nix::sys::stat::Mode::from_bits_truncate(0o600)).unwrap();
    let fifo = fifo.to_str().unwrap().to_string();
    let (mux, mut cap) = capture_mux();
    let p = platform();
    open(
        &mux,
        &p,
        HostMsg::OpenFileOps {
            id: 12,
            logon: None,
        },
    );
    assert_eq!(cap.ctrl(), AgentMsg::Opened { id: 12 });

    let write = OpenFlags {
        write: true,
        ..OpenFlags::default()
    };
    let requests = [
        Op::Digest {
            path: fifo.clone(),
            no_follow: false,
        },
        Op::Open {
            path: fifo.clone(),
            flags: OpenFlags::read(),
            mode: None,
        },
        Op::Open {
            path: fifo.clone(),
            flags: write,
            mode: None,
        },
        // A time change still refuses a FIFO without opening it.
        Op::Setstat {
            path: fifo.clone(),
            attrs: vmlab_agent_proto::fileops::SetAttrs {
                mtime_ns: Some(0),
                ..Default::default()
            },
        },
        Op::Digest {
            path: "/dev/zero".into(),
            no_follow: false,
        },
        Op::Open {
            path: "/dev/zero".into(),
            flags: OpenFlags::read(),
            mode: None,
        },
    ];
    // More requests than the session has workers: before the fix the first
    // four each took one and the rest were never served.
    for (id, op) in requests.into_iter().enumerate() {
        let what = format!("{op:?}");
        let asked = std::time::Instant::now();
        ask(&mux, 12, id as u64, op);
        let (reply, _) = cap.fileops(12);
        assert!(
            asked.elapsed() < std::time::Duration::from_secs(1),
            "{what} took {:?}",
            asked.elapsed()
        );
        assert_eq!(reply.id, id as u64);
        match reply.reply {
            Reply::Error { msg, .. } => assert!(msg.contains("not a regular file"), "{msg}"),
            other => panic!("{what}: expected a refusal, got {other:?}"),
        }
    }

    // Every worker is still there to serve a real file.
    let file = dir.path().join("f");
    std::fs::write(&file, b"abc").unwrap();
    ask(
        &mux,
        12,
        99,
        Op::Digest {
            path: file.to_str().unwrap().into(),
            no_follow: false,
        },
    );
    match cap.fileops(12).0.reply {
        Reply::Digest { len, .. } => assert_eq!(len, 3),
        other => panic!("expected a digest, got {other:?}"),
    }
    mux.remove(12);
}

#[test]
fn tail_sends_backlog_then_appends() {
    use std::io::Write;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("app.log");
    std::fs::write(&path, "old line\n").unwrap();
    let (mux, mut cap) = capture_mux();
    let p = platform();
    open(
        &mux,
        &p,
        HostMsg::OpenTail {
            id: 9,
            path: path.to_str().unwrap().into(),
            logon: None,
        },
    );
    assert_eq!(cap.ctrl(), AgentMsg::Opened { id: 9 });
    cap.data_until(9, b"old line");
    let mut f = std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap();
    writeln!(f, "fresh line").unwrap();
    f.flush().unwrap();
    cap.data_until(9, b"fresh line");
    // Rotation: replace the file wholesale; the tail follows the new one.
    drop(f);
    std::fs::remove_file(&path).unwrap();
    std::fs::write(&path, "rotated content\n").unwrap();
    cap.data_until(9, b"rotated content");
    mux.remove(9);
}

/// Code review F61c: a FIFO at the path is refused at once rather than
/// blocking the open until a writer comes; a directory is refused too.
#[cfg(unix)]
#[test]
fn tail_refuses_a_fifo_without_blocking() {
    let dir = tempfile::tempdir().unwrap();
    let fifo = dir.path().join("pipe");
    nix::unistd::mkfifo(&fifo, nix::sys::stat::Mode::from_bits_truncate(0o600)).unwrap();
    let (mux, mut cap) = capture_mux();
    let p = platform();
    for (id, path) in [(21, fifo.as_path()), (22, dir.path())] {
        open(
            &mux,
            &p,
            HostMsg::OpenTail {
                id,
                path: path.to_str().unwrap().into(),
                logon: None,
            },
        );
        match cap.ctrl() {
            AgentMsg::Error { id: Some(got), msg } => {
                assert_eq!(got, id);
                assert!(msg.contains("not a regular file"), "{msg}");
            }
            other => panic!("expected an error, got {other:?}"),
        }
    }
}

#[test]
fn metrics_subscription_emits_samples() {
    let (mux, mut cap) = capture_mux();
    let p = platform();
    let subscribed = std::time::Instant::now();
    open(&mux, &p, HostMsg::SubscribeMetrics { interval_secs: 1 });
    match cap.ctrl() {
        AgentMsg::Metrics {
            mem_used,
            mem_total,
            ..
        } => {
            assert!(mem_total > 0);
            assert!(mem_used <= mem_total);
            // The first sample covers a whole interval, not the instant
            // after the subscribe (#185).
            assert!(subscribed.elapsed() >= std::time::Duration::from_millis(900));
        }
        other => panic!("expected metrics, got {other:?}"),
    }
    open(&mux, &p, HostMsg::UnsubscribeMetrics);
}
