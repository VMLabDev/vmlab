//! What this host lets a process make a udmabuf of (card #3272): the one
//! way in which most host GPUs take the RAM of an Apple M1 machine. vmlab
//! reads these facts before a start and vmlab-hv before its import, so
//! both say the same cause and the same commands.
//!
//! Linux makes a udmabuf of at most `size_limit_mb` MiB, a parameter of the
//! `udmabuf` driver whose default is 64. The driver is built into the
//! kernel (`CONFIG_UDMABUF` is a yes or no option), so an `options` line of
//! `modprobe.d` does nothing for it: the parameter is set through sysfs or
//! on the kernel's command line.

use std::path::Path;

/// The device that makes a udmabuf.
pub const DEVICE: &str = "/dev/udmabuf";
/// The driver's limit of one udmabuf, in MiB.
pub const SIZE_LIMIT: &str = "/sys/module/udmabuf/parameters/size_limit_mb";

/// How [`DEVICE`] opens for this process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Device {
    Opens,
    Missing,
    Denied,
    /// Another error of the open.
    Failed(String),
}

/// What the host says of its udmabufs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Udmabuf {
    pub device: Device,
    /// The most MiB of one udmabuf; `None` when the host does not say.
    pub limit_mib: Option<u64>,
}

/// Why this host makes no udmabuf of a machine's RAM.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    Missing,
    Denied,
    Failed(String),
    Limit { limit_mib: u64, needs_mib: u64 },
}

impl Udmabuf {
    /// This host's.
    pub fn read() -> Self {
        Self::at(Path::new(DEVICE), Path::new(SIZE_LIMIT))
    }

    /// The facts behind two paths, which a test makes itself.
    pub fn at(device: &Path, size_limit: &Path) -> Self {
        use std::io::ErrorKind;
        let opened = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(device);
        Self {
            device: match opened {
                Ok(_) => Device::Opens,
                Err(e) if e.kind() == ErrorKind::NotFound => Device::Missing,
                Err(e) if e.kind() == ErrorKind::PermissionDenied => Device::Denied,
                Err(e) => Device::Failed(e.to_string()),
            },
            limit_mib: std::fs::read_to_string(size_limit)
                .ok()
                .and_then(|text| text.trim().parse::<i64>().ok())
                .map(|mib| mib.max(0) as u64),
        }
    }

    /// Everything that stops one udmabuf of `bytes`, so that the user mends
    /// it all in one go. Empty when nothing is known to.
    pub fn problems(&self, bytes: u64) -> Vec<Problem> {
        let needs_mib = bytes.div_ceil(1 << 20);
        let device = match &self.device {
            Device::Opens => None,
            Device::Missing => Some(Problem::Missing),
            Device::Denied => Some(Problem::Denied),
            Device::Failed(why) => Some(Problem::Failed(why.clone())),
        };
        let limit = self
            .limit_mib
            .filter(|limit_mib| *limit_mib < needs_mib)
            .map(|limit_mib| Problem::Limit {
                limit_mib,
                needs_mib,
            });
        device.into_iter().chain(limit).collect()
    }
}

impl Problem {
    /// The cause, as a clause.
    pub fn cause(&self) -> String {
        match self {
            Self::Missing => format!("this host has no {DEVICE}"),
            Self::Denied => format!("this user may not open {DEVICE}"),
            Self::Failed(why) => format!("{DEVICE} does not open ({why})"),
            Self::Limit {
                limit_mib,
                needs_mib,
            } => format!(
                "the kernel's limit for one udmabuf is {limit_mib} MiB (udmabuf.size_limit_mb) \
                 and this machine needs {needs_mib} MiB"
            ),
        }
    }

    /// What mends it, one line per step.
    pub fn fix(&self) -> Vec<String> {
        match self {
            Self::Missing => vec![
                "Run a kernel with CONFIG_UDMABUF=y. In a container, pass the device in \
                 (--device /dev/udmabuf)."
                    .into(),
            ],
            Self::Denied => vec![
                format!("Open the device to you now: sudo setfacl -m u:$USER:rw {DEVICE}"),
                "For each later start of the host: echo 'KERNEL==\"udmabuf\", GROUP=\"kvm\", \
                 MODE=\"0660\"' | sudo tee /etc/udev/rules.d/71-udmabuf.rules && sudo usermod \
                 -aG kvm $USER"
                    .into(),
            ],
            Self::Failed(_) => Vec::new(),
            Self::Limit { needs_mib, .. } => vec![
                format!("Raise the limit now: echo {needs_mib} | sudo tee {SIZE_LIMIT}"),
                format!(
                    "For each later start of the host: echo 'w {SIZE_LIMIT} - - - - {needs_mib}' \
                     | sudo tee /etc/tmpfiles.d/udmabuf.conf"
                ),
                format!(
                    "Without systemd, add udmabuf.size_limit_mb={needs_mib} to the kernel's \
                     command line."
                ),
            ],
        }
    }
}

/// The causes of `problems` as one clause.
pub fn causes(problems: &[Problem]) -> String {
    let causes: Vec<String> = problems.iter().map(Problem::cause).collect();
    causes.join(", and ")
}

/// The steps that mend all of `problems`.
pub fn fixes(problems: &[Problem]) -> Vec<String> {
    problems.iter().flat_map(Problem::fix).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1 << 30;

    fn host(device: bool, limit: Option<&str>) -> Udmabuf {
        let dir = tempfile::tempdir().unwrap();
        let (dev, param) = (dir.path().join("udmabuf"), dir.path().join("size_limit_mb"));
        if device {
            std::fs::write(&dev, "").unwrap();
        }
        if let Some(limit) = limit {
            std::fs::write(&param, limit).unwrap();
        }
        Udmabuf::at(&dev, &param)
    }

    /// The kernel's default refuses an M1's 8 GiB and names the found
    /// limit, the needed size and the commands; the size itself is enough.
    #[test]
    fn the_limit_is_read_and_compared_with_the_ram() {
        let default = host(true, Some("64\n"));
        assert_eq!(default.limit_mib, Some(64));
        let problems = default.problems(8 * GIB);
        assert_eq!(
            problems,
            [Problem::Limit {
                limit_mib: 64,
                needs_mib: 8192
            }]
        );
        let cause = causes(&problems);
        assert!(
            cause.contains("is 64 MiB") && cause.contains("needs 8192 MiB"),
            "{cause}"
        );
        let fixes = fixes(&problems);
        assert_eq!(
            fixes[0],
            "Raise the limit now: echo 8192 | sudo tee \
             /sys/module/udmabuf/parameters/size_limit_mb"
        );
        assert!(
            fixes[1].ends_with(
                "echo 'w /sys/module/udmabuf/parameters/size_limit_mb - - - - 8192' | sudo tee \
                 /etc/tmpfiles.d/udmabuf.conf"
            ),
            "{fixes:?}"
        );
        assert!(fixes[2].contains("udmabuf.size_limit_mb=8192"), "{fixes:?}");

        assert!(host(true, Some("8192")).problems(8 * GIB).is_empty());
        assert_eq!(host(true, Some("8191")).problems(8 * GIB).len(), 1);
        assert_eq!(host(true, Some("8192")).problems(8 * GIB + 1).len(), 1);
        assert_eq!(host(true, Some("-1")).problems(1).len(), 1);
        // A host that does not say its limit is left to the import.
        assert!(host(true, None).problems(8 * GIB).is_empty());
        assert!(host(true, Some("many")).problems(8 * GIB).is_empty());
    }

    #[test]
    fn a_missing_and_a_closed_device_are_named_beside_the_limit() {
        let missing = host(false, None).problems(GIB);
        assert_eq!(missing, [Problem::Missing]);
        assert!(causes(&missing).contains("no /dev/udmabuf"));
        assert!(fixes(&missing)[0].contains("CONFIG_UDMABUF=y"));

        let closed = Udmabuf {
            device: Device::Denied,
            limit_mib: Some(64),
        };
        let problems = closed.problems(GIB);
        let cause = causes(&problems);
        assert!(
            cause.contains("may not open /dev/udmabuf, and the kernel's limit"),
            "{cause}"
        );
        let fixes = fixes(&problems);
        assert!(fixes[0].contains("setfacl"), "{fixes:?}");
        assert!(fixes[1].contains("/etc/udev/rules.d/"), "{fixes:?}");
        assert!(fixes[2].contains("echo 1024 |"), "{fixes:?}");
    }
}
