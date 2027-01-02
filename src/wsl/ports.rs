//! Forwarded ports that a program of Windows has already (H7 of
//! `docs/plans/windows-install/DESIGN.md`).
//!
//! In the NAT mode of WSL that gives no error: Windows gives the connections to its
//! own program, and the forward gets only those of programs in WSL. So each forward
//! asks through Windows who answers, as the client program does
//! ([`crate::client_ports::windows`]).

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Mutex;

use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;

use crate::client_ports::windows::{self, Reached};
use crate::status::AtWindows;
use crate::sync::LockRecover as _;

/// The event for such a port.
pub(crate) const TAKEN: &str = "forward.taken_on_windows";

/// What is known of the ports of this process. A port that is opened again gets a
/// new entry.
static PORTS: Mutex<Option<HashMap<u16, watch::Receiver<State>>>> = Mutex::new(None);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Asking,
    /// Or nobody knows.
    Free,
    Taken,
}

/// Asks who has a port at Windows.
pub(crate) struct Question(watch::Sender<State>);

/// The question for a listener at this address. `None` where nobody has to ask.
pub(crate) fn question(address: SocketAddr) -> Option<Question> {
    let is_reached =
        address.is_ipv4() && (address.ip().is_loopback() || address.ip().is_unspecified());
    if !is_reached || !super::is_wsl() {
        return None;
    }
    Some(new_question(address.port()))
}

fn new_question(port: u16) -> Question {
    let (sender, receiver) = watch::channel(State::Asking);
    let mut ports = PORTS.lock_recover();
    ports.get_or_insert_default().insert(port, receiver);
    Question(sender)
}

impl Question {
    /// Returns the connections that came meanwhile.
    pub async fn ask(self, listener: &TcpListener) -> Vec<TcpStream> {
        let answer = async {
            let curl = windows::asker().await?;
            windows::who_answers(listener, |url| windows::curl(curl, url))
                .await
                .ok()
        };
        let (reached, early) = answer.await.unwrap_or((Reached::Nobody, Vec::new()));
        self.0.send_replace(match reached {
            Reached::Another => State::Taken,
            Reached::Here | Reached::Nobody => State::Free,
        });
        early
    }
}

fn entry(port: u16) -> Option<watch::Receiver<State>> {
    PORTS.lock_recover().as_ref()?.get(&port).cloned()
}

/// What is known of the port of a forward of this process.
pub(crate) fn state(port: u16) -> Option<AtWindows> {
    let port = entry(port)?;
    let state = *port.borrow();
    match state {
        // A forward that was closed meanwhile asks no more.
        State::Asking => port.has_changed().is_ok().then_some(AtWindows::Asking),
        State::Free => None,
        State::Taken => Some(AtWindows::Taken),
    }
}

/// Waits for the answer.
pub(crate) async fn is_taken(port: u16) -> bool {
    let Some(mut port) = entry(port) else {
        return false;
    };
    let answer = port.wait_for(|state| *state != State::Asking).await;
    answer.is_ok_and(|state| *state == State::Taken)
}

/// Whether a program of Windows has this port, which nothing in WSL has yet: a
/// forward opens only when its machine is ready.
pub(crate) async fn has_program(port: u16) -> bool {
    let Some(curl) = windows::asker().await else {
        return false;
    };
    let answer = windows::curl(curl, format!("http://127.0.0.1:{port}/")).await;
    let is_answered = answer.is_some_and(|(code, _)| code != windows::NOT_CONNECTED);
    // Windows passes the ports of WSL on, so that could be one that has opened meanwhile.
    is_answered && TcpStream::connect(("127.0.0.1", port)).await.is_err()
}

pub(crate) fn warning(lab: &str, port: u16) -> String {
    format!(
        "a program of Windows has port {port} already, which lab \"{lab}\" forwards. Windows \
         programs reach that program at 127.0.0.1:{port} and not the machine. Programs in WSL \
         reach the machine"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn h7_a_port_is_taken_only_after_the_answer() {
        // No forward of another test has such a port.
        let (free, taken, closed) = (1, 2, 3);
        assert_eq!(state(free), None);
        assert!(!is_taken(free).await);

        let question = new_question(free);
        assert_eq!(state(free), Some(AtWindows::Asking));
        question.0.send_replace(State::Free);
        assert_eq!(state(free), None);
        assert!(!is_taken(free).await);

        let question = new_question(taken);
        question.0.send_replace(State::Taken);
        drop(question);
        assert_eq!(state(taken), Some(AtWindows::Taken));
        assert!(is_taken(taken).await);

        drop(new_question(closed));
        assert_eq!(state(closed), None);
        assert!(!is_taken(closed).await);
    }
}
