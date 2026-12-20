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
//! - A device is attached to each port at power-on ([`Cd321x::new`]; a
//!   port that the machine makes with [`Cd321x::empty`] has none, MC7d),
//!   until the machine unplugs it ([`Cd321x::set_attached`], card #1555):
//!   while attached the
//!   status has the
//!   plug, the connection without Ra, the port as the power source and the
//!   data host; the power status has the connection on type C current;
//!   the data status a USB 2 data connection with the port as host. There
//!   is no power delivery contract, so neither driver reads the partner's
//!   identity. The system configuration is a dual-role port with data role
//!   swap (`DRP_DFP_DRD`). With no device the status, the power status and
//!   the data status read 0 (mark D: no plug, no connection, no data role).
//!   Whether a device is in the port is the machine's, not the
//!   controller's: a reset keeps it.
//! - The events at power-on are the plug event and the three status
//!   updates (mark D: what a controller raises as it boots with a device in
//!   the port), with none when the port is empty. A plug or an unplug
//!   raises the same four. A write of the clear register clears the bits it
//!   has; the mask register stores what is written. The interrupt
//!   ([`Cd321x::interrupt`]) is an event under its mask, driven on the line
//!   that the machine gives ([`Cd321x::set_irq`]): pin 106 of the pin
//!   controller, level low, shared by both controllers (card #1555).
//! - A port that faces a USB host ([`Cd321x::facing_host`], phase macos-m1
//!   MC6p, card #2813): the cable of m1n1's proxy. Its status is that of a
//!   port with a device, the data host at power-on (mark D: a link of two
//!   dual-role ports, as the J293 Mac has under macOS with a host on a
//!   USB-C to USB-C cable). `SWUF`, the swap to the upstream facing port
//!   of W4's `tps6598x_dr_set`, makes it the data device: the status loses
//!   the data role bit, the data status takes bit 7 (the device role of
//!   W4's `cd321x_update_work`), and the status and the data status
//!   updates are raised. `SWDF` swaps back. The first byte of `DATA1` is 0
//!   after either. On a port that faces no host both stay unknown, as
//!   before. While the port is the data device its link flag
//!   ([`Cd321x::device_link`]) is set: the USB 2.0 wires carry the SoC's
//!   USB controller to the host. The controller keeps the 4CC of each
//!   command it was sent, the last 64 ([`Cd321x::commands`]), for a test
//!   of what a boot loader asks.
//! - `Gaid`, the soft reset that m1n1 v1.9.9 sends before its debug USB
//!   (W2, `tps6598x_enter_kis`; phase macos-m1 MC6s, card #2857): `CMD1`
//!   reads 0, the system power state, the mask and the events go back to
//!   their power-on values, and the next [`GAID_MODE_READS`] reads of
//!   `MODE` find `BOOT` (W4's `TPS_MODE_BOOT`) while the status, the power
//!   status and the data status read 0 and the link flag is clear. The
//!   read after them finds `APP ` and the connection back, with the data
//!   role that the port had and the four events of a plug (mark D for all
//!   of it: what the J293's controller does on `Gaid` is what MC6s
//!   measures). That return is a new connection of the CC wires, which
//!   resets the eUSB2 repeater of the port (W4, `dwc3-apple.c`): the
//!   repeater's flag ([`Cd321x::repeater`]) is set when the USB 2.0 PHY
//!   that [`Cd321x::watch_phy`] names is not powered on at that moment, and
//!   clear otherwise; a reset of the controller and power-on clear it (the
//!   connection that the Mac's system made before m1n1 ran). The machine
//!   gates the wires on that flag only when its description asks for it
//!   (`apple_usb2_repeater_gate`).
//! - `GAID`, the cold reset of TI's host interface (the boot sequence run
//!   again; `Gaid` resets the digital core only), which the MC6t build
//!   sends (phase macos-m1, card #2861): the same as `Gaid` here, mark D.
//!   On the J293 the cold reset is what that try measures.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};

use super::i2c::I2cTarget;
use crate::{DeviceError, IrqLine, Resettable, Snapshot};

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
/// The port is the USB device of the connection (W4,
/// `TPS_DATA_STATUS_USB_DATA_ROLE`).
pub const DATA_STATUS_USB_DATA_ROLE: u32 = 1 << 7;

/// How many commands the controller keeps for [`Cd321x::commands`].
pub const COMMAND_LOG: usize = 64;

/// The port information of the system configuration: dual role, data
/// role swap, as the downstream port.
pub const PORTINFO_DRP_DFP_DRD: u32 = 5;

/// The Apple event bits (W4).
pub const EVENT_PLUG: u64 = 1 << 1;
pub const EVENT_STATUS_UPDATE: u64 = 1 << 8;
pub const EVENT_POWER_STATUS_UPDATE: u64 = 1 << 9;
pub const EVENT_DATA_STATUS_UPDATE: u64 = 1 << 10;

/// The four events of a plug or an unplug.
pub const EVENTS_OF_PLUG: u64 =
    EVENT_PLUG | EVENT_STATUS_UPDATE | EVENT_POWER_STATUS_UPDATE | EVENT_DATA_STATUS_UPDATE;

/// How many reads of `MODE` after `Gaid` find `BOOT`.
pub const GAID_MODE_READS: u8 = 5;

/// What `MODE` reads while the controller boots after `Gaid`.
pub const MODE_BOOT: [u8; 4] = *b"BOOT";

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
    /// Whether a device is in the port (card #1555): the machine's, kept
    /// by a reset. A snapshot of card Z13 has none in its state: a device.
    #[serde(default = "attached")]
    attached: bool,
    /// Whether what is in the port is a USB host (card #2813): the
    /// machine's, kept by a reset.
    #[serde(default)]
    partner_host: bool,
    /// Whether a swap made the port the data device.
    #[serde(default)]
    device_role: bool,
    /// The 4CC of each command, the oldest first.
    #[serde(default)]
    commands: Vec<[u8; 4]>,
    /// The reads of `MODE` that still find `BOOT` after `Gaid` (card
    /// #2857); the connection is away while it is not 0.
    #[serde(default)]
    booting: u8,
    /// Whether the port's eUSB2 repeater is in step with its USB 2.0 PHY
    /// (card #2857): set by a return after `Gaid` with the PHY off.
    #[serde(default)]
    repeater: bool,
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

fn attached() -> bool {
    true
}

impl State {
    fn power_on(attached: bool) -> Self {
        let mut bytes = [0; IRQ_WIDTH];
        if attached {
            bytes[..8].copy_from_slice(&EVENTS_OF_PLUG.to_le_bytes());
        }
        Self {
            attached,
            partner_host: false,
            device_role: false,
            commands: Vec::new(),
            booting: 0,
            repeater: false,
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

/// One port controller, with a device attached to its port or none.
pub struct Cd321x {
    state: State,
    id: String,
    /// The interrupt output: high while an event is pending under its mask.
    irq: Option<Arc<dyn IrqLine>>,
    /// Set while the port is the data device of a host (card #2813).
    link: Arc<AtomicBool>,
    /// The flag of the repeater (card #2857), a copy of the state's.
    repeater: Arc<AtomicBool>,
    /// The flag of the port's USB 2.0 PHY powered on for the device role.
    phy: Option<Arc<AtomicBool>>,
}

impl Cd321x {
    /// The controller, with `id` the key of its snapshot section.
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            state: State::power_on(true),
            id: id.into(),
            irq: None,
            link: Arc::new(AtomicBool::new(false)),
            repeater: Arc::new(AtomicBool::new(false)),
            phy: None,
        }
    }

    /// The flag that is set while the port's eUSB2 repeater is in step with
    /// its USB 2.0 PHY (card #2857).
    pub fn repeater(&self) -> Arc<AtomicBool> {
        self.repeater.clone()
    }

    /// The flag of the port's USB 2.0 PHY that a return after `Gaid` reads
    /// (`Usb2Phy::powered`, card #2857).
    pub fn watch_phy(&mut self, phy: Arc<AtomicBool>) {
        self.phy = Some(phy);
    }

    /// Whether the connection is there: a device in the port, and the
    /// controller not booting after `Gaid`.
    fn connected(&self) -> bool {
        self.state.attached && self.state.booting == 0
    }

    /// The controller of a port with a USB host on its cable (phase
    /// macos-m1 MC6p, card #2813): a plug, and the port the data host
    /// until `SWUF`.
    pub fn facing_host(id: impl Into<String>) -> Self {
        let mut controller = Self::new(id);
        controller.state.partner_host = true;
        controller
    }

    /// The flag that is set while the port is the data device of a host:
    /// the USB 2.0 wires then carry the SoC's USB controller to that host.
    pub fn device_link(&self) -> Arc<AtomicBool> {
        self.link.clone()
    }

    /// The 4CC of each command that the controller was sent, the oldest
    /// first, at most the last [`COMMAND_LOG`].
    pub fn commands(&self) -> &[[u8; 4]] {
        &self.state.commands
    }

    fn update_link(&self) {
        let state = &self.state;
        self.link.store(
            self.connected() && state.partner_host && state.device_role,
            Ordering::SeqCst,
        );
        self.repeater.store(state.repeater, Ordering::SeqCst);
    }

    /// A read of `MODE` while the controller boots after `Gaid`: the last
    /// one brings the connection back.
    fn mode_read(&mut self) {
        if self.state.booting == 0 {
            return;
        }
        self.state.booting -= 1;
        if self.state.booting > 0 {
            return;
        }
        let phy_on = self
            .phy
            .as_ref()
            .is_some_and(|phy| phy.load(Ordering::SeqCst));
        self.state.repeater = self.state.attached && !phy_on;
        log::info!(
            "{}: up again after Gaid, {}; the repeater is {}",
            self.id,
            if self.state.attached {
                "the connection is back"
            } else {
                "no device"
            },
            if self.state.repeater {
                "in step with the PHY"
            } else {
                "not in step: the PHY was on"
            }
        );
        if self.state.attached {
            self.raise(EVENTS_OF_PLUG);
        }
        self.update_link();
    }

    fn raise(&mut self, events: u64) {
        for (event, raised) in self.state.events.iter_mut().zip(events.to_le_bytes()) {
            *event |= raised;
        }
        self.update_irq();
    }

    /// The controller of a port with no device in it at power-on (phase
    /// macos-m1, MC7d): no plug, no connection, no data role and no event,
    /// until the machine plugs a device in ([`Cd321x::set_attached`]).
    pub fn empty(id: impl Into<String>) -> Self {
        Self {
            state: State::power_on(false),
            ..Self::new(id)
        }
    }

    /// The line that the interrupt drives (card #1555).
    pub fn set_irq(&mut self, irq: Arc<dyn IrqLine>) {
        self.irq = Some(irq);
        self.update_irq();
    }

    /// Whether a device is in the port.
    pub fn attached(&self) -> bool {
        self.state.attached
    }

    /// Plug a device into the port or unplug it (card #1555): the status
    /// follows, and a change raises the plug event and the three status
    /// updates.
    pub fn set_attached(&mut self, attached: bool) {
        if self.state.attached == attached {
            return;
        }
        self.state.attached = attached;
        self.state.device_role = false;
        self.update_link();
        self.raise(EVENTS_OF_PLUG);
        log::info!(
            "{}: a device is {} the port",
            self.id,
            if attached {
                "plugged into"
            } else {
                "unplugged from"
            }
        );
        self.update_irq();
    }

    fn update_irq(&self) {
        if let Some(irq) = &self.irq {
            irq.set_level(self.interrupt());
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
            MODE if state.booting > 0 => MODE_BOOT.to_vec(),
            MODE => b"APP ".to_vec(),
            CMD1 => state.cmd1.to_vec(),
            DATA1 => state.data1.clone(),
            VERSION => vec![0; 4],
            INT_EVENT1 => state.events.to_vec(),
            INT_MASK1 => state.mask.to_vec(),
            INT_CLEAR1 => vec![0; IRQ_WIDTH],
            STATUS | POWER_STATUS | DATA_STATUS if state.booting > 0 => vec![0; 4],
            STATUS if state.attached && state.device_role => (ATTACHED_STATUS
                & !STATUS_DATAROLE_HOST)
                .to_le_bytes()
                .to_vec(),
            STATUS if state.attached => ATTACHED_STATUS.to_le_bytes().to_vec(),
            STATUS => 0u32.to_le_bytes().to_vec(),
            SYSTEM_POWER_STATE => vec![state.power_state],
            SYSTEM_CONF => PORTINFO_DRP_DFP_DRD.to_le_bytes().to_vec(),
            POWER_STATUS if state.attached => POWER_STATUS_CONNECTION.to_le_bytes().to_vec(),
            POWER_STATUS => 0u16.to_le_bytes().to_vec(),
            RX_IDENTITY_SOP => vec![0; 25],
            DATA_STATUS if state.attached && state.device_role => (DATA_STATUS_DATA_CONNECTION
                | DATA_STATUS_USB2_CONNECTION
                | DATA_STATUS_USB_DATA_ROLE)
                .to_le_bytes()
                .to_vec(),
            DATA_STATUS if state.attached => (DATA_STATUS_DATA_CONNECTION
                | DATA_STATUS_USB2_CONNECTION)
                .to_le_bytes()
                .to_vec(),
            DATA_STATUS => 0u32.to_le_bytes().to_vec(),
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
                self.update_irq();
            }
            INT_CLEAR1 => {
                for (event, clear) in state.events.iter_mut().zip(bytes) {
                    *event &= !clear;
                }
                self.update_irq();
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
        if state.commands.len() >= COMMAND_LOG {
            state.commands.remove(0);
        }
        state.commands.push(command);
        log::info!(
            "{}: the command {}",
            self.id,
            String::from_utf8_lossy(&command)
        );
        match &command {
            b"SSPS" if matches!(state.data1[0], 0 | 3 | 4 | 5) => {
                state.power_state = state.data1[0];
                state.data1[0] = 0;
                state.cmd1 = [0; 4];
            }
            b"Gaid" | b"GAID" => {
                let partner_host = state.partner_host;
                let device_role = state.device_role;
                let attached = state.attached;
                let commands = std::mem::take(&mut state.commands);
                *state = State::power_on(attached);
                state.events = [0; IRQ_WIDTH];
                state.partner_host = partner_host;
                state.device_role = device_role;
                state.commands = commands;
                state.booting = GAID_MODE_READS;
                log::info!(
                    "{}: {}, the controller boots again",
                    self.id,
                    String::from_utf8_lossy(&command)
                );
                self.update_link();
                self.update_irq();
            }
            b"SWUF" | b"SWDF" if state.attached && state.partner_host => {
                state.device_role = &command == b"SWUF";
                state.data1[0] = 0;
                state.cmd1 = [0; 4];
                log::info!(
                    "{}: {}, the port is the data {}",
                    self.id,
                    String::from_utf8_lossy(&command),
                    if state.device_role { "device" } else { "host" }
                );
                self.update_link();
                self.raise(EVENT_STATUS_UPDATE | EVENT_DATA_STATUS_UPDATE);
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
            if self.state.pointer == MODE {
                self.mode_read();
            }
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
        let partner_host = self.state.partner_host;
        self.state = State::power_on(self.state.attached);
        self.state.partner_host = partner_host;
        self.update_link();
        self.update_irq();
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
        self.update_link();
        self.update_irq();
        Ok(())
    }
}

#[cfg(test)]
mod tests;
