//! The capture spike of the apps-console design (AC2, P0 proof 3).
//!
//! `capture mover [--pattern full|box] [--width W --height H] [--seconds S]`
//! opens a borderless window at the top left of the desktop and redraws it at
//! 60 Hz. Each frame carries the mover's QPC in a stamp (layout.rs), so the
//! latency from the app's own draw can be measured.
//!
//! `capture capture [--class NAME | --hwnd HEX] [--seconds S] [--buffers 2|3]
//! [--standalone] [--adapter hardware|warp] [--no-compare] [--pipeline]
//! [--from-shadow] [--out FILE]`
//! captures that window with Windows.Graphics.Capture into slot 0 of the
//! version-2 window region and prints a JSON summary of what it measured.
//!
//! Without `--standalone` it takes the IVSHMEM device whose header has
//! version 2 and the windows feature (H4). With `--standalone` it takes the
//! first device whose header has version 1 and writes the version-2 header
//! itself, because the host has no version-2 device before AC1.

#[cfg(windows)]
#[path = "../../layout.rs"]
mod layout;
#[cfg(windows)]
mod stats;
#[cfg(windows)]
mod win;

#[cfg(windows)]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match win::run(&args) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("capture: {error}");
            1
        }
    };
    std::process::exit(code);
}

#[cfg(not(windows))]
fn main() {
    eprintln!("capture: this program runs on Windows only");
    std::process::exit(2);
}
