//! A connection as the rest of vmlab uses it: one task that moves the frames
//! between a stream and [`Mux`], and handles for the channels. The stream is
//! the TLS stream on the client. On the server it is the socket that the port
//! service passes on, where TLS has ended already.

use std::io;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, ready};
use std::time::Duration;

use tokio::io::{
    AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _, ReadBuf, ReadHalf, WriteHalf,
};
use tokio::sync::Notify;
use tokio::time::{Instant, sleep, sleep_until, timeout};

use super::frame::{Decoder, FRAME_SIZE};
use super::limits;
use super::mux::{
    ByeCode, ChannelError, End, Kind, Mux, Offer, OpenError, RefuseCode, ResetCode, Side,
};

struct Shared {
    mux: Mutex<Mux>,
    /// There is something to write.
    output: Notify,
    /// There is an offer, or the connection has ended.
    offers: Notify,
    /// This side has ended the connection.
    ending: Notify,
    /// The task is done with the stream.
    done: tokio::sync::watch::Sender<bool>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Mux> {
        self.mux.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs one step on the state and starts the writer when it made output.
    fn with<T>(&self, step: impl FnOnce(&mut Mux) -> T) -> T {
        let mut mux = self.lock();
        let result = step(&mut mux);
        let output = mux.has_output();
        drop(mux);
        if output {
            self.output.notify_one();
        }
        result
    }

    fn say_bye(&self, code: ByeCode) {
        self.with(|mux| mux.say_bye(code));
        self.offers.notify_waiters();
        self.ending.notify_one();
    }

    fn finish(&self, end: End) {
        self.lock().finish_all(end);
        self.offers.notify_waiters();
        self.output.notify_one();
    }
}

/// Sends one message: its length as `u32` and its bytes. A half of a channel
/// and a local socket can carry messages too.
pub async fn send_message(
    stream: &mut (impl AsyncWrite + Unpin),
    message: &[u8],
) -> io::Result<()> {
    if message.len() > limits::MESSAGE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the message is too long",
        ));
    }
    stream
        .write_all(&(message.len() as u32).to_le_bytes())
        .await?;
    stream.write_all(message).await
}

/// Reads one message. `None` when the other side has ended its data. A message
/// over [`limits::MESSAGE`] or one that is cut off is
/// [`io::ErrorKind::InvalidData`].
pub async fn read_message(stream: &mut (impl AsyncRead + Unpin)) -> io::Result<Option<Vec<u8>>> {
    let broken = |why| io::Error::new(io::ErrorKind::InvalidData, why);
    let mut head = [0; 4];
    let mut have = 0;
    while have < head.len() {
        match stream.read(&mut head[have..]).await? {
            0 if have == 0 => return Ok(None),
            0 => return Err(broken("the message was cut off")),
            count => have += count,
        }
    }
    let len = u32::from_le_bytes(head);
    if len as usize > limits::MESSAGE {
        return Err(broken("the message is too long"));
    }
    // Grows with what really comes, not with what was announced.
    let mut message = Vec::new();
    stream
        .take(u64::from(len))
        .read_to_end(&mut message)
        .await?;
    if message.len() < len as usize {
        return Err(broken("the message was cut off"));
    }
    Ok(Some(message))
}

/// One end of a connection. When it is dropped, the connection ends in order.
pub struct Connection {
    shared: Arc<Shared>,
}

impl Connection {
    /// Starts the frames on a stream, after the hellos. It runs as a task of
    /// the present runtime.
    pub fn start<S>(stream: S, side: Side) -> Self
    where
        S: AsyncRead + AsyncWrite + Send + 'static,
    {
        let shared = Arc::new(Shared {
            mux: Mutex::new(Mux::new(side, Instant::now())),
            output: Notify::new(),
            offers: Notify::new(),
            ending: Notify::new(),
            done: tokio::sync::watch::Sender::new(false),
        });
        tokio::spawn(run(stream, Running(shared.clone())));
        Self { shared }
    }

    /// Opens a channel and waits for the answer. Only the client can.
    pub async fn open(&self, kind: Kind, data: &[u8]) -> Result<Channel, OpenError> {
        let id = self
            .shared
            .with(|mux| mux.open(kind, data, Instant::now()))?;
        // From here on a caller that gives up lets go of the channel.
        let channel = Channel {
            shared: self.shared.clone(),
            id,
            kind,
        };
        std::future::poll_fn(|cx| self.shared.lock().poll_opened(id, cx)).await?;
        Ok(channel)
    }

    /// The next channel that the client opened. `None` when the connection has
    /// ended.
    pub async fn next(&self) -> Option<Incoming> {
        loop {
            let mut changed = std::pin::pin!(self.shared.offers.notified());
            changed.as_mut().enable();
            {
                let mut mux = self.shared.lock();
                if let Some(Offer {
                    channel,
                    kind,
                    data,
                }) = mux.next_offer()
                {
                    return Some(Incoming {
                        data,
                        channel: Some(Channel {
                            shared: self.shared.clone(),
                            id: channel,
                            kind,
                        }),
                    });
                }
                if mux.end().is_some() {
                    return None;
                }
            }
            changed.await;
        }
    }

    /// Ends the connection in order: tells the other side and waits until it
    /// has heard it, at most [`limits::BYE_WAIT`]. All channels end at once, so
    /// a side that still wants data to arrive ends its channels first and reads
    /// them to the end.
    pub async fn close(&self, code: ByeCode) -> End {
        self.shared.say_bye(code);
        self.ended().await
    }

    /// Waits until the connection has ended, and says how.
    pub async fn ended(&self) -> End {
        let _ = self.shared.done.subscribe().wait_for(|done| *done).await;
        let mux = self.shared.lock();
        mux.end().expect("the task leaves a reason").clone()
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.shared.say_bye(ByeCode::Ended);
    }
}

/// A channel that the client wants to open. When it is dropped without an
/// answer, it is refused.
pub struct Incoming {
    data: Vec<u8>,
    channel: Option<Channel>,
}

impl Incoming {
    fn channel(&self) -> &Channel {
        self.channel.as_ref().expect("there until it is answered")
    }

    pub fn kind(&self) -> Kind {
        self.channel().kind
    }

    /// The data of the kind that came with it.
    pub fn data(&self) -> &[u8] {
        &self.data
    }

    pub fn accept(mut self) -> Channel {
        let channel = self.channel.take().expect("not answered yet");
        channel
            .shared
            .with(|mux| mux.accept(channel.id, Instant::now()));
        channel
    }

    pub fn refuse(mut self, code: RefuseCode, text: &str) {
        let channel = self.channel.take().expect("not answered yet");
        channel
            .shared
            .with(|mux| mux.refuse(channel.id, code, text));
        // `refuse` has let go of it already.
        channel.forget();
    }
}

/// When the last bytes of the other side came.
#[derive(Clone)]
pub struct Heard(Arc<Shared>);

impl Heard {
    pub fn last(&self) -> Instant {
        self.0.lock().last_heard()
    }
}

/// One stream of bytes in each direction. Reads end with 0 bytes when the other
/// side has ended its data, and `shutdown` ends the data of this side.
///
/// When it is dropped after `shutdown`, what was written still goes out. When
/// it is dropped before, the channel ends at once on both sides.
pub struct Channel {
    shared: Arc<Shared>,
    id: u32,
    kind: Kind,
}

impl Channel {
    pub fn kind(&self) -> Kind {
        self.kind
    }

    /// Ends the channel at once. What waits in it is dropped on both sides.
    pub fn reset(&self, code: ResetCode) {
        self.shared.with(|mux| mux.reset(self.id, code));
    }

    /// Says when the other side was heard, also after the end of the channel.
    pub fn heard(&self) -> Heard {
        Heard(self.shared.clone())
    }

    fn forget(mut self) {
        // The number 0 belongs to no channel.
        self.id = 0;
    }

    /// [`send_message`] on this channel.
    pub async fn send_message(&mut self, message: &[u8]) -> io::Result<()> {
        send_message(self, message).await
    }

    /// [`read_message`] on this channel. A message that is broken ends the
    /// channel.
    ///
    /// A message is held outside of the window. A caller that reads on many
    /// channels at once must limit how many of them it reads together.
    pub async fn read_message(&mut self) -> io::Result<Option<Vec<u8>>> {
        read_message(self)
            .await
            .map_err(|error| match error.kind() {
                io::ErrorKind::InvalidData => self.bad_message(),
                _ => error,
            })
    }

    fn bad_message(&self) -> io::Error {
        self.reset(ResetCode::BadMessage);
        ChannelError::ResetHere(ResetCode::BadMessage).into()
    }
}

impl Drop for Channel {
    fn drop(&mut self) {
        if self.id != 0 {
            self.shared.with(|mux| mux.release(self.id, Instant::now()));
        }
    }
}

impl From<ChannelError> for io::Error {
    fn from(error: ChannelError) -> Self {
        let kind = match &error {
            ChannelError::ResetByPeer(_) => io::ErrorKind::ConnectionReset,
            ChannelError::ResetHere(_) | ChannelError::Ended(_) => io::ErrorKind::ConnectionAborted,
            ChannelError::Finished => io::ErrorKind::BrokenPipe,
        };
        io::Error::new(kind, error)
    }
}

impl AsyncRead for Channel {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        out: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let space = out.initialize_unfilled();
        let count =
            ready!(
                self.shared
                    .with(|mux| mux.poll_read(self.id, cx, space, Instant::now()))
            )?;
        out.advance(count);
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for Channel {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.shared
            .with(|mux| mux.poll_write(self.id, cx, data))
            .map_err(Into::into)
    }

    /// Nothing waits for a flush: what is written goes out as soon as it can.
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(
            self.shared
                .with(|mux| mux.finish(self.id))
                .map_err(Into::into),
        )
    }
}

/// Leaves a reason when the task ends in whatever way, also with its runtime.
struct Running(Arc<Shared>);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.finish(End::Lost("this program stopped it".into()));
        self.0.done.send_replace(true);
    }
}

async fn run<S: AsyncRead + AsyncWrite>(stream: S, running: Running) {
    let shared = &*running.0;
    let work = async {
        let (mut reader, mut writer) = tokio::io::split(stream);
        let end = tokio::select! {
            end = read(&mut reader, shared) => end,
            end = write(&mut writer, shared) => end,
            end = watch(shared) => end,
        };
        shared.finish(end);
        // Closes TLS in order as well. A dead connection must not hold it up.
        let _ = timeout(Duration::from_secs(1), writer.shutdown()).await;
    };
    // The limit holds for all that comes after the end, also for a write that
    // had started before it and that the other side does not take.
    let overdue = async {
        shared.ending.notified().await;
        sleep(limits::BYE_WAIT).await;
    };
    tokio::select! {
        () = work => {}
        () = overdue => {}
    }
}

async fn read<S: AsyncRead>(stream: &mut ReadHalf<S>, shared: &Shared) -> End {
    let mut decoder = Decoder::new();
    loop {
        match stream.read(decoder.space()).await {
            Ok(0) if decoder.in_frame() => return End::Lost("it was cut inside of a frame".into()),
            Ok(0) => return End::Lost("the other side closed it without a word".into()),
            Ok(count) => decoder.filled(count),
            Err(error) => return End::Lost(error.to_string()),
        }
        let offered = shared.with(|mux| {
            let now = Instant::now();
            mux.heard(now);
            while let Some(frame) = decoder.next_frame()? {
                mux.handle(frame, now)?;
            }
            Ok(mux.has_offers())
        });
        match offered {
            Ok(true) => shared.offers.notify_waiters(),
            Ok(false) => {}
            Err(end) => return end,
        }
    }
}

async fn write<S: AsyncWrite>(stream: &mut WriteHalf<S>, shared: &Shared) -> End {
    let mut batch = Vec::with_capacity(limits::WRITE_BATCH);
    loop {
        batch.clear();
        let ended = {
            let mut mux = shared.lock();
            while batch.len() + FRAME_SIZE <= limits::WRITE_BATCH && mux.next_frame(&mut batch) {}
            mux.end().is_some()
        };
        if !batch.is_empty() {
            let written = async {
                stream.write_all(&batch).await?;
                stream.flush().await
            }
            .await;
            if let Err(error) = written {
                // The other side may have said why. The reader finds that.
                sleep(Duration::from_secs(1)).await;
                return End::Lost(error.to_string());
            }
        }
        if ended {
            // The `BYE` is out. The other side closes the connection when it
            // has read it. A close here could throw the `BYE` away, so `run`
            // limits the wait.
            let _ = stream.shutdown().await;
            return std::future::pending().await;
        }
        if batch.is_empty() {
            shared.output.notified().await;
        }
    }
}

/// The signs of life.
async fn watch(shared: &Shared) -> End {
    loop {
        let deadline = {
            let mux = shared.lock();
            mux.end().is_none().then(|| mux.deadline())
        };
        let Some(deadline) = deadline else {
            // `run` limits the time after the end.
            return std::future::pending().await;
        };
        sleep_until(deadline).await;
        if let Err(end) = shared.with(|mux| mux.tick(Instant::now())) {
            return end;
        }
    }
}
