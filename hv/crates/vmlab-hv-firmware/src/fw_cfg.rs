//! Firmware configuration protocol: QEMU's published `specs/fw_cfg.rst`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use vm_memory::{Bytes, GuestAddress};
use vmlab_hv_devices::{BusDevice, DeviceError, GuestMemory, Snapshot};

pub const IO_BASE: u16 = 0x510;
pub const IO_SIZE: u16 = 12;
const DIRECTORY: u16 = 0x19;
const FIRST_FILE: u16 = 0x20;

/// The most zero bytes one DMA read writes past the end of its item. A
/// longer read fails with the error bit and writes nothing, so a guest
/// length of up to 4 GiB costs no more than the item and this tail.
pub const DMA_READ_PAST_END_MAX: usize = 64 * 1024;

pub fn validate_file_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name.len() >= 56 || !name.is_ascii() || name.contains('\0') {
        return Err("fw_cfg filename must contain 1..55 non-NUL ASCII bytes".into());
    }
    Ok(())
}

/// Reserve platform and SMI files even when this machine does not expose them.
pub fn validate_extra_file_name(name: &str) -> Result<(), String> {
    validate_file_name(name)?;
    if matches!(
        name,
        "etc/acpi/rsdp"
            | "etc/acpi/tables"
            | "etc/table-loader"
            | "etc/e820"
            | "bootorder"
            | "etc/boot-fail-wait"
            | "etc/system-states"
            | "etc/smbios/smbios-anchor"
            | "etc/smbios/smbios-tables"
            | "bios-geometry"
            | "etc/tpm/config"
            | "etc/tpm/log"
            | "etc/smi/supported-features"
            | "etc/smi/requested-features"
            | "etc/smi/features-ok"
    ) {
        return Err(format!("reserved fw_cfg file {name}"));
    }
    Ok(())
}

#[derive(Clone, Serialize, Deserialize)]
struct Entry {
    data: Vec<u8>,
    writable: bool,
    name: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct State {
    version: u32,
    selector: u16,
    offset: u64,
    dma_address: u64,
    entries: BTreeMap<u16, Entry>,
}

/// Register on I/O ports 0x510..0x51c. DMA uses the supplied guest memory.
pub struct FwCfg {
    memory: GuestMemory,
    state: State,
}

impl FwCfg {
    pub fn new(memory: GuestMemory) -> Self {
        let mut device = Self {
            memory,
            state: State {
                version: 1,
                selector: 0,
                offset: 0,
                dma_address: 0,
                entries: BTreeMap::new(),
            },
        };
        device.insert(0, b"QEMU".to_vec(), false, None);
        device.insert(1, 3u32.to_le_bytes().to_vec(), false, None);
        device.rebuild_directory();
        device
    }

    /// Generate and register the complete q35 firmware input set.
    pub fn for_platform(
        memory: GuestMemory,
        platform: &crate::Platform,
        options: &crate::FirmwareOptions,
    ) -> Result<Self, String> {
        let mut device = Self::new(memory);
        for (key, data) in crate::platform::numeric_items(platform, options)? {
            device.add_numeric(key, data)?;
        }
        let acpi = crate::acpi::generate(platform)?;
        let mut files: BTreeMap<_, _> = crate::platform::ancillary_files(platform, options)?
            .into_iter()
            .collect();
        files.insert("etc/acpi/rsdp".into(), acpi.rsdp);
        files.insert("etc/acpi/tables".into(), acpi.tables);
        files.insert("etc/table-loader".into(), acpi.loader);
        for (name, data) in files {
            device.add_file(&name, data, false)?;
        }
        Ok(device)
    }

    /// Generate and register pc-i440fx firmware inputs without q35 devices.
    pub fn for_pc(
        memory: GuestMemory,
        platform: &crate::pc::Platform,
        options: &crate::FirmwareOptions,
    ) -> Result<Self, String> {
        let mut device = Self::new(memory);
        for (key, data) in crate::pc::numeric_items(platform, options)? {
            device.add_numeric(key, data)?;
        }
        let acpi = crate::pc::generate(platform)?;
        let mut files: BTreeMap<_, _> = crate::pc::ancillary_files(platform, options)?
            .into_iter()
            .collect();
        files.insert("etc/acpi/rsdp".into(), acpi.rsdp);
        files.insert("etc/acpi/tables".into(), acpi.tables);
        files.insert("etc/table-loader".into(), acpi.loader);
        for (name, data) in files {
            device.add_file(&name, data, false)?;
        }
        Ok(device)
    }

    /// Register the firmware inputs of an aarch64 `virt` machine. The files
    /// get the selectors that QEMU gives them: directory order from 0x20.
    pub fn for_virt(memory: GuestMemory, platform: &crate::virt::Platform) -> Result<Self, String> {
        Self::for_virt_files(memory, platform, crate::virt::files(platform)?)
    }

    /// As `for_virt`, with `files` in place of the generated ones, in
    /// directory order: the boot lockstep gives its follower the files of
    /// its leader.
    pub fn for_virt_files(
        memory: GuestMemory,
        platform: &crate::virt::Platform,
        files: Vec<(String, Vec<u8>)>,
    ) -> Result<Self, String> {
        let mut device = Self::new(memory);
        for (key, data) in crate::virt::numeric_items(platform)? {
            device.add_numeric(key, data)?;
        }
        for (name, data) in files {
            device.add_file(&name, data, false)?;
        }
        Ok(device)
    }

    fn insert(&mut self, key: u16, data: Vec<u8>, writable: bool, name: Option<String>) {
        self.state.entries.insert(
            key,
            Entry {
                data,
                writable,
                name,
            },
        );
    }

    /// Numeric items are read-only; architecture-local keys retain bit 15.
    pub fn add_numeric(&mut self, key: u16, data: Vec<u8>) -> Result<(), String> {
        if key & 0x4000 != 0 || key & 0x3fff >= FIRST_FILE || matches!(key, 0 | 1 | DIRECTORY) {
            return Err("reserved fw_cfg numeric key".into());
        }
        self.insert(key, data, false, None);
        Ok(())
    }

    /// Add a fixed-size file. DMA writes are permitted only when `writable`.
    pub fn add_file(&mut self, name: &str, data: Vec<u8>, writable: bool) -> Result<u16, String> {
        validate_file_name(name)?;
        if data.len() > u32::MAX as usize {
            return Err("fw_cfg file exceeds u32 length".into());
        }
        if self
            .state
            .entries
            .values()
            .any(|e| e.name.as_deref() == Some(name))
        {
            return Err(format!("duplicate fw_cfg file {name}"));
        }
        let key = (FIRST_FILE..0x4000)
            .find(|k| !self.state.entries.contains_key(k))
            .ok_or("fw_cfg file directory full")?;
        self.insert(key, data, writable, Some(name.into()));
        self.rebuild_directory();
        Ok(key)
    }

    pub fn file(&self, name: &str) -> Option<&[u8]> {
        self.state
            .entries
            .values()
            .find(|e| e.name.as_deref() == Some(name))
            .map(|e| e.data.as_slice())
    }

    fn rebuild_directory(&mut self) {
        let mut files: Vec<_> = self
            .state
            .entries
            .iter()
            .filter(|(_, e)| e.name.is_some())
            .collect();
        files.sort_by_key(|(_, e)| e.name.as_deref());
        let mut data = (files.len() as u32).to_be_bytes().to_vec();
        for (key, entry) in files {
            data.extend_from_slice(&(entry.data.len() as u32).to_be_bytes());
            data.extend_from_slice(&key.to_be_bytes());
            data.extend_from_slice(&[0; 2]);
            let mut name = [0; 56];
            let bytes = entry.name.as_ref().unwrap().as_bytes();
            name[..bytes.len()].copy_from_slice(bytes);
            data.extend_from_slice(&name);
        }
        self.insert(DIRECTORY, data, false, None);
    }

    fn select(&mut self, selector: u16) {
        self.state.selector = selector & !0x4000;
        self.state.offset = 0;
    }

    fn stream_read(&mut self, data: &mut [u8]) {
        data.fill(0);
        if let Some(entry) = self.state.entries.get(&self.state.selector)
            && let Ok(start) = usize::try_from(self.state.offset)
            && start < entry.data.len()
        {
            let n = data.len().min(entry.data.len() - start);
            data[..n].copy_from_slice(&entry.data[start..start + n]);
        }
        self.state.offset = self.state.offset.saturating_add(data.len() as u64);
    }

    fn dma(&mut self, descriptor: u64) {
        let result = self.transfer(descriptor);
        // An inaccessible descriptor cannot receive completion status.
        let _ = self.memory.write_slice(
            &(u32::from(result.is_err())).to_be_bytes(),
            GuestAddress(descriptor),
        );
    }

    fn transfer(&mut self, descriptor: u64) -> Result<(), ()> {
        let mut header = [0; 16];
        self.memory
            .read_slice(&mut header, GuestAddress(descriptor))
            .map_err(|_| ())?;
        let control = u32::from_be_bytes(header[..4].try_into().unwrap());
        let length = u32::from_be_bytes(header[4..8].try_into().unwrap()) as usize;
        let address = u64::from_be_bytes(header[8..].try_into().unwrap());
        if control & 8 != 0 {
            self.select((control >> 16) as u16);
        }
        if control & 2 != 0 {
            address.checked_add(length as u64).ok_or(())?;
            let data = self
                .state
                .entries
                .get(&self.state.selector)
                .map_or(&[][..], |entry| entry.data.as_slice());
            let start = usize::try_from(self.state.offset)
                .unwrap_or(usize::MAX)
                .min(data.len());
            let n = length.min(data.len() - start);
            // The item's bytes bound the work: a read reaching far past its
            // end is refused rather than zero-filled on the vCPU thread.
            if length - n > DMA_READ_PAST_END_MAX {
                return Err(());
            }
            self.memory
                .write_slice(&data[start..start + n], GuestAddress(address))
                .map_err(|_| ())?;
            if length > n {
                self.memory
                    .write_slice(&vec![0; length - n], GuestAddress(address + n as u64))
                    .map_err(|_| ())?;
            }
            self.state.offset = self.state.offset.saturating_add(length as u64);
        } else if control & 16 != 0 {
            let entry = self.state.entries.get_mut(&self.state.selector).ok_or(())?;
            let start = usize::try_from(self.state.offset).map_err(|_| ())?;
            let end = start.checked_add(length).ok_or(())?;
            if !entry.writable || end > entry.data.len() {
                return Err(());
            }
            let mut buffer = vec![0; length];
            self.memory
                .read_slice(&mut buffer, GuestAddress(address))
                .map_err(|_| ())?;
            entry.data[start..end].copy_from_slice(&buffer);
            self.state.offset = end as u64;
        } else if control & 4 != 0 {
            self.state.offset = self.state.offset.saturating_add(length as u64);
        }
        Ok(())
    }
}

impl BusDevice for FwCfg {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        data.fill(0);
        if offset == 1 && data.len() == 1 {
            self.stream_read(data);
        } else if offset >= 4
            && offset
                .checked_add(data.len() as u64)
                .is_some_and(|end| end <= 12)
        {
            let signature = b"QEMU CFG";
            data.copy_from_slice(&signature[offset as usize - 4..offset as usize - 4 + data.len()]);
        }
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        match (offset, data.len()) {
            (0, 2) => self.select(u16::from_le_bytes(data.try_into().unwrap())),
            (4, 8) => {
                let address = u64::from_be_bytes(data.try_into().unwrap());
                self.state.dma_address = 0;
                self.dma(address);
            }
            (4, 4) => {
                self.state.dma_address = (u32::from_be_bytes(data.try_into().unwrap()) as u64) << 32
            }
            (8, 4) => {
                let address =
                    self.state.dma_address | u32::from_be_bytes(data.try_into().unwrap()) as u64;
                self.state.dma_address = 0;
                self.dma(address);
            }
            _ => {}
        }
    }
}

/// The size of the register block of [`FwCfgMmio`].
pub const MMIO_SIZE: u64 = 0x18;

/// fw_cfg as a memory-mapped device, as the aarch64 `virt` machine has it:
/// the data register at 0 (a read of any width takes that many bytes of the
/// item), the selector at 8 and the DMA address at 16, both big-endian.
pub struct FwCfgMmio(pub FwCfg);

impl FwCfgMmio {
    /// Put the item stream back to where a reset leaves it.
    pub fn rewind(&mut self) {
        self.0.select(0);
        self.0.state.dma_address = 0;
    }
}

/// The item stream and the DMA address are the state of [`FwCfg`].
impl Snapshot for FwCfgMmio {
    fn state_id(&self) -> String {
        self.0.state_id()
    }
    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        self.0.save_state()
    }
    fn restore_state(&mut self, data: &[u8]) -> Result<(), DeviceError> {
        self.0.restore_state(data)
    }
}

impl BusDevice for FwCfgMmio {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        data.fill(0);
        let len = data.len() as u64;
        if offset.checked_add(len).is_some_and(|end| end <= 8) {
            self.0.stream_read(data);
        } else if offset >= 16 && offset.checked_add(len).is_some_and(|end| end <= 24) {
            // A read of the DMA register gives the signature.
            let signature = b"QEMU CFG";
            let at = offset as usize - 16;
            data.copy_from_slice(&signature[at..at + data.len()]);
        }
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        match (offset, data.len()) {
            (8, 2) => self.0.select(u16::from_be_bytes(data.try_into().unwrap())),
            // The DMA register sits at 4 of the port block: 16 here.
            (16, 8) | (16, 4) | (20, 4) => self.0.write(offset - 12, data),
            _ => {}
        }
    }
}

/// The snapshot form of an entry. A read-only entry is the host's input
/// and is the same on both sides of a compatible restore, so it is kept as
/// its length and digest: a splash image costs 32 bytes, not four bytes of
/// JSON per byte. Only a writable entry carries its bytes.
#[derive(Serialize, Deserialize)]
struct SavedEntry {
    name: Option<String>,
    writable: bool,
    len: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    data: Option<Vec<u8>>,
}

#[derive(Serialize, Deserialize)]
struct SavedState {
    version: u32,
    selector: u16,
    offset: u64,
    dma_address: u64,
    entries: BTreeMap<u16, SavedEntry>,
}

#[derive(Deserialize)]
struct Version {
    version: u32,
}

fn sha256_hex(data: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(data)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

impl FwCfg {
    /// The state of `saved` over this device's read-only bytes, or `None`
    /// when the two configurations differ.
    fn restored(&self, saved: SavedState) -> Option<State> {
        if saved.entries.len() != self.state.entries.len() {
            return None;
        }
        let mut entries = BTreeMap::new();
        for (key, entry) in saved.entries {
            let old = self.state.entries.get(&key)?;
            if old.name != entry.name
                || old.writable != entry.writable
                || old.data.len() as u64 != entry.len
            {
                return None;
            }
            let data = if old.writable {
                entry.data.filter(|data| data.len() == old.data.len())?
            } else if entry.sha256.as_deref() == Some(sha256_hex(&old.data).as_str()) {
                old.data.clone()
            } else {
                return None;
            };
            entries.insert(
                key,
                Entry {
                    data,
                    writable: old.writable,
                    name: old.name.clone(),
                },
            );
        }
        Some(State {
            version: 1,
            selector: saved.selector,
            offset: saved.offset,
            dma_address: saved.dma_address,
            entries,
        })
    }
}

impl Snapshot for FwCfg {
    fn state_id(&self) -> String {
        "fw-cfg".into()
    }
    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        let state = &self.state;
        let saved = SavedState {
            version: 2,
            selector: state.selector,
            offset: state.offset,
            dma_address: state.dma_address,
            entries: state
                .entries
                .iter()
                .map(|(key, entry)| {
                    let (sha256, data) = if entry.writable {
                        (None, Some(entry.data.clone()))
                    } else {
                        (Some(sha256_hex(&entry.data)), None)
                    };
                    let saved = SavedEntry {
                        name: entry.name.clone(),
                        writable: entry.writable,
                        len: entry.data.len() as u64,
                        sha256,
                        data,
                    };
                    (*key, saved)
                })
                .collect(),
        };
        serde_json::to_vec(&saved).map_err(|e| DeviceError::State(e.to_string()))
    }
    fn restore_state(&mut self, data: &[u8]) -> Result<(), DeviceError> {
        let incompatible = || DeviceError::State("incompatible fw_cfg configuration".into());
        let version: Version =
            serde_json::from_slice(data).map_err(|e| DeviceError::State(e.to_string()))?;
        if version.version == 2 {
            let saved: SavedState =
                serde_json::from_slice(data).map_err(|e| DeviceError::State(e.to_string()))?;
            self.state = self.restored(saved).ok_or_else(incompatible)?;
            return Ok(());
        }
        // Version 1, written before #2286, carries every entry's bytes.
        let state: State =
            serde_json::from_slice(data).map_err(|e| DeviceError::State(e.to_string()))?;
        if state.version != 1
            || state.entries.len() != self.state.entries.len()
            || state.entries.iter().any(|(key, entry)| {
                self.state.entries.get(key).is_none_or(|old| {
                    old.name != entry.name
                        || old.writable != entry.writable
                        || old.data.len() != entry.data.len()
                        || (!old.writable && old.data != entry.data)
                })
            })
        {
            return Err(incompatible());
        }
        self.state = state;
        Ok(())
    }
}
