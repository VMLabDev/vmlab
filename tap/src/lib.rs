//! TAP device creation (Linux, `/dev/net/tun`).
//!
//! Everything vmlab's afxdp fast path needs and nothing more: create a
//! non-persistent `IFF_TAP | IFF_NO_PI` device with a kernel-assigned name,
//! set its MTU, leave it down for filtering, and return the nonblocking queue
//! fd. The device disappears when the last fd — including dups held by a
//! QEMU child — closes, which is exactly the crash-safe lifetime the daemon
//! wants. Needs CAP_NET_ADMIN; callers treat failure as "fall back".
//!
//! Each device belongs to one account, so that the members of a machine-wide
//! install cannot open a queue of each other's devices by name.

use std::fs::OpenOptions;
use std::io;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::fs::OpenOptionsExt;

/// `_IOW('T', 202, int)` — same value on every Linux arch vmlab targets.
const TUNSETIFF: libc::c_ulong = 0x4004_54ca;
const TUNSETOWNER: libc::c_ulong = 0x4004_54cc;
const TUNSETOFFLOAD: libc::c_ulong = 0x4004_54d0;
const TUNSETVNETHDRSZ: libc::c_ulong = 0x4004_54d8;

/// A created TAP device: the kernel-assigned name and its queue fd.
pub struct Tap {
    pub name: String,
    pub fd: OwnedFd,
}

/// Multiple queues of one TAP, using 12-byte virtio-net headers.
pub struct VnetTap {
    pub name: String,
    pub queues: Vec<OwnedFd>,
}

/// Create raw AF_XDP queues with the link down, 12-byte headers and no offloads.
///
/// The device gets its owner right after its first queue. Another account can
/// still take a queue between these two steps. Who holds a queue can also set
/// the owner and make the device permanent, at any time until it closes the
/// queue. So before the caller uses the device, it asks the kernel in one
/// question for the number of queues, the owner, the group and the permanent
/// flag. Only when all of them are as made here can no stranger take a queue
/// after that. Then the caller takes back the rest with [`reset_settings`].
pub fn create_vnet(pattern: &str, mtu: u32, queue_pairs: u16, owner: u32) -> io::Result<VnetTap> {
    create_vnet_with(pattern, queue_pairs, |name| {
        let flags = libc::IFF_MULTI_QUEUE | libc::IFF_VNET_HDR;
        let tap = create_queue(name, mtu, flags, owner)?;
        configure_vnet(&tap.fd)?;
        Ok(tap)
    })
}

fn create_vnet_with(
    pattern: &str,
    queue_pairs: u16,
    mut open: impl FnMut(&str) -> io::Result<Tap>,
) -> io::Result<VnetTap> {
    if !(1..=31).contains(&queue_pairs) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "TAP needs 1..=31 queue pairs",
        ));
    }
    let first = open(pattern)?;
    let name = first.name;
    let mut queues = Vec::with_capacity(usize::from(queue_pairs));
    queues.push(first.fd);
    for _ in 1..queue_pairs {
        let queue = open(&name)?;
        if queue.name != name {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "TAP queue belongs to another interface",
            ));
        }
        queues.push(queue.fd);
    }
    Ok(VnetTap { name, queues })
}

/// What an ioctl of the tun driver takes: a number, or the address of one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Argument {
    Value(libc::c_ulong),
    Int(libc::c_int),
}

struct Setting {
    name: &'static str,
    call: libc::c_ulong,
    argument: Argument,
    /// Some kernels are built without it, and then nobody can have set it.
    optional: bool,
}

const fn setting(name: &'static str, call: libc::c_ulong, argument: Argument) -> Setting {
    Setting {
        name,
        call,
        argument,
        optional: false,
    }
}

const fn optional(setting: Setting) -> Setting {
    Setting {
        optional: true,
        ..setting
    }
}

/// Everything that the holder of a queue can set for the whole device without
/// any right, and that stays after the queue is closed, as `create_vnet` has
/// it. The owner, the group and the permanent flag are not here, because a
/// device with a wrong one is given up. The MAC address is not here either:
/// nothing reads the one of a fast-path TAP.
const SETTINGS: [Setting; 12] = [
    setting("TUNDETACHFILTER", 0x4010_54d6, Argument::Value(0)),
    // A `struct tun_filter` with no flags and no addresses is four zero bytes.
    setting("TUNSETTXFILTER", 0x4004_54d1, Argument::Int(0)),
    setting("TUNSETSTEERINGEBPF", 0x8004_54e0, Argument::Int(-1)),
    setting("TUNSETFILTEREBPF", 0x8004_54e1, Argument::Int(-1)),
    setting("TUNSETSNDBUF", 0x4004_54d4, Argument::Int(libc::c_int::MAX)),
    setting("TUNSETVNETHDRSZ", TUNSETVNETHDRSZ, Argument::Int(12)),
    setting("TUNSETVNETLE", 0x4004_54dc, Argument::Int(0)),
    optional(setting("TUNSETVNETBE", 0x4004_54de, Argument::Int(0))),
    setting("TUNSETOFFLOAD", TUNSETOFFLOAD, Argument::Value(0)),
    setting(
        "TUNSETLINK",
        0x4004_54cd,
        Argument::Value(libc::ARPHRD_ETHER as libc::c_ulong),
    ),
    setting("TUNSETCARRIER", 0x4004_54e2, Argument::Int(1)),
    optional(setting("TUNSETDEBUG", 0x4004_54c9, Argument::Value(0))),
];

/// Put back every setting that a stranger can have left on a device of
/// [`create_vnet`] through a queue that is closed again, such as a packet
/// filter. Call it while the link is down, and only when no stranger can have
/// a queue any more. `queue` is any queue of the device. After an error the
/// device must not be used.
pub fn reset_settings(queue: &OwnedFd) -> io::Result<()> {
    reset_settings_with(|call, argument| {
        let fd = queue.as_raw_fd();
        // SAFETY: the fd is an open TAP queue. Each call takes its argument
        // in the form that the table gives, and an address lives through it.
        #[allow(unsafe_code)]
        let result = unsafe {
            match argument {
                Argument::Value(value) => libc::ioctl(fd, call, value),
                Argument::Int(value) => libc::ioctl(fd, call, &value),
            }
        };
        if result < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    })
}

fn reset_settings_with(
    mut ioctl: impl FnMut(libc::c_ulong, Argument) -> io::Result<()>,
) -> io::Result<()> {
    for setting in &SETTINGS {
        match ioctl(setting.call, setting.argument) {
            Err(error) if setting.optional && error.raw_os_error() == Some(libc::EINVAL) => {}
            Err(error) => {
                return Err(io::Error::new(
                    error.kind(),
                    format!("{}: {error}", setting.name),
                ));
            }
            Ok(()) => {}
        }
    }
    Ok(())
}

fn configure_vnet(fd: &OwnedFd) -> io::Result<()> {
    configure_vnet_with(
        |size| {
            // SAFETY: the fd is an open TAP queue and size is live through ioctl.
            #[allow(unsafe_code)]
            let result = unsafe { libc::ioctl(fd.as_raw_fd(), TUNSETVNETHDRSZ, &size) };
            if result < 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(())
            }
        },
        |flags| {
            // SAFETY: TUNSETOFFLOAD takes the mask by value, not a pointer.
            #[allow(unsafe_code)]
            let result = unsafe { libc::ioctl(fd.as_raw_fd(), TUNSETOFFLOAD, flags) };
            if result < 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(())
            }
        },
    )
}

fn configure_vnet_with(
    set_header: impl FnOnce(libc::c_int) -> io::Result<()>,
    set_offloads: impl FnOnce(u32) -> io::Result<()>,
) -> io::Result<()> {
    set_header(12)?;
    set_offloads(0)
}

/// Create a TAP device from `pattern` (e.g. `"vmfp%d"` — the kernel picks
/// the number) that belongs to the account `owner`, set `mtu`, and leave the
/// link down. The kernel gives such a device one queue only.
pub fn create(pattern: &str, mtu: u32, owner: u32) -> io::Result<Tap> {
    create_queue(pattern, mtu, 0, owner)
}

fn create_queue(pattern: &str, mtu: u32, extra_flags: libc::c_int, owner: u32) -> io::Result<Tap> {
    let tun = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open("/dev/net/tun")?;

    #[allow(unsafe_code)]
    let mut ifr: libc::ifreq = unsafe { std::mem::zeroed() };
    let bytes = pattern.as_bytes();
    if bytes.len() >= ifr.ifr_name.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("tap name pattern `{pattern}` too long"),
        ));
    }
    for (dst, src) in ifr.ifr_name.iter_mut().zip(bytes) {
        *dst = *src as libc::c_char;
    }
    #[allow(unsafe_code)]
    unsafe {
        ifr.ifr_ifru.ifru_flags = (libc::IFF_TAP | libc::IFF_NO_PI | extra_flags) as libc::c_short;
        if libc::ioctl(tun.as_raw_fd(), TUNSETIFF, &mut ifr) < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    let name = ifr_name(&ifr);

    // SAFETY: the fd is an open TAP queue, and TUNSETOWNER takes the uid by
    // value, not a pointer.
    #[allow(unsafe_code)]
    if unsafe { libc::ioctl(tun.as_raw_fd(), TUNSETOWNER, libc::c_ulong::from(owner)) } < 0 {
        return Err(io::Error::last_os_error());
    }

    // The helper raises the link only after all queues and filters are ready.
    let sock = ScratchSocket::new()?;
    #[allow(unsafe_code)]
    unsafe {
        ifr.ifr_ifru.ifru_mtu = mtu as libc::c_int;
        if libc::ioctl(sock.0, libc::SIOCSIFMTU, &ifr) < 0 {
            return Err(io::Error::last_os_error());
        }
    }

    Ok(Tap {
        name,
        fd: OwnedFd::from(tun),
    })
}

fn ifr_name(ifr: &libc::ifreq) -> String {
    ifr.ifr_name
        .iter()
        .take_while(|c| **c != 0)
        .map(|c| *c as u8 as char)
        .collect()
}

/// RAII AF_INET dgram socket for the SIOCSIF* ioctls.
struct ScratchSocket(libc::c_int);

impl ScratchSocket {
    fn new() -> io::Result<Self> {
        #[allow(unsafe_code)]
        let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, 0) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(fd))
    }
}

impl Drop for ScratchSocket {
    fn drop(&mut self) {
        #[allow(unsafe_code)]
        unsafe {
            libc::close(self.0)
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multiqueue_uses_the_first_queues_interface_name() {
        let mut names = Vec::new();
        let tap = create_vnet_with("vmfp%d", 3, |name| {
            names.push(name.to_owned());
            let (fd, _) = std::os::unix::net::UnixDatagram::pair()?;
            Ok(Tap {
                name: "vmfp17".into(),
                fd: fd.into(),
            })
        })
        .unwrap();
        assert_eq!(names, ["vmfp%d", "vmfp17", "vmfp17"]);
        assert_eq!(tap.name, "vmfp17");
        assert_eq!(tap.queues.len(), 3);
    }

    #[test]
    fn invalid_queue_counts_do_not_open_a_device() {
        for count in [0, 32, u16::MAX] {
            assert!(
                create_vnet_with("vmfp%d", count, |_| panic!("invalid count opened TAP")).is_err()
            );
        }
    }

    #[test]
    fn vnet_queues_keep_offloads_disabled() {
        let mut sizes = Vec::new();
        let mut masks = Vec::new();
        configure_vnet_with(
            |size| {
                sizes.push(size);
                Ok(())
            },
            |mask| {
                masks.push(mask);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(sizes, [12]);
        assert_eq!(masks, [0]);
    }

    #[test]
    fn a_setting_that_cannot_be_put_back_is_an_error() {
        for (at, setting) in SETTINGS.iter().enumerate() {
            for code in [libc::EINVAL, libc::EBUSY] {
                let mut calls = 0;
                let result = reset_settings_with(|call, _| {
                    calls += 1;
                    if call == setting.call {
                        return Err(io::Error::from_raw_os_error(code));
                    }
                    Ok(())
                });
                if setting.optional && code == libc::EINVAL {
                    result.unwrap();
                    assert_eq!(calls, SETTINGS.len());
                } else {
                    let error = result.unwrap_err().to_string();
                    assert!(error.starts_with(setting.name), "{error}");
                    assert_eq!(calls, at + 1);
                }
            }
        }
    }

    #[test]
    fn a_queue_creation_error_stops_the_attachment() {
        let mut opened = 0;
        let error = create_vnet_with("vmfp%d", 3, |_| {
            opened += 1;
            if opened == 2 {
                return Err(io::Error::from_raw_os_error(libc::EMFILE));
            }
            let (fd, _) = std::os::unix::net::UnixDatagram::pair()?;
            Ok(Tap {
                name: "vmfp17".into(),
                fd: fd.into(),
            })
        })
        .err()
        .unwrap();
        assert_eq!(error.raw_os_error(), Some(libc::EMFILE));
        assert_eq!(opened, 2);
    }

    #[test]
    fn vnet_configuration_errors_are_reported() {
        let error = configure_vnet_with(
            |_| Err(io::Error::from_raw_os_error(libc::ENOTTY)),
            |_| panic!("offloads configured after a header failure"),
        )
        .unwrap_err();
        assert_eq!(error.raw_os_error(), Some(libc::ENOTTY));
        for errno in [libc::EINVAL, libc::EIO] {
            let mut attempts = 0;
            let error = configure_vnet_with(
                |size| {
                    assert_eq!(size, 12);
                    Ok(())
                },
                |mask| {
                    attempts += 1;
                    assert_eq!(mask, 0);
                    Err(io::Error::from_raw_os_error(errno))
                },
            )
            .unwrap_err();
            assert_eq!(attempts, 1);
            assert_eq!(error.raw_os_error(), Some(errno));
        }
    }

    #[test]
    fn create_needs_net_admin_or_succeeds() {
        // Privileged: a real tap with a kernel-assigned name that vanishes
        // when `t` drops. Otherwise a clean io::Error, and which one is an
        // environment fact, not a bug: EPERM without CAP_NET_ADMIN, ENODEV
        // when the tun driver is not registered (kernel upgraded in place,
        // so /lib/modules has nothing to load), ENOENT with no device node
        // at all. Asserting EPERM alone made this test fail on a host that
        // simply had not rebooted.
        match create("vmfptest%d", 1500, 0) {
            Ok(t) => {
                assert!(t.name.starts_with("vmfptest"));
                assert!(t.fd.as_raw_fd() >= 0);
            }
            Err(e) => {
                let errno = e.raw_os_error();
                assert!(
                    matches!(
                        errno,
                        Some(libc::EPERM)
                            | Some(libc::EACCES)
                            | Some(libc::ENODEV)
                            | Some(libc::ENOENT)
                    ),
                    "unexpected tap failure: {e}"
                );
            }
        }
    }

    #[test]
    fn overlong_pattern_rejected() {
        assert!(create("waytoolongtapname%d", 1500, 0).is_err());
    }
}
