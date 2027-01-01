//! The channels of a connection (sections 2.4 to 2.7 of the design): what each
//! frame of the other side means, which frame goes out next, how far each
//! window is open, and the signs of life. No I/O and no task: the driver in
//! [`super::conn`] hands it frames and the time, and the tests and the fuzz
//! target do the same.
//!
//! Everything that the other side can make this side hold has a bound:
//!
//! - received data by the windows,
//! - channels by [`limits::CHANNELS`], where one counts until the program here
//!   has let go of it, so that opening and resetting in a loop gains nothing,
//! - answers that wait to be sent by one entry in `control` for each channel,
//!   one `PONG`, and as many `REFUSE` as a correct client can cause.

use std::collections::{HashMap, VecDeque};
use std::task::{Context, Poll, Waker};

use tokio::time::Instant;

use super::frame::{self, Frame, Violation};
use super::limits;
use super::queue::ByteQueue;

/// Which end of the connection this is. Only the client opens channels (C16).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Client,
    Server,
}

macro_rules! codes {
    ($(#[$doc:meta])* $name:ident { $($(#[$vdoc:meta])* $variant:ident = $code:literal => $text:literal,)* }) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum $name {
            $($(#[$vdoc])* $variant,)*
            /// A code of a newer version.
            Other(u16),
        }

        impl $name {
            pub fn from_code(code: u16) -> Self {
                match code {
                    $($code => Self::$variant,)*
                    other => Self::Other(other),
                }
            }

            pub fn code(self) -> u16 {
                match self {
                    $(Self::$variant => $code,)*
                    Self::Other(code) => code,
                }
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                match self {
                    $(Self::$variant => f.write_str($text),)*
                    Self::Other(code) => write!(f, "code {code}"),
                }
            }
        }
    };
}

codes! {
    /// Why a channel was not opened.
    RefuseCode {
        TooMany = 1 => "too many channels are open",
        UnknownKind = 2 => "the other side does not know this kind of channel",
        NotAllowed = 3 => "not allowed",
    }
}

codes! {
    /// Why a channel ended at once.
    ResetCode {
        /// The program at the other end does not need it any more.
        Cancelled = 1 => "cancelled",
        /// A message was longer than [`limits::MESSAGE`] or not complete.
        BadMessage = 2 => "a message was too long or not complete",
    }
}

codes! {
    /// Why a connection ended in order.
    ByeCode {
        Ended = 1 => "ended",
        GoingDown = 2 => "the other side is going down",
        KeyUsedTwice = 3 => "the key is used by two machines",
    }
}

/// The class of a kind (C18).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    Interactive,
    Bulk,
}

/// The kinds of channels (section 2.5 of the design).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Status,
    Command,
    Files,
    Changes,
    Vnc,
    /// One connection to a port of the client.
    Forward,
    /// Which ports the client shall open.
    Ports,
    /// The pictures of a console.
    Picture,
    /// Its keys and pointer, and its cursor in the other direction.
    Input,
    /// One question or one text for the clipboard of a machine.
    Clipboard,
    /// What a machine plays.
    Sound,
    /// What the microphone of the client hears, for a machine.
    Microphone,
}

impl Kind {
    pub const ALL: [Kind; 12] = [
        Kind::Status,
        Kind::Command,
        Kind::Files,
        Kind::Changes,
        Kind::Vnc,
        Kind::Forward,
        Kind::Ports,
        Kind::Picture,
        Kind::Input,
        Kind::Clipboard,
        Kind::Sound,
        Kind::Microphone,
    ];

    pub fn code(self) -> u16 {
        match self {
            Kind::Status => 1,
            Kind::Command => 2,
            Kind::Files => 3,
            Kind::Changes => 4,
            Kind::Vnc => 5,
            Kind::Forward => 6,
            Kind::Ports => 7,
            Kind::Picture => 8,
            Kind::Input => 9,
            Kind::Clipboard => 10,
            Kind::Sound => 11,
            Kind::Microphone => 12,
        }
    }

    pub fn from_code(code: u16) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.code() == code)
    }

    pub fn class(self) -> Class {
        match self {
            Kind::Status
            | Kind::Command
            | Kind::Changes
            | Kind::Vnc
            | Kind::Ports
            | Kind::Picture
            | Kind::Input
            | Kind::Sound
            | Kind::Microphone => Class::Interactive,
            // A long text must not hold up keys and pictures.
            Kind::Files | Kind::Forward | Kind::Clipboard => Class::Bulk,
        }
    }

    fn first_window(self) -> u32 {
        match self.class() {
            Class::Interactive => limits::BASE_WINDOW,
            Class::Bulk => limits::BULK_WINDOW,
        }
    }
}

/// How the connection ended.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum End {
    #[error("this side ended the connection")]
    Here,
    #[error("the other side ended the connection: {0}")]
    Bye(ByeCode),
    #[error("the connection was lost: {0}")]
    Lost(String),
    #[error("the connection was lost: the other side gave no sign of life")]
    Silent,
    #[error("the other side does not keep to the protocol: {0}")]
    Violation(#[from] Violation),
}

/// Why a channel could not be opened.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OpenError {
    #[error("only the client opens channels")]
    NotTheClient,
    #[error(
        "the data for the new channel is longer than {} bytes",
        limits::OPEN_DATA
    )]
    DataTooLong,
    #[error("too many channels are open")]
    TooMany,
    #[error("the channel was refused: {code}{}", detail(.text))]
    Refused { code: RefuseCode, text: String },
    /// The other side took the channel and ended it at once.
    #[error(transparent)]
    Channel(#[from] ChannelError),
    #[error(transparent)]
    Ended(#[from] End),
}

fn detail(text: &str) -> String {
    if text.is_empty() {
        String::new()
    } else {
        format!(" ({text})")
    }
}

/// Why a channel does not go on.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ChannelError {
    #[error("the other side ended the channel: {0}")]
    ResetByPeer(ResetCode),
    #[error("this side ended the channel: {0}")]
    ResetHere(ResetCode),
    #[error("the channel has no more data to send")]
    Finished,
    #[error(transparent)]
    Ended(#[from] End),
}

/// A channel that the client opened and that nobody has answered yet.
#[derive(Debug, PartialEq, Eq)]
pub struct Offer {
    pub channel: u32,
    pub kind: Kind,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum State {
    /// Opened here. The answer is not there yet.
    Opening,
    /// Opened by the other side. The program here has not answered yet.
    Offered,
    Up,
    Refused(RefuseCode, String),
    /// Ended at once. Later frames for it are dropped.
    Reset(ChannelError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SendEnd {
    Open,
    /// `END` goes out after the data that waits.
    Wanted,
    Sent,
}

/// The control frames of a channel that wait to be sent. There is one of each
/// at most.
#[derive(Default)]
struct Owed {
    open: Option<Vec<u8>>,
    accept: bool,
    window: bool,
    reset: Option<ResetCode>,
}

struct Entry {
    kind: Kind,
    state: State,
    /// The program here has a handle for it.
    held: bool,
    owed: Owed,
    /// It has an entry in `Mux::control`.
    in_control: bool,

    send: ByteQueue,
    credit: u32,
    send_end: SendEnd,
    /// It has an entry in `Mux::ready`.
    in_ready: bool,

    received: ByteQueue,
    /// The size of the window that this side gives.
    window: u32,
    /// How much of it the other side may still use.
    open: u32,
    peer_ended: bool,
    last_grant: Instant,

    reader: Option<Waker>,
    writer: Option<Waker>,
    opener: Option<Waker>,
}

impl Entry {
    fn new(kind: Kind, state: State, held: bool, now: Instant) -> Self {
        Self {
            kind,
            state,
            held,
            owed: Owed::default(),
            in_control: false,
            send: ByteQueue::default(),
            credit: 0,
            send_end: SendEnd::Open,
            in_ready: false,
            received: ByteQueue::default(),
            window: limits::BASE_WINDOW,
            open: 0,
            peer_ended: false,
            last_grant: now,
            reader: None,
            writer: None,
            opener: None,
        }
    }

    fn end_is_due(&self) -> bool {
        self.state == State::Up && self.send_end == SendEnd::Wanted && self.send.is_empty()
    }

    fn owes(&self) -> bool {
        self.owed.open.is_some()
            || self.owed.accept
            || self.owed.window
            || self.owed.reset.is_some()
            || self.end_is_due()
    }

    fn is_sendable(&self) -> bool {
        self.state == State::Up && self.credit > 0 && !self.send.is_empty()
    }

    /// Nothing can happen on it any more, and nobody here wants to know.
    fn is_over(&self) -> bool {
        !self.held
            && !self.owes()
            && match self.state {
                State::Opening | State::Offered => false,
                State::Refused(..) | State::Reset(_) => true,
                State::Up => self.send_end == SendEnd::Sent && self.peer_ended,
            }
    }

    fn wake(&mut self) {
        for waker in [&mut self.reader, &mut self.writer, &mut self.opener] {
            if let Some(waker) = waker.take() {
                waker.wake();
            }
        }
    }
}

enum Control {
    Channel(u32),
    Refuse {
        channel: u32,
        code: RefuseCode,
        text: String,
    },
}

pub struct Mux {
    side: Side,
    channels: HashMap<u32, Entry>,
    /// The highest channel number whose `OPEN` was sent or received.
    opened: u32,
    /// The client: the highest channel number that was given out.
    numbered: u32,
    /// The server: channels that the program has not taken yet.
    offers: VecDeque<u32>,

    control: VecDeque<Control>,
    refusals: usize,
    /// Channels that can send data, one queue for each class.
    ready: [VecDeque<u32>; 2],
    /// Interactive data frames in a row while a bulk frame waited.
    before_bulk: u32,

    /// What is left of [`limits::WINDOW_STORE`].
    store: u32,

    last_heard: Instant,
    last_ping: Option<Instant>,
    ping: bool,
    pings: u64,
    pong: Option<[u8; 8]>,

    bye: Option<ByeCode>,
    bye_sent: bool,
    end: Option<End>,
}

impl Mux {
    pub fn new(side: Side, now: Instant) -> Self {
        Self {
            side,
            channels: HashMap::new(),
            opened: 0,
            numbered: 0,
            offers: VecDeque::new(),
            control: VecDeque::new(),
            refusals: 0,
            ready: Default::default(),
            before_bulk: 0,
            store: limits::WINDOW_STORE,
            last_heard: now,
            last_ping: None,
            ping: false,
            pings: 0,
            pong: None,
            bye: None,
            bye_sent: false,
            end: None,
        }
    }

    // ---- The frames of the other side ------------------------------------

    /// Handles one frame. An `Err` ends the connection, also for a `BYE`.
    pub fn handle(&mut self, frame: Frame<'_>, now: Instant) -> Result<(), End> {
        if let Frame::Bye(code) = frame {
            return Err(End::Bye(ByeCode::from_code(code)));
        }
        // After the own end only the end of the other side still counts.
        if self.end.is_some() {
            return Ok(());
        }
        self.channel_frame(frame, now).map_err(End::Violation)
    }

    fn channel_frame(&mut self, frame: Frame<'_>, now: Instant) -> Result<(), Violation> {
        match frame {
            Frame::Open {
                channel,
                kind,
                window,
                data,
            } => self.on_open(channel, kind, window, data, now)?,
            Frame::Accept { channel, window } => {
                let Some(entry) = self.known(channel)? else {
                    return Ok(());
                };
                match entry.state {
                    State::Opening => {}
                    State::Reset(_) => return Ok(()),
                    _ => return Err(Violation::WrongState),
                }
                entry.credit = first_credit(window)?;
                entry.state = State::Up;
                entry.last_grant = now;
                entry.wake();
            }
            Frame::Refuse {
                channel,
                code,
                text,
            } => {
                let Some(entry) = self.known(channel)? else {
                    return Ok(());
                };
                match entry.state {
                    State::Opening => {}
                    State::Reset(_) => return Ok(()),
                    _ => return Err(Violation::WrongState),
                }
                let text = printable(text);
                self.finish_channel(channel, State::Refused(RefuseCode::from_code(code), text));
            }
            Frame::Data { channel, data } => {
                let Some(entry) = self.known(channel)? else {
                    return Ok(());
                };
                match entry.state {
                    State::Up if !entry.peer_ended => {}
                    State::Reset(_) => return Ok(()),
                    _ => return Err(Violation::WrongState),
                }
                entry.open = entry
                    .open
                    .checked_sub(data.len() as u32)
                    .ok_or(Violation::OverWindow)?;
                if entry.held {
                    entry.received.push(data);
                    if let Some(reader) = entry.reader.take() {
                        reader.wake();
                    }
                } else {
                    // The program let go of the channel after its own end. The
                    // rest of the other side is of no use to it.
                    self.used(channel, now);
                }
            }
            Frame::Window { channel, bytes } => {
                let Some(entry) = self.known(channel)? else {
                    return Ok(());
                };
                match entry.state {
                    State::Up => {}
                    State::Reset(_) => return Ok(()),
                    _ => return Err(Violation::WrongState),
                }
                entry.credit = entry
                    .credit
                    .checked_add(bytes)
                    .filter(|credit| *credit <= limits::MAX_WINDOW)
                    .ok_or(Violation::WindowTooLarge)?;
                self.queue_data(channel);
            }
            Frame::End { channel } => {
                let Some(entry) = self.known(channel)? else {
                    return Ok(());
                };
                match entry.state {
                    State::Up if !entry.peer_ended => {}
                    State::Reset(_) => return Ok(()),
                    _ => return Err(Violation::WrongState),
                }
                entry.peer_ended = true;
                entry.owed.window = false;
                if let Some(reader) = entry.reader.take() {
                    reader.wake();
                }
                self.drop_if_over(channel);
            }
            Frame::Reset { channel, code } => self.on_reset(channel, ResetCode::from_code(code))?,
            // Only the newest one gets an answer, so that a side that sends
            // them without reading makes nothing grow here.
            Frame::Ping(token) => self.pong = Some(token),
            Frame::Pong(_) => {}
            Frame::Bye(_) => unreachable!("handled by the caller"),
        }
        Ok(())
    }

    /// The entry of a channel. `None` for one that is closed already.
    fn known(&mut self, channel: u32) -> Result<Option<&mut Entry>, Violation> {
        if channel > self.opened {
            return Err(Violation::NeverOpened);
        }
        Ok(self.channels.get_mut(&channel))
    }

    fn on_open(
        &mut self,
        channel: u32,
        kind: u16,
        window: u32,
        data: &[u8],
        now: Instant,
    ) -> Result<(), Violation> {
        if self.side == Side::Client {
            return Err(Violation::ServerOpened);
        }
        // Without gaps, so that "never opened" and "closed" stay apart without
        // a list of the closed ones.
        if self.opened.checked_add(1) != Some(channel) {
            return Err(Violation::ChannelNumber);
        }
        // A correct client counts a channel until it has the answer, so it never
        // has more of them on the way than this.
        if self.refusals >= limits::CHANNELS {
            return Err(Violation::TooManyOpens);
        }
        let credit = first_credit(window)?;
        self.opened = channel;
        let kind = Kind::from_code(kind);
        let code = match kind {
            _ if self.channels.len() >= limits::CHANNELS => Some(RefuseCode::TooMany),
            None => Some(RefuseCode::UnknownKind),
            Some(_) => None,
        };
        if let Some(code) = code {
            self.push_refusal(channel, code, String::new());
            return Ok(());
        }
        let kind = kind.expect("an unknown kind was refused");
        let mut entry = Entry::new(kind, State::Offered, false, now);
        entry.credit = credit;
        // Until the program takes the offer, its data waits here.
        entry.received.push(data);
        self.channels.insert(channel, entry);
        self.offers.push_back(channel);
        Ok(())
    }

    fn on_reset(&mut self, channel: u32, code: ResetCode) -> Result<(), Violation> {
        if self.known(channel)?.is_none() {
            // The client gave up before it had the answer. Without this, a
            // correct client could make more than its share of answers wait.
            if self.refusals == 0 {
                return Ok(());
            }
            let before = self.control.len();
            self.control
                .retain(|c| !matches!(c, Control::Refuse { channel: c, .. } if *c == channel));
            self.refusals -= before - self.control.len();
            return Ok(());
        }
        let entry = &self.channels[&channel];
        if matches!(entry.state, State::Reset(_) | State::Refused(..)) {
            return Ok(());
        }
        // This may be the first answer to an `OPEN`: the other program took the
        // channel and let go of it before the `ACCEPT` was out.
        self.offers.retain(|offer| *offer != channel);
        self.finish_channel(channel, State::Reset(ChannelError::ResetByPeer(code)));
        Ok(())
    }

    // ---- The program at this end -----------------------------------------

    /// Opens a channel. [`Self::poll_opened`] has the answer.
    pub fn open(&mut self, kind: Kind, data: &[u8], now: Instant) -> Result<u32, OpenError> {
        if let Some(end) = &self.end {
            return Err(end.clone().into());
        }
        if self.side != Side::Client {
            return Err(OpenError::NotTheClient);
        }
        if data.len() > limits::OPEN_DATA {
            return Err(OpenError::DataTooLong);
        }
        // The second case takes years. A new connection counts from 1 again.
        if self.channels.len() >= limits::CHANNELS || self.numbered == u32::MAX {
            return Err(OpenError::TooMany);
        }
        self.numbered += 1;
        let channel = self.numbered;
        let mut entry = Entry::new(kind, State::Opening, true, now);
        entry.owed.open = Some(data.to_vec());
        self.widen(&mut entry, kind.first_window());
        self.channels.insert(channel, entry);
        self.queue_control(channel);
        Ok(channel)
    }

    pub fn poll_opened(
        &mut self,
        channel: u32,
        cx: &mut Context<'_>,
    ) -> Poll<Result<(), OpenError>> {
        let entry = self.entry(channel);
        match &entry.state {
            State::Up => Poll::Ready(Ok(())),
            State::Refused(code, text) => Poll::Ready(Err(OpenError::Refused {
                code: *code,
                text: text.clone(),
            })),
            State::Reset(error) => Poll::Ready(Err(error.clone().into())),
            State::Opening | State::Offered => match &self.end {
                Some(end) => Poll::Ready(Err(end.clone().into())),
                None => {
                    self.entry(channel).opener = Some(cx.waker().clone());
                    Poll::Pending
                }
            },
        }
    }

    pub fn has_offers(&self) -> bool {
        !self.offers.is_empty()
    }

    /// The next channel that the client opened. The program answers it with
    /// [`Self::accept`] or [`Self::refuse`].
    pub fn next_offer(&mut self) -> Option<Offer> {
        let channel = self.offers.pop_front()?;
        let entry = self.entry(channel);
        entry.held = true;
        let kind = entry.kind;
        let mut data = Vec::new();
        entry
            .received
            .take(usize::MAX, |part| data.extend_from_slice(part));
        Some(Offer {
            channel,
            kind,
            data,
        })
    }

    /// Takes an offer. When the client gave up meanwhile, the channel says so
    /// at its first use.
    pub fn accept(&mut self, channel: u32, now: Instant) {
        let entry = self.entry(channel);
        if entry.state != State::Offered || self.end.is_some() {
            return;
        }
        let mut entry = self.channels.remove(&channel).expect("it was just there");
        entry.state = State::Up;
        entry.owed.accept = true;
        entry.last_grant = now;
        let first = entry.kind.first_window();
        self.widen(&mut entry, first);
        self.channels.insert(channel, entry);
        self.queue_control(channel);
    }

    /// Refuses an offer and lets go of it.
    pub fn refuse(&mut self, channel: u32, code: RefuseCode, text: &str) {
        let entry = self.entry(channel);
        entry.held = false;
        if entry.state == State::Offered {
            self.remove(channel);
            if self.end.is_none() {
                let end = text.floor_char_boundary(limits::REFUSE_TEXT);
                self.push_refusal(channel, code, text[..end].to_owned());
            }
        } else {
            self.drop_if_over(channel);
        }
    }

    /// Reads into `out`. `Ok(0)` is the end of the other side's data.
    pub fn poll_read(
        &mut self,
        channel: u32,
        cx: &mut Context<'_>,
        out: &mut [u8],
        now: Instant,
    ) -> Poll<Result<usize, ChannelError>> {
        let ended = self.end.clone();
        let entry = self.entry(channel);
        if !entry.received.is_empty() {
            let mut at = 0;
            let count = entry.received.take(out.len(), |part| {
                out[at..at + part.len()].copy_from_slice(part);
                at += part.len();
            });
            self.used(channel, now);
            return Poll::Ready(Ok(count));
        }
        if let State::Reset(error) = &entry.state {
            return Poll::Ready(Err(error.clone()));
        }
        if entry.peer_ended || out.is_empty() {
            return Poll::Ready(Ok(0));
        }
        if let Some(end) = ended {
            return Poll::Ready(Err(end.into()));
        }
        entry.reader = Some(cx.waker().clone());
        Poll::Pending
    }

    /// Takes as much of `data` as the channel holds at this time.
    pub fn poll_write(
        &mut self,
        channel: u32,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<Result<usize, ChannelError>> {
        let ended = self.end.clone();
        let entry = self.entry(channel);
        if let State::Reset(error) = &entry.state {
            return Poll::Ready(Err(error.clone()));
        }
        if let Some(end) = ended {
            return Poll::Ready(Err(end.into()));
        }
        if entry.send_end != SendEnd::Open {
            return Poll::Ready(Err(ChannelError::Finished));
        }
        let count = data.len().min(limits::SEND_BUFFER - entry.send.len());
        if count == 0 && !data.is_empty() {
            entry.writer = Some(cx.waker().clone());
            return Poll::Pending;
        }
        entry.send.push(&data[..count]);
        self.queue_data(channel);
        Poll::Ready(Ok(count))
    }

    /// Ends this side's data. What was written before still goes out.
    pub fn finish(&mut self, channel: u32) -> Result<(), ChannelError> {
        let ended = self.end.clone();
        let entry = self.entry(channel);
        if let State::Reset(error) = &entry.state {
            return Err(error.clone());
        }
        if let Some(end) = ended {
            return Err(end.into());
        }
        if entry.send_end == SendEnd::Open {
            entry.send_end = SendEnd::Wanted;
            self.queue_control(channel);
        }
        Ok(())
    }

    /// Ends the channel at once. What waits in it is dropped on both sides.
    pub fn reset(&mut self, channel: u32, code: ResetCode) {
        let ended = self.end.is_some();
        let entry = self.entry(channel);
        if ended || matches!(entry.state, State::Reset(_) | State::Refused(..)) {
            return;
        }
        if entry.state == State::Up && entry.send_end == SendEnd::Sent && entry.peer_ended {
            // Both sides have ended it. The other one may have forgotten it.
            return;
        }
        self.finish_channel(channel, State::Reset(ChannelError::ResetHere(code)));
        self.entry(channel).owed.reset = Some(code);
        self.queue_control(channel);
    }

    /// The program lets go of a channel. When it had ended its data, that data
    /// still goes out, and what the other side sends is dropped. Else the
    /// channel ends at once.
    pub fn release(&mut self, channel: u32, now: Instant) {
        let entry = self.entry(channel);
        match entry.state {
            State::Offered => return self.refuse(channel, RefuseCode::NotAllowed, ""),
            State::Up if entry.send_end != SendEnd::Open => {
                entry.held = false;
                entry.reader = None;
                entry.writer = None;
                entry.received.clear();
                self.used(channel, now);
            }
            _ => {
                self.reset(channel, ResetCode::Cancelled);
                self.entry(channel).held = false;
            }
        }
        self.drop_if_over(channel);
    }

    /// Ends the connection in order. All channels end with it.
    pub fn say_bye(&mut self, code: ByeCode) {
        if self.end.is_none() {
            self.bye = Some(code);
            self.finish_all(End::Here);
        }
    }

    // ---- The next frame --------------------------------------------------

    pub fn has_output(&self) -> bool {
        match self.end {
            Some(_) => self.bye.is_some() && !self.bye_sent,
            None => {
                self.ping
                    || self.pong.is_some()
                    || !self.control.is_empty()
                    || self.ready.iter().any(|queue| !queue.is_empty())
            }
        }
    }

    /// Appends the next frame to `out`, in the order of C18. `false` when
    /// there is none.
    pub fn next_frame(&mut self, out: &mut Vec<u8>) -> bool {
        if self.end.is_some() {
            let Some(code) = self.bye.filter(|_| !self.bye_sent) else {
                return false;
            };
            Frame::Bye(code.code()).encode(out);
            self.bye_sent = true;
            return true;
        }
        if let Some(token) = self.pong.take() {
            Frame::Pong(token).encode(out);
            return true;
        }
        if std::mem::take(&mut self.ping) {
            self.pings += 1;
            Frame::Ping(self.pings.to_le_bytes()).encode(out);
            return true;
        }
        while let Some(control) = self.control.pop_front() {
            match control {
                Control::Refuse {
                    channel,
                    code,
                    text,
                } => {
                    self.refusals -= 1;
                    Frame::Refuse {
                        channel,
                        code: code.code(),
                        text: &text,
                    }
                    .encode(out);
                    return true;
                }
                Control::Channel(channel) => {
                    if self.channel_control(channel, out) {
                        return true;
                    }
                }
            }
        }
        self.next_data(out)
    }

    /// Writes one of the control frames that a channel owes.
    fn channel_control(&mut self, channel: u32, out: &mut Vec<u8>) -> bool {
        let entry = self.entry(channel);
        entry.in_control = false;
        if let Some(data) = entry.owed.open.take() {
            entry.open = entry.window;
            Frame::Open {
                channel,
                kind: entry.kind.code(),
                window: entry.window,
                data: &data,
            }
            .encode(out);
            self.opened = channel;
        } else if let Some(code) = entry.owed.reset.take() {
            Frame::Reset {
                channel,
                code: code.code(),
            }
            .encode(out);
        } else if std::mem::take(&mut entry.owed.accept) {
            entry.open = entry.window;
            Frame::Accept {
                channel,
                window: entry.window,
            }
            .encode(out);
        } else if std::mem::take(&mut entry.owed.window) {
            let bytes = entry.window - entry.open - entry.received.len() as u32;
            if bytes == 0 {
                self.queue_control(channel);
                return false;
            }
            entry.open += bytes;
            Frame::Window { channel, bytes }.encode(out);
        } else if entry.end_is_due() {
            entry.send_end = SendEnd::Sent;
            Frame::End { channel }.encode(out);
        } else {
            return false;
        }
        self.queue_control(channel);
        self.drop_if_over(channel);
        true
    }

    fn next_data(&mut self, out: &mut Vec<u8>) -> bool {
        let [interactive, bulk] = &mut self.ready;
        let bulk_turn = interactive.is_empty() || self.before_bulk + 1 >= limits::BULK_SHARE;
        let channel = if !bulk.is_empty() && bulk_turn {
            self.before_bulk = 0;
            bulk.pop_front()
        } else {
            // Counted only while a bulk frame waits.
            self.before_bulk = if bulk.is_empty() {
                0
            } else {
                self.before_bulk + 1
            };
            interactive.pop_front()
        };
        let Some(channel) = channel else {
            return false;
        };
        let entry = self.entry(channel);
        entry.in_ready = false;
        let count = entry
            .send
            .len()
            .min(entry.credit as usize)
            .min(limits::FRAME_DATA);
        debug_assert!(count > 0, "only a channel that can send is in the queue");
        frame::data_header(out, channel, count);
        entry.send.take(count, |part| out.extend_from_slice(part));
        entry.credit -= count as u32;
        // Not after each frame: a writer that wakes up for more than one is
        // cheaper.
        if entry.send.len() <= limits::SEND_BUFFER / 2
            && let Some(writer) = entry.writer.take()
        {
            writer.wake();
        }
        self.queue_data(channel);
        self.queue_control(channel);
        true
    }

    // ---- Signs of life ---------------------------------------------------

    /// Bytes of the other side have come in, of whatever frame.
    pub fn heard(&mut self, now: Instant) {
        self.last_heard = now;
        self.last_ping = None;
    }

    pub fn last_heard(&self) -> Instant {
        self.last_heard
    }

    /// When [`Self::tick`] has something to do, as far as is known now.
    pub fn deadline(&self) -> Instant {
        let ping = self.last_ping.unwrap_or(self.last_heard) + limits::PING_AFTER;
        ping.min(self.last_heard + limits::DEAD_AFTER)
    }

    /// Asks for a sign of life, or finds that the connection is dead.
    pub fn tick(&mut self, now: Instant) -> Result<(), End> {
        let deadline = self.deadline();
        if now < deadline || self.end.is_some() {
            return Ok(());
        }
        // This side itself stood still, for example in a suspended machine or
        // under a debugger. What the other side sent meanwhile waits in the
        // socket, so its silence is not proved. It gets the time after a
        // `PING` once more.
        if now - deadline > limits::PING_AFTER {
            self.last_heard = now - limits::PING_AFTER;
        } else if now >= self.last_heard + limits::DEAD_AFTER {
            return Err(End::Silent);
        }
        self.last_ping = Some(now);
        self.ping = true;
        Ok(())
    }

    // ---- The end ---------------------------------------------------------

    /// The connection is over. The first reason stays.
    pub fn finish_all(&mut self, end: End) {
        if self.end.is_some() {
            return;
        }
        self.end = Some(end);
        self.control.clear();
        self.refusals = 0;
        self.ready.iter_mut().for_each(VecDeque::clear);
        for channel in self.offers.drain(..) {
            self.channels.remove(&channel);
        }
        self.channels.retain(|_, entry| {
            entry.owed = Owed::default();
            entry.in_control = false;
            entry.in_ready = false;
            entry.send.clear();
            entry.wake();
            if !entry.held {
                self.store += entry.window - limits::BASE_WINDOW;
            }
            entry.held
        });
    }

    pub fn end(&self) -> Option<&End> {
        self.end.as_ref()
    }

    // ---- Small steps -----------------------------------------------------

    fn entry(&mut self, channel: u32) -> &mut Entry {
        self.channels
            .get_mut(&channel)
            .expect("a channel stays in the table while something names it")
    }

    fn push_refusal(&mut self, channel: u32, code: RefuseCode, text: String) {
        self.refusals += 1;
        self.control.push_back(Control::Refuse {
            channel,
            code,
            text,
        });
    }

    fn queue_control(&mut self, channel: u32) {
        let entry = self.entry(channel);
        if !entry.in_control && entry.owes() {
            entry.in_control = true;
            self.control.push_back(Control::Channel(channel));
        }
    }

    fn queue_data(&mut self, channel: u32) {
        let entry = self.entry(channel);
        if !entry.in_ready && entry.is_sendable() {
            entry.in_ready = true;
            let class = entry.kind.class() as usize;
            self.ready[class].push_back(channel);
        }
    }

    /// Makes a window as large as `size`, as far as the store has it.
    fn widen(&mut self, entry: &mut Entry, size: u32) {
        let more = (size - entry.window).min(self.store);
        entry.window += more;
        self.store -= more;
    }

    /// Data of a channel was used up here. Opens its window again when half of
    /// it is used, and makes it larger when that happened fast.
    fn used(&mut self, channel: u32, now: Instant) {
        let store = self.store;
        let entry = self.entry(channel);
        if entry.state != State::Up
            || entry.peer_ended
            || entry.owed.window
            || entry.owed.accept
            || entry.window - entry.open - (entry.received.len() as u32) < entry.window / 2
        {
            return;
        }
        let mut more = 0;
        if now.duration_since(entry.last_grant) < limits::WINDOW_GROWS_WITHIN {
            more = entry
                .window
                .min(limits::MAX_WINDOW - entry.window)
                .min(store);
            entry.window += more;
        }
        entry.last_grant = now;
        entry.owed.window = true;
        self.store -= more;
        self.queue_control(channel);
    }

    /// Brings a channel to its last state and drops what it holds.
    fn finish_channel(&mut self, channel: u32, state: State) {
        let entry = self.entry(channel);
        entry.state = state;
        // An `OPEN` that did not go out yet still has to, so that the numbers
        // have no gap.
        entry.owed = Owed {
            open: entry.owed.open.take(),
            ..Owed::default()
        };
        entry.send.clear();
        entry.received.clear();
        entry.wake();
        let extra = entry.window - limits::BASE_WINDOW;
        entry.window = limits::BASE_WINDOW;
        entry.open = 0;
        self.store += extra;
        self.unqueue(channel);
        self.queue_control(channel);
        self.drop_if_over(channel);
    }

    /// Takes a channel out of the queues for sending. One that still owes its
    /// `OPEN` keeps its place, because the numbers have to go out in order.
    fn unqueue(&mut self, channel: u32) {
        let entry = self.entry(channel);
        let class = entry.kind.class() as usize;
        let in_ready = std::mem::take(&mut entry.in_ready);
        let in_control = entry.owed.open.is_none() && std::mem::take(&mut entry.in_control);
        if in_ready {
            self.ready[class].retain(|c| *c != channel);
        }
        if in_control {
            self.control
                .retain(|c| !matches!(c, Control::Channel(c) if *c == channel));
        }
    }

    fn drop_if_over(&mut self, channel: u32) {
        let ended = self.end.is_some();
        if self
            .channels
            .get(&channel)
            .is_some_and(|entry| entry.is_over() || (ended && !entry.held))
        {
            self.remove(channel);
        }
    }

    fn remove(&mut self, channel: u32) {
        self.unqueue(channel);
        if let Some(entry) = self.channels.remove(&channel) {
            self.store += entry.window - limits::BASE_WINDOW;
        }
    }

    #[cfg(any(test, fuzzing))]
    pub fn channels(&self) -> usize {
        self.channels.len()
    }

    /// The bounds of this module, for the tests and the fuzz target.
    #[cfg(any(test, fuzzing))]
    pub fn check(&self) {
        assert!(self.channels.len() <= limits::CHANNELS);
        assert!(self.refusals <= 2 * limits::CHANNELS);
        assert!(self.offers.len() <= self.channels.len());
        let extra: u64 = self
            .channels
            .values()
            .map(|e| u64::from(e.window - limits::BASE_WINDOW))
            .sum();
        assert_eq!(
            extra + u64::from(self.store),
            u64::from(limits::WINDOW_STORE),
            "the store lost or gained something"
        );
        for (channel, entry) in &self.channels {
            assert!(entry.window <= limits::MAX_WINDOW);
            if entry.state != State::Offered {
                assert!(
                    entry.open as usize + entry.received.len() <= entry.window as usize,
                    "more data than the window"
                );
            }
            assert!(entry.received.len() <= limits::MAX_WINDOW as usize);
            assert!(entry.send.len() <= limits::SEND_BUFFER);
            assert!(!entry.is_over(), "a channel that is over was kept");
            if self.end.is_none() {
                assert!(entry.in_control || !entry.owes(), "control of {channel}");
                assert_eq!(entry.in_ready, entry.is_sendable(), "data of {channel}");
            }
        }
        let queued = self.channels.values().filter(|e| e.in_control).count();
        assert_eq!(self.control.len(), self.refusals + queued);
        let ready = self.channels.values().filter(|e| e.in_ready).count();
        assert_eq!(self.ready.iter().map(VecDeque::len).sum::<usize>(), ready);
    }
}

fn first_credit(window: u32) -> Result<u32, Violation> {
    if window > limits::MAX_WINDOW {
        return Err(Violation::WindowTooLarge);
    }
    Ok(window)
}

/// A text of the other side, safe to print: control characters could move the
/// cursor of a terminal or rewrite lines.
pub fn printable(text: &str) -> String {
    text.replace(|c: char| c.is_control(), "\u{fffd}")
}
