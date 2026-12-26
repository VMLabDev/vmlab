//! Whether the host GPU of an Apple M1 machine reaches the machine's RAM
//! (card #3272). vmlab-hv renders the guest's jobs from guest RAM, which it
//! imports into the host's Vulkan: as a udmabuf, else by the host pointer.
//! With neither it copies the pages of each job, up to a bound. A Linux
//! guest lives with that; macOS does not, and shows no login window.
//!
//! The judgement asks the cheap question first. A host whose udmabuf takes
//! the RAM passes without a Vulkan device. Only where it does not is
//! vmlab-hv asked (`--probe-gpu-ram`) whether the GPU imports a host
//! pointer, which needs no udmabuf. The last word is vmlab-hv's own import
//! at the start, which refuses a macOS machine before its guest runs.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use vmlab_hv_proto::host::{GpuRamAnswer, GpuRamFacts};
use vmlab_hv_proto::udmabuf::{self, Udmabuf};

use super::hostgpu::RenderPlan;
use super::process::ChildEnv;
use super::resolve::ResolvedVm;
use crate::config::model::{GpuMode, is_macos_m1};

/// The time vmlab-hv has to open the GPU and answer.
const PROBE_TIMEOUT: Duration = Duration::from_secs(20);

/// A machine with the M1's GPU, as far as the judgement reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Machine {
    name: String,
    macos: bool,
    /// Bytes.
    memory: u64,
}

impl Machine {
    /// A macOS machine with the M1's GPU that no lab declares: the build VM
    /// of a template.
    pub fn macos(name: &str, memory: u64) -> Self {
        Self {
            name: name.into(),
            macos: true,
            memory,
        }
    }

    /// `None` for a VM without `gpu { mode = "agx" }`.
    pub fn of(vm: &ResolvedVm) -> Option<Self> {
        vm.gpu
            .as_ref()
            .filter(|gpu| gpu.mode == GpuMode::Agx)
            .map(|_| Self {
                name: vm.name.clone(),
                macos: is_macos_m1(vm.board, vm.profile.as_deref()),
                memory: vm.memory,
            })
    }
}

/// What a start of the machine is told. The texts name the VM.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Nothing is known to stop the import.
    Imports,
    /// The machine starts, and this is said once.
    Warned(String),
    /// macOS on a GPU that cannot import the RAM.
    Refused(String),
}

/// Judge `machine` by this host's udmabuf facts, and by `probe`, the GPU's
/// answer about host pointers, which is asked only when they fail.
pub fn judge(
    machine: &Machine,
    host: &Udmabuf,
    probe: impl FnOnce() -> Result<GpuRamFacts, String>,
) -> Verdict {
    let problems = host.problems(machine.memory);
    if problems.is_empty() {
        return Verdict::Imports;
    }
    let vm = format!("vm \"{}\"", machine.name);
    let causes = udmabuf::causes(&problems);
    let with_fixes = |text: String| {
        let mut lines = vec![text];
        lines.extend(udmabuf::fixes(&problems));
        lines.join("\n")
    };
    match probe() {
        Ok(facts) if facts.host_pointer => Verdict::Imports,
        Ok(facts) => {
            let why = facts.why.unwrap_or_else(|| "it takes none".into());
            let cannot = format!(
                "the host GPU {} cannot import the machine's RAM: {causes}, and the GPU does not \
                 take it {why}",
                facts.device
            );
            if machine.macos {
                Verdict::Refused(with_fixes(format!(
                    "{vm}: {cannot}. Without the import macOS shows no login window"
                )))
            } else {
                Verdict::Warned(with_fixes(format!(
                    "{vm}: {cannot}. vmlab-hv copies the pages of each GPU job instead: the \
                     guest's GPU is slower, and a job that needs more than 64 MiB of pages is \
                     not drawn"
                )))
            }
        }
        Err(why) => Verdict::Warned(with_fixes(format!(
            "{vm}: {causes}. Only a host GPU that imports host pointers works without it, and \
             vmlab could not ask the GPU ({why}), so the start decides"
        ))),
    }
}

/// [`judge`] on this host, with the vmlab-hv at `binary` and the GPU of the
/// `render` plan.
pub fn judge_on_host(machine: &Machine, binary: &Path, render: &RenderPlan) -> Verdict {
    let Some(gpu) = &render.gpu else {
        return Verdict::Imports;
    };
    judge(machine, &Udmabuf::read(), || {
        probe(binary, &gpu.render_node, &render.env)
    })
}

/// Ask the vmlab-hv at `binary` about the GPU of the `render` plan. `Err` is
/// also its answer for a GPU that cannot render the M1's jobs, in the words
/// of a start.
pub fn ask(binary: &Path, render: &RenderPlan) -> Result<GpuRamFacts, String> {
    let gpu = render.gpu.as_ref().ok_or("the host has no render node")?;
    probe(binary, &gpu.render_node, &render.env)
}

/// Ask the vmlab-hv at `binary` what the GPU of `node` does with a pointer
/// into guest RAM, in the environment a start gives it.
fn probe(binary: &Path, node: &Path, env: &ChildEnv) -> Result<GpuRamFacts, String> {
    let mut command = Command::new(binary);
    command
        .arg("--probe-gpu-ram")
        .arg(node)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for key in &env.remove {
        command.env_remove(key);
    }
    command.envs(env.set.iter().map(|(k, v)| (k, v)));
    let said = |e: std::io::Error| format!("{} --probe-gpu-ram: {e}", binary.display());
    let mut child = command.spawn().map_err(said)?;
    let deadline = Instant::now() + PROBE_TIMEOUT;
    let status = loop {
        match child.try_wait().map_err(said)? {
            Some(status) => break status,
            None if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "{} --probe-gpu-ram did not answer in {} s",
                    binary.display(),
                    PROBE_TIMEOUT.as_secs()
                ));
            }
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    if !status.success() {
        return Err(format!(
            "{} --probe-gpu-ram failed: {status}",
            binary.display()
        ));
    }
    // The one line fits the pipe, so the child never waited for a reader.
    let stdout = child.stdout.take().expect("piped");
    let answer: GpuRamAnswer = serde_json::from_reader(stdout).map_err(|e| {
        format!(
            "{} --probe-gpu-ram answered no facts: {e}",
            binary.display()
        )
    })?;
    answer
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use vmlab_hv_proto::udmabuf::Device;

    use super::*;

    fn machine(macos: bool) -> Machine {
        Machine {
            name: "mac".into(),
            macos,
            memory: 8 << 30,
        }
    }

    fn host(device: Device, limit_mib: u64) -> Udmabuf {
        Udmabuf {
            device,
            limit_mib: Some(limit_mib),
        }
    }

    fn gpu(host_pointer: bool) -> Result<GpuRamFacts, String> {
        Ok(GpuRamFacts {
            device: "Test GPU".into(),
            host_pointer,
            why: (!host_pointer).then(|| "by host pointer: ERROR_INVALID_EXTERNAL_HANDLE".into()),
        })
    }

    /// A limit the RAM fits in passes, and no GPU is opened for it.
    #[test]
    fn a_host_whose_udmabuf_takes_the_ram_is_not_probed() {
        for macos in [true, false] {
            let verdict = judge(&machine(macos), &host(Device::Opens, 8192), || {
                panic!("the GPU is not asked")
            });
            assert_eq!(verdict, Verdict::Imports);
        }
    }

    /// The kernel's default limit under macOS on a GPU that takes no host
    /// pointer, the fault of card #3272: the refusal names the cause, the
    /// limit, the need and the commands. The closed and the missing device
    /// are refused too.
    #[test]
    fn macos_is_refused_by_name_when_nothing_imports_its_ram() {
        for (facts, says) in [
            (host(Device::Opens, 64), "is 64 MiB"),
            (host(Device::Denied, 8192), "may not open /dev/udmabuf"),
            (host(Device::Missing, 8192), "no /dev/udmabuf"),
        ] {
            let Verdict::Refused(text) = judge(&machine(true), &facts, || gpu(false)) else {
                panic!("{facts:?} is not refused");
            };
            assert!(
                text.starts_with("vm \"mac\": the host GPU Test GPU cannot import"),
                "{text}"
            );
            assert!(text.contains(says), "{text}");
            assert!(text.contains("ERROR_INVALID_EXTERNAL_HANDLE"), "{text}");
            assert!(text.contains("no login window"), "{text}");
            if facts.limit_mib == Some(64) {
                assert!(text.contains("needs 8192 MiB"), "{text}");
                assert!(text.contains("\nRaise the limit now: echo 8192 | sudo tee"));
                assert!(text.contains("\nFor each later start of the host: "));
            }
        }
    }

    /// A GPU that imports the host pointer (NVIDIA's) needs no udmabuf: the
    /// limit alone refuses and warns of nothing.
    #[test]
    fn a_gpu_that_takes_the_host_pointer_is_not_refused_on_the_limit() {
        for macos in [true, false] {
            for facts in [host(Device::Opens, 64), host(Device::Missing, 64)] {
                assert_eq!(
                    judge(&machine(macos), &facts, || gpu(true)),
                    Verdict::Imports
                );
            }
        }
    }

    /// A Linux guest lives with the copies: a warning, with the commands.
    #[test]
    fn a_linux_guest_is_warned_and_not_refused() {
        let Verdict::Warned(text) = judge(&machine(false), &host(Device::Opens, 64), || gpu(false))
        else {
            panic!("no warning");
        };
        assert!(text.contains("copies the pages of each GPU job"), "{text}");
        assert!(text.contains("echo 8192 | sudo tee"), "{text}");
    }

    /// Where the GPU cannot be asked, nothing is refused on a guess.
    #[test]
    fn an_unanswered_probe_leaves_it_to_the_start() {
        for macos in [true, false] {
            let Verdict::Warned(text) = judge(&machine(macos), &host(Device::Opens, 64), || {
                Err("no vmlab-hv".into())
            }) else {
                panic!("no warning");
            };
            assert!(
                text.contains("(no vmlab-hv), so the start decides"),
                "{text}"
            );
        }
    }

    /// The probe runs the binary with the node and reads its answer; a
    /// binary that is absent, fails or answers something else says so.
    #[test]
    fn the_probe_reads_the_answer_of_vmlab_hv() {
        let fixture = |name: &str| {
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures")
                .join(name)
        };
        let ask = |binary: PathBuf, node: &str| {
            let env = ChildEnv {
                remove: Vec::new(),
                set: vec![("GPU_RAM_PROBE".into(), "1".into())],
            };
            probe(&binary, Path::new(node), &env)
        };
        let facts = ask(fixture("gpu-ram-probe"), "/dev/dri/renderD128").unwrap();
        assert_eq!(facts, gpu(false).unwrap());
        let failed = ask(fixture("gpu-ram-probe"), "/dev/dri/renderD200").unwrap_err();
        assert!(failed.contains("failed"), "{failed}");
        assert!(ask("/no/vmlab-hv".into(), "/dev/dri/renderD128").is_err());
    }
}
