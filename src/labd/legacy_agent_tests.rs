//! Compile the C POSIX adapter and run the same contract as any other binary.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use anyhow::{Context, Result, ensure};

use vmlab_agent_proto::{
    AgentMsg, FrameDecoder, FrameKind, HostMsg, PROTO_VERSION, encode_ctrl, encode_frame,
};

use super::vm_agent::conformance::Fixture;
use super::vm_agent::{AgentHandle, SessionEvent};

const BUDGET: Duration = Duration::from_secs(12);

/// Exercise the guest parser on the host. HolyC omits parentheses on calls
/// without arguments and declares record types with class.
#[test]
fn templeos_json() -> Result<()> {
    let source = include_str!("../../guest/agent-templeos/VmlabAgt.HC");
    let (_, parser) = source.split_once("#define JT_UNDEF").unwrap();
    let (parser, _) = parser.split_once("// ---- reading a frame").unwrap();
    let parser = format!("#define JT_UNDEF{parser}")
        .replace("class CVaTok", "struct CVaTok")
        .replace("VaParseVal<", "VaParseVal()<")
        .replace("VaParseStr<", "VaParseStr()<")
        .replace("return VaParseStr;", "return VaParseStr();")
        .replace("return VaParsePrim;", "return VaParsePrim();");
    let dir = tempfile::tempdir()?;
    std::fs::write(dir.path().join("parser.h"), parser)?;
    let bin = dir.path().join("templeos_json");
    let cc = std::env::var("CC").unwrap_or_else(|_| "cc".into());
    let status = Command::new(cc)
        .args(["-std=c99", "-I"])
        .arg(dir.path())
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/guest/agent-templeos/tests/json.c"
        ))
        .arg("-o")
        .arg(&bin)
        .status()?;
    ensure!(status.success(), "TempleOS parser test did not compile");
    let status = Command::new(bin).current_dir(dir.path()).status()?;
    ensure!(status.success(), "TempleOS parser test failed");
    Ok(())
}

#[test]
fn dos_exec_startup_and_shutdown() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let bin = dir.path().join("dos_support");
    let cc = std::env::var("CC").unwrap_or_else(|_| "cc".into());
    let status = Command::new(cc)
        .args(["-std=c89", "-Wall", "-Wextra", "-Werror", "-o"])
        .arg(&bin)
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/guest/agent-legacy/tests/dos_support.c"
        ))
        .status()?;
    ensure!(status.success(), "DOS support test did not compile");
    let status = Command::new(bin).current_dir(dir.path()).status()?;
    ensure!(status.success(), "DOS support test failed");
    Ok(())
}

/// The Win32 adapter's port and service lifecycle (`win32_support.h`) on
/// stub Win32 calls: typed registry reads, one agent per port, the serial
/// mouse reclaim on the agent's port only, and a service stop the loop's
/// own thread carries out.
#[test]
fn win32_port_and_service_lifecycle() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let bin = dir.path().join("win32_support");
    let cc = std::env::var("CC").unwrap_or_else(|_| "cc".into());
    let status = Command::new(cc)
        .args(["-std=c89", "-Wall", "-Wextra", "-Werror", "-o"])
        .arg(&bin)
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/guest/agent-legacy/tests/win32_support.c"
        ))
        .status()?;
    ensure!(status.success(), "Win32 support test did not compile");
    let status = Command::new(bin).current_dir(dir.path()).status()?;
    ensure!(status.success(), "Win32 support test failed");
    Ok(())
}

/// The fuzz target `legacy_agent` (`guest/agent-legacy/fuzz/fuzz_agent.c`)
/// builds with the host's compiler as a plain program and runs each of its
/// seeds and kept reproducers once: the agent's loop over a stub platform,
/// with the harness's oracle.
#[test]
fn the_fuzz_harness_runs_its_seeds() -> Result<()> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("guest/agent-legacy");
    let dir = tempfile::tempdir()?;
    let bin = dir.path().join("fuzz_agent");
    let cc = std::env::var("CC").unwrap_or_else(|_| "cc".into());
    let status = Command::new(&cc)
        .args(["-std=c99", "-Wall", "-Wextra", "-Werror", "-O1"])
        .args([
            "-DFUZZ_STANDALONE",
            "-DAGENT_VERSION=\"agent-legacy=fuzz\"",
            "-I",
        ])
        .arg(root.join("src"))
        .arg("-o")
        .arg(&bin)
        .args(
            ["json.c", "wire.c", "agent.c"]
                .iter()
                .map(|f| root.join("src").join(f)),
        )
        .arg(root.join("fuzz/fuzz_agent.c"))
        .status()
        .context("C compiler required for the legacy agent's fuzz harness")?;
    ensure!(status.success(), "the fuzz harness did not compile cleanly");
    let mut inputs: Vec<PathBuf> = std::fs::read_dir(root.join("fuzz/corpus/legacy_agent"))?
        .map(|entry| entry.map(|e| e.path()))
        .collect::<std::io::Result<_>>()?;
    inputs.sort();
    ensure!(!inputs.is_empty(), "the harness has seeds");
    let out = Command::new(bin).args(&inputs).output()?;
    ensure!(
        out.status.success(),
        "the fuzz harness failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    ensure!(
        String::from_utf8_lossy(&out.stdout).lines().count() == inputs.len(),
        "the harness ran every input"
    );
    Ok(())
}

fn build(dir: &Path) -> Result<PathBuf> {
    build_with(dir, &[])
}

fn build_with(dir: &Path, flags: &[&str]) -> Result<PathBuf> {
    let src = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("guest/agent-legacy/src");
    let bin = dir.join("agent");
    let cc = std::env::var("CC").unwrap_or_else(|_| "cc".into());
    let status = Command::new(&cc)
        .args(flags)
        .args(["-std=c99", "-Wall", "-Wextra", "-Werror", "-O1"])
        .arg("-DAGENT_VERSION=\"agent-legacy=test\"")
        .arg("-o")
        .arg(&bin)
        .args(
            ["json.c", "wire.c", "agent.c", "plat_posix.c"]
                .iter()
                .map(|f| src.join(f)),
        )
        .status()
        .context("C compiler required for legacy agent conformance")?;
    ensure!(status.success(), "legacy agent did not compile cleanly");
    Ok(bin)
}

#[tokio::test]
async fn legacy_announces_after_one_second_on_a_coarse_clock() -> Result<()> {
    use tokio::io::AsyncReadExt;

    let dir = tempfile::tempdir()?;
    let bin = build_with(
        dir.path(),
        &[
            "-Wl,--wrap=plat_now_ms,--wrap=plat_sleep_ms",
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/guest/agent-legacy/tests/coarse_clock.c"
            ),
        ],
    )?;
    let fixture = Fixture::process(&bin, "listen", vec![]).await?;
    let mut stream = tokio::net::UnixStream::connect(fixture.socket()).await?;
    tokio::time::timeout(BUDGET, async {
        // The fixture prefixes the stream with line noise.
        while stream.read_u8().await? != 0 {}
        // The first tick past one second is tick 63 (1008 ms), across clock wrap.
        let mut bytes = [0; 64];
        stream.read_exact(&mut bytes).await?;
        assert_eq!(bytes[..63], [b'.'; 63]);
        assert_eq!(bytes[63], 0);
        Ok::<_, std::io::Error>(())
    })
    .await??;
    Ok(())
}

#[tokio::test]
async fn legacy_agent_conformance() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let bin = build(dir.path())?;
    let fixture = Fixture::process(&bin, "listen", vec![]).await?;
    fixture.run("legacy", None).await
}

#[tokio::test]
async fn legacy_exec_names_a_missing_cwd_or_program() -> Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let dir = tempfile::tempdir()?;
    let bin = build(dir.path())?;
    let fixture = Fixture::process(&bin, "listen", vec![]).await?;
    let mut stream = tokio::net::UnixStream::connect(fixture.socket()).await?;
    let mut decoder = FrameDecoder::new();
    let mut diagnostics = Vec::new();

    for (id, argv, cwd, missing) in [
        (1, "pwd", Some("/nonexistent-dir"), "/nonexistent-dir"),
        (2, "/nonexistent-program", None, "/nonexistent-program"),
    ] {
        let request = serde_json::json!({"cmd": "open_exec", "id": id, "argv": [argv], "cwd": cwd});
        stream
            .write_all(&encode_frame(
                FrameKind::Ctrl,
                0,
                &serde_json::to_vec(&request)?,
            ))
            .await?;
        let mut stderr = Vec::new();
        let mut buf = [0; 4096];
        'reply: loop {
            while let Some(frame) = decoder.next_frame() {
                match frame.kind {
                    FrameKind::DataErr => stderr.extend(frame.payload),
                    FrameKind::Ctrl => {
                        if let AgentMsg::Exited { code, .. } =
                            serde_json::from_slice(&frame.payload)?
                        {
                            assert_eq!(code, 127);
                            break 'reply;
                        }
                    }
                    _ => {}
                }
            }
            let n = stream.read(&mut buf).await?;
            ensure!(n > 0, "agent disconnected while running {argv}");
            decoder.push(&buf[..n]);
        }
        diagnostics.push((missing, String::from_utf8(stderr)?));
    }
    assert!(
        diagnostics
            .iter()
            .all(|(path, stderr)| stderr.contains(path)),
        "expected stderr to name each missing path: {diagnostics:?}"
    );
    Ok(())
}

#[tokio::test]
async fn legacy_close_ends_what_the_exec_started() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let bin = build(dir.path())?;
    let fixture = Fixture::process(&bin, "listen", vec![]).await?;
    // The fixture shares the socket directory with its isolated agent.
    let fifo = fixture.socket().with_file_name("descendant");
    rustix::fs::mknodat(
        rustix::fs::CWD,
        &fifo,
        rustix::fs::FileType::Fifo,
        rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR,
        0,
    )?;
    let handle = AgentHandle::connect(fixture.socket(), BUDGET).await?;
    let mut reader = handle
        .open_exec(
            vec!["cat".into(), fifo.to_str().unwrap().into()],
            vec![],
            None,
            None,
        )
        .await?;
    // Preserve the exec's stdin in the background subshell. Closing the
    // session closes that pipe. A surviving descendant then writes to the
    // FIFO before exiting. The reader sees EOF in either case.
    let mut argv =
        sh("exec 3<&0 4>&1; (echo ready >&4; read -r line <&3; echo survived) >\"$1\" & wait");
    argv.extend(["sh".into(), fifo.to_str().unwrap().into()]);
    let mut exec = handle.open_exec(argv, vec![], None, None).await?;
    loop {
        match exec.recv().await {
            Some(SessionEvent::Data(data)) if !data.is_empty() => break,
            Some(SessionEvent::Exited(_) | SessionEvent::Error(_)) | None => {
                anyhow::bail!("descendant never became ready");
            }
            _ => {}
        }
    }
    exec.close().await;
    let mut stderr = Vec::new();
    while let Some(event) = reader.recv().await {
        match event {
            SessionEvent::Data(data) => {
                anyhow::bail!(
                    "descendant survived close: {}",
                    String::from_utf8_lossy(&data)
                );
            }
            SessionEvent::Stderr(data) => stderr.extend(data),
            SessionEvent::Exited(code) => {
                ensure!(
                    code == 0,
                    "FIFO reader exited with {code}: {}",
                    String::from_utf8_lossy(&stderr)
                );
                return Ok(());
            }
            SessionEvent::Error(err) => anyhow::bail!("FIFO reader: {err}"),
            _ => {}
        }
    }
    anyhow::bail!("FIFO reader did not report exit")
}

#[tokio::test]
async fn legacy_exec_reports_exit_with_inherited_output_pipes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let bin = build(dir.path())?;
    let fixture = Fixture::process(&bin, "listen", vec![]).await?;
    let handle = AgentHandle::connect(fixture.socket(), BUDGET).await?;
    let keep_running = tempfile::tempdir()?;
    let mut argv = sh("(while [ -d \"$1\" ]; do sleep 1; done) & \
                       printf stdout; printf stderr >&2; exit 3");
    argv.push("sh".into());
    argv.push(keep_running.path().to_str().unwrap().into());

    let output = handle.exec(argv, vec![], None, None, BUDGET, None).await?;
    assert_eq!(output.exit_code, 3);
    assert_eq!(output.stdout, b"stdout");
    assert_eq!(output.stderr, b"stderr");
    Ok(())
}

/// F49: a full argv (the agent's MAX_ARGV, 64) still reaches execvp with its
/// NULL terminator. F52: a child inherits none of the agent's descriptors —
/// not the channel, not the listener, not another exec's pipe ends.
#[tokio::test]
async fn legacy_agent_full_argv_and_no_inherited_descriptors() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let bin = build(dir.path())?;
    let fixture = Fixture::process(&bin, "listen", vec![]).await?;
    let handle = AgentHandle::connect(fixture.socket(), BUDGET).await?;

    let mut argv = sh("echo $#");
    argv.push("x".into());
    argv.extend((0..60).map(|i| format!("a{i}")));
    assert_eq!(argv.len(), 64);
    let out = handle.exec(argv, vec![], None, None, BUDGET, None).await?;
    ensure!(
        out.exit_code == 0 && out.stdout == b"60\n",
        "full argv: exit {} stdout {:?}",
        out.exit_code,
        String::from_utf8_lossy(&out.stdout)
    );

    // No child sees the channel or the listener (both sockets). Only
    // sockets are looked for: the test runner may hand the agent other
    // descriptors (a jobserver pipe) that are not the agent's to close.
    let script = "for f in /proc/$$/fd/*; do n=${f##*/}; l=$(readlink \"$f\"); \
                  case \"$l\" in socket:*) [ \"$n\" -gt 2 ] && echo \"$n -> $l\";; esac; done; true";
    let out = handle
        .exec(sh(script), vec![], None, None, BUDGET, None)
        .await?;
    ensure!(
        out.exit_code == 0 && out.stdout.is_empty(),
        "the child inherited the agent channel: {}",
        String::from_utf8_lossy(&out.stdout)
    );

    // A later child must not hold an earlier one's stdin open: `cat` sees
    // its EOF while `sleep` (forked after it) still runs.
    let mut cat = handle
        .open_exec(vec!["cat".into()], vec![], None, None)
        .await?;
    let sleeper = handle.open_exec(sh("sleep 20"), vec![], None, None).await?;
    cat.eof().await?;
    let exited = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(event) = cat.recv().await {
            if let SessionEvent::Exited(code) = event {
                return Some(code);
            }
        }
        None
    })
    .await;
    sleeper.close().await;
    ensure!(
        matches!(exited, Ok(Some(0))),
        "cat did not see its EOF while a later child ran: {exited:?}"
    );
    Ok(())
}

/// The agent's control messages off a raw connection, up to the first hello
/// or pong. The fixture's line noise and the agent's idle bytes are skipped
/// by the decoder, as the host's reader skips them.
async fn first_hello_or_pong(stream: &mut tokio::net::UnixStream) -> Result<AgentMsg> {
    use tokio::io::AsyncReadExt;
    let mut decoder = FrameDecoder::new();
    let mut buf = [0u8; 4096];
    loop {
        while let Some(frame) = decoder.next_frame() {
            if frame.kind != FrameKind::Ctrl {
                continue;
            }
            let msg: AgentMsg = serde_json::from_slice(&frame.payload)?;
            if matches!(msg, AgentMsg::Hello { .. } | AgentMsg::Pong { .. }) {
                return Ok(msg);
            }
        }
        let n = stream.read(&mut buf).await?;
        ensure!(n > 0, "the agent closed the connection");
        decoder.push(&buf[..n]);
    }
}

fn hello(token: &str) -> Result<Vec<u8>> {
    Ok(encode_ctrl(&HostMsg::Hello {
        proto_version: PROTO_VERSION,
        token: token.into(),
    })?)
}

async fn open_reply(
    stream: &mut tokio::net::UnixStream,
    request: serde_json::Value,
) -> Result<serde_json::Value> {
    let payload = serde_json::to_vec(&request)?;
    raw_reply(stream, &payload).await
}

async fn raw_reply(
    stream: &mut tokio::net::UnixStream,
    payload: &[u8],
) -> Result<serde_json::Value> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    stream
        .write_all(&encode_frame(FrameKind::Ctrl, 0, payload))
        .await?;
    let mut decoder = FrameDecoder::new();
    let mut buf = [0u8; 4096];
    loop {
        while let Some(frame) = decoder.next_frame() {
            if frame.kind == FrameKind::Ctrl {
                let msg: serde_json::Value = serde_json::from_slice(&frame.payload)?;
                if matches!(
                    msg["event"].as_str(),
                    Some("opened" | "error" | "shutting_down")
                ) {
                    return Ok(msg);
                }
            }
        }
        let n = stream.read(&mut buf).await?;
        ensure!(n > 0, "the agent closed the connection before replying");
        decoder.push(&buf[..n]);
    }
}

#[tokio::test]
async fn legacy_shutdown_rejects_invalid_modes_before_ack() -> Result<()> {
    use serde_json::json;

    let dir = tempfile::tempdir()?;
    let bin = build(dir.path())?;
    let fixture = Fixture::process(&bin, "listen", vec![]).await?;
    let mut stream = tokio::net::UnixStream::connect(fixture.socket()).await?;
    for request in [
        json!({"cmd":"shutdown"}),
        json!({"cmd":"shutdown", "mode":false}),
        json!({"cmd":"shutdown", "mode":"restart"}),
        json!({"cmd":"shutdown", "mode":"halt\0suffix"}),
        json!({"cmd":"shutdown", "mode":"x".repeat(32)}),
    ] {
        let reply = tokio::time::timeout(BUDGET, open_reply(&mut stream, request)).await??;
        assert_eq!(reply["event"], "error");
        assert_eq!(reply["msg"], "shutdown: invalid mode");
    }
    Ok(())
}

#[tokio::test]
async fn legacy_control_limits() -> Result<()> {
    use serde_json::json;
    use tokio::io::AsyncWriteExt;

    let dir = tempfile::tempdir()?;
    let bin = build(dir.path())?;
    let fixture = Fixture::process(&bin, "listen", vec![]).await?;
    let mut stream = tokio::net::UnixStream::connect(fixture.socket()).await?;
    let mut extra = json!(0);
    for _ in 0..7 {
        extra = json!([extra]);
    }
    let mut request = json!({"cmd":"open_exec", "id":u32::MAX, "argv":["cat"], "extra":extra});
    let reply = open_reply(&mut stream, request.clone()).await?;
    assert_eq!(reply, json!({"event":"opened", "id":u32::MAX}));
    request["extra"] = json!({"nested":extra});
    let reply = open_reply(&mut stream, request).await?;
    assert_eq!(reply["msg"], "unparseable control message");

    // A valid grant has no reply. Fill the window exactly, then exceed it.
    let grant = |bytes: u64| json!({"cmd":"window_adjust", "id":u32::MAX, "bytes":bytes});
    let fill = serde_json::to_vec(&grant(u64::from(u32::MAX) - 256 * 1024))?;
    stream
        .write_all(&encode_frame(FrameKind::Ctrl, 0, &fill))
        .await?;
    let probe = json!({"cmd":"open_exec", "id":0, "argv":[]});
    let reply = open_reply(&mut stream, probe).await?;
    assert!(reply.get("id").is_none(), "{reply}");
    for bytes in [1, u64::from(u32::MAX) + 1] {
        let reply = tokio::time::timeout(BUDGET, open_reply(&mut stream, grant(bytes))).await??;
        assert_eq!(reply["msg"], "invalid window adjustment");
        assert_eq!(reply["id"], u32::MAX);
    }
    Ok(())
}

#[tokio::test]
async fn legacy_open_exec_refuses_control_channel() -> Result<()> {
    use serde_json::json;

    let dir = tempfile::tempdir()?;
    let bin = build(dir.path())?;
    let fixture = Fixture::process(&bin, "listen", vec![]).await?;
    let mut stream = tokio::net::UnixStream::connect(fixture.socket()).await?;
    for request in [
        json!({"cmd": "open_exec", "id": 0, "argv": ["true"]}),
        json!({"cmd": "open_exec", "id": 4294967297_u64, "argv": ["true"]}),
        json!({"cmd": "open_exec", "argv": ["true"]}),
    ] {
        let reply = open_reply(&mut stream, request.clone()).await?;
        assert_eq!(reply["event"], "error", "request {request}: {reply}");
        assert!(reply.get("id").is_none(), "{reply}");
    }
    Ok(())
}

/// Review `legacy-agents.md` F6. A serial line gives the agent no sign that
/// the host hung up, so a frame the host was cut off in stays half read, and
/// the decoder used to take the next connection's bytes as the rest of it:
/// 60000 claimed bytes swallowed every hello until they were filled. A hello
/// inside a frame that is still open now restarts the framing.
///
/// No time limit decides this. The bytes after the hello fill the cut
/// frame's claim exactly, so an agent that waits for the claim answers the
/// last ping first, and one that restarts answers the hello first.
#[tokio::test]
async fn legacy_hello_after_a_truncated_frame_is_answered() -> Result<()> {
    use tokio::io::AsyncWriteExt;
    let dir = tempfile::tempdir()?;
    let bin = build(dir.path())?;
    let fixture = Fixture::process(&bin, "listen", vec![]).await?;
    let mut stream = tokio::net::UnixStream::connect(fixture.socket()).await?;

    const CLAIMED: usize = 60000;
    let mut cut = encode_frame(FrameKind::Data, 7, &[b'x'; CLAIMED]);
    // The 13-byte header and the first 100 bytes of the payload.
    cut.truncate(13 + 100);
    let ping = encode_ctrl(&HostMsg::Ping)?;
    let mut next = hello("after-the-cut")?;
    next.extend_from_slice(&ping);
    let filler = vec![0u8; CLAIMED - 100 - next.len()];

    stream.write_all(&cut).await?;
    stream.write_all(&next).await?;
    stream.write_all(&filler).await?;
    stream.write_all(&ping).await?;

    match first_hello_or_pong(&mut stream).await? {
        AgentMsg::Hello { token, .. } => assert_eq!(token, "after-the-cut"),
        other => panic!("the cut frame swallowed the hello; the agent answered {other:?} first"),
    }
    Ok(())
}

/// F6, the short case: the cut frame lacks fewer bytes than a hello has, so
/// the hello's first bytes complete it and the hello itself straddles its
/// end. The agent used to take the completed frame, report it unparseable,
/// and skip the rest of the hello as garbage.
#[tokio::test]
async fn legacy_hello_that_straddles_the_end_of_a_truncated_frame_is_answered() -> Result<()> {
    use tokio::io::AsyncWriteExt;
    let dir = tempfile::tempdir()?;
    let bin = build(dir.path())?;
    let fixture = Fixture::process(&bin, "listen", vec![]).await?;
    let mut stream = tokio::net::UnixStream::connect(fixture.socket()).await?;

    let ping = encode_ctrl(&HostMsg::Ping)?;
    let cut = &ping[..ping.len() - 5];
    // Two writes: the agent may see the completed frame before the hello is
    // whole, or both at once. Either way the hello is answered.
    stream.write_all(cut).await?;
    stream.write_all(&hello("across-the-end")?).await?;
    stream.write_all(&ping).await?;

    match first_hello_or_pong(&mut stream).await? {
        AgentMsg::Hello { token, .. } => assert_eq!(token, "across-the-end"),
        other => panic!("the cut frame swallowed the hello; the agent answered {other:?} first"),
    }
    Ok(())
}

/// Review `legacy-agents.md` F9. The agent used to end its loop as soon as
/// the platform said a shutdown was initiated. Where the guest then stays up
/// (here: no capabilities and no init to ask, so `/sbin/shutdown` cannot
/// act) the machine ran on with no agent. The agent now serves until the
/// guest takes it down.
///
/// No time limit decides this. An agent that exits closes the connection,
/// which ends the read. One that stays answers the ping.
#[tokio::test]
async fn legacy_agent_survives_a_shutdown_that_did_not_happen() -> Result<()> {
    use tokio::io::AsyncWriteExt;
    use vmlab_agent_proto::ShutdownMode;

    let dir = tempfile::tempdir()?;
    let bin = build(dir.path())?;
    let fixture = Fixture::process(&bin, "listen", vec![]).await?;
    let mut stream = tokio::net::UnixStream::connect(fixture.socket()).await?;

    stream
        .write_all(&encode_ctrl(&HostMsg::Shutdown {
            mode: ShutdownMode::Reboot,
        })?)
        .await?;
    stream.write_all(&encode_ctrl(&HostMsg::Ping)?).await?;

    match first_hello_or_pong(&mut stream).await? {
        AgentMsg::Pong { .. } => Ok(()),
        other => panic!("expected a pong after the shutdown request, got {other:?}"),
    }
}

/// Review `legacy-agents.md` F11. `\u0000` decodes to a NUL byte, and every
/// string the agent hands a platform is NUL-terminated: the argument
/// `one\0two` ran as `one`, and the env key `A\0B` with any value became
/// `A=B`. Each is refused now, and so is a NUL in an env value or the cwd.
#[tokio::test]
async fn legacy_exec_refuses_a_nul_in_argv_and_env() -> Result<()> {
    use serde_json::json;

    let dir = tempfile::tempdir()?;
    let bin = build(dir.path())?;
    let fixture = Fixture::process(&bin, "listen", vec![]).await?;
    let mut stream = tokio::net::UnixStream::connect(fixture.socket()).await?;
    for request in [
        json!({"cmd": "open_exec", "id": 1, "argv": ["echo", "one\u{0}two"]}),
        json!({"cmd": "open_exec", "id": 2, "argv": ["true"], "env": [["A\u{0}B", "value"]]}),
        json!({"cmd": "open_exec", "id": 3, "argv": ["true"], "env": [["A", "v\u{0}w"]]}),
        json!({"cmd": "open_exec", "id": 4, "argv": ["true"], "cwd": "/\u{0}tmp"}),
    ] {
        let reply = open_reply(&mut stream, request.clone()).await?;
        assert_eq!(reply["event"], "error", "request {request}: {reply}");
        assert_eq!(reply["id"], request["id"], "{reply}");
        let message = reply["msg"].as_str().unwrap_or_default();
        assert!(message.contains("NUL"), "request {request}: {reply}");
    }
    Ok(())
}

fn sh(script: &str) -> Vec<String> {
    vec!["sh".into(), "-c".into(), script.into()]
}

/// The NT build under Wine, on a COM1 that is a pty: the one way this host
/// can run `plat_win32.c`. `None` when the host has no mingw or no Wine.
struct WineAgent {
    dir: tempfile::TempDir,
    socket: PathBuf,
    child: Option<std::process::Child>,
}

/// Not a limit a step must meet: the client API wants a budget, and a first
/// Wine start builds a whole prefix. It only ends a run that hangs.
const WINE_HANG_GUARD: Duration = Duration::from_secs(1800);

fn found(tool: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(tool).is_file()))
}

impl WineAgent {
    fn wine(&self, program: &str) -> Command {
        let mut command = Command::new(program);
        command
            .env("WINEPREFIX", self.dir.path().join("prefix"))
            .env("WINEDEBUG", "-all")
            .env("WINEDLLOVERRIDES", "mscoree=;mshtml=;winemenubuilder.exe=")
            // The C locale gives the guest the Western code page (1252).
            .env("LC_ALL", "C")
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .stdin(std::process::Stdio::null());
        command
    }

    fn start() -> Result<Option<Self>> {
        const CC: &str = "i686-w64-mingw32-gcc";
        if !found(CC) || !found("wine") || !found("wineserver") {
            eprintln!("skipped: the Win32 legacy agent needs {CC}, wine and wineserver");
            return Ok(None);
        }
        let dir = tempfile::tempdir()?;
        let src = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("guest/agent-legacy/src");
        let exe = dir.path().join("agent.exe");
        let status = Command::new(CC)
            .args(["-std=c99", "-Wall", "-Wextra", "-Werror"])
            .args(["-Wno-cast-function-type", "-Os", "-static"])
            .arg("-DAGENT_VERSION=\"agent-legacy=test\"")
            .arg("-o")
            .arg(&exe)
            .args(
                ["json.c", "wire.c", "agent.c", "plat_win32.c"]
                    .iter()
                    .map(|f| src.join(f)),
            )
            .args(["-ladvapi32", "-luser32"])
            .status()?;
        ensure!(status.success(), "the Win32 legacy agent did not compile");

        // COM1 is a pty. The slave stays open here so the master never
        // reports a hang-up between two opens on the Wine side.
        let master =
            rustix::pty::openpt(rustix::pty::OpenptFlags::RDWR | rustix::pty::OpenptFlags::NOCTTY)?;
        rustix::pty::grantpt(&master)?;
        rustix::pty::unlockpt(&master)?;
        let pts = rustix::pty::ptsname(&master, Vec::new())?;
        let pts = pts.to_str()?.to_string();
        let slave = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&pts)?;
        let mut term = rustix::termios::tcgetattr(&slave)?;
        term.make_raw();
        rustix::termios::tcsetattr(&slave, rustix::termios::OptionalActions::Now, &term)?;

        let socket = dir.path().join("agent.sock");
        let listener = std::os::unix::net::UnixListener::bind(&socket)?;
        let master = std::fs::File::from(master);
        std::thread::spawn(move || {
            let _slave = slave;
            let Ok((stream, _)) = listener.accept() else {
                return;
            };
            let (Ok(mut to_guest), Ok(mut from_host)) = (master.try_clone(), stream.try_clone())
            else {
                return;
            };
            std::thread::spawn(move || std::io::copy(&mut from_host, &mut to_guest));
            let (mut from_guest, mut to_host) = (master, stream);
            let _ = std::io::copy(&mut from_guest, &mut to_host);
        });

        let mut agent = Self {
            dir,
            socket,
            child: None,
        };
        // Wine reads its port map when the prefix starts, so the prefix is
        // made, told, and let stop before the agent starts it again.
        let status = agent
            .wine("wine")
            .args(["reg", "add", r"HKLM\Software\Wine\Ports", "/v", "COM1"])
            .args(["/t", "REG_SZ", "/d", &pts, "/f"])
            .stdout(std::process::Stdio::null())
            .status()?;
        ensure!(status.success(), "wine reg add failed: {status}");
        ensure!(agent.wine("wineserver").arg("-w").status()?.success());
        let child = agent
            .wine("wine")
            .arg(&exe)
            .args(["--console", "--port", "COM1"])
            .stdout(std::process::Stdio::null())
            .spawn()?;
        agent.child = Some(child);
        Ok(Some(agent))
    }

    /// A host path as the guest names it: Wine's `Z:` is the host's `/`.
    fn guest_path(path: &Path) -> String {
        format!("Z:{}", path.to_str().unwrap().replace('/', "\\"))
    }
}

impl Drop for WineAgent {
    fn drop(&mut self) {
        if let Some(child) = &mut self.child {
            let _ = child.kill();
            let _ = child.wait();
        }
        // Everything else the prefix started (services, the server itself).
        let _ = self.wine("wineserver").arg("-k").status();
        let _ = self.wine("wineserver").arg("-w").status();
    }
}

#[tokio::test]
async fn legacy_win32_replies_keep_large_channel_ids() -> Result<()> {
    use serde_json::json;
    use tokio::io::AsyncReadExt;

    let Some(agent) = WineAgent::start()? else {
        return Ok(());
    };
    let mut stream = tokio::net::UnixStream::connect(&agent.socket).await?;
    // Opening COM1 purges its buffers. Wait for the agent's idle byte before
    // sending requests so the purge cannot discard them.
    assert_eq!(stream.read_u8().await?, 0);
    // serde_json only emits valid UTF-8. Send overlong NULs as raw bytes.
    for nul in [&b"\xc0\x80"[..], b"\xe0\x80\x80", b"\xf0\x80\x80\x80"] {
        let mut payload = br#"{"cmd":"open_exec","id":1,"argv":["cmd","/c","exit"#.to_vec();
        payload.extend_from_slice(nul);
        payload.extend_from_slice(br#"suffix"]}"#);
        let reply = raw_reply(&mut stream, &payload).await?;
        assert_eq!(reply["event"], "error", "{reply}");
        assert!(reply["msg"].as_str().unwrap().contains("not valid UTF-8"));
    }
    let reply = open_reply(
        &mut stream,
        json!({"cmd": "open_exec", "id": u32::MAX, "argv": []}),
    )
    .await?;
    assert_eq!(reply["event"], "error", "{reply}");
    assert_eq!(reply["id"], u32::MAX, "{reply}");

    let id = 3_000_000_000u32;
    let reply = open_reply(
        &mut stream,
        json!({"cmd": "open_exec", "id": id, "argv": ["cmd", "/c", "exit"]}),
    )
    .await?;
    assert_eq!(reply, json!({"event": "opened", "id": id}));
    Ok(())
}

/// Review `legacy-agents.md` F1. A character the guest's code page lacks
/// used to reach the command as `?`, which `del` reads as a wildcard: the
/// two-character name the host sent deleted another two-character file.
/// The exec is refused instead, by naming what did not convert, for an
/// argument, an environment entry and the `cwd` alike.
#[tokio::test]
async fn legacy_win32_exec_refuses_text_outside_the_code_page() -> Result<()> {
    let Some(agent) = WineAgent::start()? else {
        return Ok(());
    };
    let handle = AgentHandle::connect_serial(
        &agent.socket,
        WINE_HANG_GUARD,
        super::vm_agent::Greeting::GuestFirst { fallback: false },
    )
    .await?;
    let exec = |argv: &[&str], env: &[(&str, &str)], cwd: Option<&str>| {
        let argv = argv.iter().map(|a| a.to_string()).collect();
        let env = env
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        let handle = handle.clone();
        let cwd = cwd.map(str::to_string);
        async move {
            handle
                .exec(argv, env, cwd, None, WINE_HANG_GUARD, None)
                .await
        }
    };
    let refused = |what: &str, result: Result<super::vm_agent::ExecOutput>, wants: &[&str]| {
        let text = match result {
            Ok(out) => format!("it ran and exited {}", out.exit_code),
            Err(e) => format!("{e:#}"),
        };
        ensure!(
            wants.iter().all(|want| text.contains(want)),
            "{what}: expected a refusal with {wants:?}, got: {text}"
        );
        Ok(())
    };

    let victims = agent.dir.path().join("t");
    std::fs::create_dir(&victims)?;
    let victim = victims.join("ab.txt");
    std::fs::write(&victim, "kept")?;
    let dir = WineAgent::guest_path(&victims);

    // The control: the guest runs commands, and text the code page holds
    // passes (U+00E9 is in 1252).
    let out = exec(&["cmd", "/c", "echo", "caf\u{e9}"], &[], Some(&dir)).await?;
    ensure!(
        out.exit_code == 0 && out.stdout.starts_with(b"caf"),
        "control: exit {} stdout {:?}",
        out.exit_code,
        String::from_utf8_lossy(&out.stdout)
    );

    let name = format!("{dir}\\\u{65e5}\u{672c}.txt");
    let result = exec(&["cmd", "/c", "del", &name], &[], None).await;
    ensure!(
        victim.exists(),
        "`del` of a name outside the code page deleted {}",
        victim.display()
    );
    refused("argument", result, &["argument 3", "U+65E5", "code page"])?;

    // A best-fit look-alike is as wrong as `?`: a full-width quote must not
    // arrive as the ASCII one.
    let result = exec(&["cmd", "/c", "echo", "\u{ff02}"], &[], None).await;
    refused("best fit", result, &["argument 3", "U+FF02"])?;

    let result = exec(
        &["cmd", "/c", "echo"],
        &[("A", "plain"), ("B", "\u{65e5}")],
        None,
    )
    .await;
    refused("env", result, &["env entry 1", "U+65E5"])?;

    let missing = format!("{dir}\\\u{672c}");
    let result = exec(&["cmd", "/c", "echo"], &[], Some(&missing)).await;
    refused("cwd", result, &["cwd", "U+672C"])?;
    Ok(())
}
