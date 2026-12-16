//! The Synopsys DesignWare USB 2.0 OTG controller (DWC2) of the BCM2835
//! family in host mode (phase raspi RD3, card RC12): the USB host of the
//! Pi 3B at 0x3f98_0000, with its one root port, eight host channels and
//! buffer DMA. Control, bulk and interrupt transfers; no isochronous
//! transfer, no device mode, no slave (FIFO) mode, no descriptor DMA.
//!
//! A channel runs its whole transfer when the guest enables it: every
//! packet of it, against the device at its address, found through the
//! hubs on the root port ([`Attached::find`]). A device that NAKs a control
//! or bulk transfer keeps the channel enabled, and [`Dwc2::advance`] (the
//! machine's millisecond poll) asks again, as the core retries a
//! non-periodic transfer by itself in DMA mode; a NAKed interrupt
//! transfer halts the channel with NAK, and the driver asks again in a
//! later frame. The frame number counts microframes on the machine's
//! clock, and the poll raises the start-of-frame interrupt when it moved.
//!
//! Sources: RS5 *from memory* (the register layout as the BSD `dwc_otg`
//! drivers and Linux's `dwc2` and `dwc_otg` name it, the host channel
//! programming model of buffer DMA mode); USB 2.0 for the transfers; RS6,
//! a running QEMU 11.1.3 `raspi3b` through qtest
//! (`docs/hwref/raspi3b-usb-oracle.json`, recorded by
//! `scripts/raspi3b-usb-oracle.py`), which settled the reset values, what
//! each register keeps, the identity registers, the port's bits and the
//! interrupt status after each transfer. Like QEMU's model, a channel
//! leaves the data PID of HCTSIZ as the driver wrote it and counts no
//! packet for a zero-length one: the devices on this seam check no data
//! toggle, and Linux reads the length of a transfer from XferSize. No
//! QEMU source was read.

use std::sync::Arc;

use vm_memory::{Bytes, GuestAddress};

use super::{
    Attached, PointerEvent, UsbDevice, UsbSpeed, UsbTransfer,
    state::{Reader, Writer, invalid},
};
use crate::pl031::Clock;
use crate::{BusDevice, DeviceError, GuestMemory, IrqLine, Resettable, Snapshot};

/// The register block.
pub const SIZE: u64 = 0x1_0000;
/// Host channels (`GHWCFG2` bits 17:14 + 1).
pub const CHANNELS: usize = 8;

const GOTGCTL: usize = 0x000;
const GAHBCFG: usize = 0x008;
const GRSTCTL: usize = 0x010;
const GINTSTS: usize = 0x014;
const GINTMSK: usize = 0x018;
const GNPTXSTS: usize = 0x02c;
const GSNPSID: usize = 0x040;
const GHWCFG4: usize = 0x050;
const HPTXFSIZ: usize = 0x100;
const HFNUM: usize = 0x408;
const HPTXSTS: usize = 0x410;
const HAINT: usize = 0x414;
const HAINTMSK: usize = 0x418;
const HPRT0: usize = 0x440;
const HC_BASE: usize = 0x500;
const HC_END: usize = HC_BASE + 0x20 * CHANNELS;
const PCGCCTL: usize = 0xe00;

/// The identity registers, as QEMU's `raspi3b` answers them: release
/// 2.94a, internal DMA, eight host channels, a 4096-word data FIFO.
const IDENTITY: [u32; 5] = [0x4f54_294a, 0, 0x250d_c016, 0x1000_0044, 0];

// GINTSTS bits.
const CURMOD: u32 = 1 << 0;
const SOF: u32 = 1 << 3;
const NPTXFEMP: u32 = 1 << 5;
const PRTINT: u32 = 1 << 24;
const HCHINT: u32 = 1 << 25;
const PTXFEMP: u32 = 1 << 26;
const CONIDSTSCHNG: u32 = 1 << 28;
/// The remote wakeup of the device on a suspended port (`WkUpInt`).
const WKUPINT: u32 = 1 << 31;
/// The bits that the core computes: a write leaves them.
const GINTSTS_READ_ONLY: u32 = CURMOD | (1 << 4) | NPTXFEMP | 0xc0 | PRTINT | HCHINT | PTXFEMP;

// HPRT0 bits.
const PRTCONNSTS: u32 = 1 << 0;
const PRTCONNDET: u32 = 1 << 1;
const PRTENA: u32 = 1 << 2;
const PRTENCHNG: u32 = 1 << 3;
const PRTOVRCURRCHNG: u32 = 1 << 5;
const PRTRES: u32 = 1 << 6;
const PRTSUSP: u32 = 1 << 7;
const PRTRST: u32 = 1 << 8;
const PRTPWR: u32 = 1 << 12;
const PRTTSTCTL: u32 = 0xf << 13;

// HCCHAR bits.
const CHDIS: u32 = 1 << 30;
const CHEN: u32 = 1 << 31;

// HCINT bits.
const XFERCOMPL: u32 = 1 << 0;
const CHHLTD: u32 = 1 << 1;
const AHBERR: u32 = 1 << 2;
const STALL: u32 = 1 << 3;
const NAK: u32 = 1 << 4;
const XACTERR: u32 = 1 << 7;

/// GRSTCTL's bits that the core clears when it is done, which is at once.
const GRSTCTL_SELF_CLEARING: u32 = 0x37;
const AHBIDLE: u32 = 1 << 31;

/// A microframe, in nanoseconds.
const MICROFRAME_NS: u64 = 125_000;
/// What HFNUM's frame remaining reads, as QEMU's does.
const FRAME_REMAINING: u32 = 0x2edf;

const PID_SETUP: u32 = 3;

#[derive(Clone, Copy, Default)]
struct Channel {
    hcchar: u32,
    hcsplt: u32,
    hcint: u32,
    hcintmsk: u32,
    hctsiz: u32,
    hcdma: u32,
}

impl Channel {
    fn enabled(&self) -> bool {
        self.hcchar & CHEN != 0
    }
    fn max_packet(&self) -> usize {
        (self.hcchar & 0x7ff) as usize
    }
    fn endpoint(&self) -> u8 {
        ((self.hcchar >> 11) & 0xf) as u8
    }
    fn is_in(&self) -> bool {
        self.hcchar & (1 << 15) != 0
    }
    fn kind(&self) -> u32 {
        (self.hcchar >> 18) & 3
    }
    fn address(&self) -> u8 {
        ((self.hcchar >> 22) & 0x7f) as u8
    }
    fn size(&self) -> usize {
        (self.hctsiz & 0x7_ffff) as usize
    }
    fn packets(&self) -> u32 {
        (self.hctsiz >> 19) & 0x3ff
    }
    fn pid(&self) -> u32 {
        (self.hctsiz >> 29) & 3
    }
    fn set_progress(&mut self, size: usize, packets: u32) {
        self.hctsiz =
            (self.hctsiz & 0xe000_0000) | (packets & 0x3ff) << 19 | (size as u32 & 0x7_ffff);
    }
}

/// The DWC2 in host mode with the device on its root port.
pub struct Dwc2 {
    id: String,
    mem: GuestMemory,
    /// The bits of a bus address that name RAM.
    bus_mask: u32,
    irq: Arc<dyn IrqLine>,
    clock: Arc<dyn Clock>,
    /// Every register that keeps what is written, by its word.
    regs: Vec<u32>,
    gintsts: u32,
    /// HPRT0's power, enable, change, reset, suspend and test bits.
    hprt: u32,
    channels: [Channel; CHANNELS],
    root: Option<Attached>,
    /// When the frame counter started, and the frame of the last poll.
    frame_start: u64,
    last_frame: u32,
}

/// The reset value of each register that keeps what is written.
fn reset_registers() -> Vec<u32> {
    let mut regs = vec![0u32; 0x1000 / 4];
    for (offset, value) in [
        (0x000, 0x000d_0000),
        (GRSTCTL, AHBIDLE),
        (0x00c, 0x0000_1400),
        (0x024, 0x0000_0400),
        (0x028, 0x0400_0000),
        (0x030, 0x1100_0000),
        (0x058, 0x0000_0010),
        (HPTXFSIZ, 0x01f4_0000),
        (0x400, 0x0000_0200),
        (0x404, 0x0000_ea60),
    ] {
        regs[offset / 4] = value;
    }
    regs
}

impl Dwc2 {
    pub fn new(
        id: impl Into<String>,
        mem: GuestMemory,
        bus_mask: u32,
        irq: Arc<dyn IrqLine>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        let frame_start = clock.now_ns();
        Self {
            id: id.into(),
            mem,
            bus_mask,
            irq,
            clock,
            regs: reset_registers(),
            gintsts: CONIDSTSCHNG,
            hprt: PRTPWR,
            channels: [Channel::default(); CHANNELS],
            root: None,
            frame_start,
            last_frame: 0x3fff,
        }
    }

    /// Put `device` on the root port, the hub of the board.
    pub fn attach(&mut self, device: Box<dyn UsbDevice>) -> Result<(), DeviceError> {
        if self.root.is_some() {
            return Err(DeviceError::Other("the DWC2's root port is in use".into()));
        }
        self.root = Some(Attached::new(device));
        if self.hprt & PRTPWR != 0 {
            self.hprt |= PRTCONNDET;
        }
        self.update_irq();
        Ok(())
    }

    pub fn inject_key(&mut self, qcode: &str, down: bool) -> Result<(), DeviceError> {
        match &mut self.root {
            Some(root) => root.device.inject_key(qcode, down),
            None => Err(DeviceError::Other("no USB device on the DWC2".into())),
        }
    }

    pub fn inject_pointer(&mut self, event: PointerEvent) -> Result<(), DeviceError> {
        match &mut self.root {
            Some(root) => root.device.inject_pointer(event),
            None => Err(DeviceError::Other("no USB device on the DWC2".into())),
        }
    }

    fn frame(&self) -> u32 {
        let elapsed = self.clock.now_ns().saturating_sub(self.frame_start);
        ((elapsed / MICROFRAME_NS + 0x3fff) & 0x3fff) as u32
    }

    /// The machine's poll: the start of a frame, and the transfers that a
    /// device NAKed asked for again.
    pub fn advance(&mut self) {
        let frame = self.frame();
        if frame != self.last_frame {
            self.last_frame = frame;
            self.gintsts |= SOF;
        }
        for n in 0..CHANNELS {
            if self.channels[n].enabled() {
                self.run(n);
            }
        }
        self.wake();
        self.update_irq();
    }

    /// The remote wakeup of a suspended device (card RC13): the hubs resume
    /// the ports whose device signals it, and when the root port is
    /// suspended and its device signals it the core detects the wakeup: it
    /// drives resume (`PRTRES`) and raises `WkUpInt`. The driver ends the
    /// resume by clearing `PRTRES`, which leaves the port out of suspend.
    /// Without it a keyboard that Linux autosuspends behind the hub never
    /// types again.
    fn wake(&mut self) {
        let Some(root) = &mut self.root else {
            return;
        };
        root.device.resume_ports();
        if self.hprt & PRTSUSP != 0 && self.hprt & PRTRES == 0 && root.device.remote_wakeup() {
            self.hprt |= PRTRES;
            self.gintsts |= WKUPINT;
        }
    }

    fn connected(&self) -> bool {
        self.hprt & PRTPWR != 0 && self.root.is_some()
    }

    fn port(&self) -> u32 {
        let mut value = self.hprt;
        if self.connected() {
            value |= PRTCONNSTS;
            let speed = match self.root.as_ref().map(|root| root.device.speed()) {
                Some(UsbSpeed::Full) => 1,
                Some(UsbSpeed::Low) => 2,
                _ => 0,
            };
            value |= speed << 17;
        }
        value
    }

    fn interrupt_status(&self) -> u32 {
        let mut value = self.gintsts | CURMOD | NPTXFEMP | PTXFEMP;
        if self.hprt & (PRTCONNDET | PRTENCHNG | PRTOVRCURRCHNG) != 0 {
            value |= PRTINT;
        }
        value
    }

    fn haint(&self) -> u32 {
        self.channels
            .iter()
            .enumerate()
            .filter(|(_, c)| c.hcint & c.hcintmsk != 0)
            .fold(0, |bits, (n, _)| bits | 1 << n)
    }

    /// The host channel interrupt follows the channel status through
    /// HAINTMSK. The dwc_otg FIQ handler masks a pending channel here so
    /// the IRQ handler can service it later.
    fn update_channels(&mut self) {
        if self.haint() & self.regs[HAINTMSK / 4] != 0 {
            self.gintsts |= HCHINT;
        } else {
            self.gintsts &= !HCHINT;
        }
    }

    fn update_irq(&self) {
        let enabled = self.regs[GAHBCFG / 4] & 1 != 0;
        let pending = self.interrupt_status() & self.regs[GINTMSK / 4] != 0;
        self.irq.set_level(enabled && pending);
    }

    fn halt(&mut self, n: usize, why: u32) {
        let channel = &mut self.channels[n];
        channel.hcchar &= !(CHEN | CHDIS);
        channel.hcint |= CHHLTD | why;
        self.update_channels();
        self.update_irq();
    }

    /// Run the transfer of enabled channel `n` as far as the device lets it.
    fn run(&mut self, n: usize) {
        let channel = self.channels[n];
        let kind = channel.kind();
        if kind == 1 {
            // Isochronous transfers are not a part of this model.
            return self.halt(n, XACTERR);
        }
        let port_up = self.connected() && self.hprt & PRTENA != 0;
        let address = channel.address();
        let Some(device) = self
            .root
            .as_mut()
            .filter(|_| port_up)
            .and_then(|root| root.find(address))
        else {
            // Nothing answers: the transaction errors out (QEMU's model
            // leaves the channel enabled instead).
            return self.halt(n, XACTERR);
        };
        let dma = GuestAddress(u64::from(channel.hcdma & self.bus_mask));
        let endpoint = channel.endpoint();
        let mps = channel.max_packet().max(1);
        let capacity = channel.size().min(channel.packets() as usize * mps);
        let into = channel.is_in();
        let answer = if into {
            let answer = if endpoint == 0 {
                device.control_in(capacity)
            } else {
                device.device.transfer(0x80 | endpoint, &[], capacity)
            };
            if let UsbTransfer::Ack(bytes) = &answer
                && !bytes.is_empty()
                && self
                    .mem
                    .write_slice(&bytes[..bytes.len().min(capacity)], dma)
                    .is_err()
            {
                return self.halt(n, AHBERR);
            }
            answer
        } else {
            let mut data = vec![0u8; channel.size()];
            if !data.is_empty() && self.mem.read_slice(&mut data, dma).is_err() {
                return self.halt(n, AHBERR);
            }
            if endpoint == 0 && channel.pid() == PID_SETUP {
                device.setup(&data)
            } else if endpoint == 0 {
                device.control_out(&data)
            } else {
                device.device.transfer(endpoint, &data, 0)
            }
        };
        let moved = match answer {
            UsbTransfer::Ack(bytes) => {
                if into {
                    bytes.len().min(capacity)
                } else {
                    channel.size()
                }
            }
            UsbTransfer::Out(actual) => actual.min(channel.size()),
            // A periodic transfer is tried once in its frame; the core
            // retries a non-periodic one by itself.
            UsbTransfer::Nak if kind == 3 => return self.halt(n, NAK),
            UsbTransfer::Nak => return,
            UsbTransfer::Stall => return self.halt(n, STALL),
            UsbTransfer::Babble | UsbTransfer::TransactionError => return self.halt(n, XACTERR),
        };
        let packets = moved.div_ceil(mps) as u32;
        let channel = &mut self.channels[n];
        channel.set_progress(
            channel.size() - moved,
            channel.packets().saturating_sub(packets),
        );
        channel.hcdma = channel.hcdma.wrapping_add(moved as u32);
        self.halt(n, XFERCOMPL);
    }

    fn write_hcchar(&mut self, n: usize, value: u32) {
        let channel = &mut self.channels[n];
        let was = channel.enabled();
        if value & CHEN != 0 && value & CHDIS != 0 {
            channel.hcchar = value;
            self.halt(n, 0);
        } else if value & CHEN != 0 && !was {
            channel.hcchar = value & !CHDIS;
            self.run(n);
        } else if !was {
            channel.hcchar = value & !CHDIS;
        }
        // A write to an enabled channel without the halt changes nothing.
    }

    fn write_port(&mut self, value: u32) {
        let mut hprt = self.hprt;
        hprt &= !(value & (PRTCONNDET | PRTENCHNG | PRTOVRCURRCHNG));
        if value & PRTENA != 0 {
            hprt &= !PRTENA;
        }
        hprt = (hprt & !(PRTPWR | PRTRST | PRTSUSP | PRTRES | PRTTSTCTL))
            | (value & (PRTPWR | PRTSUSP | PRTRES | PRTTSTCTL));
        // The end of a resume leaves the port out of suspend.
        if self.hprt & PRTRES != 0 && value & PRTRES == 0 {
            hprt &= !PRTSUSP;
        }
        let was_reset = self.hprt & PRTRST != 0;
        if value & PRTPWR == 0 {
            hprt &= !(PRTENA | PRTRST);
        } else if self.hprt & PRTPWR == 0 && self.root.is_some() {
            hprt |= PRTCONNDET;
        }
        if value & PRTRST != 0 && hprt & PRTPWR != 0 {
            hprt = (hprt | PRTRST) & !PRTENA;
        } else if was_reset && hprt & PRTPWR != 0 && self.root.is_some() {
            // The end of a port reset: the device answers at address 0,
            // and the port is enabled.
            if let Some(root) = &mut self.root {
                root.reset();
            }
            hprt |= PRTENA | PRTENCHNG;
        }
        self.hprt = hprt;
    }

    fn read_register(&mut self, offset: usize) -> u32 {
        match offset {
            GINTSTS => self.interrupt_status(),
            GNPTXSTS => 0x0004_0400,
            GSNPSID..=GHWCFG4 => IDENTITY[(offset - GSNPSID) / 4],
            0x104..=0x13c => 0,
            HFNUM => FRAME_REMAINING << 16 | self.frame(),
            HPTXSTS => 0x0010_8000,
            HAINT => self.haint(),
            HPRT0 => self.port(),
            HC_BASE..HC_END => {
                let channel = &self.channels[(offset - HC_BASE) / 0x20];
                match (offset - HC_BASE) % 0x20 {
                    0x00 => channel.hcchar,
                    0x04 => channel.hcsplt,
                    0x08 => channel.hcint,
                    0x0c => channel.hcintmsk,
                    0x10 => channel.hctsiz,
                    0x14 => channel.hcdma,
                    _ => 0,
                }
            }
            GOTGCTL => self.regs[0] | 0x000d_0000,
            0x01c | 0x020 => 0,
            0x800..PCGCCTL | 0xe04..0x1000 => 0,
            _ if offset < 0x1000 => self.regs[offset / 4],
            _ => 0,
        }
    }

    fn write_register(&mut self, offset: usize, value: u32) {
        match offset {
            GRSTCTL => {
                if value & 1 != 0 {
                    self.soft_reset();
                }
                self.regs[GRSTCTL / 4] = (value & !GRSTCTL_SELF_CLEARING) | AHBIDLE;
            }
            GINTSTS => self.gintsts &= !(value & !GINTSTS_READ_ONLY),
            GNPTXSTS | GSNPSID..=GHWCFG4 | 0x104..=0x13c | HFNUM | HPTXSTS | HAINT => {}
            HAINTMSK => {
                self.regs[HAINTMSK / 4] = value & 0xffff;
                self.update_channels();
            }
            HPRT0 => self.write_port(value),
            HC_BASE..HC_END => {
                let n = (offset - HC_BASE) / 0x20;
                match (offset - HC_BASE) % 0x20 {
                    0x00 => self.write_hcchar(n, value),
                    0x04 => self.channels[n].hcsplt = value,
                    0x08 => {
                        self.channels[n].hcint &= !value;
                        self.update_channels();
                    }
                    0x0c => {
                        self.channels[n].hcintmsk = value & 0x3fff;
                        self.update_channels();
                    }
                    0x10 => self.channels[n].hctsiz = value,
                    0x14 => self.channels[n].hcdma = value,
                    _ => {}
                }
            }
            0x01c | 0x020 | 0x800..PCGCCTL | 0xe04..0x1000 => {}
            _ if offset < 0x1000 => self.regs[offset / 4] = value,
            _ => {}
        }
        self.update_irq();
    }

    /// The core soft reset: the channels stop and the interrupts clear.
    /// The registers that the driver set stay.
    fn soft_reset(&mut self) {
        for channel in &mut self.channels {
            channel.hcchar &= !(CHEN | CHDIS);
            channel.hcint = 0;
        }
        self.gintsts &= !(SOF | HCHINT);
    }
}

impl BusDevice for Dwc2 {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        let value = self.read_register((offset & !3) as usize);
        crate::bcm2835::put(offset, value, data);
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        let word = (offset & !3) as usize;
        let mut bytes = if data.len() == 4 {
            [0u8; 4]
        } else {
            // A narrower write merges into what the register holds.
            self.read_register(word).to_le_bytes()
        };
        let start = (offset & 3) as usize;
        for (index, byte) in data.iter().enumerate() {
            if let Some(slot) = bytes.get_mut(start + index) {
                *slot = *byte;
            }
        }
        self.write_register(word, u32::from_le_bytes(bytes));
    }
}

impl Resettable for Dwc2 {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.regs = reset_registers();
        self.gintsts = CONIDSTSCHNG;
        self.hprt = PRTPWR;
        self.channels = [Channel::default(); CHANNELS];
        if let Some(root) = &mut self.root {
            root.reset();
            self.hprt |= PRTCONNDET;
        }
        self.frame_start = self.clock.now_ns();
        self.last_frame = 0x3fff;
        self.update_irq();
        Ok(())
    }
}

/// The controller in a snapshot (RG7, card RC13): its registers, its
/// channels, the frame counter's start, which is a time of the machine's
/// clock that the machine restores before its devices, and the device on
/// the root port with the devices behind it. A channel runs its transfer
/// when it is enabled, so no transfer is in flight at a save: a NAKed one
/// stays enabled and the poll asks again after the restore.
impl Snapshot for Dwc2 {
    fn state_id(&self) -> String {
        self.id.clone()
    }
    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        let mut w = Writer(b"VHVDWC01".to_vec());
        w.u64(self.regs.len() as u64);
        for &value in &self.regs {
            w.u64(u64::from(value));
        }
        w.u64(u64::from(self.gintsts));
        w.u64(u64::from(self.hprt));
        for channel in &self.channels {
            for value in [
                channel.hcchar,
                channel.hcsplt,
                channel.hcint,
                channel.hcintmsk,
                channel.hctsiz,
                channel.hcdma,
            ] {
                w.u64(u64::from(value));
            }
        }
        w.u64(self.frame_start);
        w.u64(u64::from(self.last_frame));
        w.u64(u64::from(self.root.is_some()));
        if let Some(root) = &self.root {
            root.save(&mut w)?;
        }
        Ok(w.0)
    }
    fn restore_state(&mut self, bytes: &[u8]) -> Result<(), DeviceError> {
        let mut r = Reader(bytes);
        if r.take(8)? != b"VHVDWC01" {
            return Err(invalid());
        }
        if r.u64()? != self.regs.len() as u64 {
            return Err(invalid());
        }
        let mut regs = vec![0u32; self.regs.len()];
        for value in &mut regs {
            *value = r.u32()?;
        }
        let gintsts = r.u32()?;
        let hprt = r.u32()?;
        let mut channels = [Channel::default(); CHANNELS];
        for channel in &mut channels {
            let mut values = [0u32; 6];
            for value in &mut values {
                *value = r.u32()?;
            }
            let [hcchar, hcsplt, hcint, hcintmsk, hctsiz, hcdma] = values;
            *channel = Channel {
                hcchar,
                hcsplt,
                hcint,
                hcintmsk,
                hctsiz,
                hcdma,
            };
        }
        let frame_start = r.u64()?;
        let last_frame = r.u32()?;
        if r.bool()? != self.root.is_some() {
            return Err(DeviceError::State(
                "the DWC2 of the snapshot has another device on its root port".into(),
            ));
        }
        if let Some(root) = &mut self.root {
            root.restore(&mut r)?;
        }
        r.end()?;
        self.regs = regs;
        self.gintsts = gintsts;
        self.hprt = hprt;
        self.channels = channels;
        self.frame_start = frame_start;
        self.last_frame = last_frame;
        // Older snapshots can contain HCHINT from before a mask write.
        self.update_channels();
        self.update_irq();
        Ok(())
    }
}

#[cfg(test)]
mod oracle;
#[cfg(test)]
mod tests;
