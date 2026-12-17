// Copyright 2019 The ChromiumOS Authors
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE.crosvm file.

//! The usbdevfs syscall surface.
//!
//! crosvm calls these ioctls directly on the open `File`; here they sit
//! behind a trait so the device layer can be exercised against a fake
//! kernel side (the unit tests) as well as the real one.

use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
use std::os::raw::{c_int, c_uint, c_void};
use std::ptr;

use super::sys::{
    self, usbdevfs_ctrltransfer, usbdevfs_disconnect_claim, usbdevfs_ioctl, usbdevfs_setinterface,
};

/// The usbdevfs operations a [`super::Device`] needs. Errors carry errno:
/// `WouldBlock` from `reap_urb` means "no completed URB right now" and
/// `NotFound` (ENODEV) means the device is gone.
pub trait UsbFs: Send + Sync {
    /// Physical topology of the open descriptor, even if its address was reused.
    fn connection_info(&self) -> io::Result<sys::usbdevfs_conninfo_ex>;
    /// read(2) the full descriptor blob from the usbdevfs file.
    fn read_descriptors(&self) -> io::Result<Vec<u8>>;
    /// Submit `urb` for asynchronous processing. The URB, and the buffer it
    /// points at, must stay untouched until reaped or discarded.
    fn submit_urb(&self, urb: *mut sys::usbdevfs_urb) -> io::Result<()>;
    /// Reap one completed URB, or `WouldBlock` when none is ready.
    fn reap_urb(&self) -> io::Result<*mut sys::usbdevfs_urb>;
    /// Ask the kernel to cancel an in-flight URB; it is still reaped later,
    /// with a cancelled status.
    fn discard_urb(&self, urb: *mut sys::usbdevfs_urb) -> io::Result<()>;
    /// Synchronous control transfer with a timeout in milliseconds. The
    /// returned value is the number of bytes transferred.
    fn control(&self, transfer: &usbdevfs_ctrltransfer) -> io::Result<c_int>;
    /// Claim `interface`, detaching whatever host kernel driver owns it. A
    /// claim another usbdevfs user holds (another VM, a libusb program) is
    /// not such a driver: it stays, and the call fails with EBUSY.
    /// Returns true if a kernel driver had to be detached.
    fn claim_interface(&self, interface: u8) -> io::Result<bool>;
    /// Reset the physical device before returning it to the host.
    fn reset_device(&self) -> io::Result<()>;
    /// Release an interface previously claimed with `claim_interface`.
    fn release_interface(&self, interface: u8) -> io::Result<()>;
    /// Let host kernel drivers bind to `interface` again. This is the
    /// USBDEVFS_CONNECT sub-ioctl; crosvm never issues it (notes/03 F23),
    /// vmlab-hv does, so a detached device returns to the host.
    fn connect_interface(&self, interface: u8) -> io::Result<()>;
    /// Activate an alternate setting for an interface.
    fn set_interface(&self, interface: u8, alt_setting: u8) -> io::Result<()>;
    /// Set the active configuration.
    fn set_configuration(&self, config: u8) -> io::Result<()>;
    /// Clear a halt/stall condition on an endpoint.
    fn clear_halt(&self, endpoint: u8) -> io::Result<()>;
    /// USBDEVFS_GET_SPEED: 1 low, 2 full, 3 high, 4 wireless, 5 super,
    /// 6 super-plus.
    fn get_speed(&self) -> io::Result<c_int>;
}

/// The real usbdevfs: ioctls on an open `/dev/bus/usb/<bus>/<dev>` file.
pub struct Usbdevfs {
    file: File,
}

impl Usbdevfs {
    pub fn new(file: File) -> Self {
        Usbdevfs { file }
    }

    fn ioctl(&self, nr: u32) -> io::Result<c_int> {
        loop {
            // SAFETY: a plain ioctl with no argument on a valid fd; the
            // return value is checked.
            let ret = unsafe { libc::ioctl(self.file.as_raw_fd(), nr as libc::c_ulong) };
            if ret >= 0 {
                return Ok(ret);
            }
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(libc::EINTR) {
                return Err(error);
            }
        }
    }

    fn ioctl_with_ptr(&self, nr: u32, arg: *mut c_void) -> io::Result<c_int> {
        loop {
            // SAFETY: the caller guarantees `arg` points at a valid object
            // of the type this ioctl number expects; a pointer is passed
            // pointer-sized through the variadic argument.
            let ret = unsafe { libc::ioctl(self.file.as_raw_fd(), nr as libc::c_ulong, arg) };
            if ret >= 0 {
                return Ok(ret);
            }
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(libc::EINTR) {
                return Err(error);
            }
        }
    }

    fn ioctl_with_ref<T>(&self, nr: u32, arg: &T) -> io::Result<c_int> {
        self.ioctl_with_ptr(nr, arg as *const T as *mut c_void)
    }

    fn ioctl_with_mut_ref<T>(&self, nr: u32, arg: &mut T) -> io::Result<c_int> {
        self.ioctl_with_ptr(nr, arg as *mut T as *mut c_void)
    }
}

/// The name of the kernel driver that stands for a claim made through
/// usbdevfs (`usbfs_driver` in `drivers/usb/core/devio.c`).
const USBFS_DRIVER: &[u8] = b"usbfs";

/// The USBDEVFS_DISCONNECT_CLAIM argument for `interface`. The kernel
/// unbinds whatever driver holds the interface before it claims, and a
/// claim another process made through usbdevfs is the driver `usbfs`. With
/// no flag the call would take the interface from that process (another
/// VM's vmlab-hv in the middle of its transfers). `EXCEPT_DRIVER` with the
/// name `usbfs` makes the kernel answer EBUSY instead and leave that claim
/// alone; every other host driver is still detached.
fn disconnect_claim_request(interface: u8) -> usbdevfs_disconnect_claim {
    let mut driver = [0u8; sys::USBDEVFS_MAXDRIVERNAME + 1];
    driver[..USBFS_DRIVER.len()].copy_from_slice(USBFS_DRIVER);
    usbdevfs_disconnect_claim {
        interface: c_uint::from(interface),
        flags: sys::USBDEVFS_DISCONNECT_CLAIM_EXCEPT_DRIVER,
        driver,
    }
}

impl UsbFs for Usbdevfs {
    fn connection_info(&self) -> io::Result<sys::usbdevfs_conninfo_ex> {
        let mut info = sys::usbdevfs_conninfo_ex::default();
        self.ioctl_with_mut_ref(sys::USBDEVFS_CONNINFO_EX, &mut info)?;
        Ok(info)
    }

    fn read_descriptors(&self) -> io::Result<Vec<u8>> {
        use std::io::{Read, Seek, SeekFrom};
        let mut file = self.file.try_clone()?;
        file.seek(SeekFrom::Start(0))?;
        let mut descriptors = Vec::new();
        file.read_to_end(&mut descriptors)?;
        Ok(descriptors)
    }

    fn submit_urb(&self, urb: *mut sys::usbdevfs_urb) -> io::Result<()> {
        self.ioctl_with_ptr(sys::USBDEVFS_SUBMITURB, urb.cast())
            .map(|_| ())
    }

    fn reap_urb(&self) -> io::Result<*mut sys::usbdevfs_urb> {
        let mut urb_ptr: *mut sys::usbdevfs_urb = ptr::null_mut();
        self.ioctl_with_mut_ref(sys::USBDEVFS_REAPURBNDELAY, &mut urb_ptr)
            .map(|_| urb_ptr)
    }

    fn discard_urb(&self, urb: *mut sys::usbdevfs_urb) -> io::Result<()> {
        self.ioctl_with_ptr(sys::USBDEVFS_DISCARDURB, urb.cast())
            .map(|_| ())
    }

    fn control(&self, transfer: &usbdevfs_ctrltransfer) -> io::Result<c_int> {
        self.ioctl_with_ref(sys::USBDEVFS_CONTROL, transfer)
    }

    fn claim_interface(&self, interface: u8) -> io::Result<bool> {
        // A plain claim takes a driverless interface without a separate
        // GETDRIVER lookup. Only a busy interface needs DISCONNECT_CLAIM.
        let ifnum = c_uint::from(interface);
        match self.ioctl_with_ref(sys::USBDEVFS_CLAIMINTERFACE, &ifnum) {
            Ok(_) => return Ok(false),
            Err(e) if e.raw_os_error() == Some(libc::EBUSY) => {}
            Err(e) => return Err(e),
        }
        let request = disconnect_claim_request(interface);
        self.ioctl_with_ref(sys::USBDEVFS_DISCONNECT_CLAIM, &request)
            .map(|_| true)
    }

    fn reset_device(&self) -> io::Result<()> {
        self.ioctl(sys::USBDEVFS_RESET).map(|_| ())
    }

    fn release_interface(&self, interface: u8) -> io::Result<()> {
        let ifnum: c_uint = c_uint::from(interface);
        self.ioctl_with_ref(sys::USBDEVFS_RELEASEINTERFACE, &ifnum)
            .map(|_| ())
    }

    fn connect_interface(&self, interface: u8) -> io::Result<()> {
        let connect = usbdevfs_ioctl {
            ifno: c_int::from(interface),
            ioctl_code: sys::USBDEVFS_CONNECT as c_int,
            data: ptr::null_mut(),
        };
        self.ioctl_with_ref(sys::USBDEVFS_IOCTL, &connect)
            .map(|_| ())
    }

    fn set_interface(&self, interface: u8, alt_setting: u8) -> io::Result<()> {
        let setinterface = usbdevfs_setinterface {
            interface: c_uint::from(interface),
            altsetting: c_uint::from(alt_setting),
        };
        self.ioctl_with_ref(sys::USBDEVFS_SETINTERFACE, &setinterface)
            .map(|_| ())
    }

    fn set_configuration(&self, config: u8) -> io::Result<()> {
        let config: c_int = c_int::from(config);
        self.ioctl_with_ref(sys::USBDEVFS_SETCONFIGURATION, &config)
            .map(|_| ())
    }

    fn clear_halt(&self, endpoint: u8) -> io::Result<()> {
        let endpoint: c_uint = c_uint::from(endpoint);
        self.ioctl_with_ref(sys::USBDEVFS_CLEAR_HALT, &endpoint)
            .map(|_| ())
    }

    fn get_speed(&self) -> io::Result<c_int> {
        self.ioctl(sys::USBDEVFS_GET_SPEED)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Review usb.md F1: the claim must not take the interface from another
    /// usbdevfs user. The kernel compares `driver` with `strncmp` over the
    /// whole field, so the name must be NUL-terminated inside it.
    #[test]
    fn a_claim_leaves_the_claim_of_another_usbfs_user_alone() {
        let request = disconnect_claim_request(3);
        assert_eq!(request.interface, 3);
        assert_eq!(
            request.flags,
            sys::USBDEVFS_DISCONNECT_CLAIM_EXCEPT_DRIVER,
            "without EXCEPT_DRIVER the kernel releases any driver on the interface, \
             another process's usbfs claim included"
        );
        let end = request.driver.iter().position(|b| *b == 0);
        assert_eq!(end.map(|end| &request.driver[..end]), Some(&b"usbfs"[..]));
    }
}
