//! The JSON lines that the agent service and its console-session capture
//! helper trade over their two one-way named pipes, one object per line
//! (DESIGN.md H1, B3 to B6). The agent turns the helper's lines into the
//! records of the app channel (AC7); the helper turns the agent's into calls.
//!
//! - agent → helper: `{"watch":{"session":S,"job":H}}` (serve the windows of
//!   the processes in the job whose handle `H` the agent duplicated into the
//!   helper), `{"unwatch":S}`, `{"raise":ID}`, `{"focus":{"id":ID,"seq":N}}`,
//!   `{"close":ID}`, `{"resize":{"id":ID,"width":W,"height":H}}`,
//!   `{"drop":{"id":ID,"x":X,"y":Y,"paths":[...]}}` (AC10).
//! - helper → agent: `{"ready":{...}}` once the region is mapped,
//!   `{"opened":{...}}`, `{"changed":{...}}`, `{"closed":{...}}`,
//!   `{"refused":{...}}`, `{"focused":{...}}`, `{"drops":{...}}` (the
//!   session's drop folder, after `watch`), `{"dropped":{...}}`,
//!   `{"log":"..."}`, and
//!   `{"failed":"..."}` when the helper cannot serve at all and exits.

use serde_json::{Value, json};
use vmlab_agent_proto::app::AppRecord;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToHelper {
    Watch {
        session: u32,
        job: u64,
    },
    Unwatch {
        session: u32,
    },
    Raise {
        id: u64,
    },
    Focus {
        id: u64,
        seq: u64,
    },
    Close {
        id: u64,
    },
    /// Drop files of the session's drop folder on a window, at a pixel of
    /// its frame (AC10, U9).
    Drop {
        id: u64,
        x: u32,
        y: u32,
        paths: Vec<String>,
    },
    Resize {
        id: u64,
        width: u32,
        height: u32,
    },
}

/// A window as the app channel first names it (B3).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Opened {
    pub session: u32,
    pub id: u64,
    pub pid: u32,
    pub title: String,
    pub width: u32,
    pub height: u32,
    /// The window id of its owner window, or of the window a popup
    /// belongs to, 0 for none.
    pub parent: u64,
    pub resizable: bool,
    /// A menu, a drop-down list or a tooltip, shown against its parent (P2).
    pub popup: bool,
    /// The top left pixel on the guest desktop.
    pub x: i32,
    pub y: i32,
    pub dpi: u32,
}

/// What changed of a window that the app channel reports (B3, W11).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Changed {
    pub session: u32,
    pub id: u64,
    pub title: String,
    pub minimized: bool,
    pub focused: bool,
    pub suspended: bool,
    pub x: i32,
    pub y: i32,
    pub dpi: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FromHelper {
    Ready {
        slots: u32,
        adapter: String,
        build: u32,
    },
    Opened(Opened),
    Changed(Changed),
    Closed {
        session: u32,
        id: u64,
    },
    /// A window that got no slot, or a session whose program showed no
    /// window in time (`id` 0) (B4).
    Refused {
        session: u32,
        id: u64,
        title: String,
        reason: String,
    },
    /// The answer to `focus` (B5): `how` names the way that worked or the
    /// last one tried (U3).
    Focused {
        id: u64,
        seq: u64,
        ok: bool,
        how: String,
    },
    /// The folder files dropped on the session's windows go into (AC10).
    DropFolder {
        session: u32,
        path: String,
    },
    /// The answer to `drop`.
    Dropped {
        id: u64,
        ok: bool,
        detail: String,
    },
    /// The step of its start the helper begins, before `ready`: the step
    /// a helper that never says `ready` hangs in.
    Step(String),
    Log(String),
    Failed(String),
}

impl ToHelper {
    /// The helper request of a host record of the app channel (B5), `None`
    /// for a record the host does not send.
    pub fn of_record(record: &AppRecord) -> Option<ToHelper> {
        Some(match record {
            &AppRecord::Focus { id, seq } => ToHelper::Focus { id, seq },
            &AppRecord::Raise { id } => ToHelper::Raise { id },
            &AppRecord::Close { id } => ToHelper::Close { id },
            AppRecord::Drop { id, x, y, paths } => ToHelper::Drop {
                id: *id,
                x: *x,
                y: *y,
                paths: paths.clone(),
            },
            &AppRecord::Resize { id, width, height } => ToHelper::Resize { id, width, height },
            _ => return None,
        })
    }

    pub fn line(&self) -> String {
        match self {
            ToHelper::Watch { session, job } => json!({"watch": {"session": session, "job": job}}),
            ToHelper::Unwatch { session } => json!({ "unwatch": session }),
            ToHelper::Raise { id } => json!({ "raise": id }),
            ToHelper::Focus { id, seq } => json!({"focus": {"id": id, "seq": seq}}),
            ToHelper::Close { id } => json!({ "close": id }),
            ToHelper::Resize { id, width, height } => {
                json!({"resize": {"id": id, "width": width, "height": height}})
            }
            ToHelper::Drop { id, x, y, paths } => {
                json!({"drop": {"id": id, "x": x, "y": y, "paths": paths}})
            }
        }
        .to_string()
    }

    pub fn parse(line: &str) -> Option<ToHelper> {
        let value: Value = serde_json::from_str(line.trim()).ok()?;
        let (key, body) = value.as_object()?.iter().next()?;
        let u = |v: &Value, k: &str| v.get(k).and_then(Value::as_u64);
        Some(match key.as_str() {
            "watch" => ToHelper::Watch {
                session: u32::try_from(u(body, "session")?).ok()?,
                job: u(body, "job")?,
            },
            "unwatch" => ToHelper::Unwatch {
                session: u32::try_from(body.as_u64()?).ok()?,
            },
            "raise" => ToHelper::Raise { id: body.as_u64()? },
            "focus" => ToHelper::Focus {
                id: u(body, "id")?,
                seq: u(body, "seq")?,
            },
            "close" => ToHelper::Close { id: body.as_u64()? },
            "resize" => ToHelper::Resize {
                id: u(body, "id")?,
                width: u32::try_from(u(body, "width")?).ok()?,
                height: u32::try_from(u(body, "height")?).ok()?,
            },
            "drop" => ToHelper::Drop {
                id: u(body, "id")?,
                x: u32::try_from(u(body, "x")?).ok()?,
                y: u32::try_from(u(body, "y")?).ok()?,
                paths: body
                    .get("paths")?
                    .as_array()?
                    .iter()
                    .map(|p| p.as_str().map(str::to_string))
                    .collect::<Option<Vec<_>>>()?,
            },
            _ => return None,
        })
    }
}

impl FromHelper {
    pub fn line(&self) -> String {
        match self {
            FromHelper::Ready {
                slots,
                adapter,
                build,
            } => json!({"ready": {"slots": slots, "adapter": adapter, "build": build}}),
            FromHelper::Opened(o) => json!({"opened": {
                "session": o.session, "id": o.id, "pid": o.pid, "title": o.title,
                "width": o.width, "height": o.height, "parent": o.parent,
                "resizable": o.resizable, "popup": o.popup, "x": o.x, "y": o.y, "dpi": o.dpi,
            }}),
            FromHelper::Changed(c) => json!({"changed": {
                "session": c.session, "id": c.id, "title": c.title,
                "minimized": c.minimized, "focused": c.focused, "suspended": c.suspended,
                "x": c.x, "y": c.y, "dpi": c.dpi,
            }}),
            FromHelper::Closed { session, id } => {
                json!({"closed": {"session": session, "id": id}})
            }
            FromHelper::Refused {
                session,
                id,
                title,
                reason,
            } => {
                json!({"refused": {"session": session, "id": id, "title": title, "reason": reason}})
            }
            FromHelper::Focused { id, seq, ok, how } => {
                json!({"focused": {"id": id, "seq": seq, "ok": ok, "how": how}})
            }
            FromHelper::DropFolder { session, path } => {
                json!({"drops": {"session": session, "path": path}})
            }
            FromHelper::Dropped { id, ok, detail } => {
                json!({"dropped": {"id": id, "ok": ok, "detail": detail}})
            }
            FromHelper::Step(text) => json!({ "step": text }),
            FromHelper::Log(text) => json!({ "log": text }),
            FromHelper::Failed(text) => json!({ "failed": text }),
        }
        .to_string()
    }

    pub fn parse(line: &str) -> Option<FromHelper> {
        let value: Value = serde_json::from_str(line.trim()).ok()?;
        let (key, b) = value.as_object()?.iter().next()?;
        let u = |k: &str| b.get(k).and_then(Value::as_u64);
        let u32_ = |k: &str| u(k).and_then(|v| u32::try_from(v).ok());
        let s = |k: &str| b.get(k).and_then(Value::as_str).map(str::to_string);
        let f = |k: &str| b.get(k).and_then(Value::as_bool);
        let i = |k: &str| {
            b.get(k)
                .and_then(Value::as_i64)
                .and_then(|v| i32::try_from(v).ok())
        };
        Some(match key.as_str() {
            "ready" => FromHelper::Ready {
                slots: u32_("slots")?,
                adapter: s("adapter")?,
                build: u32_("build")?,
            },
            "opened" => FromHelper::Opened(Opened {
                session: u32_("session")?,
                id: u("id")?,
                pid: u32_("pid")?,
                title: s("title")?,
                width: u32_("width")?,
                height: u32_("height")?,
                parent: u("parent")?,
                resizable: f("resizable")?,
                popup: f("popup").unwrap_or(false),
                x: i("x").unwrap_or(0),
                y: i("y").unwrap_or(0),
                dpi: u32_("dpi")?,
            }),
            "changed" => FromHelper::Changed(Changed {
                session: u32_("session")?,
                id: u("id")?,
                title: s("title")?,
                minimized: f("minimized")?,
                focused: f("focused")?,
                suspended: f("suspended")?,
                x: i("x").unwrap_or(0),
                y: i("y").unwrap_or(0),
                dpi: u32_("dpi")?,
            }),
            "closed" => FromHelper::Closed {
                session: u32_("session")?,
                id: u("id")?,
            },
            "refused" => FromHelper::Refused {
                session: u32_("session")?,
                id: u("id")?,
                title: s("title")?,
                reason: s("reason")?,
            },
            "focused" => FromHelper::Focused {
                id: u("id")?,
                seq: u("seq")?,
                ok: f("ok")?,
                how: s("how")?,
            },
            "drops" => FromHelper::DropFolder {
                session: u32_("session")?,
                path: s("path")?,
            },
            "dropped" => FromHelper::Dropped {
                id: u("id")?,
                ok: f("ok")?,
                detail: s("detail")?,
            },
            "step" => FromHelper::Step(b.as_str()?.to_string()),
            "log" => FromHelper::Log(b.as_str()?.to_string()),
            "failed" => FromHelper::Failed(b.as_str()?.to_string()),
            _ => return None,
        })
    }

    /// What a line means on the app channel of its session (B3, B4, B5):
    /// `Some(Ok(record))` to relay, `Some(Err(why))` when the helper cannot
    /// serve at all, `None` for a line the channel does not carry (`ready`,
    /// `step`).
    pub fn record(&self) -> Option<Result<AppRecord, String>> {
        Some(Ok(match self {
            FromHelper::Ready { .. } | FromHelper::Step(_) => return None,
            FromHelper::Opened(o) => AppRecord::WindowOpened {
                id: o.id,
                pid: o.pid,
                title: o.title.clone(),
                width: o.width,
                height: o.height,
                parent: (o.parent != 0).then_some(o.parent),
                resizable: o.resizable,
                popup: o.popup,
                x: o.x,
                y: o.y,
                dpi: Some(o.dpi),
            },
            FromHelper::Changed(c) => AppRecord::WindowChanged {
                id: c.id,
                title: Some(c.title.clone()),
                minimized: Some(c.minimized),
                focused: Some(c.focused),
                suspended: Some(c.suspended),
                x: Some(c.x),
                y: Some(c.y),
                dpi: Some(c.dpi),
            },
            FromHelper::Closed { id, .. } => AppRecord::WindowClosed { id: *id },
            FromHelper::Refused { title, reason, .. } => AppRecord::WindowRefused {
                reason: match title.is_empty() {
                    true => reason.clone(),
                    false => format!("{title}: {reason}"),
                },
            },
            FromHelper::Focused { id, seq, ok, .. } => AppRecord::Focused {
                id: *id,
                seq: *seq,
                ok: *ok,
            },
            FromHelper::DropFolder { path, .. } => AppRecord::DropFolder { path: path.clone() },
            FromHelper::Dropped { id, ok, detail } => AppRecord::Dropped {
                id: *id,
                ok: *ok,
                detail: detail.clone(),
            },
            FromHelper::Log(text) => AppRecord::Log { text: text.clone() },
            FromHelper::Failed(why) => return Some(Err(why.clone())),
        }))
    }

    /// The app session a line belongs to, for the agent's routing; `None`
    /// for a line about the helper as a whole or about a window id.
    pub fn session(&self) -> Option<u32> {
        match self {
            FromHelper::Opened(o) => Some(o.session),
            FromHelper::Changed(c) => Some(c.session),
            FromHelper::Closed { session, .. }
            | FromHelper::Refused { session, .. }
            | FromHelper::DropFolder { session, .. } => Some(*session),
            _ => None,
        }
    }
}
