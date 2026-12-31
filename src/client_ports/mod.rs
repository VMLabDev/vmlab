//! The port forwards of a lab that a client has started (PF1 to PF9 in section
//! 6.8 of `docs/plans/server-mode/DESIGN.md`, PRD §23.8). Unfinished, and in no
//! release.
//!
//! Such a forward opens on the client. On the server it is a private socket in
//! the runtime directory of the lab, and never a port. The lab daemon says which
//! forwards there are ([`crate::labd::client_ports`]), the link daemon passes
//! that on ([`link`]), and the client program opens the ports ([`client`]). Each
//! connection to one of them is a channel of the kind `forward`.

pub(crate) mod client;
pub(crate) mod link;
mod windows;

use std::io;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _, split};
use tokio::sync::mpsc;
use tokio::time::{Instant, sleep_until};

use crate::config::model::{Lab, Proto};
use crate::labd::forward_plan::bind_address;
use crate::sync::LockRecover as _;

/// What a copy holds of each direction. Four frames of the connection.
const PIECE: usize = 64 * 1024;

/// Datagrams of one peer that wait. More are dropped, as a full socket does.
const DATAGRAMS: usize = 64;

/// A peer of a UDP forward without a datagram in either direction for so long is
/// forgotten, as with a local forward.
pub(crate) const PEER_IDLE: Duration = Duration::from_secs(60);

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Transport {
    Tcp,
    Udp,
}

impl From<Proto> for Transport {
    /// `both` listens on TCP, as a local forward does.
    fn from(proto: Proto) -> Self {
        match proto {
            Proto::Udp => Self::Udp,
            Proto::Tcp | Proto::Both => Self::Tcp,
        }
    }
}

/// A port of the client, as a lab file asks for it.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub(crate) struct Port {
    pub bind: Ipv4Addr,
    /// `None` is any free one.
    pub port: Option<u16>,
    pub transport: Transport,
}

/// The ports that a lab file asks for.
pub(crate) fn declared(lab: &Lab) -> impl Iterator<Item = Port> {
    let forwards = lab.segments.iter().flat_map(|segment| &segment.forwards);
    let forwards = forwards.map(|f| (f.bind, f.host_port, f.proto));
    let ports = lab.containers.iter().flat_map(|container| &container.ports);
    let ports = ports.map(|p| (p.bind, p.host_port, p.proto));
    forwards.chain(ports).map(|(bind, port, proto)| Port {
        bind: bind_address(bind, false),
        port,
        transport: proto.into(),
    })
}

/// A forward that runs, and the port that it wants at the client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Wanted {
    /// By chance, so an old one never leads to another forward.
    pub id: u64,
    pub machine: String,
    pub guest_port: u16,
    pub port: Port,
    /// The free port that it had last. It gets this one again if it can.
    pub held: Option<u16>,
}

/// The forwards of one lab, for the client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct LabPorts {
    pub name: String,
    /// At the client.
    pub folder: PathBuf,
    pub wanted: Vec<Wanted>,
}

/// What the client says about one forward.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Opened {
    pub id: u64,
    pub state: State,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum State {
    Open { port: u16 },
    Closed { why: String },
}

/// The name of a forward in the data of `OPEN`.
fn address(lab: &str, id: u64) -> String {
    format!("{lab}/{id:016x}")
}

fn from_address(data: &[u8]) -> Option<(&str, u64)> {
    let (lab, id) = std::str::from_utf8(data).ok()?.split_once('/')?;
    let is_id = id.len() == 16 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    let is_good = is_id && crate::config::validate::is_dns_label(lab);
    is_good.then_some((lab, u64::from_str_radix(id, 16).ok()?))
}

/// Ends a task with the value.
struct Task(tokio::task::JoinHandle<()>);

impl Drop for Task {
    fn drop(&mut self) {
        self.0.abort();
    }
}

// ---- Datagrams on a stream ------------------------------------------------

/// Each one has its length before it, 2 bytes with the lowest first.
async fn write_datagram(to: &mut (impl AsyncWrite + Unpin), datagram: &[u8]) -> io::Result<()> {
    let len = u16::try_from(datagram.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
    let mut message = Vec::with_capacity(2 + datagram.len());
    message.extend(len.to_le_bytes());
    message.extend(datagram);
    to.write_all(&message).await
}

async fn read_datagram(from: &mut (impl AsyncRead + Unpin)) -> io::Result<Vec<u8>> {
    let len = from.read_u16_le().await?;
    let mut datagram = vec![0; len.into()];
    from.read_exact(&mut datagram).await?;
    Ok(datagram)
}

/// The datagrams of one peer in both directions, until one side ends or nothing
/// came for `idle`.
pub(crate) async fn carry_datagrams<F: Future<Output = io::Result<()>>>(
    stream: impl AsyncRead + AsyncWrite,
    mut from: mpsc::Receiver<Vec<u8>>,
    to: impl Fn(Vec<u8>) -> F,
    idle: Duration,
) -> io::Result<()> {
    let (mut read, mut write) = split(stream);
    let last = Mutex::new(Instant::now());
    let used = || *last.lock_recover() = Instant::now();
    let send = async {
        while let Some(datagram) = from.recv().await {
            used();
            write_datagram(&mut write, &datagram).await?;
        }
        io::Result::Ok(())
    };
    let receive = async {
        loop {
            let datagram = read_datagram(&mut read).await?;
            used();
            to(datagram).await?;
        }
    };
    let rest = async {
        loop {
            let end = *last.lock_recover() + idle;
            if end <= Instant::now() {
                return;
            }
            sleep_until(end).await;
        }
    };
    tokio::select! {
        result = send => result,
        result = receive => result,
        () = rest => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pf1_the_name_of_a_forward_leads_only_to_a_forward() {
        let id = 0x00ab_cdef_0123_4567;
        assert_eq!(address("web", id), "web/00abcdef01234567");
        assert_eq!(from_address(b"web/00abcdef01234567"), Some(("web", id)));
        for name in [
            &b"web"[..],
            b"web/",
            b"web/1",
            b"web/00ABCDEF01234567",
            b"web/+0abcdef01234567",
            b"../00abcdef01234567",
            b"web/../control.sock",
            b"web/x/00abcdef01234567",
            b"\xff/00abcdef01234567",
        ] {
            assert_eq!(from_address(name), None, "{name:?}");
        }
    }

    #[tokio::test]
    async fn datagrams_keep_their_borders_and_an_idle_peer_ends() {
        let (near, far) = tokio::io::duplex(200_000);
        let (send, from) = mpsc::channel(4);
        let (back, mut came) = mpsc::unbounded_channel();
        let idle = Duration::from_millis(300);
        let to = move |datagram| std::future::ready(back.send(datagram).map_err(io::Error::other));
        let carried = tokio::spawn(async move { carry_datagrams(near, from, to, idle).await });
        let sizes = [0, 1, 65_507];
        for size in sizes {
            send.send(vec![7; size]).await.unwrap();
        }
        let (mut read, mut write) = split(far);
        for size in sizes {
            assert_eq!(read_datagram(&mut read).await.unwrap(), vec![7; size]);
            write_datagram(&mut write, &vec![9; size]).await.unwrap();
            assert_eq!(came.recv().await.unwrap(), vec![9; size]);
        }
        assert!(write_datagram(&mut write, &[0; 65_536]).await.is_err());
        // `send` is still there, so only the time ends it.
        carried.await.unwrap().unwrap();
    }
}
