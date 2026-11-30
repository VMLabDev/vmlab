//! The host half of a file drop on an app window (apps console AC10, U9).
//! The core plans the drop ([`crate::app::AppCore::plan_drop`]); this copies
//! each file into the guest's drop folder through the lab daemon's
//! `machine.push_file`, which carries it over fileops, off the event loop.
//! The drop request goes to the agent only once every copy is in the guest.

use crate::app::DropPlan;
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::mpsc;

/// Longest reply line taken from the lab daemon.
const MAX_REPLY: u64 = 1024 * 1024;

/// Copies every file of `plan` into the guest. A copy takes as long as the
/// file needs, so no timeout: the daemon answers or its socket closes.
pub fn push(socket: &Path, machine: &str, plan: &DropPlan) -> Result<()> {
    for (id, (host, guest)) in plan.copies.iter().enumerate() {
        request(
            socket,
            id as u64 + 1,
            "machine.push_file",
            json!({"machine": machine, "from": host, "to": guest}),
        )
        .with_context(|| format!("copying {} into the guest", host.display()))?;
    }
    Ok(())
}

fn request(socket: &Path, id: u64, command: &str, args: Value) -> Result<Value> {
    let mut stream = UnixStream::connect(socket)
        .with_context(|| format!("connecting to {}", socket.display()))?;
    serde_json::to_writer(
        &mut stream,
        &json!({"type": "req", "id": id, "cmd": command, "args": args}),
    )?;
    stream.write_all(b"\n")?;
    let mut reader = BufReader::new(stream);
    loop {
        let mut line = String::new();
        let count = reader.by_ref().take(MAX_REPLY + 1).read_line(&mut line)?;
        if count == 0 {
            bail!("the lab daemon closed the connection");
        }
        if count as u64 > MAX_REPLY || !line.ends_with('\n') {
            bail!("the lab daemon's reply is too long");
        }
        let reply: Value = serde_json::from_str(&line)?;
        if reply["type"] != "resp" || reply["id"] != id {
            continue;
        }
        if let Some(error) = reply["err"].as_str() {
            bail!("{error}");
        }
        return Ok(reply["ok"].clone());
    }
}

/// One thread that copies the drops in order and reports each.
pub struct Pusher {
    plans: mpsc::Sender<DropPlan>,
}

impl Pusher {
    /// `done` gets each plan with the outcome of its copies.
    pub fn start(
        socket: PathBuf,
        machine: String,
        mut done: impl FnMut(DropPlan, Result<(), String>) + Send + 'static,
    ) -> std::io::Result<Self> {
        let (plans, rx) = mpsc::channel::<DropPlan>();
        std::thread::Builder::new()
            .name("viewer-drop".into())
            .spawn(move || {
                for plan in rx {
                    let outcome = push(&socket, &machine, &plan).map_err(|e| format!("{e:#}"));
                    done(plan, outcome);
                }
            })?;
        Ok(Self { plans })
    }

    pub fn send(&self, plan: DropPlan) -> Result<()> {
        self.plans
            .send(plan)
            .map_err(|_| anyhow::anyhow!("the drop thread ended"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    /// The copies reach the lab daemon as `machine.push_file` requests in
    /// order, and a refusal of the daemon fails the drop with its words.
    #[test]
    fn each_copy_is_a_push_file_request_and_a_refusal_fails_the_drop() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("lab.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let daemon = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for (n, stream) in listener.incoming().take(3).enumerate() {
                let stream = stream.unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let request: Value = serde_json::from_str(&line).unwrap();
                let id = request["id"].clone();
                let mut out = stream;
                // Another reply first, which the client skips.
                writeln!(out, "{}", json!({"type": "event", "id": 0})).unwrap();
                let reply = if n < 2 {
                    json!({"type": "resp", "id": id, "ok": {"len": 1}})
                } else {
                    json!({"type": "resp", "id": id, "err": "access denied"})
                };
                writeln!(out, "{reply}").unwrap();
                seen.push(request);
            }
            seen
        });
        let plan = DropPlan {
            window: 7,
            x: 1,
            y: 2,
            copies: vec![
                ("/h/a.txt".into(), r"C:\d\a.txt".into()),
                ("/h/b.txt".into(), r"C:\d\b.txt".into()),
            ],
        };
        push(&socket, "win", &plan).unwrap();
        let refused = push(
            &socket,
            "win",
            &DropPlan {
                copies: vec![("/h/c.txt".into(), r"C:\d\c.txt".into())],
                ..plan
            },
        )
        .unwrap_err();
        assert!(
            format!("{refused:#}").contains("access denied"),
            "{refused:#}"
        );
        let seen = daemon.join().unwrap();
        assert_eq!(seen[0]["cmd"], "machine.push_file");
        assert_eq!(
            seen[0]["args"],
            json!({"machine": "win", "from": "/h/a.txt", "to": r"C:\d\a.txt"})
        );
        assert_eq!(seen[1]["args"]["to"], r"C:\d\b.txt");
        assert_eq!(seen[2]["args"]["from"], "/h/c.txt");
    }
}
