//! The SMC of the Apple M1 (phase asahi N15, card Z12): the coprocessor
//! that holds the keys of the machine, behind its ASC (`asc.rs`) at
//! `smc@23e400000` with its mailbox at `mbox@23e408000`, and its SRAM at
//! `0x2_3fe0_0000` (the `sram` of the Linux node). No firmware runs (D1):
//! the SMC is a table of keys in Rust on its RTKit endpoint 0x20.
//!
//! Sources: W4, Linux's `mfd/macsmc.c` and `include/linux/mfd/macsmc.h`
//! (the messages of endpoint 0x20 and their fields, the shared buffer in
//! SRAM that `INITIALIZE` answers with, data of up to four bytes in the
//! answer and more in the buffer, the key info of six bytes, the key by
//! index answered byte-swapped, the flags of a key), `power/reset/
//! macsmc-reboot.c` (the key `MBSE` and its actions, the shutdown flag
//! that makes `off1` stay off), `gpio/gpio-macsmc.c` (the keys `gP00` and
//! on and their commands), and at v7.3.7 `rtc/rtc-macsmc.c` (the key
//! `CLKM`) and `hwmon/macsmc-hwmon.c` with `hwmon-common.dtsi`,
//! `hwmon-mini.dtsi` and `hwmon-fan.dtsi` (the sensors of the Mac mini and
//! their types). Read for facts, nothing copied.
//!
//! The keys are those that Linux reads and writes (D7, X2), and three more
//! that Linux does not use, for macOS 27.3.1 (the second table):
//!
//! | Key | Type | Size | What |
//! |---|---|---|---|
//! | `#KEY` | `ui32` | 4 | The count of keys, big-endian. |
//! | `CLKM` | `hex_` | 6 | The PMIC's RTC counter (`pmic.rs`). |
//! | `MBSE` | `hex_` | 4 | The power action: `off1` powers off when the PMIC's shutdown flag is set and resets the machine when it is not, `phra` resets it; the warnings (`offw`, `rest`, `slpw`) and the rest are kept and do nothing. |
//! | `NTAP` | `flag` | 1 | Whether the SMC may notify: kept (it never notifies). |
//! | `gP00` to `gP0f` | `ui32` | 4 | The SMC's GPIOs, outputs at 0. |
//! | `F0Ac`, `F0Mn`, `F0Mx`, `F0Tg` | `flt ` | 4 | The fan: its speed, minimum, maximum and target. |
//! | `F0Md` | `ui8 ` | 1 | The fan's mode. |
//! | `zVML` | `ui8 ` | 1 | vmlab-hv's own last key, after the GPIOs: the GPIO driver walks the keys by index past `gP0f` until one sorts after `gPff`, and fails its probe at an index the SMC lacks. A real SMC has many keys after its GPIOs. |
//! | `PSTR`, `PDTR`, `PMVR`, `TH0x`, `VD0R`, `ID0R`, `TW0P` | `flt ` | 4 | The sensors of the Mac mini. |
//!
//! Marks: E by Linux for each key of this table (the RTC, the reboot driver, the
//! GPIO driver's probe and the sensors of the hwmon driver). D: the type
//! codes of `CLKM`, `MBSE` and the GPIOs, the values of the sensors, the
//! GPIOs' count and state, the name of `zVML`, the error code of a refused message (0x84,
//! which Linux only tests for 0), and that `MBSE` acts as the write
//! arrives.
//!
//! **Under the 13.5 kernel of macOS** (MC7c, card #2789, a trace of that
//! kernel on this model): its client boots RTKit in another order than
//! Linux (the system endpoints start before the first page of the
//! endpoint map is answered), sends `INITIALIZE`, and asks for the info of
//! about 60 keys, most of them keys of a battery, a charger and a lid.
//! This SMC is a Mac mini's and lacks them: each gets the error answer
//! (K2 of the design, KX1) and a line at the debug level with the key's
//! name. The PMU driver below the SMC's nub asks for the info of `MBSE`
//! and registers the kernel's restart routine, which writes `rest` and
//! then `phra`. Of the GPIO commands the client also sends command 0 with
//! a field in bits 23:16 (`CMD_ACTION` of gpio-macsmc.c, which no open
//! driver sends), the read of the interrupt mode (command 6) and the
//! interrupt enable (command 4): the SMC acts on none of them, each is
//! refused with a warning (KX1's third answer).
//!
//! **Under the 27.3.1 kernel of macOS** (G1863, card #3408) the SMC has
//! three more keys. None of them comes from Linux:
//!
//! | Key | Type | Size | What |
//! |---|---|---|---|
//! | `aDC#` | `ui32` | 4 | The count of measuring channels, little-endian: 1. |
//! | `aDC?` | `ui32` | 4 | The description of a channel: a message that writes the channel's number and reads the number of the key that holds its value. |
//! | `TP8d` | `ioft` | 8 | The value of channel 0, a temperature of the PMU. |
//!
//! Marks of these three. TR, boots of that kernel on this model: the
//! client reads `aDC#`, asks `aDC?` for channel 0, asks for the info of the
//! key that our answer names, and then reads that key again and again.
//! With these answers the clock service of that release starts, and the
//! window server, which waits for it, goes on. TR too: the kernel needs the
//! name `TP8d`. One boot with this name goes on (`c3408f1`), and one boot
//! with a name of our own in its place stops (`c3408p1`): the guest asks for
//! the info of that key, never reads it, and its clock service finds no
//! sensor. No boot shows which channel of a real SMC has this key. D: that
//! there is one channel, the types of `aDC#` and `aDC?`, and the value of
//! `TP8d`. The type `ioft` is one of the two types of a sensor that Linux's
//! hwmon driver knows.

use std::collections::BTreeMap;
use std::sync::Arc;

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::apple::pmic::Pmic;
use crate::apple::rtkit::Rtkit;
use crate::{BusDevice, DeviceError, Resettable, Snapshot};

/// The SMC's endpoint.
pub const ENDPOINT: u8 = 0x20;

/// The SRAM: its size (the Linux node's `sram`), the shared buffer of the
/// keys at its start (Linux assumes 0x1000 bytes) and the buffers of the
/// service endpoints after it (vmlab-hv's own places, mark D).
pub const SRAM_SIZE: u64 = 0x10_0000;
pub const SHMEM: u64 = 0;
pub const SHMEM_SIZE: usize = 0x1000;
pub const SERVICE_BUFFERS: u64 = 0x1000;

/// The messages of the endpoint, in bits 7:0.
pub const MSG_READ_KEY: u8 = 0x10;
pub const MSG_WRITE_KEY: u8 = 0x11;
pub const MSG_GET_KEY_BY_INDEX: u8 = 0x12;
pub const MSG_GET_KEY_INFO: u8 = 0x13;
pub const MSG_INITIALIZE: u8 = 0x17;
pub const MSG_NOTIFICATION: u8 = 0x18;
pub const MSG_RW_KEY: u8 = 0x20;

/// The answer to a message that the SMC refuses (mark D).
pub const RESULT_ERROR: u8 = 0x84;

/// The flags of a key.
pub const READABLE: u8 = 1 << 7;
pub const WRITABLE: u8 = 1 << 6;

/// The commands of a GPIO key, in bits 31:24 of the word written.
pub const GPIO_CMD_OUTPUT: u32 = 1 << 24;
pub const GPIO_CMD_INPUT: u32 = 2 << 24;
pub const GPIO_CMD_PINMODE: u32 = 3 << 24;
pub const GPIO_MODE_OUTPUT: u32 = 1;
pub const GPIO_MODE_VALUE_1: u32 = 2;
/// How many GPIO keys the SMC has.
pub const GPIOS: u8 = 16;

/// What `MBSE` asks of the machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    PowerOff,
    Reset,
}

/// A key as a number, the first character in the high byte, as Linux's
/// `SMC_KEY` makes it.
pub fn key(name: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*name)
}

/// Why the SMC refuses a message. Each gets [`RESULT_ERROR`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Refusal {
    /// The SMC has no key of this name or at this index.
    NoKey,
    /// The key is not readable, or not writable.
    Access,
    /// The size of the data is not the key's.
    Size,
    /// A command of a GPIO key that the SMC does not know, a measuring
    /// channel that it lacks, or a write and read in one message on a key
    /// that takes none.
    Command,
    /// A kind of message that the SMC does not know.
    Message,
}

/// The name of a key number for a log line: its four characters, or the
/// number where one is not printable.
fn key_name(number: u32) -> String {
    let bytes = number.to_be_bytes();
    if bytes.iter().all(|byte| byte.is_ascii_graphic()) {
        String::from_utf8_lossy(&bytes).into_owned()
    } else {
        format!("{number:#x}")
    }
}

/// What a key's value is.
#[derive(Clone, Copy, Debug)]
enum Value {
    /// The count of keys.
    Count,
    /// The RTC counter of the PMIC.
    Clock,
    /// A GPIO.
    Gpio(u8),
    /// The description of a measuring channel, which `RW_KEY` alone asks.
    Channel,
    /// Bytes that a write changes, with their first value.
    Stored(&'static [u8]),
}

#[derive(Clone, Copy, Debug)]
struct KeyDef {
    name: [u8; 4],
    kind: [u8; 4],
    size: u8,
    flags: u8,
    value: Value,
}

const fn float(value: f32) -> [u8; 4] {
    value.to_bits().to_le_bytes()
}

/// The values of the sensors: vmlab-hv's own (mark D), each a little-endian
/// float as Linux's `apple_smc_read_u32` takes it.
const TW0P: [u8; 4] = float(42.0);
const PSTR: [u8; 4] = float(6.5);
const PDTR: [u8; 4] = float(7.0);
const PMVR: [u8; 4] = float(1.5);
const TH0X: [u8; 4] = float(38.0);
const VD0R: [u8; 4] = float(230.0);
const ID0R: [u8; 4] = float(0.03);
const F0AC: [u8; 4] = float(1700.0);
const F0MN: [u8; 4] = float(1700.0);
const F0MX: [u8; 4] = float(4000.0);
const F0TG: [u8; 4] = float(1700.0);
/// 35 degrees as `ioft`: little-endian, with 16 bits after the point.
const TP8D: [u8; 8] = (35u64 << 16).to_le_bytes();

/// The measuring channels: each is the key that holds its value.
const CHANNELS: [[u8; 4]; 1] = [*b"TP8d"];
const CHANNEL_COUNT: [u8; 4] = (CHANNELS.len() as u32).to_le_bytes();

/// Every key, in no order: [`keys`] sorts them.
const KEYS: &[KeyDef] = &[
    KeyDef {
        name: *b"#KEY",
        kind: *b"ui32",
        size: 4,
        flags: READABLE,
        value: Value::Count,
    },
    KeyDef {
        name: *b"CLKM",
        kind: *b"hex_",
        size: 6,
        flags: READABLE,
        value: Value::Clock,
    },
    KeyDef {
        name: *b"MBSE",
        kind: *b"hex_",
        size: 4,
        flags: READABLE | WRITABLE,
        value: Value::Stored(&[0; 4]),
    },
    KeyDef {
        name: *b"NTAP",
        kind: *b"flag",
        size: 1,
        flags: READABLE | WRITABLE,
        value: Value::Stored(&[0]),
    },
    KeyDef {
        name: *b"aDC#",
        kind: *b"ui32",
        size: 4,
        flags: READABLE,
        value: Value::Stored(&CHANNEL_COUNT),
    },
    KeyDef {
        name: *b"aDC?",
        kind: *b"ui32",
        size: 4,
        flags: READABLE | WRITABLE,
        value: Value::Channel,
    },
    KeyDef {
        name: *b"TP8d",
        kind: *b"ioft",
        size: 8,
        flags: READABLE,
        value: Value::Stored(&TP8D),
    },
    sensor(*b"TW0P", &TW0P, 0),
    sensor(*b"PSTR", &PSTR, 0),
    sensor(*b"PDTR", &PDTR, 0),
    sensor(*b"PMVR", &PMVR, 0),
    sensor(*b"TH0x", &TH0X, 0),
    sensor(*b"VD0R", &VD0R, 0),
    sensor(*b"ID0R", &ID0R, 0),
    sensor(*b"F0Ac", &F0AC, 0),
    sensor(*b"F0Mn", &F0MN, 0),
    sensor(*b"F0Mx", &F0MX, 0),
    sensor(*b"F0Tg", &F0TG, WRITABLE),
    KeyDef {
        name: *b"F0Md",
        kind: *b"ui8 ",
        size: 1,
        flags: READABLE | WRITABLE,
        value: Value::Stored(&[0]),
    },
    KeyDef {
        name: *b"zVML",
        kind: *b"ui8 ",
        size: 1,
        flags: READABLE,
        value: Value::Stored(&[0]),
    },
];

const fn sensor(name: [u8; 4], value: &'static [u8; 4], flags: u8) -> KeyDef {
    KeyDef {
        name,
        kind: *b"flt ",
        size: 4,
        flags: READABLE | flags,
        value: Value::Stored(value),
    }
}

const HEX: &[u8; 16] = b"0123456789abcdef";

/// Every key of the SMC in the order of their numbers, which is the order
/// of `GET_KEY_BY_INDEX` that the GPIO driver searches.
fn keys() -> Vec<KeyDef> {
    let mut keys: Vec<KeyDef> = KEYS.to_vec();
    keys.extend((0..GPIOS).map(|n| KeyDef {
        name: [
            b'g',
            b'P',
            HEX[usize::from(n >> 4)],
            HEX[usize::from(n & 0xf)],
        ],
        kind: *b"ui32",
        size: 4,
        flags: READABLE | WRITABLE,
        value: Value::Gpio(n),
    }));
    keys.sort_by_key(|def| key(&def.name));
    keys
}

/// A GPIO: whether it is an output, and its level. Each starts as an
/// output at 0 (mark D).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Gpio {
    pub output: bool,
    pub level: bool,
}

impl Default for Gpio {
    fn default() -> Self {
        Self {
            output: true,
            level: false,
        }
    }
}

/// What a snapshot keeps of the SMC.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct SmcState {
    /// Whether the AP sent `INITIALIZE`.
    pub initialized: bool,
    /// The values of the keys that a write changed, by name.
    pub values: BTreeMap<String, Vec<u8>>,
    pub gpios: BTreeMap<u8, Gpio>,
    /// What `MBSE` asked of the machine and it did not take yet.
    pub action: Option<Action>,
}

/// The SMC's SRAM, which the guest maps and the SMC reads and writes.
#[derive(Clone)]
pub struct Sram(Arc<Mutex<Vec<u8>>>);

impl Default for Sram {
    fn default() -> Self {
        Self(Arc::new(Mutex::new(vec![0; SRAM_SIZE as usize])))
    }
}

impl Sram {
    pub fn read(&self, offset: u64, len: usize) -> Vec<u8> {
        let sram = self.0.lock();
        let from = (offset as usize).min(sram.len());
        let to = (from + len).min(sram.len());
        let mut bytes = sram[from..to].to_vec();
        bytes.resize(len, 0);
        bytes
    }

    pub fn write(&self, offset: u64, bytes: &[u8]) -> bool {
        let mut sram = self.0.lock();
        let from = offset as usize;
        let Some(to) = from.checked_add(bytes.len()).filter(|to| *to <= sram.len()) else {
            return false;
        };
        sram[from..to].copy_from_slice(bytes);
        true
    }
}

/// The SRAM as a device of the bus, with the key `id` for its snapshot
/// section.
pub struct SramWindow {
    sram: Sram,
    id: String,
}

impl SramWindow {
    pub fn new(id: impl Into<String>, sram: Sram) -> Self {
        Self {
            sram,
            id: id.into(),
        }
    }
}

impl BusDevice for SramWindow {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        data.copy_from_slice(&self.sram.read(offset, data.len()));
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        self.sram.write(offset, data);
    }
}

/// The SMC's firmware starts again: its SRAM is volatile.
impl Resettable for SramWindow {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.sram.0.lock().fill(0);
        Ok(())
    }
}

/// The pages of the SRAM that are not 0.
impl Snapshot for SramWindow {
    fn state_id(&self) -> String {
        self.id.clone()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        let sram = self.sram.0.lock();
        let pages: BTreeMap<usize, Vec<u8>> = sram
            .chunks(0x1000)
            .enumerate()
            .filter(|(_, page)| page.iter().any(|byte| *byte != 0))
            .map(|(n, page)| (n, page.to_vec()))
            .collect();
        super::save_json(&self.id, &pages)
    }

    fn restore_state(&mut self, state: &[u8]) -> Result<(), DeviceError> {
        let pages: BTreeMap<usize, Vec<u8>> = super::load_json(&self.id, state)?;
        let mut sram = self.sram.0.lock();
        sram.fill(0);
        for (n, page) in pages {
            let from = n * 0x1000;
            let to = (from + page.len()).min(sram.len());
            if from < to {
                sram[from..to].copy_from_slice(&page[..to - from]);
            }
        }
        Ok(())
    }
}

/// The SMC's function: its keys on endpoint 0x20.
pub struct Smc {
    state: SmcState,
    keys: Vec<KeyDef>,
    sram: Sram,
    /// The SRAM's guest physical address.
    sram_base: u64,
    pmic: Arc<Mutex<Pmic>>,
}

/// A message of the SMC's endpoint, as Linux packs it.
fn fields(msg: u64) -> (u8, u64, usize, usize, u32) {
    (
        msg as u8,
        (msg >> 12) & 0xf,
        ((msg >> 16) & 0xff) as usize,
        ((msg >> 24) & 0xff) as usize,
        (msg >> 32) as u32,
    )
}

impl Smc {
    /// The SMC with its SRAM at `sram_base` and the PMIC whose RTC and
    /// shutdown flag it reads.
    pub fn new(sram: Sram, sram_base: u64, pmic: Arc<Mutex<Pmic>>) -> Self {
        Self {
            state: SmcState::default(),
            keys: keys(),
            sram,
            sram_base,
            pmic,
        }
    }

    /// Where the service endpoints' buffers start, for RTKit.
    pub fn service_buffers(&self) -> u64 {
        self.sram_base + SERVICE_BUFFERS
    }

    pub fn state(&self) -> &SmcState {
        &self.state
    }

    /// What `MBSE` asked of the machine, once.
    pub fn take_action(&mut self) -> Option<Action> {
        self.state.action.take()
    }

    /// The firmware starts again.
    pub fn reset(&mut self) {
        self.state = SmcState::default();
    }

    pub fn save(&self) -> SmcState {
        self.state.clone()
    }

    pub fn restore(&mut self, state: SmcState) {
        self.state = state;
    }

    fn find(&self, number: u32) -> Option<KeyDef> {
        self.keys
            .iter()
            .find(|def| key(&def.name) == number)
            .copied()
    }

    /// A message of the AP to the endpoint: the answer goes out through
    /// `rtkit`.
    pub fn receive(&mut self, rtkit: &mut Rtkit, msg: u64) {
        let (kind, id, size, wsize, data) = fields(msg);
        if kind == MSG_INITIALIZE {
            // The answer is the address of the shared buffer, alone.
            self.state.initialized = true;
            rtkit.send_app(ENDPOINT, self.sram_base + SHMEM);
            return;
        }
        let written = match kind {
            MSG_WRITE_KEY => self.sram.read(SHMEM, size),
            MSG_RW_KEY => self.sram.read(SHMEM, wsize),
            _ => Vec::new(),
        };
        let answer = match kind {
            MSG_READ_KEY => self.read_key(data, size),
            MSG_WRITE_KEY => self.write_key(data, &written).map(|()| (size, 0)),
            MSG_RW_KEY => self.rw_key(data, &written, size),
            MSG_GET_KEY_BY_INDEX => self
                .keys
                .get(data as usize)
                .map(|def| (0, u32::from_le_bytes(def.name)))
                .ok_or(Refusal::NoKey),
            MSG_GET_KEY_INFO => self
                .find(data)
                .map(|def| {
                    let mut info = vec![def.size];
                    info.extend_from_slice(&def.kind);
                    info.push(def.flags);
                    self.sram.write(SHMEM, &info);
                    (0, 0)
                })
                .ok_or(Refusal::NoKey),
            _ => Err(Refusal::Message),
        };
        // The key of a message by index is a number, not a name.
        let name = match kind {
            MSG_GET_KEY_BY_INDEX => format!("index {data}"),
            _ => key_name(data),
        };
        let reply = match answer {
            Ok((size, data)) => {
                log::trace!("smc: message {kind:#x} of {name}: {written:x?} answered");
                (id << 12) | ((size as u64 & 0xff) << 16) | (u64::from(data) << 32)
            }
            // A key that the SMC lacks: the answer that Apple's driver
            // gets for most of what it asks (K2), so not a warning.
            Err(Refusal::NoKey) => {
                log::debug!("smc: message {kind:#x} of {name}: no such key");
                (id << 12) | u64::from(RESULT_ERROR)
            }
            Err(refusal) => {
                log::warn!("smc: message {msg:#x} of {name} refused ({refusal:?}): {written:x?}");
                (id << 12) | u64::from(RESULT_ERROR)
            }
        };
        rtkit.send_app(ENDPOINT, reply);
    }

    /// The value of a key.
    fn value(&self, def: &KeyDef) -> Vec<u8> {
        match def.value {
            Value::Count => (self.keys.len() as u32).to_be_bytes().to_vec(),
            Value::Clock => {
                self.pmic.lock().rtc_counter().to_le_bytes()[..usize::from(def.size)].to_vec()
            }
            Value::Gpio(n) => {
                let gpio = self.state.gpios.get(&n).copied().unwrap_or_default();
                u32::from(gpio.level).to_le_bytes().to_vec()
            }
            Value::Channel => vec![0; usize::from(def.size)],
            Value::Stored(first) => self
                .state
                .values
                .get(&String::from_utf8_lossy(&def.name).into_owned())
                .cloned()
                .unwrap_or_else(|| first.to_vec()),
        }
    }

    /// A read of `size` bytes: up to four in the answer, more in the
    /// shared buffer. The answer's size is the key's.
    fn read_key(&self, number: u32, size: usize) -> Result<(usize, u32), Refusal> {
        let def = self.find(number).ok_or(Refusal::NoKey)?;
        if def.flags & READABLE == 0 {
            return Err(Refusal::Access);
        }
        let mut value = self.value(&def);
        value.resize(size.max(value.len()), 0);
        Ok((usize::from(def.size), self.answer(&value[..size])))
    }

    fn answer(&self, bytes: &[u8]) -> u32 {
        if bytes.len() <= 4 {
            let mut word = [0u8; 4];
            word[..bytes.len()].copy_from_slice(bytes);
            u32::from_le_bytes(word)
        } else {
            self.sram.write(SHMEM, bytes);
            0
        }
    }

    fn write_key(&mut self, number: u32, bytes: &[u8]) -> Result<(), Refusal> {
        let def = self.find(number).ok_or(Refusal::NoKey)?;
        if def.flags & WRITABLE == 0 {
            return Err(Refusal::Access);
        }
        if bytes.len() != usize::from(def.size) {
            return Err(Refusal::Size);
        }
        match def.value {
            Value::Gpio(n) => {
                let word = u32::from_le_bytes(bytes.try_into().map_err(|_| Refusal::Size)?);
                if word & 0xff00_0000 != GPIO_CMD_OUTPUT {
                    return Err(Refusal::Command);
                }
                self.state.gpios.insert(
                    n,
                    Gpio {
                        output: true,
                        level: word & 1 != 0,
                    },
                );
            }
            Value::Stored(_) => {
                self.state.values.insert(
                    String::from_utf8_lossy(&def.name).into_owned(),
                    bytes.to_vec(),
                );
                if &def.name == b"MBSE" {
                    self.mbse(bytes);
                }
            }
            Value::Count | Value::Clock | Value::Channel => return Err(Refusal::Access),
        }
        Ok(())
    }

    /// `MBSE`: the action, a four-character code written as a
    /// little-endian word of its `SMC_KEY` number.
    fn mbse(&mut self, bytes: &[u8]) {
        let word = u32::from_le_bytes(bytes.try_into().unwrap_or_default());
        let code = word.to_be_bytes();
        let name = String::from_utf8_lossy(&code).into_owned();
        let action = match &code {
            b"off1" if self.pmic.lock().shutdown_flag() => Some(Action::PowerOff),
            b"off1" | b"phra" => Some(Action::Reset),
            _ => None,
        };
        match action {
            Some(action) => log::info!("smc: MBSE = {name}: {action:?}"),
            None => log::info!("smc: MBSE = {name}"),
        }
        if action.is_some() {
            self.state.action = action;
        }
    }

    /// A write and a read in one message: the GPIOs' commands, and the
    /// description of a measuring channel.
    fn rw_key(&mut self, number: u32, bytes: &[u8], size: usize) -> Result<(usize, u32), Refusal> {
        let def = self.find(number).ok_or(Refusal::NoKey)?;
        if !matches!(def.value, Value::Gpio(_) | Value::Channel) {
            return Err(Refusal::Command);
        }
        let word = u32::from_le_bytes(bytes.try_into().map_err(|_| Refusal::Size)?);
        let Value::Gpio(n) = def.value else {
            let name = CHANNELS.get(word as usize).ok_or(Refusal::Command)?;
            return match size {
                4 => Ok((4, key(name))),
                _ => Err(Refusal::Size),
            };
        };
        let gpio = self.state.gpios.get(&n).copied().unwrap_or_default();
        let value = match word & 0xff00_0000 {
            GPIO_CMD_PINMODE => {
                (u32::from(gpio.output) * GPIO_MODE_OUTPUT)
                    | (u32::from(gpio.level) * GPIO_MODE_VALUE_1)
            }
            GPIO_CMD_OUTPUT | GPIO_CMD_INPUT => u32::from(gpio.level),
            _ => return Err(Refusal::Command),
        };
        if size != 4 {
            return Err(Refusal::Size);
        }
        Ok((4, value))
    }
}

#[cfg(test)]
mod tests;
