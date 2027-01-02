//! Whether a program of Windows reaches a port of WSL (WS7 of
//! `docs/plans/server-mode/t3-wsl.md`).
//!
//! In the NAT mode Windows passes its own `127.0.0.1` on to WSL, and says nothing
//! when one of its programs has the port already: that program gets the
//! connections. So this asks through Windows and looks who answers.

use std::io;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::Command;
use tokio::sync::OnceCell;
use tokio::time::{Instant, sleep, timeout};

/// Time for Windows to notice the port. It looks about once a second.
const NOTICE: Duration = Duration::from_secs(6);

/// The pause before it is asked again.
const AGAIN: Duration = Duration::from_millis(300);

/// Time for one question, and what `curl.exe` takes of it, in seconds.
const QUESTION: Duration = Duration::from_secs(5);
const ANSWER: &str = "3";

/// A connection that says nothing for so long is not the question.
const FIRST_BYTES: Duration = Duration::from_millis(500);

/// `curl` writes this at its end, also after an error.
const RAN: &str = "|curl";

/// `curl` could not connect.
pub(crate) const NOT_CONNECTED: i32 = 7;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reached {
    /// This listener has answered.
    Here,
    /// A program of Windows has answered.
    Another,
    /// Nobody, or there is no way to ask.
    Nobody,
}

/// `curl.exe`, when this is WSL in the NAT mode. In the mirrored mode a used port
/// is an error already.
pub(crate) async fn asker() -> Option<&'static PathBuf> {
    static CURL: OnceCell<Option<PathBuf>> = OnceCell::const_new();
    let find = async || {
        if !crate::wsl::is_wsl() {
            return None;
        }
        let output = async |program: &str, words: &[&str]| {
            let output = Command::new(program).args(words).output();
            let output = timeout(QUESTION, output).await.ok()?.ok()?;
            Some(String::from_utf8(output.stdout).ok()?.trim().to_owned())
        };
        if output("wslinfo", &["--networking-mode"]).await? != "nat" {
            return None;
        }
        let curl = output("wslpath", &["-u", r"C:\Windows\System32\curl.exe"]).await?;
        Some(PathBuf::from(curl)).filter(|curl| curl.is_file())
    };
    CURL.get_or_init(find).await.as_ref()
}

/// Asks with this `curl.exe`. The exit code and what came.
pub(crate) async fn curl(program: &PathBuf, url: String) -> Option<(i32, Vec<u8>)> {
    for mut init in crate::wsl::inits() {
        let output = init
            .arg(program)
            .args(["curl.exe", "-s", "-m", ANSWER, "--noproxy", "*"])
            .args(["-w", RAN, &url])
            .current_dir("/")
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output();
        let output = timeout(QUESTION, output).await.ok()?.ok()?;
        // Without the word the answer is one of `/init`, which did not start it.
        if let Some(came) = output.stdout.strip_suffix(RAN.as_bytes()) {
            return Some((output.status.code()?, came.to_owned()));
        }
    }
    None
}

/// Asks who gets the connections of Windows to this port. Connections that come
/// meanwhile are given back, so none is lost.
pub(crate) async fn who_answers<F: Future<Output = Option<(i32, Vec<u8>)>>>(
    listener: &TcpListener,
    curl: impl Fn(String) -> F,
) -> io::Result<(Reached, Vec<TcpStream>)> {
    let port = listener.local_addr()?.port();
    let [question, answer] = [(); 2].map(|()| hex::encode(rand::random::<[u8; 16]>()));
    let url = format!("http://127.0.0.1:{port}/{question}");
    let end = Instant::now() + NOTICE;
    let ask = async {
        loop {
            match curl(url.clone()).await {
                None => return Reached::Nobody,
                Some((NOT_CONNECTED, _)) if Instant::now() < end => sleep(AGAIN).await,
                Some((NOT_CONNECTED, _)) => return Reached::Nobody,
                Some((_, came)) if came == answer.as_bytes() => return Reached::Here,
                Some(_) => return Reached::Another,
            }
        }
    };
    let mut ask = std::pin::pin!(ask);
    let mut others = Vec::new();
    let request = format!("GET /{question} ");
    loop {
        tokio::select! {
            reached = &mut ask => return Ok((reached, others)),
            accepted = listener.accept() => {
                let (mut stream, _) = accepted?;
                // The question goes on meanwhile, because it waits for this.
                let look = is_question(&stream, request.as_bytes());
                let is_question = tokio::select! {
                    is_question = look => is_question,
                    reached = &mut ask => {
                        others.push(stream);
                        return Ok((reached, others));
                    }
                };
                if is_question {
                    let _ = say(&mut stream, &answer).await;
                } else {
                    others.push(stream);
                }
            }
        }
    }
}

/// Looks at the first bytes and leaves them there.
async fn is_question(stream: &TcpStream, request: &[u8]) -> bool {
    let mut first = vec![0; request.len()];
    let look = async {
        loop {
            match stream.peek(&mut first).await {
                Ok(count) if count == request.len() => return first == request,
                Ok(count) if count > 0 && request.starts_with(&first[..count]) => {
                    sleep(Duration::from_millis(5)).await;
                }
                _ => return false,
            }
        }
    };
    timeout(FIRST_BYTES, look).await.unwrap_or(false)
}

async fn say(stream: &mut TcpStream, answer: &str) -> io::Result<()> {
    // What is left unread would turn the end into a reset.
    let mut request = [0; 4096];
    let _ = stream.read(&mut request).await?;
    let len = answer.len();
    let text =
        format!("HTTP/1.1 200 OK\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n{answer}");
    stream.write_all(text.as_bytes()).await?;
    stream.shutdown().await
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn listener() -> TcpListener {
        TcpListener::bind("127.0.0.1:0").await.unwrap()
    }

    /// Does what `curl.exe` does.
    async fn get(url: String) -> Option<(i32, Vec<u8>)> {
        let (address, path) = url.strip_prefix("http://")?.split_once('/')?;
        let mut stream = TcpStream::connect(address).await.ok()?;
        let request = format!("GET /{path} HTTP/1.1\r\nHost: {address}\r\n\r\n");
        stream.write_all(request.as_bytes()).await.ok()?;
        let mut answer = String::new();
        stream.read_to_string(&mut answer).await.ok()?;
        Some((0, answer.split_once("\r\n\r\n")?.1.into()))
    }

    #[tokio::test]
    async fn ws7_the_own_answer_comes_back_and_no_other_connection_is_lost() {
        let listener = listener().await;
        let address = listener.local_addr().unwrap();
        let mut early = TcpStream::connect(address).await.unwrap();
        early.write_all(b"GET / HTTP/1.1\r\n").await.unwrap();
        // It waits for the first word of the other side.
        let _silent = TcpStream::connect(address).await.unwrap();
        // Windows needs a moment to notice the port.
        let tries = std::sync::atomic::AtomicUsize::new(0);
        let curl = |url| {
            let first = tries.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 0;
            async move {
                match first {
                    true => Some((NOT_CONNECTED, Vec::new())),
                    false => get(url).await,
                }
            }
        };
        let (reached, mut others) = who_answers(&listener, curl).await.unwrap();
        assert_eq!((reached, others.len()), (Reached::Here, 2));
        let mut first = [0; 3];
        others[0].read_exact(&mut first).await.unwrap();
        assert_eq!(&first, b"GET");
    }

    #[tokio::test]
    async fn ws7_a_program_of_windows_that_has_the_port_is_noticed() {
        let listener = listener().await;
        for (code, text) in [(0, "a page"), (52, ""), (28, "")] {
            let curl = |_| std::future::ready(Some((code, text.into())));
            let (reached, _) = who_answers(&listener, curl).await.unwrap();
            assert_eq!(reached, Reached::Another, "{code}");
        }
        let (reached, _) = who_answers(&listener, |_| std::future::ready(None))
            .await
            .unwrap();
        assert_eq!(reached, Reached::Nobody);
    }
}
