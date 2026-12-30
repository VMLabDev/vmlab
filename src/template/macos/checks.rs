//! What the host needs for the build of a macOS template, asked before
//! anything is written (phase macos-m1, step TS3, section 4 of "The finished
//! template" in `hv/docs/plans/phase-macos-m1/DESIGN.md`): the space, and
//! for a build that boots macOS a GPU that draws its login window, and
//! memory. To compose the disk takes minutes, and without these the build
//! fails after them.

use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use vmlab_hv_proto::host::GpuRamFacts;
use vmlab_hv_proto::udmabuf::Udmabuf;

use crate::config::host::HostConfig;
use crate::config::model::Gpu;
use crate::qemu::{gpu_ram, hostgpu};
use crate::template::archive_key;
use crate::template::macos::Version;

/// A GB, as the sizes of files are given.
const GB: u64 = 1_000_000_000;
const GIB: u64 = 1 << 30;

/// The free space of a build with a boot: the composed disk of 27.3.1 has
/// 20 GB, the overlays of the boots and the sealed copy the rest. An
/// estimate of the design.
const SPACE_WITH_BOOT: u64 = 60 * GB;
/// The free space of a build without one: the composed disk and the sealed
/// copy of it, of 27.3.1, the larger release (card #3274, measured).
const SPACE: u64 = 45 * GB;
/// The free space of a store on another file system: the sealed copy.
const SPACE_OF_STORE: u64 = 30 * GB;
/// The available memory below which the build warns: vmlab-hv had 16 GiB at
/// the desktop with a guest of 8 (`reports/card-3125.md`).
const MEMORY: u64 = 20 * GIB;

/// The free space of a folder, `None` when the host does not say.
#[derive(Debug, Clone)]
pub struct Space {
    pub path: PathBuf,
    pub free: Option<u64>,
}

impl Space {
    fn of(path: &Path) -> Space {
        let there = path.ancestors().find(|p| p.exists()).unwrap_or(path);
        Space {
            path: path.to_path_buf(),
            free: crate::template::artefact::free_space(there),
        }
    }

    fn needs(&self, bytes: u64, what: &str) -> Result<()> {
        match self.free {
            Some(free) if free < bytes => bail!(
                "{what} needs {} GB free in {}, and there are {} GB",
                bytes / GB,
                self.path.display(),
                free / GB
            ),
            _ => Ok(()),
        }
    }
}

/// What a build that boots macOS asks of the host beside the space.
#[derive(Debug, Clone)]
pub struct Boot {
    /// Why no GPU of this host draws the login window.
    pub gpu: Result<(), String>,
    /// The available memory in bytes, `None` when the host does not say.
    pub memory: Option<u64>,
    /// The host configuration has `apple { pmp_clpc_name }`.
    pub pmp_name: bool,
}

impl Boot {
    /// This host's answers for the build VM `gpu` with `memory` bytes.
    pub fn of_host(gpu: &Gpu, memory: u64, host: &HostConfig) -> Boot {
        let sysfs = hostgpu::Sysfs::host();
        let binary = host.vmlab_hv.as_deref();
        let binary = binary.unwrap_or(Path::new(crate::labd::hypervisor::vmlab_hv::BINARY));
        let meminfo = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
        Boot {
            gpu: gpu_of(gpu, memory, host, &sysfs, &Udmabuf::read(), |plan| {
                gpu_ram::ask(binary, plan)
            }),
            memory: crate::config::host::available_memory(&meminfo),
            pmp_name: host.apple.pmp_clpc_name.is_some(),
        }
    }
}

/// Whether the host GPU of `gpu` draws the login window of a macOS machine
/// with `memory` bytes: there is a render node, `probe` opens it as a start
/// does (TB10), and it imports the machine's RAM (card #3272).
fn gpu_of(
    gpu: &Gpu,
    memory: u64,
    host: &HostConfig,
    sysfs: &hostgpu::Sysfs,
    udmabuf: &Udmabuf,
    probe: impl FnOnce(&hostgpu::RenderPlan) -> Result<GpuRamFacts, String>,
) -> Result<(), String> {
    let plan = hostgpu::render_plan(
        Some(gpu),
        Some("aarch64"),
        host,
        sysfs,
        &crate::paths::data_dir(),
        crate::config::hypervisor::HypervisorKind::Vmlab,
    )
    .map_err(|e| format!("{e:#}"))?;
    let facts = probe(&plan)?;
    let machine = gpu_ram::Machine::macos("build", memory);
    match gpu_ram::judge(&machine, udmabuf, || Ok(facts)) {
        gpu_ram::Verdict::Imports => Ok(()),
        gpu_ram::Verdict::Warned(why) | gpu_ram::Verdict::Refused(why) => Err(why),
    }
}

/// The host of a build.
#[derive(Debug, Clone)]
pub struct Host {
    /// `None` for a build without a boot.
    pub boot: Option<Boot>,
    pub work: Space,
    /// The store, when a sealed disk has to be copied into it.
    pub store: Option<Space>,
}

impl Host {
    /// This host, for a build in `work` that installs into `store`.
    pub fn of(work: &Path, store: &Path, boot: Option<Boot>) -> Host {
        use std::os::unix::fs::MetadataExt as _;
        let device = |path: &Path| {
            let there = path.ancestors().find(|p| p.exists())?;
            Some(std::fs::metadata(there).ok()?.dev())
        };
        Host {
            boot,
            work: Space::of(work),
            store: (device(work) != device(store)).then(|| Space::of(store)),
        }
    }

    /// Refuse a host that cannot do the build, and give the warnings for
    /// one that can.
    pub fn check(&self) -> Result<Vec<String>> {
        let mut warnings = Vec::new();
        if let Some(boot) = &self.boot {
            if let Err(why) = &boot.gpu {
                bail!(
                    "the build boots macOS and logs its user in at the screen, which this host \
                     cannot draw: {why}"
                );
            }
            if let Some(free) = boot.memory.filter(|free| *free < MEMORY) {
                warnings.push(format!(
                    "{} GiB of memory are available, and the build VM is slow with less than {} \
                     GiB: macOS can then panic, and its boot is tried again",
                    free / GIB,
                    MEMORY / GIB
                ));
            }
            // TB11, by the boots of `reports/card-3008.md`.
            if !boot.pmp_name {
                warnings.push(
                    "the host configuration has no `host.apple.pmp_clpc_name`: macOS then uses \
                     four of its eight CPUs, so the build is slower and may need more tries"
                        .into(),
                );
            }
        }
        let needed = match self.boot {
            Some(_) => SPACE_WITH_BOOT,
            None => SPACE,
        };
        self.work.needs(needed, "the build")?;
        if let Some(store) = &self.store {
            store.needs(SPACE_OF_STORE, "the template store")?;
        }
        Ok(warnings)
    }
}

/// The program that reads the pages of the setup.
pub const TESSERACT: &str = "tesseract";

/// Refuse a host without `program`, when the first login of `release` shows
/// pages that the build has to read (N2 of the review of #3262).
pub fn reads_the_setup(release: Version, program: &str) -> Result<()> {
    if release != Version::V27_3_1 || crate::qemu::process::binary_on_path(program) {
        return Ok(());
    }
    bail!(
        "the first login of macOS {} shows pages of its setup, which the build reads with \
         tesseract, and this host has no tesseract in PATH: install it",
        release.name()
    )
}

/// Refuse a host configuration without `dcp_interface` for a build of
/// `release` that boots macOS, when that release has no display without it:
/// the build logs its user in at the screen (card #3794).
pub fn has_a_display(release: Version, host: &HostConfig) -> Result<()> {
    if release != Version::V27_3_1 || host.apple.dcp_interface.is_some() {
        return Ok(());
    }
    bail!(
        "the build logs its user in at the screen, and macOS {} has no display without \
         `host.apple.dcp_interface`, which the host configuration does not set. Run {} on a \
         Mac, and see {}",
        release.name(),
        archive_key::SCRIPT,
        archive_key::MANUAL
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::model::GpuMode;
    use vmlab_hv_proto::udmabuf::Device;

    fn gpu() -> Gpu {
        Gpu {
            vram: None,
            virtual_display: false,
            virtual_display_memory: None,
            mode: GpuMode::Agx,
            host_gpu: None,
            span: Default::default(),
        }
    }

    /// N2 of the review of #3262: without tesseract a build of 27.3.1 ends
    /// before it composes, and 13.5 needs none.
    #[test]
    fn a_host_that_cannot_read_the_setup_is_refused() {
        let there = |release, program| reads_the_setup(release, program);
        assert!(there(Version::V27_3_1, "sh").is_ok());
        assert!(there(Version::V13_5, "no-such-program-3172").is_ok());
        let why = there(Version::V27_3_1, "no-such-program-3172").unwrap_err();
        assert!(why.to_string().contains("no tesseract in PATH"), "{why}");
    }

    /// Card #3794: without the value a build of 27.3.1 that boots ends
    /// before it composes, and names the field and the script. 13.5 needs
    /// none, and no message shows the value.
    #[test]
    fn a_boot_of_27_3_1_without_its_display_value_is_refused() {
        let without = HostConfig::default();
        let set = r#"import <vmlab-host.wcl> host { apple { dcp_interface = "12345678" } }"#;
        let with = HostConfig::parse(set, "made-up").unwrap();
        assert!(has_a_display(Version::V13_5, &without).is_ok());
        assert!(has_a_display(Version::V27_3_1, &with).is_ok());
        let why = has_a_display(Version::V27_3_1, &without).unwrap_err();
        let why = why.to_string();
        for want in [
            "no display",
            "host.apple.dcp_interface",
            archive_key::SCRIPT,
        ] {
            assert!(why.contains(want), "{want}: {why}");
        }
    }

    /// A made-up sysfs under `root`, with one render node when `node`.
    fn sysfs(root: &Path, node: bool) -> hostgpu::Sysfs {
        let node = node.then_some("renderD128");
        hostgpu::testing::fake_gpu(root, "0000:03:00.0", node, "amdgpu");
        hostgpu::Sysfs::new(root)
    }

    /// TS3: a host without a render node is refused before its GPU is
    /// asked, then one whose probe fails, with the words of the start, and
    /// one that cannot give the GPU the RAM.
    #[test]
    fn a_host_that_cannot_draw_macos_is_refused_by_the_reason() {
        let dir = tempfile::tempdir().unwrap();
        let host = HostConfig::default();
        let limit = |limit_mib| Udmabuf {
            device: Device::Opens,
            limit_mib: Some(limit_mib),
        };
        let facts = GpuRamFacts {
            device: "Test GPU".into(),
            host_pointer: false,
            why: None,
        };
        let ask = |node: bool, limit_mib: u64, answer: Result<GpuRamFacts, String>| {
            let root = tempfile::tempdir_in(dir.path()).unwrap();
            let sysfs = sysfs(root.path(), node);
            gpu_of(&gpu(), 8 << 30, &host, &sysfs, &limit(limit_mib), |_| {
                assert!(node, "a host without a render node is not asked");
                answer
            })
        };
        let err = ask(false, 8192, Ok(facts.clone())).unwrap_err();
        assert!(err.contains("this host has no render node"), "{err}");
        let old = "the Apple M1's GPU needs a host GPU with Vulkan 1.3: Old GPU has 1.1";
        assert_eq!(ask(true, 8192, Err(old.into())), Err(old.into()));
        let err = ask(true, 64, Ok(facts.clone())).unwrap_err();
        assert!(err.contains("the host GPU Test GPU"), "{err}");
        assert_eq!(ask(true, 8192, Ok(facts)), Ok(()));
    }

    /// TS3: too little space is refused with both sizes and the folder, the
    /// store only where it is on another file system. Little memory and a
    /// missing name of the PMP (TB11) are one warning each, and a build without a boot asks for neither GPU nor memory.
    #[test]
    fn little_space_is_refused_and_little_memory_is_warned_about() {
        let space = |path: &str, gb: u64| Space {
            path: path.into(),
            free: Some(gb * GB),
        };
        let boot = |gpu: Result<(), String>, gib: u64| {
            Some(Boot {
                gpu,
                memory: Some(gib * GIB),
                pmp_name: true,
            })
        };
        let check = |boot, work, store: Option<u64>| {
            let host = Host {
                boot,
                work: space("/work", work),
                store: store.map(|gb| space("/store", gb)),
            };
            host.check().map_err(|e| format!("{e:#}"))
        };
        assert_eq!(check(boot(Ok(()), 20), 60, Some(30)), Ok(Vec::new()));
        assert_eq!(check(None, 45, None), Ok(Vec::new()));

        let warned = check(boot(Ok(()), 19), 60, None).unwrap();
        assert_eq!(warned.len(), 1, "{warned:?}");
        assert!(warned[0].contains("19 GiB of memory"), "{warned:?}");

        let unnamed = Boot {
            pmp_name: false,
            ..boot(Ok(()), 20).unwrap()
        };
        let warned = check(Some(unnamed), 60, None).unwrap();
        assert_eq!(warned.len(), 1, "{warned:?}");
        assert!(warned[0].contains("pmp_clpc_name"), "{warned:?}");

        let err = check(boot(Err("no GPU".into()), 64), 500, None).unwrap_err();
        assert!(err.contains("cannot draw: no GPU"), "{err}");
        for (boot, work, store, wants) in [
            (boot(Ok(()), 64), 59, None, ["60 GB free in /work", "59 GB"]),
            (None, 44, None, ["45 GB free in /work", "44 GB"]),
            (None, 45, Some(29), ["30 GB free in /store", "29 GB"]),
        ] {
            let err = check(boot, work, store).unwrap_err();
            for want in wants {
                assert!(err.contains(want), "{want}: {err}");
            }
        }
    }

    /// The store of a build is looked at by itself only where it is on
    /// another file system than the work folder.
    #[test]
    fn a_store_on_the_same_file_system_is_not_asked_for_space() {
        let dir = tempfile::tempdir().unwrap();
        let (work, store) = (dir.path().join("work"), dir.path().join("a/store"));
        let host = Host::of(&work, &store, None);
        assert!(host.store.is_none() && host.work.free.is_some());
        let host = Host::of(&work, Path::new("/proc/self"), None);
        assert!(host.store.is_some());
    }
}
