//! The USB type C port controller of the Apple M1 (phase asahi N16, card
//! Z13): `apple,cd321x` in the Linux tree, a TI TPS6598x with Apple's
//! firmware. The J274 has two, `usb-pd@38` and `usb-pd@3f` on the first
//! I2C bus, one for each type C port; m1n1 calls them `hpm0` and `hpm1`.
//!
//! Sources: W4, Linux's `drivers/usb/typec/tipd/core.c` and `tps6598x.h`
//! (the register numbers and the bits of the status, power status, data
//! status and events, the block protocol in which the first byte of a read
//! is the length of the register, the 4CC commands through `CMD1` and
//! `DATA1` with `!CMD` for an unknown one, `SSPS` and the system power
//! state, the Apple event bits, what the probe of a `cd321x` reads) and the
//! nodes of `t8103-jxxx.dtsi`; W2, m1n1 v1.9.9 (`src/tps6598x.c`: the same
//! commands, the nine bytes of the event, mask and clear registers of the
//! CD3218B12, `SSPS` to state 0 at its start and the masks it saves,
//! clears and gives back; `src/usb.c`). Read for facts, nothing copied.
//!
//! What the model does:
//!
//! - A register is a block of bytes with a length. A read starts with the
//!   length and then gives the bytes, and zeros after them; a register
//!   that the model does not have has length 0. A write is the register
//!   number, the count, then the bytes.
//! - `VID` reads TI's vendor number 0x0451 (mark D: Linux checks that it is
//!   not 0) and `MODE` reads `APP `: the application firmware runs, so
//!   neither driver loads a patch.
//! - A write of `CMD1` runs the command at once: `CMD1` reads 0 after it
//!   and the first byte of `DATA1` is the result, 0 for success. `SSPS`
//!   sets the system power state to the first byte of `DATA1` (0, 3, 4 or
//!   5). Every other command leaves `!CMD` in `CMD1`, as the controller
//!   answers one that it does not know (mark D: no guest of this card sends
//!   another).
//! - The system power state is 3 at power-on (mark D for the value): the
//!   controller comes up in a low-power state, and the boot loader takes it
//!   to 0 (the `SSPS` of m1n1 and of Linux's probe, W4).
//! - A device is attached to each port at power-on: the status has the
//!   plug, the connection without Ra, the port as the power source and the
//!   data host; the power status has the connection on type C current;
//!   the data status a USB 2 data connection with the port as host. There
//!   is no power delivery contract, so neither driver reads the partner's
//!   identity. The system configuration is a dual-role port with data role
//!   swap (`DRP_DFP_DRD`).
//! - The events at power-on are the plug event and the three status
//!   updates (mark D: what a controller raises as it boots with a device in
//!   the port). A write of the clear register clears the bits it has; the
//!   mask register stores what is written. The interrupt
//!   ([`Cd321x::interrupt`]) is an event under its mask; the machine wires
//!   it to nothing yet, as the pin controller has no interrupt model, and
//!   Linux finds the device at its probe.

use serde::{Deserialize, Serialize};

use super::i2c::I2cTarget;
use crate::{DeviceError, Resettable, Snapshot};

/// The registers (W4).
pub const VID: u8 = 0x00;
pub const MODE: u8 = 0x03;
pub const CMD1: u8 = 0x08;
pub const DATA1: u8 = 0x09;
pub const VERSION: u8 = 0x0f;
pub const INT_EVENT1: u8 = 0x14;
pub const INT_MASK1: u8 = 0x16;
pub const INT_CLEAR1: u8 = 0x18;
pub const STATUS: u8 = 0x1a;
pub const SYSTEM_POWER_STATE: u8 = 0x20;
pub const SYSTEM_CONF: u8 = 0x28;
pub const POWER_STATUS: u8 = 0x3f;
pub const RX_IDENTITY_SOP: u8 = 0x48;
pub const DATA_STATUS: u8 = 0x5f;

/// The length of the event, mask and clear registers of the CD3218B12.
pub const IRQ_WIDTH: usize = 9;

/// TI's USB vendor number.
pub const TI_VID: u32 = 0x0451;

/// `!CMD`: what `CMD1` reads after a command that the controller does not
/// know.
pub const INVALID_CMD: [u8; 4] = *b"!CMD";

/// The bits of the status (W4).
pub const STATUS_PLUG_PRESENT: u32 = 1 << 0;
pub const STATUS_CONN_STATE_CONN_NO_R_A: u32 = 6 << 1;
pub const STATUS_PORTROLE_SOURCE: u32 = 1 << 5;
pub const STATUS_DATAROLE_HOST: u32 = 1 << 6;
pub const STATUS_VBUS_5V: u32 = 1 << 20;

/// The bits of the power status and the data status.
pub const POWER_STATUS_CONNECTION: u16 = 1 << 0;
pub const DATA_STATUS_DATA_CONNECTION: u32 = 1 << 0;
pub const DATA_STATUS_USB2_CONNECTION: u32 = 1 << 4;

/// The port information of the system configuration: dual role, data
/// role swap, as the downstream port.
pub const PORTINFO_DRP_DFP_DRD: u32 = 5;

/// The Apple event bits (W4).
pub const EVENT_PLUG: u64 = 1 << 1;
pub const EVENT_STATUS_UPDATE: u64 = 1 << 8;
pub const EVENT_POWER_STATUS_UPDATE: u64 = 1 << 9;
pub const EVENT_DATA_STATUS_UPDATE: u64 = 1 << 10;

/// The system power state at power-on.
pub const POWER_STATE_AT_RESET: u8 = 3;

/// The status of the attached device.
pub const ATTACHED_STATUS: u32 = STATUS_PLUG_PRESENT
    | STATUS_CONN_STATE_CONN_NO_R_A
    | STATUS_PORTROLE_SOURCE
    | STATUS_DATAROLE_HOST
    | STATUS_VBUS_5V;

/// What the transfer under way does.
#[derive(Clone, Default, Serialize, Deserialize)]
enum Phase {
    /// No transfer, or one that is not addressed to this controller.
    #[default]
    Idle,
    /// A write: its bytes so far.
    Write(Vec<u8>),
    /// A read: the register, and the next byte to give (0 is the length).
    Read { register: u8, at: usize },
}

#[derive(Clone, Serialize, Deserialize)]
struct State {
    power_state: u8,
    cmd1: [u8; 4],
    data1: Vec<u8>,
    events: [u8; IRQ_WIDTH],
    mask: [u8; IRQ_WIDTH],
    /// The register that the last write named: a read without a write
    /// before it reads that one.
    pointer: u8,
    phase: Phase,
}

impl State {
    fn power_on() -> Self {
        let events =
            EVENT_PLUG | EVENT_STATUS_UPDATE | EVENT_POWER_STATUS_UPDATE | EVENT_DATA_STATUS_UPDATE;
        let mut bytes = [0; IRQ_WIDTH];
        bytes[..8].copy_from_slice(&events.to_le_bytes());
        Self {
            power_state: POWER_STATE_AT_RESET,
            cmd1: [0; 4],
            data1: vec![0; 64],
            events: bytes,
            mask: [0; IRQ_WIDTH],
            pointer: 0,
            phase: Phase::Idle,
        }
    }
}

/// One port controller, with a device attached to its port.
pub struct Cd321x {
    state: State,
    id: String,
}

impl Cd321x {
    /// The controller, with `id` the key of its snapshot section.
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            state: State::power_on(),
            id: id.into(),
        }
    }

    /// The system power state.
    pub fn power_state(&self) -> u8 {
        self.state.power_state
    }

    /// Whether an event is pending under its mask: the interrupt, which is
    /// low-active on the pin of the Linux tree.
    pub fn interrupt(&self) -> bool {
        self.state
            .events
            .iter()
            .zip(self.state.mask)
            .any(|(event, mask)| event & mask != 0)
    }

    /// The bytes of a register, or `None` for one that the model does not
    /// have.
    pub fn register(&self, register: u8) -> Option<Vec<u8>> {
        let state = &self.state;
        Some(match register {
            VID => TI_VID.to_le_bytes().to_vec(),
            MODE => b"APP ".to_vec(),
            CMD1 => state.cmd1.to_vec(),
            DATA1 => state.data1.clone(),
            VERSION => vec![0; 4],
            INT_EVENT1 => state.events.to_vec(),
            INT_MASK1 => state.mask.to_vec(),
            INT_CLEAR1 => vec![0; IRQ_WIDTH],
            STATUS => ATTACHED_STATUS.to_le_bytes().to_vec(),
            SYSTEM_POWER_STATE => vec![state.power_state],
            SYSTEM_CONF => PORTINFO_DRP_DFP_DRD.to_le_bytes().to_vec(),
            POWER_STATUS => POWER_STATUS_CONNECTION.to_le_bytes().to_vec(),
            RX_IDENTITY_SOP => vec![0; 25],
            DATA_STATUS => (DATA_STATUS_DATA_CONNECTION | DATA_STATUS_USB2_CONNECTION)
                .to_le_bytes()
                .to_vec(),
            _ => return None,
        })
    }

    /// A write of `bytes` into `register`, in the block protocol.
    fn write_register(&mut self, register: u8, bytes: &[u8]) {
        let state = &mut self.state;
        match register {
            DATA1 => {
                let count = bytes.len().min(state.data1.len());
                state.data1[..count].copy_from_slice(&bytes[..count]);
            }
            INT_MASK1 => {
                let count = bytes.len().min(IRQ_WIDTH);
                state.mask[..count].copy_from_slice(&bytes[..count]);
            }
            INT_CLEAR1 => {
                for (event, clear) in state.events.iter_mut().zip(bytes) {
                    *event &= !clear;
                }
            }
            CMD1 if bytes.len() >= 4 => {
                let command: [u8; 4] = bytes[..4].try_into().unwrap_or_default();
                self.command(command);
            }
            _ => log::debug!(
                "{}: a write of {} bytes to register {register:#x}, which keeps none",
                self.id,
                bytes.len()
            ),
        }
    }

    /// Run a 4CC command.
    fn command(&mut self, command: [u8; 4]) {
        let state = &mut self.state;
        match &command {
            b"SSPS" if matches!(state.data1[0], 0 | 3 | 4 | 5) => {
                state.power_state = state.data1[0];
                state.data1[0] = 0;
                state.cmd1 = [0; 4];
            }
            _ => {
                log::info!(
                    "{}: the command {:?}, which this model does not know",
                    self.id,
                    String::from_utf8_lossy(&command)
                );
                state.cmd1 = INVALID_CMD;
            }
        }
    }
}

impl I2cTarget for Cd321x {
    fn start(&mut self, read: bool) -> bool {
        if read {
            if let Phase::Write(bytes) = &self.state.phase
                && let Some(register) = bytes.first()
            {
                self.state.pointer = *register;
            }
            self.state.phase = Phase::Read {
                register: self.state.pointer,
                at: 0,
            };
        } else {
            self.finish_write();
            self.state.phase = Phase::Write(Vec::new());
        }
        true
    }

    fn write(&mut self, byte: u8) {
        if let Phase::Write(bytes) = &mut self.state.phase {
            bytes.push(byte);
        }
    }

    fn read(&mut self) -> u8 {
        let Phase::Read { register, at } = self.state.phase else {
            return 0;
        };
        let bytes = self.register(register).unwrap_or_default();
        let byte = match at {
            0 => bytes.len() as u8,
            at => bytes.get(at - 1).copied().unwrap_or(0),
        };
        self.state.phase = Phase::Read {
            register,
            at: at + 1,
        };
        byte
    }

    fn stop(&mut self) {
        self.finish_write();
        self.state.phase = Phase::Idle;
    }
}

impl Cd321x {
    /// The end of a write: a register number alone sets the register that a
    /// read reads, and with a count and bytes writes them.
    fn finish_write(&mut self) {
        let Phase::Write(bytes) = std::mem::take(&mut self.state.phase) else {
            return;
        };
        let Some((&register, rest)) = bytes.split_first() else {
            return;
        };
        self.state.pointer = register;
        if let Some((&count, data)) = rest.split_first() {
            let count = usize::from(count).min(data.len());
            self.write_register(register, &data[..count]);
        }
    }
}

impl Resettable for Cd321x {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.state = State::power_on();
        Ok(())
    }
}

/// The registers that change and the transfer under way (card Z13).
impl Snapshot for Cd321x {
    fn state_id(&self) -> String {
        self.id.clone()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        super::save_json(&self.id, &self.state)
    }

    fn restore_state(&mut self, state: &[u8]) -> Result<(), DeviceError> {
        let state: State = super::load_json(&self.id, state)?;
        if state.data1.len() != 64 {
            return Err(DeviceError::State(format!(
                "{}: DATA1 is 64 bytes",
                self.id
            )));
        }
        self.state = state;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
