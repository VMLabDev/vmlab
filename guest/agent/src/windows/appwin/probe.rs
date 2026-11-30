//! `vmlab-agent --app-console-probe [--seconds N] [--close] -- PROGRAM ARGS...`:
//! the live check of the capture helper on a Windows guest (AC5), without the
//! app channel. The mode `console` (`console.rs`) is the path `vmlab app run`
//! takes; the probe stays for measuring the helper alone. Run as SYSTEM (`vmlab exec`
//! runs as the agent), it makes a job, starts the program in the console
//! session inside it, watches the job through the helper, and prints every
//! line of the helper as JSON with the milliseconds since the start. For the
//! first window it sends `raise`, then `focus` three times, and prints the
//! round trip of each. With `--focus-cycle N` it then asks for the focus of
//! each open window in turn, N times, one every 1.5 s (the run moves the
//! host's pointer and clicks the guest desktop meanwhile, so the guest has
//! had recent real input). With `--close` it closes every window at the end
//! and waits for the closes.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use crate::appwin::lines::FromHelper;

use super::manager;

pub fn main(args: &[String]) -> ! {
    match run(args) {
        Ok(()) => std::process::exit(0),
        Err(e) => {
            eprintln!("vmlab-agent --app-console-probe: {e}");
            std::process::exit(1);
        }
    }
}

fn run(args: &[String]) -> Result<(), String> {
    let split = args
        .iter()
        .position(|a| a == "--")
        .ok_or("usage: --app-console-probe [--seconds N] [--close] -- PROGRAM ARGS...")?;
    let (options, argv) = (&args[..split], &args[split + 1..]);
    if argv.is_empty() {
        return Err("no program after --".into());
    }
    let mut seconds = 20u64;
    let mut close = false;
    let mut cycle = 0u64;
    let mut it = options.iter();
    while let Some(option) = it.next() {
        match option.as_str() {
            "--seconds" => {
                seconds = it
                    .next()
                    .and_then(|v| v.parse().ok())
                    .ok_or("--seconds needs a number")?
            }
            "--close" => close = true,
            "--focus-cycle" => {
                cycle = it
                    .next()
                    .and_then(|v| v.parse().ok())
                    .ok_or("--focus-cycle needs a number")?
            }
            other => return Err(format!("unknown option {other}")),
        }
    }
    let start = Instant::now();
    let print = |what: &str| println!("{{\"ms\":{},{what}}}", start.elapsed().as_millis());
    let job = manager::new_job()?;
    let (tx, rx) = mpsc::channel();
    let watch = manager::watch(&job, tx)?;
    print(&format!("\"watching\":{}", watch.session()));
    let (_process, pid) = manager::launch_in_console(argv, None, &job)?;
    print(&format!("\"started\":{{\"pid\":{pid}}}"));
    let end = start + Duration::from_secs(seconds);
    let mut first = None;
    let mut open = Vec::new();
    let mut focus_sent: Vec<Instant> = Vec::new();
    let mut closing = false;
    let mut cycled = 0u64;
    let mut next_cycle: Option<Instant> = None;
    loop {
        let now = Instant::now();
        if cycled < cycle
            && !closing
            && let Some(at) = next_cycle
            && now >= at
            && !open.is_empty()
        {
            let id = open[cycled as usize % open.len()];
            let seq = focus_sent.len() as u64 + 1;
            focus_sent.push(Instant::now());
            watch.focus(id, seq)?;
            cycled += 1;
            next_cycle = Some(now + Duration::from_millis(1500));
        }
        if now >= end && !closing {
            if !close || open.is_empty() {
                break;
            }
            closing = true;
            for &id in &open {
                watch.close(id)?;
            }
        }
        if closing && open.is_empty() {
            break;
        }
        if closing && now >= end + Duration::from_secs(10) {
            return Err(format!("windows still open 10 s after close: {open:?}"));
        }
        let line = match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(line) => line,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err("the helper went away".into()),
        };
        let text = line.line();
        print(&text[1..text.len() - 1]);
        match line {
            FromHelper::Opened(o) => {
                open.push(o.id);
                if first.is_none() {
                    first = Some(o.id);
                    watch.raise(o.id)?;
                    focus_sent.push(Instant::now());
                    watch.focus(o.id, 1)?;
                }
            }
            FromHelper::Closed { id, .. } => open.retain(|&o| o != id),
            FromHelper::Focused { id, seq, .. } => {
                let sent = focus_sent[(seq - 1) as usize];
                print(&format!(
                    "\"focus_round_trip_us\":{{\"seq\":{seq},\"us\":{}}}",
                    sent.elapsed().as_micros()
                ));
                if seq < 3 {
                    focus_sent.push(Instant::now());
                    watch.focus(id, seq + 1)?;
                } else if seq == 3 {
                    next_cycle = Some(Instant::now() + Duration::from_secs(3));
                }
            }
            FromHelper::Failed(why) => return Err(why),
            _ => {}
        }
    }
    print("\"done\":true");
    drop(watch);
    Ok(())
}
