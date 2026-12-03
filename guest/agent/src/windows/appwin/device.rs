//! The window device as the helper reaches it (DESIGN.md H4): every IVSHMEM
//! interface is opened and mapped, and the one whose header has version 2 and
//! the windows feature is kept. The version-1 monitor device is left alone:
//! its mapping is released at once by closing the handle (F5, K5).

use std::ffi::c_void;

use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CM_Get_Device_Interface_List_SizeW,
    CM_Get_Device_Interface_ListW, CR_SUCCESS,
};
use windows_sys::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::core::GUID;

use crate::appwin::region::{self, Memory};
use crate::windows::proc::Owned;

/// The device interface of the Red Hat IVSHMEM driver
/// (`guest/vdisplay-windows/ivshmem.h`).
const IVSHMEM_INTERFACE: GUID = GUID::from_u128(0xdf576976_569d_4672_95a0_f57e4ea0b210);
const IOCTL_SIZE: u32 = 0x0022_2004;
const IOCTL_MAP: u32 = 0x0022_2008;
const IOCTL_RING: u32 = 0x0022_2010;
/// Write-combined, as the monitor driver maps its region.
const CACHE_WRITE_COMBINED: u8 = 2;

#[repr(C)]
#[derive(Default)]
struct Mapping {
    peer_id: u16,
    size: u64,
    memory: usize,
    vectors: u16,
}

#[repr(C)]
struct Ring {
    peer_id: u16,
    vector: u16,
}

/// The mapped window device. Closing the handle releases the mapping, so the
/// value owns both.
pub struct Device {
    handle: Owned,
    base: *mut u8,
    size: u64,
    pub path: String,
}

impl Device {
    /// A view of the region for the slot writer.
    pub fn memory(&self) -> Memory {
        // SAFETY: the driver maps the whole BAR page aligned, and it stays
        // mapped while the handle is open; the writer lives inside the
        // helper's run, which keeps the device.
        unsafe { Memory::new(self.base, self.size) }
    }

    /// Rings the doorbell: the host reads the slots now and not at its next
    /// poll.
    pub fn ring(&self) -> bool {
        let request = Ring {
            peer_id: 0,
            vector: 0,
        };
        let mut returned = 0u32;
        // SAFETY: an open device handle and an input buffer of the size given.
        unsafe {
            DeviceIoControl(
                self.handle.0,
                IOCTL_RING,
                &request as *const Ring as *const c_void,
                size_of::<Ring>() as u32,
                std::ptr::null_mut(),
                0,
                &mut returned,
                std::ptr::null_mut(),
            ) != 0
        }
    }
}

fn os_error() -> std::io::Error {
    std::io::Error::last_os_error()
}

/// Every IVSHMEM interface path that is present, NUL terminated.
fn interfaces() -> Result<Vec<Vec<u16>>, String> {
    let mut length = 0u32;
    // SAFETY: valid pointers; the list is double-NUL terminated.
    unsafe {
        if CM_Get_Device_Interface_List_SizeW(
            &mut length,
            &IVSHMEM_INTERFACE,
            std::ptr::null(),
            CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
        ) != CR_SUCCESS
        {
            return Err("CM_Get_Device_Interface_List_SizeW failed".into());
        }
        let mut buffer = vec![0u16; length as usize + 2];
        if CM_Get_Device_Interface_ListW(
            &IVSHMEM_INTERFACE,
            std::ptr::null(),
            buffer.as_mut_ptr(),
            buffer.len() as u32,
            CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
        ) != CR_SUCCESS
        {
            return Err("CM_Get_Device_Interface_ListW failed".into());
        }
        Ok(buffer
            .split(|c| *c == 0)
            .filter(|s| !s.is_empty())
            .map(|s| s.iter().copied().chain([0]).collect())
            .collect())
    }
}

/// Opens and maps one interface; the error names the step that refused.
fn map(path: &[u16], step: &mut dyn FnMut(&str)) -> Result<Device, String> {
    let text = String::from_utf16_lossy(&path[..path.len() - 1]);
    // SAFETY: a NUL-terminated path; the out buffers have the sizes given.
    unsafe {
        step(&format!("device: open {text}"));
        let raw = CreateFileW(
            path.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        );
        if raw == INVALID_HANDLE_VALUE {
            return Err(format!("open {text}: {}", os_error()));
        }
        let handle = Owned(raw);
        let mut size = 0u64;
        let mut returned = 0u32;
        step(&format!("device: IOCTL_SIZE of {text}"));
        if DeviceIoControl(
            handle.0,
            IOCTL_SIZE,
            std::ptr::null(),
            0,
            &mut size as *mut u64 as *mut c_void,
            8,
            &mut returned,
            std::ptr::null_mut(),
        ) == 0
        {
            return Err(format!("size of {text}: {}", os_error()));
        }
        let mut mapping = Mapping::default();
        step(&format!("device: IOCTL_MAP of {text}"));
        if DeviceIoControl(
            handle.0,
            IOCTL_MAP,
            &CACHE_WRITE_COMBINED as *const u8 as *const c_void,
            1,
            &mut mapping as *mut Mapping as *mut c_void,
            size_of::<Mapping>() as u32,
            &mut returned,
            std::ptr::null_mut(),
        ) == 0
        {
            return Err(format!("map {text}: {}", os_error()));
        }
        if mapping.memory == 0 || mapping.size != size || mapping.memory % 8 != 0 {
            return Err(format!("map {text}: no memory, or a size that differs"));
        }
        Ok(Device {
            handle,
            base: mapping.memory as *mut u8,
            size,
            path: text,
        })
    }
}

/// The window device: the first IVSHMEM interface whose header the slot
/// writer accepts. The error lists why each one was not taken. `step` hears
/// each driver call before it is made.
pub fn open(step: &mut dyn FnMut(&str)) -> Result<Device, String> {
    step("device: list the IVSHMEM interfaces");
    let paths = interfaces()?;
    if paths.is_empty() {
        return Err("no IVSHMEM device: the machine has no window device, or the IVSHMEM driver is not installed or did not load (it loads only with Secure Boot off)".into());
    }
    let mut refused = Vec::new();
    for path in paths {
        match map(&path, step) {
            Ok(device) => match region::validate(&device.memory()) {
                Ok(_) => return Ok(device),
                // Dropping the device closes the handle and the mapping.
                Err(why) => {
                    step(&format!("device: close {}", device.path));
                    refused.push(format!("{}: {why}", device.path))
                }
            },
            Err(why) => refused.push(why),
        }
    }
    Err(format!("no window device: {}", refused.join("; ")))
}
