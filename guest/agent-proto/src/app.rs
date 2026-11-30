//! The `app` vocabulary (PRD §20): the records that ride an
//! [`OpenApp`](crate::HostMsg::OpenApp) **data** channel.
//!
//! A shared app puts one guest program's windows on the host desktop. The
//! window protocol is the guest family's own — waypipe or X11 for a Linux
//! guest, RDP RemoteApp for a Windows one — and the agent only carries its
//! bytes. Each transport connection the protocol makes is its own channel,
//! opened by the host with [`OpenAppConn`](crate::HostMsg::OpenAppConn), so
//! every connection has its own credit window and a stalled one cannot hold
//! up the rest.
//!
//! Waypipe and X11 clients connect *out* of the guest, and ADR-0013 gives the
//! guest no channel open. So the agent accepts the guest-side connection,
//! parks it, and tells the host with a [`Pending`](AppRecord::Pending) record
//! on the already-open app channel; the host answers with an `OpenAppConn`,
//! which adopts the oldest parked connection. RDP runs the other way: the
//! host-side client dials, and each `OpenAppConn` makes the agent dial the
//! guest's own RDP listener on loopback.
//!
//! The records are length-prefixed inside the app channel's byte stream, the
//! same framing as [`crate::watch`]:
//!
//! ```text
//! len u32 LE | JSON (len bytes)
//! ```

use serde::{Deserialize, Serialize};

/// Largest single record either side accepts. App records are small; this is
/// a decoder-buffer bound, and anything larger is a desynced stream.
pub const MAX_RECORD: usize = 1024 * 1024;

/// How long the agent keeps an accepted guest-side connection parked waiting
/// for the host's [`OpenAppConn`](crate::HostMsg::OpenAppConn) before it
/// closes it.
pub const PENDING_GRACE_SECS: u64 = 30;

/// The guest TCP port an RDP app session's connections are dialled to, on
/// the guest's loopback interface.
pub const RDP_PORT: u16 = 3389;

/// Which window protocol an app session carries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum AppMode {
    /// Linux guest. The agent listens on a private unix socket and runs
    /// `waypipe --socket <it> server -- <argv>`; every connection waypipe
    /// makes to that socket becomes a [`AppRecord::Pending`].
    Waypipe,
    /// Linux guest. The agent listens as a fresh X display, writes an
    /// Xauthority file holding `cookie` (32 lowercase hex digits, an
    /// `MIT-MAGIC-COOKIE-1`) and runs `argv` with `DISPLAY` and `XAUTHORITY`
    /// pointing at them. The host minted the cookie and checks it on every
    /// connection before substituting its own display's real one.
    X11 { cookie: String },
    /// Windows guest. The agent makes sure the guest can serve a RemoteApp
    /// session (an edition with an RDP host, Remote Desktop enabled,
    /// unlisted programs allowed, the account able to log on remotely), then
    /// answers every [`OpenAppConn`](crate::HostMsg::OpenAppConn) by dialling
    /// `127.0.0.1:`[`RDP_PORT`]. It starts no process: the RDP client names
    /// the program.
    Rdp,
    /// Windows guest on vmlab-hv with the window device (apps console B1).
    /// The agent starts `argv` in the console session with the token of the
    /// user logged on there, inside a job, and its capture helper copies each
    /// top-level window of the job into a slot of the window device. Pixels
    /// never cross this channel (D8): it carries the window records of B3 and
    /// B4 one way and the requests of B5 the other. No transport connection
    /// exists, so [`OpenAppConn`](crate::HostMsg::OpenAppConn) is refused.
    Console,
}

/// One record on an app channel. Each variant travels in one direction only.
///
/// The agent writes `Ready`, `Pending`, `Log` and negotiated `Diagnostic`
/// records, and in [`AppMode::Console`] the `window_*` records and
/// `focused`, `drop_folder` and `dropped`. The host writes `focus`, `raise`,
/// `close`, `resize` and `drop`, in
/// [`AppMode::Console`] only. `Exited` and `Failed` are
/// written by the lab daemon on its relay to the CLI, translating the
/// control-channel [`AgentMsg::Exited`](crate::AgentMsg::Exited) and
/// [`AgentMsg::Error`](crate::AgentMsg::Error) the CLI never sees; an agent
/// never sends them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "record", rename_all = "snake_case")]
pub enum AppRecord {
    /// **agent→host**, once: the session is set up and, for waypipe and X11,
    /// the program has been started; for RDP, the guest's RDP listener
    /// accepts connections, so the host starts its RDP client on this record.
    /// `display` is the X display name the program was given (`":12"`),
    /// absent for the other modes.
    Ready {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        display: Option<String>,
    },
    /// **agent→host**: a guest-side connection was accepted and is parked
    /// until the host opens an [`OpenAppConn`](crate::HostMsg::OpenAppConn)
    /// for it. One record per connection. Never sent in [`AppMode::Rdp`].
    Pending,
    /// **agent→host**: a line the program wrote to stdout or stderr, lossily
    /// decoded, without its trailing newline. Includes waypipe's stderr
    /// unless `open_app.split_logs` was negotiated.
    Log { text: String },
    /// **agent→host**: waypipe's own stderr, separate from program output.
    /// Only sent after a host opts in with `open_app.split_logs`.
    Diagnostic { text: String },
    /// **daemon→CLI**: the program exited with `code`; the session is over.
    Exited { code: i32 },
    /// **daemon→CLI**: the session failed and is over.
    Failed { msg: String },
    /// **agent→host**, console mode (B3): a top-level window of the
    /// session's job got slot `id` of the window device. `id` is the window
    /// id of the region, which the host subscribes to on the display socket
    /// (W2). `parent` is the window id of its owner window, if it has one,
    /// and for a popup (a menu, a drop-down list, a tooltip) the window it
    /// belongs to (P2). `x` and `y` are the position of the window's top
    /// left pixel on the guest desktop, which places a popup against its
    /// parent on the host. Absent from an older agent: 0, and no popup.
    WindowOpened {
        id: u64,
        pid: u32,
        title: String,
        width: u32,
        height: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent: Option<u64>,
        resizable: bool,
        #[serde(default)]
        popup: bool,
        #[serde(default)]
        x: i32,
        #[serde(default)]
        y: i32,
        /// The window's DPI (`GetDpiForWindow`), 96 at 100 %: the viewer
        /// sizes the host window by it (apps console AC10). Absent from an
        /// agent before AC10, which the viewer takes as 96.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dpi: Option<u32>,
    },
    /// **agent→host**, console mode (B3): what changed of window `id`. An
    /// absent field did not change. `suspended` is the slot flag of H6: the
    /// input desktop is not `Default` (lock screen, UAC, nobody logged on).
    WindowChanged {
        id: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        minimized: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        focused: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        suspended: Option<bool>,
        /// The new position on the guest desktop, as in `window_opened`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        x: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        y: Option<i32>,
        /// The window's DPI, when it moved to a monitor of another scale.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dpi: Option<u32>,
    },
    /// **agent→host**, console mode (B3): window `id` closed; its slot is
    /// free.
    WindowClosed { id: u64 },
    /// **agent→host**, console mode (B4): a window that got no slot (table
    /// full, heap full, larger than the maximum), or a session whose program
    /// showed no window in time.
    WindowRefused { reason: String },
    /// **agent→host**, console mode (B5): the answer to `focus` with the
    /// same `id` and `seq`; `ok` is whether the window has the foreground.
    Focused { id: u64, seq: u64, ok: bool },
    /// **host→agent**, console mode (B5, B6): give window `id` the
    /// foreground and answer with `focused` carrying `seq`.
    Focus { id: u64, seq: u64 },
    /// **host→agent**, console mode (B5): put window `id` on top without the
    /// focus.
    Raise { id: u64 },
    /// **host→agent**, console mode (B5): post `WM_CLOSE` to window `id`.
    Close { id: u64 },
    /// **host→agent**, console mode (B5, W9): the host window of `id` was
    /// resized to `width` x `height` pixels; size the guest window to match.
    /// The guest keeps its desktop and clamps the size to the work area of
    /// the window's monitor (U7), and the next frame carries the size it
    /// took. Only to an agent with
    /// [`APP_CONSOLE_RESIZE`](crate::features::APP_CONSOLE_RESIZE).
    Resize { id: u64, width: u32, height: u32 },
    /// **agent→host**, console mode (AC10, U9), once after `ready`: the
    /// guest folder that files dropped on this session's windows are copied
    /// into, an empty folder of the console user's that the agent made for
    /// the session and removes at its end if it is still empty.
    DropFolder { path: String },
    /// **host→agent**, console mode (AC10, U9): the host copied `paths`
    /// (guest paths inside the session's drop folder) into the guest; drop
    /// them on window `id` at pixel `x`, `y` of its surface, as a drag from
    /// the shell would, so that a program that takes drops through OLE and
    /// one that takes `WM_DROPFILES` both get them. Answered by `dropped`.
    Drop {
        id: u64,
        x: u32,
        y: u32,
        paths: Vec<String>,
    },
    /// **agent→host**, console mode (AC10): the answer to `drop`. `ok` is
    /// whether the window took the files; `detail` says the effect or why
    /// not.
    Dropped { id: u64, ok: bool, detail: String },
}

impl AppRecord {
    /// Whether the host writes this record (B5): the requests a console
    /// session's viewer sends. Every other record is the agent's or the lab
    /// daemon's, and a host record from the agent is a desynced stream.
    pub fn is_host_request(&self) -> bool {
        matches!(
            self,
            AppRecord::Focus { .. }
                | AppRecord::Raise { .. }
                | AppRecord::Close { .. }
                | AppRecord::Resize { .. }
                | AppRecord::Drop { .. }
        )
    }
}

/// Encode one record for an app channel's byte stream.
pub fn encode_record(record: &AppRecord) -> Vec<u8> {
    let json = serde_json::to_vec(record).expect("app record serializes");
    let mut out = Vec::with_capacity(4 + json.len());
    out.extend_from_slice(&(json.len() as u32).to_le_bytes());
    out.extend_from_slice(&json);
    out
}

/// Reassembles records from an app channel's byte stream: feed every byte
/// with [`push`](Self::push), then drain with
/// [`next_record`](Self::next_record) until it yields `None`.
#[derive(Debug, Default)]
pub struct RecordDecoder {
    buf: Vec<u8>,
}

impl RecordDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// The next complete record, or `None` while more bytes are needed. An
    /// error means the stream is unusable, and the caller fails the session.
    pub fn next_record(&mut self) -> Result<Option<AppRecord>, String> {
        if self.buf.len() < 4 {
            return Ok(None);
        }
        let len = u32::from_le_bytes(self.buf[..4].try_into().unwrap()) as usize;
        if len > MAX_RECORD {
            return Err(format!("app record of {len} bytes exceeds {MAX_RECORD}"));
        }
        if self.buf.len() < 4 + len {
            return Ok(None);
        }
        let record = serde_json::from_slice(&self.buf[4..4 + len])
            .map_err(|e| format!("undecodable app record: {e}"));
        self.buf.drain(..4 + len);
        Ok(Some(record?))
    }
}

/// Whether `cookie` is a well-formed [`AppMode::X11`] cookie: exactly 32
/// lowercase hex digits.
pub fn valid_cookie(cookie: &str) -> bool {
    cookie.len() == 32
        && cookie
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode_all(bytes: &[u8], chunk: usize) -> Vec<AppRecord> {
        let mut dec = RecordDecoder::new();
        let mut out = Vec::new();
        for part in bytes.chunks(chunk.max(1)) {
            dec.push(part);
            while let Some(r) = dec.next_record().unwrap() {
                out.push(r);
            }
        }
        out
    }

    /// Records survive being split across arbitrary frame boundaries.
    #[test]
    fn records_reassemble_across_any_chunking() {
        let records = vec![
            AppRecord::Ready {
                display: Some(":12".into()),
            },
            AppRecord::Pending,
            AppRecord::Log {
                text: "waypipe: hello".into(),
            },
            AppRecord::Diagnostic {
                text: "waypipe: warning".into(),
            },
            AppRecord::Exited { code: 3 },
            AppRecord::Failed { msg: "gone".into() },
            AppRecord::WindowOpened {
                id: 7,
                pid: 4242,
                title: "Notepad".into(),
                width: 640,
                height: 480,
                parent: None,
                resizable: true,
                popup: false,
                x: -8,
                y: 40,
                dpi: Some(144),
            },
            AppRecord::WindowChanged {
                id: 7,
                title: None,
                minimized: Some(false),
                focused: None,
                suspended: Some(true),
                x: Some(10),
                y: None,
                dpi: None,
            },
            AppRecord::WindowClosed { id: 7 },
            AppRecord::WindowRefused {
                reason: "the slot table is full".into(),
            },
            AppRecord::Focused {
                id: 7,
                seq: 2,
                ok: true,
            },
            AppRecord::Focus { id: 7, seq: 2 },
            AppRecord::Raise { id: 7 },
            AppRecord::Close { id: 7 },
            AppRecord::Resize {
                id: 7,
                width: 800,
                height: 600,
            },
            AppRecord::DropFolder {
                path: r"C:\Users\dev\Downloads\vmlab-drops\1-7".into(),
            },
            AppRecord::Drop {
                id: 7,
                x: 10,
                y: 20,
                paths: vec![r"C:\Users\dev\Downloads\vmlab-drops\1-7\a.txt".into()],
            },
            AppRecord::Dropped {
                id: 7,
                ok: true,
                detail: "copy".into(),
            },
        ];
        let bytes: Vec<u8> = records.iter().flat_map(encode_record).collect();
        for chunk in [1, 3, 7, 64, bytes.len()] {
            assert_eq!(decode_all(&bytes, chunk), records, "chunk {chunk}");
        }
    }

    /// The JSON spelling is part of the contract the agent and the CLI share.
    #[test]
    fn the_wire_spelling_is_stable() {
        assert_eq!(
            serde_json::to_string(&AppRecord::Pending).unwrap(),
            r#"{"record":"pending"}"#
        );
        assert_eq!(
            serde_json::to_string(&AppRecord::Ready { display: None }).unwrap(),
            r#"{"record":"ready"}"#
        );
        assert_eq!(
            serde_json::to_string(&AppMode::X11 {
                cookie: "00".repeat(16)
            })
            .unwrap(),
            format!(r#"{{"mode":"x11","cookie":"{}"}}"#, "00".repeat(16))
        );
        assert_eq!(
            serde_json::to_string(&AppMode::Rdp).unwrap(),
            r#"{"mode":"rdp"}"#
        );
        assert_eq!(
            serde_json::to_string(&AppMode::Console).unwrap(),
            r#"{"mode":"console"}"#
        );
    }

    /// The console records are spelled as the viewer reads and writes them
    /// (`hv/crates/vmlab-hv-viewer/src/app.rs`, B3 to B5).
    #[test]
    fn the_console_records_are_spelled_as_the_viewer_has_them() {
        let spelled = |r: &AppRecord| serde_json::to_string(r).unwrap();
        assert_eq!(
            spelled(&AppRecord::WindowOpened {
                id: 5,
                pid: 9,
                title: "Notepad".into(),
                width: 640,
                height: 480,
                parent: Some(4),
                resizable: true,
                popup: true,
                x: 100,
                y: -20,
                dpi: None,
            }),
            r#"{"record":"window_opened","id":5,"pid":9,"title":"Notepad","width":640,"height":480,"parent":4,"resizable":true,"popup":true,"x":100,"y":-20}"#
        );
        // From an agent before P2: no position, no popup.
        assert!(matches!(
            serde_json::from_str::<AppRecord>(
                r#"{"record":"window_opened","id":5,"pid":9,"title":"","width":1,"height":1,"resizable":false}"#
            )
            .unwrap(),
            AppRecord::WindowOpened {
                popup: false,
                x: 0,
                y: 0,
                ..
            }
        ));
        assert_eq!(
            spelled(&AppRecord::WindowChanged {
                id: 5,
                title: None,
                minimized: None,
                focused: Some(true),
                suspended: None,
                x: None,
                y: None,
                dpi: Some(120),
            }),
            r#"{"record":"window_changed","id":5,"focused":true,"dpi":120}"#
        );
        assert_eq!(
            spelled(&AppRecord::DropFolder {
                path: r"C:\d".into()
            }),
            r#"{"record":"drop_folder","path":"C:\\d"}"#
        );
        assert_eq!(
            spelled(&AppRecord::Dropped {
                id: 5,
                ok: false,
                detail: "none".into()
            }),
            r#"{"record":"dropped","id":5,"ok":false,"detail":"none"}"#
        );
        assert_eq!(
            spelled(&AppRecord::Focused {
                id: 5,
                seq: 3,
                ok: false
            }),
            r#"{"record":"focused","id":5,"seq":3,"ok":false}"#
        );
        // What the viewer sends.
        for (json, record) in [
            (
                r#"{"record":"focus","id":5,"seq":1}"#,
                AppRecord::Focus { id: 5, seq: 1 },
            ),
            (r#"{"record":"raise","id":5}"#, AppRecord::Raise { id: 5 }),
            (r#"{"record":"close","id":5}"#, AppRecord::Close { id: 5 }),
            (
                r#"{"record":"resize","id":5,"width":800,"height":600}"#,
                AppRecord::Resize {
                    id: 5,
                    width: 800,
                    height: 600,
                },
            ),
            (
                r#"{"record":"drop","id":5,"x":1,"y":2,"paths":["C:\\d\\a"]}"#,
                AppRecord::Drop {
                    id: 5,
                    x: 1,
                    y: 2,
                    paths: vec![r"C:\d\a".into()],
                },
            ),
        ] {
            assert_eq!(serde_json::from_str::<AppRecord>(json).unwrap(), record);
            assert!(record.is_host_request());
        }
        assert!(!AppRecord::WindowClosed { id: 5 }.is_host_request());
        assert!(!AppRecord::Ready { display: None }.is_host_request());
    }

    /// An oversized length prefix is a desynced stream, not a huge record.
    #[test]
    fn an_oversized_record_is_refused() {
        let mut dec = RecordDecoder::new();
        dec.push(&((MAX_RECORD as u32) + 1).to_le_bytes());
        assert!(dec.next_record().is_err());
    }

    #[test]
    fn cookies_are_32_lowercase_hex_digits() {
        assert!(valid_cookie(&"0123456789abcdef".repeat(2)));
        assert!(!valid_cookie(&"0123456789ABCDEF".repeat(2)));
        assert!(!valid_cookie("abc"));
        assert!(!valid_cookie(&"g".repeat(32)));
    }
}
