use std::sync::Arc;

use vm_memory::{Bytes, GuestAddress};

use crate::{DeviceError, GuestMemory};

use super::state::{Reader, Writer};

/// A bus that a controller does its DMA on when its memory is not one
/// mapping: each access is translated as it happens. `false`: the address
/// did not translate, and nothing more was read or written.
///
/// The xHCI core of an Apple M1's type C port under a macOS kernel is
/// behind such a bus (phase macos-m1, MC7d): that kernel maps a buffer in
/// its DART and invalidates nothing, so the translation of the last
/// invalidation, which a window of the DART is, does not hold the buffer.
pub trait BusMemory: Send + Sync {
    fn read(&self, address: u64, bytes: &mut [u8]) -> bool;
    fn write(&self, address: u64, bytes: &[u8]) -> bool;
}

/// What a controller reads and writes its rings, contexts and buffers in.
pub(super) trait DmaMemory {
    fn dma_read(&self, addr: u64, bytes: &mut [u8]) -> Result<(), DeviceError>;
    fn dma_write(&self, addr: u64, bytes: &[u8]) -> Result<(), DeviceError>;
}

impl DmaMemory for GuestMemory {
    fn dma_read(&self, addr: u64, bytes: &mut [u8]) -> Result<(), DeviceError> {
        self.read_slice(bytes, GuestAddress(addr))
            .map_err(|e| DeviceError::Memory(e.to_string()))
    }

    fn dma_write(&self, addr: u64, bytes: &[u8]) -> Result<(), DeviceError> {
        self.write_slice(bytes, GuestAddress(addr))
            .map_err(|e| DeviceError::Memory(e.to_string()))
    }
}

/// The memory of a controller: guest memory, or a window of it, unless
/// the machine gave it a bus ([`BusMemory`]).
pub(super) struct Dma {
    pub memory: GuestMemory,
    pub bus: Option<Arc<dyn BusMemory>>,
}

impl DmaMemory for Dma {
    fn dma_read(&self, addr: u64, bytes: &mut [u8]) -> Result<(), DeviceError> {
        match &self.bus {
            None => self.memory.dma_read(addr, bytes),
            Some(bus) if bus.read(addr, bytes) => Ok(()),
            Some(_) => Err(DeviceError::Memory(format!(
                "USB DMA: a read of {} bytes at {addr:#x} did not translate",
                bytes.len()
            ))),
        }
    }

    fn dma_write(&self, addr: u64, bytes: &[u8]) -> Result<(), DeviceError> {
        match &self.bus {
            None => self.memory.dma_write(addr, bytes),
            Some(bus) if bus.write(addr, bytes) => Ok(()),
            Some(_) => Err(DeviceError::Memory(format!(
                "USB DMA: a write of {} bytes at {addr:#x} did not translate",
                bytes.len()
            ))),
        }
    }
}

pub(super) fn read<const N: usize>(
    mem: &impl DmaMemory,
    addr: u64,
) -> Result<[u8; N], DeviceError> {
    addr.checked_add(N as u64)
        .ok_or_else(|| DeviceError::Memory("USB DMA overflow".into()))?;
    #[cfg(test)]
    super::dma_probe::count();
    let mut bytes = [0; N];
    mem.dma_read(addr, &mut bytes)?;
    Ok(bytes)
}

pub(super) fn write(mem: &impl DmaMemory, addr: u64, bytes: &[u8]) -> Result<(), DeviceError> {
    addr.checked_add(bytes.len() as u64)
        .ok_or_else(|| DeviceError::Memory("USB DMA overflow".into()))?;
    mem.dma_write(addr, bytes)
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Trb {
    pub parameter: u64,
    pub status: u32,
    pub control: u32,
}

impl Trb {
    pub fn read(mem: &impl DmaMemory, addr: u64) -> Result<Self, DeviceError> {
        let b = read::<16>(mem, addr)?;
        Ok(Self {
            parameter: u64::from_le_bytes(b[..8].try_into().unwrap()),
            status: u32::from_le_bytes(b[8..12].try_into().unwrap()),
            control: u32::from_le_bytes(b[12..].try_into().unwrap()),
        })
    }
    pub fn write(self, mem: &impl DmaMemory, addr: u64) -> Result<(), DeviceError> {
        let mut b = [0; 16];
        b[..8].copy_from_slice(&self.parameter.to_le_bytes());
        b[8..12].copy_from_slice(&self.status.to_le_bytes());
        b[12..].copy_from_slice(&self.control.to_le_bytes());
        write(mem, addr, &b)
    }
    pub fn kind(self) -> u32 {
        (self.control >> 10) & 63
    }
    pub fn length(self) -> usize {
        (self.status & 0x1ffff) as usize
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Ring {
    pub pointer: u64,
    pub cycle: bool,
}

/// What `Ring::pop_within` found.
pub(super) enum Pop {
    /// The TRB at this address, now consumed.
    Trb(u64, Trb),
    /// The next TRB is not the guest's to give yet.
    Empty,
    /// The caller's reads ran out first.
    Spent,
}

impl Ring {
    pub fn new(value: u64) -> Self {
        Self {
            pointer: value & !15,
            cycle: value & 1 != 0,
        }
    }
    pub fn value(self) -> u64 {
        self.pointer | u64::from(self.cycle)
    }
    /// Take the next TRB the guest has queued, following Link TRBs. Each TRB
    /// read, Link TRBs included, is charged to `reads`: with none left this
    /// reads nothing more and answers `Pop::Spent`. Link-only loops are
    /// bounded, as are callers' command/TD walks.
    pub fn pop_within(
        &mut self,
        mem: &impl DmaMemory,
        reads: &mut usize,
    ) -> Result<Pop, DeviceError> {
        for _ in 0..256 {
            if *reads == 0 {
                return Ok(Pop::Spent);
            }
            *reads -= 1;
            let trb = Trb::read(mem, self.pointer)?;
            if (trb.control & 1 != 0) != self.cycle {
                return Ok(Pop::Empty);
            }
            let addr = self.pointer;
            if trb.kind() == 6 {
                self.pointer = trb.parameter & !15;
                if trb.control & 2 != 0 {
                    self.cycle = !self.cycle;
                }
            } else {
                self.pointer = self
                    .pointer
                    .checked_add(16)
                    .ok_or_else(|| DeviceError::Memory("USB ring overflow".into()))?;
                return Ok(Pop::Trb(addr, trb));
            }
        }
        Err(DeviceError::Other("USB ring contains a link loop".into()))
    }
    pub fn save(self, w: &mut Writer) {
        w.u64(self.pointer);
        w.u64(u64::from(self.cycle));
    }
    pub fn restore(r: &mut Reader<'_>) -> Result<Self, DeviceError> {
        let pointer = r.u64()?;
        if pointer & 15 != 0 {
            return Err(super::state::invalid());
        }
        Ok(Self {
            pointer,
            cycle: r.bool()?,
        })
    }
}
