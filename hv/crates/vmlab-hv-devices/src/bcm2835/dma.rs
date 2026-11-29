//! The DMA engine of the BCM2835 family (DESIGN.md RD7 and RD3): the
//! channels that run chains of control blocks, memory to memory for the
//! framebuffer and between memory and a peripheral's data register for
//! SDHOST (card RC11). `bcm2708_fb` scrolls the text console with channel 0
//! (the legacy API of the Raspberry Pi kernel) and waits until the
//! channel's `ACTIVE` bit clears, so a register file that keeps the bit
//! would hang the console; `sdhost-bcm2835` moves every transfer of more
//! than one block through a channel paced by DREQ 13.
//!
//! A channel runs its chain when the guest sets `ACTIVE`, before the write
//! returns: it loads each control block (transfer information, source,
//! destination, length, stride, next), copies, sets `INT` where the block
//! asks for an interrupt, and ends with `END` set and `ACTIVE` clear. The
//! interrupt line of a channel is high while its `INT` is set.
//!
//! A transfer whose source or destination is the data register of an
//! attached peripheral ([`DreqPort`]) moves through that port. Paced by the
//! DREQ of its `PERMAP`, it stops where the peripheral asks for nothing:
//! the channel stays active with its progress in its source, destination
//! and length registers, and goes on at the next [`Dma::poll`] or the next
//! start. `ABORT` drops the held block and goes on with `NEXTCONBK`, which
//! the guest may clear first, as Linux's `bcm2835-dma` does to stop a
//! channel. A transfer to or from any other peripheral (a bus address in
//! `0x7e00_0000..0x7f00_0000`), or paced by a DREQ that no port has, is
//! logged once and skipped, and the chain goes on.
//!
//! The BCM2711 layout runs channels 0 to 10, and its channels from 11 (the
//! 40-bit engine) keep what is written, with their reset and abort bits
//! clearing at once, as the register file of RC1 did. The BCM2835 layout
//! (group B1) runs channels 0 to 14. The `LITE` bit of `DEBUG` reads 0 on
//! every channel, as on QEMU's `raspi3b`: it only shortens the frames that
//! Linux builds.
//!
//! Sources: RS1, the DMA chapter of "BCM2835 ARM Peripherals" *from
//! memory* (the registers of a channel, the control block, 2D mode, DREQ
//! pacing and `PERMAP`); RS3, the trees `bcm2711-rpi-4-b.dtb` and
//! `bcm2710-rpi-3-b.dtb` (the interrupts of the channels and
//! `brcm,dma-channel-mask`); RS6, QEMU 11.1.3's `raspi3b` through qtest
//! (`docs/hwref/raspi3b-sdhost-oracle.json`); RS7, Linux's
//! `drivers/video/fbdev/bcm2708_fb.c`, `drivers/dma/bcm2708-dmaengine.c`
//! and `drivers/dma/bcm2835-dma.c` (how the kernel starts, stops and waits
//! on a channel, the control blocks of a slave transfer, and the height
//! minus one of a 2D length), and QEMU's `hw/dma/bcm2835_dma.c`, read and
//! not copied.

use std::sync::Arc;

use parking_lot::Mutex;
use vm_memory::{Bytes, GuestAddress};

use crate::{BusDevice, DeviceError, GuestMemory, IrqLine, Resettable, Snapshot};

/// The size of the register block of the channels 0 to 14 and the global
/// registers.
pub const SIZE: u64 = 0x1000;
/// The channels of the BCM2711 layout that run control blocks; from 11 the
/// 40-bit engine, whose registers are kept as written.
pub const CHANNELS: usize = 11;
/// The channels of the BCM2835 layout (group B1): 0 to 14, all of them in
/// the format of channel 0 (7 to 14 are the lite channels).
pub const BCM2835_CHANNELS: usize = 15;

const CS_ACTIVE: u32 = 1 << 0;
const CS_END: u32 = 1 << 1;
const CS_INT: u32 = 1 << 2;
/// Set when a chain ends, until the channel is started again or reset.
const CS_PAUSED: u32 = 1 << 4;
const CS_ERROR: u32 = 1 << 8;
const CS_ABORT: u32 = 1 << 30;
const CS_RESET: u32 = 1 << 31;
/// The bits of `CS` that the guest sets and reads back: the priorities, the
/// wait for outstanding writes, and the debug pause.
const CS_KEPT: u32 = 0xff << 16 | 1 << 28 | 1 << 29;

const TI_INT_EN: u32 = 1 << 0;
const TI_TDMODE: u32 = 1 << 1;
const TI_D_INC: u32 = 1 << 4;
const TI_D_DREQ: u32 = 1 << 6;
const TI_D_IGNORE: u32 = 1 << 7;
const TI_S_INC: u32 = 1 << 8;
const TI_S_DREQ: u32 = 1 << 10;
const TI_S_IGNORE: u32 = 1 << 11;
const TI_PERMAP_SHIFT: u32 = 16;

const INT_STATUS: u64 = 0xfe0;
const ENABLE: u64 = 0xff0;
/// `ENABLE` at reset: every channel, as QEMU's `raspi3b` reads it.
const ENABLE_RESET: u32 = 0xffff;
/// The largest chain that one start runs: a loop of control blocks ends.
const MAX_BLOCKS: usize = 4096;
/// The largest piece of a transfer that is copied at once.
const PIECE: usize = 64 * 1024;

/// A peripheral that a channel moves data to or from, paced by its DREQ:
/// SDHOST's data port (RC11). The engine calls it with its own lock held,
/// so a port never calls the engine.
pub trait DreqPort: Send {
    /// Whether the peripheral asks for a transfer: it has data to give, or
    /// room to take.
    fn dreq(&mut self) -> bool;
    /// Whole words into `out`; returns the bytes given, fewer when the
    /// peripheral has no more.
    fn read(&mut self, out: &mut [u8]) -> usize;
    /// Bytes from `data`; returns how many the peripheral took.
    fn write(&mut self, data: &[u8]) -> usize;
}

type SharedPort = Arc<Mutex<dyn DreqPort>>;

struct Port {
    dreq: u32,
    /// The bus address of the port's data register.
    bus: u32,
    port: Arc<Mutex<dyn DreqPort>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Channel {
    cs: u32,
    conblk: u32,
    /// The registers loaded from the last control block: transfer
    /// information, source, destination, length, stride, next. A held
    /// transfer keeps its progress in the source, destination and length.
    block: [u32; 6],
    debug: u32,
    /// The current block waits for its peripheral's DREQ: the channel
    /// stays active and goes on where it stopped.
    held: bool,
}

/// How a control block's transfer ended.
enum Outcome {
    /// The source and the destination after the transfer.
    Done(u32, u32),
    /// An address left RAM.
    Fault,
    /// The paced peripheral asks for nothing now: the source, the
    /// destination and the bytes that are left.
    Held(u32, u32, u32),
}

pub struct Dma {
    memory: GuestMemory,
    /// The bits of a bus address that name RAM.
    bus_mask: u32,
    channels: Vec<Channel>,
    /// Each interrupt line with the channels that drive it.
    lines: Vec<(Arc<dyn IrqLine>, u16)>,
    enable: u32,
    /// The registers of the channels past `channels`, kept as written.
    upper: Vec<u32>,
    ports: Vec<Port>,
    /// Whether a transfer that is not modelled was logged.
    warned: bool,
}

impl Dma {
    /// `lines` is the interrupt line of each channel that runs control
    /// blocks: 11 on the BCM2711 ([`CHANNELS`]), whose channels from 11 keep
    /// what is written, or 15 on the BCM2835 ([`BCM2835_CHANNELS`]). The
    /// same line may serve several channels (RS3).
    pub fn new(memory: GuestMemory, bus_mask: u32, lines: Vec<Arc<dyn IrqLine>>) -> Self {
        let count = lines.len().min(BCM2835_CHANNELS);
        let mut grouped: Vec<(Arc<dyn IrqLine>, u16)> = Vec::new();
        for (channel, line) in lines.into_iter().enumerate().take(count) {
            match grouped
                .iter_mut()
                .find(|(known, _)| Arc::ptr_eq(known, &line))
            {
                Some((_, mask)) => *mask |= 1 << channel,
                None => grouped.push((line, 1 << channel)),
            }
        }
        Self {
            memory,
            bus_mask,
            channels: vec![Channel::default(); count],
            lines: grouped,
            enable: ENABLE_RESET,
            upper: vec![0; ((INT_STATUS - count as u64 * 0x100) / 4) as usize],
            ports: Vec::new(),
            warned: false,
        }
    }

    /// Put a peripheral's data register at bus address `bus`, paced by
    /// DREQ `dreq` (the `PERMAP` of a transfer).
    pub fn attach(&mut self, dreq: u32, bus: u32, port: Arc<Mutex<dyn DreqPort>>) {
        self.ports.push(Port { dreq, bus, port });
    }

    /// Go on with each channel that waits for its peripheral.
    pub fn poll(&mut self) {
        let waiting: Vec<usize> = (0..self.channels.len())
            .filter(|&index| {
                let channel = &self.channels[index];
                channel.held && channel.cs & CS_ACTIVE != 0
            })
            .collect();
        if waiting.is_empty() {
            return;
        }
        for index in waiting {
            self.run(index, false);
        }
        self.update();
    }

    fn int_status(&self) -> u16 {
        self.channels
            .iter()
            .enumerate()
            .filter(|(_, channel)| channel.cs & CS_INT != 0)
            .fold(0, |mask, (index, _)| mask | 1 << index)
    }

    fn update(&self) {
        let status = self.int_status();
        for (line, mask) in &self.lines {
            line.set_level(status & mask != 0);
        }
    }

    fn not_modelled(&mut self, what: &str) {
        if !self.warned {
            self.warned = true;
            log::info!("raspi dma: {what} is not modelled; the transfer is skipped");
        }
    }

    /// The RAM address of a bus address, or `None` for a peripheral.
    fn ram(&self, bus: u32) -> Option<u64> {
        ((bus >> 24) != 0x7e).then_some(u64::from(bus & self.bus_mask))
    }

    fn port_at(&self, bus: u32) -> Option<Arc<Mutex<dyn DreqPort>>> {
        self.ports
            .iter()
            .find(|port| port.bus == bus & !3)
            .map(|port| port.port.clone())
    }

    fn read_ram(&self, address: u64, bytes: &mut [u8]) -> bool {
        self.memory.read_slice(bytes, GuestAddress(address)).is_ok()
    }

    /// Copy one control block's transfer.
    fn transfer(
        &mut self,
        ti: u32,
        source: u32,
        destination: u32,
        length: u32,
        stride: u32,
    ) -> Outcome {
        let ports = (self.port_at(source), self.port_at(destination));
        if ports.0.is_some() || ports.1.is_some() {
            return self.port_transfer(ti, source, destination, length, ports);
        }
        if ti & (TI_S_DREQ | TI_D_DREQ) != 0 {
            self.not_modelled("a transfer paced by the DREQ of a peripheral that is not here");
            return Outcome::Done(source, destination);
        }
        let (Some(mut from), Some(mut to)) = (self.ram(source), self.ram(destination)) else {
            self.not_modelled("a transfer to or from a peripheral");
            return Outcome::Done(source, destination);
        };
        let (start_from, start_to) = (from, to);
        let (row, rows) = if ti & TI_TDMODE != 0 {
            (
                (length & 0xffff) as usize,
                ((length >> 16) & 0x3fff) as usize + 1,
            )
        } else {
            ((length & 0x3fff_ffff) as usize, 1)
        };
        let source_stride = i64::from(stride as u16 as i16);
        let destination_stride = i64::from((stride >> 16) as u16 as i16);
        let mut buffer = vec![0u8; row.min(PIECE)];
        for row_index in 0..rows {
            let mut done = 0;
            while done < row {
                let count = (row - done).min(PIECE);
                let piece = &mut buffer[..count];
                if ti & TI_S_IGNORE != 0 {
                    piece.fill(0);
                } else if ti & TI_S_INC != 0 {
                    if !self.read_ram(from + done as u64, piece) {
                        return Outcome::Fault;
                    }
                } else {
                    // A source that does not move repeats its word.
                    let mut word = [0u8; 4];
                    if !self.read_ram(from, &mut word) {
                        return Outcome::Fault;
                    }
                    for (index, byte) in piece.iter_mut().enumerate() {
                        *byte = word[(done + index) % 4];
                    }
                }
                if ti & TI_D_IGNORE == 0 {
                    let (at, bytes) = if ti & TI_D_INC != 0 {
                        (to + done as u64, &piece[..])
                    } else {
                        (to, &piece[count.saturating_sub(4)..])
                    };
                    if self.memory.write_slice(bytes, GuestAddress(at)).is_err() {
                        return Outcome::Fault;
                    }
                }
                done += count;
            }
            if ti & TI_S_INC != 0 {
                from = from.wrapping_add(row as u64);
            }
            if ti & TI_D_INC != 0 {
                to = to.wrapping_add(row as u64);
            }
            // The strides go between the rows.
            if row_index + 1 < rows {
                from = from.wrapping_add_signed(source_stride);
                to = to.wrapping_add_signed(destination_stride);
            }
        }
        // The address registers end where the transfer did, in the alias
        // of the bus address they started in.
        let end = |bus: u32, start: u64, now: u64| bus.wrapping_add(now.wrapping_sub(start) as u32);
        Outcome::Done(
            end(source, start_from, from),
            end(destination, start_to, to),
        )
    }

    /// A transfer between RAM and a peripheral's data register, in one
    /// dimension. Paced by the DREQ of `PERMAP`, it stops where the
    /// peripheral asks for nothing and is held there.
    fn port_transfer(
        &mut self,
        ti: u32,
        mut source: u32,
        mut destination: u32,
        length: u32,
        ports: (Option<SharedPort>, Option<SharedPort>),
    ) -> Outcome {
        let (from_port, to_port) = match ports {
            (Some(port), None) if self.ram(destination).is_some() => (Some(port), None),
            (None, Some(port)) if self.ram(source).is_some() => (None, Some(port)),
            _ => {
                self.not_modelled("a transfer between two peripherals");
                return Outcome::Done(source, destination);
            }
        };
        if ti & TI_TDMODE != 0 {
            self.not_modelled("a 2D transfer to or from a peripheral");
            return Outcome::Done(source, destination);
        }
        let paced = ti & (TI_S_DREQ | TI_D_DREQ) != 0;
        let permap = (ti >> TI_PERMAP_SHIFT) & 0x1f;
        let pacer = if paced && permap != 0 {
            match self.ports.iter().find(|port| port.dreq == permap) {
                Some(port) => Some(port.port.clone()),
                None => {
                    self.not_modelled("a DREQ of a peripheral that is not here");
                    return Outcome::Done(source, destination);
                }
            }
        } else {
            None
        };
        let mut left = (length & 0x3fff_ffff) as usize;
        let mut buffer = vec![0u8; left.min(PIECE)];
        while left > 0 {
            if let Some(pacer) = &pacer
                && !pacer.lock().dreq()
            {
                return Outcome::Held(source, destination, left as u32);
            }
            let count = left.min(PIECE);
            let piece = &mut buffer[..count];
            let moved = if let Some(port) = &from_port {
                let mut given = port.lock().read(piece);
                if given == 0 {
                    if paced {
                        return Outcome::Held(source, destination, left as u32);
                    }
                    piece.fill(0);
                    given = count;
                }
                if ti & TI_D_IGNORE == 0 {
                    let to = self.ram(destination).unwrap_or_default();
                    let (at, bytes) = if ti & TI_D_INC != 0 {
                        (to, &piece[..given])
                    } else {
                        (to, &piece[given.saturating_sub(4)..given])
                    };
                    if self.memory.write_slice(bytes, GuestAddress(at)).is_err() {
                        return Outcome::Fault;
                    }
                }
                given
            } else {
                let from = self.ram(source).unwrap_or_default();
                if ti & TI_S_IGNORE != 0 {
                    piece.fill(0);
                } else if ti & TI_S_INC != 0 {
                    if !self.read_ram(from, piece) {
                        return Outcome::Fault;
                    }
                } else {
                    let mut word = [0u8; 4];
                    if !self.read_ram(from, &mut word) {
                        return Outcome::Fault;
                    }
                    for (index, byte) in piece.iter_mut().enumerate() {
                        *byte = word[index % 4];
                    }
                }
                let port = to_port.as_ref().expect("a port at one end");
                let taken = port.lock().write(piece);
                if taken == 0 {
                    if paced {
                        return Outcome::Held(source, destination, left as u32);
                    }
                    count
                } else {
                    taken
                }
            };
            if ti & TI_S_INC != 0 {
                source = source.wrapping_add(moved as u32);
            }
            if ti & TI_D_INC != 0 {
                destination = destination.wrapping_add(moved as u32);
            }
            left -= moved.min(left);
        }
        Outcome::Done(source, destination)
    }

    /// Run the chain of control blocks of a channel, from a held block or
    /// from `CONBLK_AD`, to its end or to a block that waits for its DREQ.
    /// A start with no block to run leaves the channel active and idle, as
    /// QEMU's `raspi3b` does and Linux's `bcm2835-dma` expects (it writes
    /// `ACTIVE` to a finished channel); `ran` says a block was in progress
    /// before the call (an abort of a held block), so the chain ends.
    fn run(&mut self, index: usize, ran: bool) {
        let mut blocks = 0;
        let mut ran = ran || self.channels[index].held;
        loop {
            if !self.channels[index].held {
                if self.channels[index].conblk == 0 || blocks == MAX_BLOCKS {
                    break;
                }
                let Some(address) = self.ram(self.channels[index].conblk) else {
                    self.channels[index].cs |= CS_ERROR;
                    break;
                };
                let mut raw = [0u8; 32];
                if !self.read_ram(address, &mut raw) {
                    self.channels[index].cs |= CS_ERROR;
                    break;
                }
                let word =
                    |at: usize| u32::from_le_bytes(raw[at * 4..at * 4 + 4].try_into().unwrap());
                self.channels[index].block = [word(0), word(1), word(2), word(3), word(4), word(5)];
            }
            self.channels[index].held = false;
            blocks += 1;
            ran = true;
            let [ti, source, destination, length, stride, _] = self.channels[index].block;
            match self.transfer(ti, source, destination, length, stride) {
                Outcome::Done(source, destination) => {
                    let channel = &mut self.channels[index];
                    channel.block[1] = source;
                    channel.block[2] = destination;
                    // What is left: no byte of a row. A 2D length keeps its
                    // count of rows, as QEMU's `raspi3b` reads it.
                    channel.block[3] = if ti & TI_TDMODE != 0 {
                        length & 0x3fff_0000
                    } else {
                        0
                    };
                }
                Outcome::Fault => {
                    log::warn!(
                        "raspi dma: channel {index}: a transfer from {source:#x} to \
                         {destination:#x} leaves RAM"
                    );
                    self.channels[index].cs |= CS_ERROR;
                }
                Outcome::Held(source, destination, left) => {
                    let channel = &mut self.channels[index];
                    channel.block[1] = source;
                    channel.block[2] = destination;
                    channel.block[3] = left;
                    channel.held = true;
                    return;
                }
            }
            if ti & TI_INT_EN != 0 {
                self.channels[index].cs |= CS_INT;
            }
            self.channels[index].conblk = self.channels[index].block[5];
        }
        if blocks == MAX_BLOCKS {
            log::warn!("raspi dma: channel {index}: a chain of {MAX_BLOCKS} blocks was cut");
        }
        if ran {
            let channel = &mut self.channels[index];
            channel.cs = (channel.cs & !CS_ACTIVE) | CS_END | CS_PAUSED;
        }
    }

    fn count(&self) -> u64 {
        self.channels.len() as u64
    }

    fn read_register(&self, offset: u64) -> u32 {
        match offset {
            INT_STATUS => u32::from(self.int_status()),
            ENABLE => self.enable,
            _ if offset < self.count() * 0x100 => {
                let channel = &self.channels[(offset / 0x100) as usize];
                match offset % 0x100 {
                    0x00 => channel.cs,
                    0x04 => channel.conblk,
                    register @ 0x08..=0x1c => channel.block[(register as usize - 8) / 4],
                    0x20 => channel.debug,
                    _ => 0,
                }
            }
            _ => self
                .upper
                .get(self.upper_index(offset))
                .copied()
                .unwrap_or(0),
        }
    }

    fn upper_index(&self, offset: u64) -> usize {
        (offset.saturating_sub(self.count() * 0x100) / 4) as usize
    }

    fn write_register(&mut self, offset: u64, value: u32) {
        match offset {
            INT_STATUS => {}
            ENABLE => self.enable = value,
            _ if offset < self.count() * 0x100 => {
                let index = (offset / 0x100) as usize;
                let channel = &mut self.channels[index];
                match offset % 0x100 {
                    0x00 => {
                        if value & CS_RESET != 0 {
                            // The registers of the last block stay, as on
                            // QEMU's `raspi3b`.
                            *channel = Channel {
                                block: channel.block,
                                ..Channel::default()
                            };
                        } else {
                            // END and INT clear when 1 is written.
                            let cleared = channel.cs & !(value & (CS_END | CS_INT));
                            channel.cs =
                                (cleared & !CS_KEPT & !CS_ABORT & !CS_ACTIVE) | (value & CS_KEPT);
                            // ABORT ends the current block and goes on with
                            // the next.
                            let aborted = value & CS_ABORT != 0 && channel.held;
                            if aborted {
                                channel.held = false;
                                channel.conblk = channel.block[5];
                            }
                            if value & CS_ACTIVE != 0 {
                                channel.cs = (channel.cs | CS_ACTIVE) & !CS_PAUSED;
                                self.run(index, aborted);
                            } else if aborted {
                                channel.cs |= CS_END | CS_PAUSED;
                            }
                        }
                    }
                    0x04 => channel.conblk = value,
                    // NEXTCONBK: the guest clears it to stop a chain.
                    0x1c => channel.block[5] = value,
                    // The error bits of DEBUG clear when 1 is written.
                    0x20 => channel.debug &= !(value & 7),
                    _ => {}
                }
            }
            _ => {
                let index = self.upper_index(offset);
                // The reset and abort bits of a channel clear at once.
                let value = if offset.is_multiple_of(0x100) {
                    value & !(CS_RESET | CS_ABORT)
                } else {
                    value
                };
                if let Some(slot) = self.upper.get_mut(index) {
                    *slot = value;
                }
            }
        }
        self.update();
    }
}

impl BusDevice for Dma {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        let value = self.read_register(offset & !3);
        super::put(offset, value, data);
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        self.write_register(offset & !3, super::take(offset, data));
    }
}

impl Resettable for Dma {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.channels.fill(Channel::default());
        self.enable = ENABLE_RESET;
        self.upper.fill(0);
        self.warned = false;
        self.update();
        Ok(())
    }
}

const MAGIC: &[u8; 8] = b"RPIDMA01";

/// The engine in a snapshot. A chain runs inside the write that starts it,
/// to its end or to a block that waits for its DREQ, whose progress is in
/// the channel's registers and its `held` flag.
#[derive(serde::Serialize, serde::Deserialize)]
struct Saved {
    channels: Vec<Channel>,
    enable: u32,
    upper: Vec<u32>,
}

impl Snapshot for Dma {
    fn state_id(&self) -> String {
        "raspi/dma".into()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        super::save_state(
            MAGIC,
            &Saved {
                channels: self.channels.to_vec(),
                enable: self.enable,
                upper: self.upper.clone(),
            },
        )
    }

    fn restore_state(&mut self, bytes: &[u8]) -> Result<(), DeviceError> {
        let saved: Saved = super::load_state(MAGIC, bytes, "raspi/dma")?;
        if saved.channels.len() != self.channels.len() {
            return Err(DeviceError::State(
                "raspi/dma: the state has another count of channels".into(),
            ));
        }
        let channels = saved.channels;
        if saved.upper.len() != self.upper.len() {
            return Err(DeviceError::State(
                "raspi/dma: the state has another register block".into(),
            ));
        }
        self.channels = channels;
        self.enable = saved.enable;
        self.upper = saved.upper;
        self.update();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    const RAM: u64 = 0x10_0000;
    const BUS: u32 = 0xc000_0000;

    #[derive(Default)]
    struct Line(AtomicBool);

    impl IrqLine for Line {
        fn set_level(&self, high: bool) {
            self.0.store(high, Ordering::SeqCst);
        }
    }

    fn dma() -> (Dma, Vec<Arc<Line>>) {
        let memory = GuestMemory::from_ranges(&[(GuestAddress(RAM), 0x10_0000)]).unwrap();
        let lines: Vec<Arc<Line>> = (0..10).map(|_| Arc::new(Line::default())).collect();
        // Channels 9 and 10 share a line, as on the BCM2711.
        let mut wired: Vec<Arc<dyn IrqLine>> = lines
            .iter()
            .map(|line| line.clone() as Arc<dyn IrqLine>)
            .collect();
        wired.push(wired[9].clone());
        (Dma::new(memory, 0x3fff_ffff, wired), lines)
    }

    fn write(dma: &mut Dma, offset: u64, value: u32) {
        dma.write(offset, &value.to_le_bytes());
    }

    fn read(dma: &mut Dma, offset: u64) -> u32 {
        let mut data = [0; 4];
        dma.read(offset, &mut data);
        u32::from_le_bytes(data)
    }

    fn block(dma: &Dma, at: u64, words: [u32; 8]) {
        let bytes: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        dma.memory.write_slice(&bytes, GuestAddress(at)).unwrap();
    }

    #[test]
    fn a_chain_of_two_blocks_copies_and_interrupts_once_at_its_end() {
        let (mut dma, lines) = dma();
        let source = RAM + 0x1000;
        dma.memory
            .write_slice(b"hello, raspi!!!!", GuestAddress(source))
            .unwrap();
        let inc = TI_S_INC | TI_D_INC;
        block(
            &dma,
            RAM,
            [
                inc,
                BUS | source as u32,
                BUS | (RAM + 0x2000) as u32,
                8,
                0,
                BUS | (RAM + 0x20) as u32,
                0,
                0,
            ],
        );
        block(
            &dma,
            RAM + 0x20,
            [
                inc | TI_INT_EN,
                BUS | (source + 8) as u32,
                BUS | (RAM + 0x2008) as u32,
                8,
                0,
                0,
                0,
                0,
            ],
        );
        write(&mut dma, 0x04, BUS | RAM as u32);
        write(&mut dma, 0x00, CS_ACTIVE);
        let cs = read(&mut dma, 0x00);
        assert_eq!(cs & (CS_ACTIVE | CS_END | CS_INT), CS_END | CS_INT);
        let mut copied = [0u8; 16];
        dma.memory
            .read_slice(&mut copied, GuestAddress(RAM + 0x2000))
            .unwrap();
        assert_eq!(&copied, b"hello, raspi!!!!");
        assert!(lines[0].0.load(Ordering::SeqCst));
        assert_eq!(read(&mut dma, INT_STATUS), 1);
        write(&mut dma, 0x00, CS_INT | CS_END);
        assert_eq!(read(&mut dma, 0x00) & (CS_END | CS_INT), 0);
        assert!(!lines[0].0.load(Ordering::SeqCst));
    }

    #[test]
    fn a_2d_block_copies_rows_from_the_bottom_with_a_negative_stride() {
        let (mut dma, _) = dma();
        // Four rows of 8 bytes, 16 bytes apart: move rows 0 to 2 down by
        // one, from the bottom row upwards, as `bcm2708_fb` copies an area
        // to a lower place.
        let screen = RAM + 0x4000;
        for row in 0..4u8 {
            dma.memory
                .write_slice(&[row + 1; 8], GuestAddress(screen + 16 * u64::from(row)))
                .unwrap();
        }
        let pitch = 16i32;
        let width = 8i32;
        let stride = (((-pitch - width) as u32) << 16) | ((-pitch - width) as u16 as u32);
        let source = BUS | (screen + 16 * 2) as u32;
        let destination = BUS | (screen + 16 * 3) as u32;
        let length = (2 << 16) | 8;
        block(
            &dma,
            RAM,
            [
                TI_S_INC | TI_D_INC | TI_TDMODE,
                source,
                destination,
                length,
                stride,
                0,
                0,
                0,
            ],
        );
        write(&mut dma, 0x04, BUS | RAM as u32);
        write(&mut dma, 0x00, CS_ACTIVE);
        let mut screen_bytes = [0u8; 64];
        dma.memory
            .read_slice(&mut screen_bytes, GuestAddress(screen))
            .unwrap();
        for (row, value) in [1u8, 1, 2, 3].iter().enumerate() {
            assert_eq!(
                &screen_bytes[row * 16..row * 16 + 8],
                &[*value; 8],
                "row {row}"
            );
        }
    }

    #[test]
    fn a_shared_line_stays_high_while_either_channel_interrupts() {
        let (mut dma, lines) = dma();
        for channel in [9u64, 10] {
            block(
                &dma,
                RAM + 0x40 * channel,
                [
                    TI_INT_EN | TI_S_IGNORE | TI_D_INC,
                    0,
                    BUS | 0x18_0000,
                    4,
                    0,
                    0,
                    0,
                    0,
                ],
            );
            write(
                &mut dma,
                channel * 0x100 + 4,
                BUS | (RAM + 0x40 * channel) as u32,
            );
            write(&mut dma, channel * 0x100, CS_ACTIVE);
        }
        assert_eq!(read(&mut dma, INT_STATUS), 0x600);
        write(&mut dma, 0x900, CS_INT);
        assert!(lines[9].0.load(Ordering::SeqCst));
        write(&mut dma, 0xa00, CS_INT);
        assert!(!lines[9].0.load(Ordering::SeqCst));
    }

    #[test]
    fn peripherals_and_dreqs_are_skipped_and_a_reset_clears_the_channel() {
        let (mut dma, _) = dma();
        block(
            &dma,
            RAM,
            [
                TI_S_INC | TI_D_DREQ,
                BUS | RAM as u32,
                0x7e20_1000,
                4,
                0,
                0,
                0,
                0,
            ],
        );
        write(&mut dma, 0x104, BUS | RAM as u32);
        write(&mut dma, 0x100, CS_ACTIVE | 1 << 16);
        assert_eq!(read(&mut dma, 0x100), CS_END | CS_PAUSED | 1 << 16);
        assert_eq!(read(&mut dma, 0x108), TI_S_INC | TI_D_DREQ);
        write(&mut dma, 0x100, CS_RESET);
        assert_eq!(read(&mut dma, 0x100), 0);
        // The 40-bit channels keep what is written, without reset and abort.
        write(&mut dma, 0xb00, CS_RESET | 5);
        assert_eq!(read(&mut dma, 0xb00), 5);
    }
}
