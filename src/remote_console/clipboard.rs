//! The clipboard of a console on a server.
//!
//! The viewer asks a lab daemon for the clipboard of the machine. For a machine on a
//! server the helper on the client answers in its place: it serves a control socket
//! that knows the two requests for this one machine and no other, and passes each one
//! through a channel of its own. So the settings, the directions and the limits are
//! those of the viewer and of the lab daemon. Only the client asks, never the server.

use std::io;
use std::pin::Pin;
use std::time::Duration;

use anyhow::Result;
use async_trait::async_trait;
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt as _};
use tokio::net::UnixStream;
use tokio::time::timeout;
use vmlab_link::conn::{Channel, read_message, send_message};

use super::message::{Clip, bad};
use crate::clientd::Want;
use crate::proto::client::LabClient;
use crate::proto::server::{Handler, Streamer};
use crate::proto::vocab::WireRequest as _;
use crate::proto::{CommandError, LabRequest};

/// The longest text. The viewer takes no longer answer, and the lab daemon no longer
/// request.
const TEXT: usize = 16 * 1024 * 1024;

/// A text goes out in parts of this size.
const PART: usize = 256 * 1024;

/// Time for the text of a client on a slow connection.
const PATIENCE: Duration = Duration::from_secs(60);

/// Time for the lab daemon. It gives up the guest after 10 s.
const ANSWER: Duration = Duration::from_secs(15);

/// The viewer starts waiting before the server receives the text. Allow time
/// to open the channel and return the reply after both server waits.
pub(crate) const VIEWER_TIMEOUT: Duration =
    Duration::from_secs(PATIENCE.as_secs() + ANSWER.as_secs() + 5);

#[test]
fn viewer_waits_for_both_the_upload_and_the_lab_reply() {
    assert!(VIEWER_TIMEOUT > PATIENCE + ANSWER);
}

/// Opens a channel.
pub(crate) type Open =
    dyn Fn(Want) -> Pin<Box<dyn Future<Output = Result<UnixStream>> + Send>> + Send + Sync;

/// What the viewer finds in the place of the lab daemon.
pub(crate) struct Shared {
    lab: String,
    vm: String,
    open: Box<Open>,
}

impl Shared {
    pub fn new(lab: &str, vm: &str, open: Box<Open>) -> Self {
        Self {
            lab: lab.to_owned(),
            vm: vm.to_owned(),
            open,
        }
    }

    /// Asks the machine for its text, or gives it one.
    async fn ask(&self, text: Option<String>) -> Result<Option<String>> {
        let want = Want::Clipboard(format!("{}/{}", self.lab, self.vm));
        let mut stream = (self.open)(want).await?;
        match &text {
            None => send_message(&mut stream, &Clip::Get.encode()).await?,
            Some(text) => send_text(&mut stream, text).await?,
        }
        let first = read_message(&mut stream).await?;
        match (text, Clip::decode(&first.unwrap_or_default())?) {
            (_, Clip::Failed(why)) => anyhow::bail!("{why}"),
            (Some(_), Clip::End) => Ok(None),
            (None, first) => Ok(Some(read_text(&mut stream, first).await?)),
            (Some(_), _) => Err(bad("a wrong answer for the clipboard").into()),
        }
    }
}

#[async_trait]
impl Handler<LabRequest> for Shared {
    async fn handle(&self, request: LabRequest, _: &Streamer) -> Result<Value, CommandError> {
        let text = match request {
            LabRequest::MachineClipboardGet { machine } if machine == self.vm => None,
            LabRequest::MachineClipboardSet { machine, text } if machine == self.vm => Some(text),
            other => {
                let text = format!("`{}` is not for the viewer of {}", other.cmd(), self.vm);
                return Err(CommandError::unsupported(text));
            }
        };
        match self.ask(text).await {
            Ok(Some(text)) => Ok(Value::String(text)),
            Ok(None) => Ok(Value::Bool(true)),
            Err(error) => Err(CommandError::failed(format!("{error:#}"))),
        }
    }
}

async fn send_text(stream: &mut (impl AsyncWrite + Unpin), text: &str) -> io::Result<()> {
    for part in text.as_bytes().chunks(PART) {
        send_message(stream, &Clip::Text(part).encode()).await?;
    }
    send_message(stream, &Clip::End.encode()).await
}

/// The text that begins with this message.
async fn read_text(stream: &mut (impl AsyncRead + Unpin), first: Clip<'_>) -> io::Result<String> {
    let mut text = Vec::new();
    // `true` at the end.
    let mut take = |message: Clip| match message {
        Clip::Text(part) if text.len() + part.len() <= TEXT => {
            text.extend_from_slice(part);
            Ok(false)
        }
        Clip::Text(_) => Err(bad("the text for the clipboard is too long")),
        Clip::End => Ok(true),
        _ => Err(bad("no text for the clipboard")),
    };
    let mut is_end = take(first)?;
    while !is_end {
        let message = read_message(stream).await?;
        is_end = take(Clip::decode(&message.unwrap_or_default())?)?;
    }
    String::from_utf8(text).map_err(|_| bad("the text for the clipboard is not UTF-8"))
}

/// Serves a channel of the kind `clipboard`: one request to this lab daemon.
pub(crate) async fn serve(mut channel: Channel, lab: LabClient, machine: String) -> io::Result<()> {
    let request = async {
        let first = read_message(&mut channel).await?;
        io::Result::Ok(match Clip::decode(&first.unwrap_or_default())? {
            Clip::Get => LabRequest::MachineClipboardGet { machine },
            first => LabRequest::MachineClipboardSet {
                text: read_text(&mut channel, first).await?,
                machine,
            },
        })
    };
    let request = timeout(PATIENCE, request).await??;
    let is_get = matches!(request, LabRequest::MachineClipboardGet { .. });
    match timeout(ANSWER, lab.send(request)).await {
        Ok(Ok(Value::String(text))) if is_get => send_text(&mut channel, &text).await?,
        Ok(Ok(_)) if !is_get => send_message(&mut channel, &Clip::End.encode()).await?,
        failed => {
            let why = match failed {
                Ok(Ok(_)) => "the lab daemon gave no text".to_owned(),
                Ok(Err(error)) => error.to_string(),
                Err(_) => "the lab daemon does not answer".to_owned(),
            };
            send_message(&mut channel, &Clip::Failed(&why).encode()).await?;
        }
    }
    channel.shutdown().await
}
