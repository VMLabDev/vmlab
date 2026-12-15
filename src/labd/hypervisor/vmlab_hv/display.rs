//! The **frames** and **input** capabilities of a vmlab-hv VM (ADR-0020;
//! PRD §22, phase 2b), over its native frame protocol rather than the
//! control socket: vmlab-hv serves `display.sock` beside the control socket,
//! and `vnc.sock` with it for human viewers (`vmlab console`, `gui = true`).
//!
//! Its handshake advertises the two as `display` and `input`; the wire
//! client is [`crate::hvdisplay`].

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result};
use vmlab_hv_display::Message;

use super::super::{Frames, Input};
use crate::hvdisplay::{InputConn, button_bit};

/// The native frame socket vmlab-hv binds beside `control`.
pub(crate) fn native_sock(control: &Path) -> PathBuf {
    control.with_file_name("display.sock")
}

/// The RFB socket vmlab-hv binds beside `control` — the `vnc.sock` every
/// VNC consumer already looks for.
pub(crate) fn rfb_sock(control: &Path) -> PathBuf {
    control.with_file_name("vnc.sock")
}

/// How long a scripted key is held: QMP `send-key`'s default, so a guest
/// reads a chord the way it does under QEMU.
const KEY_HOLD: Duration = Duration::from_millis(100);

/// One machine's display socket, as the two capabilities.
#[derive(Clone)]
pub(crate) struct HvDisplay {
    path: PathBuf,
    input: Arc<Mutex<InputConn>>,
}

impl HvDisplay {
    pub(crate) fn new(path: PathBuf) -> Self {
        Self {
            input: Arc::new(Mutex::new(InputConn::new(path.clone()))),
            path,
        }
    }

    /// Send on the blocking pool, in order: the connection is shared and
    /// one sender at a time holds it.
    async fn send(
        &self,
        write: impl FnOnce(&mut InputConn) -> Result<()> + Send + 'static,
    ) -> Result<()> {
        let input = self.input.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = input.lock().unwrap_or_else(|p| p.into_inner());
            write(&mut conn)
        })
        .await
        .context("vmlab-hv input task")?
    }
}

#[async_trait::async_trait]
impl Frames for HvDisplay {
    /// The frame written as PNG, which the display's loader reads by its
    /// bytes whatever the file is called.
    async fn screendump(&self, to: &Path) -> Result<()> {
        let image = crate::hvdisplay::capture(&self.path).await?;
        crate::vision::save_png(&image, to)
    }
}

#[async_trait::async_trait]
impl Input for HvDisplay {
    async fn send_keys(&self, keys: &[&str]) -> Result<()> {
        let key = |qcode: &&str, down| Message::Key {
            qcode: qcode.to_string(),
            down,
        };
        let press: Vec<_> = keys.iter().map(|k| key(k, true)).collect();
        let release: Vec<_> = keys.iter().rev().map(|k| key(k, false)).collect();
        // Dropping the caller detaches the task, so key-up still runs.
        let display = self.clone();
        tokio::spawn(async move {
            display.send(move |input| input.send(&press)).await?;
            tokio::time::sleep(KEY_HOLD).await;
            display.send(move |input| input.send(&release)).await
        })
        .await
        .context("vmlab-hv chord task")?
    }

    async fn pointer_to(&self, x: u32, y: u32, width: u32, height: u32) -> Result<()> {
        self.send(move |input| {
            input.send(&[Message::PointerAbs {
                x,
                y,
                width,
                height,
            }])
        })
        .await
    }

    async fn button(&self, button: &str, down: bool) -> Result<()> {
        let bit = button_bit(button)?;
        self.send(move |input| input.button(bit, down)).await
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixListener;

    use super::*;

    /// Review F11 (docs/reviews/display-2.md): scripted input waits for the
    /// Hello of its connection under the machine's input lock. A hypervisor
    /// that takes the connection and never answers must cost one call, not
    /// the lock: the call gives up, and the next one can take the mutex. No
    /// clock is asserted on: without the handshake's deadline the first
    /// call does not end.
    #[tokio::test]
    async fn input_to_a_silent_hypervisor_gives_the_lock_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("display.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let (heard, hello) = std::sync::mpsc::channel();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let Message::Hello { .. } = vmlab_hv_display::receive(&stream).unwrap().message else {
                panic!("the client opens with a Hello");
            };
            heard.send(()).unwrap();
            // Nothing is answered; this ends when the client closes.
            while vmlab_hv_display::receive(&stream).is_ok() {}
        });
        let display = HvDisplay {
            input: Arc::new(Mutex::new(InputConn::with_patience(
                path.clone(),
                Duration::from_millis(50),
            ))),
            path,
        };
        let refused = display.pointer_to(1, 2, 4, 4).await;
        assert!(refused.is_err(), "a silent hypervisor took the input");
        hello.recv().expect("the server read the Hello");
        assert!(
            display.input.try_lock().is_ok(),
            "the call that gave up still holds the input lock"
        );
        server.join().unwrap();
    }
}
