//! The boots of a macOS build on a fake machine (TS4 to TS7). No Apple file:
//! the disk, the boot set and the guest are the test's own.

use std::sync::atomic::AtomicUsize;
use std::sync::{Mutex, MutexGuard};

use tokio_util::sync::CancellationToken;

use super::*;
use crate::labd::hypervisor::fake::{self, FakeHypervisor, Played, Run, Script};
use crate::labd::hypervisor::{Launch, LaunchSpec, testing::Selected};
use crate::template::TemplateStore;
use crate::template::build::{BuildRun, run_build};
use crate::template::macos;

/// What the console of the made-up guest says beside a panic.
const CONSOLE: &str = "a line of the kernel";
/// What the made-up vmlab-hv logs.
const HV_LOG: &str = "a line of vmlab-hv";

/// The guest of the test. It keeps what the build does to it.
#[derive(Default)]
pub(crate) struct Mac {
    state: Mutex<State>,
    /// The boots, from 1, that write a panic to their console.
    panics: Vec<usize>,
}

#[derive(Default)]
struct State {
    boots: usize,
    /// The backing file of the disk of each boot.
    from: Vec<String>,
    nics: Vec<usize>,
}

impl Mac {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }
}

impl fake::Guest for Mac {
    fn boot(&self, spec: &LaunchSpec) {
        let Launch::Vm { paths, .. } = &spec.machine else {
            panic!("the build boots a VM");
        };
        let mut state = self.state();
        state.boots += 1;
        let backing = crate::template::store::qcow2_backing_file(&paths.primary_disk).unwrap();
        let name = Path::new(&backing.unwrap()).file_name().unwrap().to_owned();
        state.from.push(name.into_string().unwrap());
        state.nics.push(paths.nics.len());
        assert!(paths.macos_boot.is_some() && paths.m1n1.is_none());
        std::fs::write(&spec.log, format!("{HV_LOG}\n")).unwrap();
        let panic = match self.panics.contains(&state.boots) {
            true => "panic(cpu 1 caller 0x0)",
            false => "",
        };
        let console = paths.serial_log.as_ref().unwrap();
        std::fs::write(console, format!("{CONSOLE}\n{panic}\n")).unwrap();
    }

    fn exec(&self, argv: &[String], _stdin: &[u8]) -> Option<(i32, String)> {
        Some((i32::from(argv.iter().any(|a| a == "/fail")), String::new()))
    }
}

/// A clock for a guest that answers at once.
fn times() -> Times {
    Times {
        look: Duration::from_millis(20),
        limit: Duration::from_secs(20),
        shutdown: Duration::from_secs(10),
        ask: Duration::from_millis(20),
    }
}

pub(crate) fn rig() -> Rig {
    Rig {
        times: times(),
        free: Arc::new(|_| None),
    }
}

/// Every machine of this thread is a made-up Mac, until the guard goes.
pub(crate) fn select(mac: &Arc<Mac>, runs: Vec<Run>) -> (Arc<FakeHypervisor>, Selected) {
    select_with(mac, runs, true)
}

fn select_with(mac: &Arc<Mac>, runs: Vec<Run>, agent: bool) -> (Arc<FakeHypervisor>, Selected) {
    let hv = FakeHypervisor::new(Script {
        agent,
        runs,
        guest: Some(Played(mac.clone())),
        vmlab_hv: true,
        emulator_binary: Some("/bin/true".into()),
        ..Script::default()
    });
    (hv.clone(), crate::labd::hypervisor::testing::select(hv))
}

/// A build of a made-up template, and everything that it leaves.
struct Build {
    dir: tempfile::TempDir,
    mac: Arc<Mac>,
    hv: Arc<FakeHypervisor>,
    log: Arc<Mutex<String>>,
    end: Result<(), String>,
}

/// What a case changes in a build that ends well.
struct Case {
    mac: Mac,
    runs: Vec<Run>,
    agent: bool,
    /// The blocks of the template beside the `login`.
    blocks: String,
    rig: Rig,
    cancel: CancellationToken,
}

impl Default for Case {
    fn default() -> Self {
        Self {
            mac: Mac::default(),
            runs: Vec::new(),
            agent: true,
            blocks: String::new(),
            rig: rig(),
            cancel: CancellationToken::new(),
        }
    }
}

impl Build {
    async fn of(case: Case) -> Build {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = tempfile::tempdir().unwrap();
        let (root, work) = (dir.path().join("root"), dir.path().join("work"));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(
            root.join("good.ws"),
            "use vmlab\nfn main(lab: Lab) {\n  let r = lab.vm(\"build\").unwrap().exec(\"/good\", []).unwrap()\n}\n",
        )
        .unwrap();
        std::fs::write(
            root.join("bad.ws"),
            "use vmlab\nfn bad() -> Result[unit, string] { Err(\"the step is bad\") }\nfn main(lab: Lab) {\n  let r = lab.vm(\"build\").unwrap().exec(\"/fail\", []).unwrap()\n  \
             if r.exit_code != 0 { bad().unwrap() }\n}\n",
        )
        .unwrap();
        // The runtime folder of a build has the name of its template.
        let number = NEXT.fetch_add(1, Ordering::SeqCst);
        let source = format!(
            r#"import <vmlab.wcl>
            template "mac-{}-{number}" {{ arch = "aarch64" version = "13.5" board = "j274"
              profile = "macos-m1" source "image" {{ path = "restore.ipsw" }}
              login "user" {{ user = "lab" password = "vmlab123!" }} {} }}"#,
            std::process::id(),
            case.blocks
        );
        let def = crate::config::load_template_source(&source, "<test>", &root)
            .unwrap()
            .templates
            .remove(0);
        let prepare: macos::Prepare = Arc::new(|_, _, work, _| {
            let boot = BootSet::in_dir(&work.join("boot-set"));
            std::fs::create_dir(work.join("boot-set"))?;
            for file in boot.files() {
                std::fs::write(file, "made up")?;
            }
            let disk = work.join("macos-disk.img");
            std::fs::write(&disk, vec![7; 1 << 20])?;
            let made = macos::Prepared {
                boot,
                disk,
                preboot_dir: String::new(),
                cache: Vec::new(),
            };
            Ok((made, "made-up".to_string()))
        });
        let lab = build_lab_name(&def.arch, &def.name);
        let sockets = crate::paths::lab_runtime_dir_in(&crate::paths::runtime_dir(), &lab);
        let mac = Arc::new(case.mac);
        let (hv, _selected) = select_with(&mac, case.runs, case.agent);
        let store = TemplateStore::new(dir.path().join("templates"));
        let profiles = crate::profiles::ProfileSet::shipped().unwrap();
        let text = Arc::new(Mutex::new(String::new()));
        let sink = text.clone();
        let log: OutputSink = Arc::new(move |line| sink.lock().unwrap().push_str(&line));
        let control = BuildControl {
            cancel: case.cancel,
            ..Default::default()
        };
        let run = BuildRun {
            version: "13.5.0",
            control: &control,
            macos: Some(prepare),
            boots: case.rig,
        };
        let end = run_build(&def, &root, &work, &store, &profiles, &log, run).await;
        let _ = std::fs::remove_dir_all(sockets);
        Build {
            dir,
            mac,
            hv,
            log: text,
            end: end.map(drop).map_err(|e| format!("{e:#}")),
        }
    }

    fn installed(&self) -> bool {
        let store = self.dir.path().join("templates");
        let metas = walk(&store);
        metas.iter().any(|f| f.ends_with("disk.qcow2"))
    }

    /// The disk that a boot left, and any file of its VM.
    fn left(&self) -> Vec<PathBuf> {
        walk(&self.dir.path().join("work/.vmlab/vms"))
    }

    fn stages(&self) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(self.dir.path().join("work"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| n.starts_with("stage-"))
            .collect();
        names.sort();
        names
    }
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .map(|e| e.unwrap().path())
        .flat_map(|p| if p.is_dir() { walk(&p) } else { vec![p] })
        .collect()
}

/// TS4: each boot runs over the disk of the last good one, without a network
/// card unless it is the boot of the steps and the template has one, and the
/// last disk is what the store gets.
#[tokio::test]
async fn each_boot_stands_on_the_disk_of_the_last_good_one() {
    let build = Build::of(Case::default()).await;
    assert_eq!(build.end, Ok(()));
    assert_eq!(build.mac.state().from, ["stage-0.qcow2", "stage-1.qcow2"]);
    assert_eq!(build.mac.state().nics, [0, 0]);
    assert!(build.installed() && build.left().is_empty());

    for (blocks, nics) in [
        (r#"provision "good.ws" {}"#, [0, 0, 0]),
        (r#"nic { nat = true } provision "good.ws" {}"#, [0, 0, 1]),
    ] {
        let build = Build::of(Case {
            blocks: blocks.into(),
            ..Case::default()
        })
        .await;
        assert_eq!(build.end, Ok(()), "{}", build.log.lock().unwrap());
        assert_eq!(build.mac.state().from[2], "stage-2.qcow2");
        assert_eq!(build.mac.state().nics, nics);
        assert!(build.installed());
    }
}

/// TS4, the table of section 2: whatever ends a boot, its disk is removed
/// and nothing is in the store. A boot gets three tries, and the error names
/// the boot and the cause of each. It has the log of vmlab-hv, and never the
/// console of the guest.
#[tokio::test]
async fn a_boot_that_does_not_end_well_gets_three_tries() {
    let soon = Duration::from_millis(60);
    let short = |limit, shutdown| Rig {
        times: Times {
            limit,
            shutdown,
            ..times()
        },
        ..rig()
    };
    let long = Duration::from_secs(20);
    let hangs = Run {
        ignores_agent_shutdown: true,
        ..Run::forever()
    };
    let silent = Run {
        agent_answers_after: Some(long),
        ..Run::forever()
    };
    let cases = [
        (
            "the guest panicked",
            Case {
                mac: Mac {
                    panics: vec![1, 2, 3],
                    ..Mac::default()
                },
                runs: vec![silent.clone()],
                ..Case::default()
            },
        ),
        (
            "the guest reset itself",
            Case {
                runs: vec![Run {
                    ignores_agent_shutdown: true,
                    ..Run::guest_resets(soon, long)
                }],
                ..Case::default()
            },
        ),
        (
            "ended by itself (crashed, exit status: 1)",
            Case {
                runs: vec![Run {
                    ignores_agent_shutdown: true,
                    ..Run::dies(soon, "exit status: 1")
                }],
                ..Case::default()
            },
        ),
        (
            "ended by itself (guest_initiated",
            Case {
                runs: vec![Run {
                    agent_answers_after: Some(long),
                    ..Run::guest_powers_off(soon)
                }],
                ..Case::default()
            },
        ),
        (
            "the guest did not power off in time",
            Case {
                runs: vec![hangs],
                rig: short(long, soon),
                ..Case::default()
            },
        ),
        (
            "the guest hung",
            Case {
                runs: vec![silent],
                rig: short(soon, long),
                ..Case::default()
            },
        ),
    ];
    for (cause, case) in cases {
        let build = Build::of(case).await;
        let error = build.end.clone().unwrap_err();
        assert_eq!(error.matches(cause).count(), 3, "{cause}: {error}");
        assert!(error.contains("did not get through the first boot"));
        assert!(error.contains("try 3, after "), "{error}");
        assert!(error.contains(HV_LOG), "{error}");
        let log = build.log.lock().unwrap().clone();
        assert!(!format!("{error}{log}").contains(CONSOLE), "{error}{log}");
        assert_eq!(build.hv.starts(), 3, "{cause}");
        assert_eq!(build.stages(), ["stage-0.qcow2"], "{cause}");
        assert!(build.left().is_empty() && !build.installed(), "{cause}");
    }
}

/// TS4: a good boot after a bad one counts, and the tries of the next boot
/// start again.
#[tokio::test]
async fn a_new_try_starts_from_the_last_good_disk() {
    let build = Build::of(Case {
        mac: Mac {
            panics: vec![1, 2, 4, 5],
            ..Mac::default()
        },
        // The guest that panicked says no more.
        runs: [true, true, false, true, true, false]
            .map(|panics| Run {
                agent_answers_after: panics.then_some(Duration::from_secs(20)),
                ..Run::forever()
            })
            .into(),
        ..Case::default()
    })
    .await;
    assert_eq!(build.end, Ok(()), "{}", build.log.lock().unwrap());
    let from = build.mac.state().from.clone();
    let stages: Vec<_> = from.iter().map(|f| &f[..7]).collect();
    assert_eq!(
        stages,
        [
            "stage-0", "stage-0", "stage-0", "stage-1", "stage-1", "stage-1"
        ]
    );
    assert!(build.installed());
}

/// TS4: silence of the agent alone is no failure.
#[tokio::test]
async fn an_agent_that_answers_late_costs_no_try() {
    let late = Run {
        agent_answers_after: Some(Duration::from_millis(400)),
        ..Run::forever()
    };
    let build = Build::of(Case {
        runs: vec![late],
        ..Case::default()
    })
    .await;
    assert_eq!((build.end.clone(), build.hv.starts()), (Ok(()), 2));
}

/// TS4: a full disk and a stop end the build at once.
#[tokio::test]
async fn a_full_disk_and_a_stop_get_no_new_try() {
    let silent = || Run {
        agent_answers_after: Some(Duration::from_secs(20)),
        ..Run::forever()
    };
    let looks = Arc::new(AtomicUsize::new(0));
    let build = Build::of(Case {
        runs: vec![silent()],
        rig: Rig {
            free: Arc::new(move |_| match looks.fetch_add(1, Ordering::SeqCst) {
                0..3 => Some(LEAST_FREE),
                _ => Some(LEAST_FREE - 1),
            }),
            ..rig()
        },
        ..Case::default()
    })
    .await;
    let error = build.end.clone().unwrap_err();
    assert!(error.contains("less than 5 GiB are free on the file system /"));
    assert_eq!(build.hv.starts(), 1);
    assert!(build.left().is_empty() && !build.installed());

    let cancel = CancellationToken::new();
    let stop = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(500)).await;
        stop.cancel();
    });
    let build = Build::of(Case {
        runs: vec![silent()],
        cancel,
        ..Case::default()
    })
    .await;
    assert_eq!(build.end, Err("build cancelled".into()));
    assert!(build.hv.starts() <= 1);
    assert!(build.left().is_empty() && !build.installed());
}

/// TS4: a step of the user that fails ends the build. A panic under the
/// steps is one more try, as in each other boot.
#[tokio::test]
async fn a_bad_step_ends_the_build_and_a_panic_under_the_steps_does_not() {
    let build = Build::of(Case {
        blocks: r#"provision "bad.ws" {}"#.into(),
        ..Case::default()
    })
    .await;
    let error = build.end.clone().unwrap_err();
    assert!(error.contains("a step of the template failed"), "{error}");
    assert!(error.contains("the step is bad"), "{error}");
    assert_eq!(build.hv.starts(), 3);
    assert_eq!(build.stages().len(), 3);
    assert!(build.left().is_empty() && !build.installed());

    let build = Build::of(Case {
        blocks: r#"provision "bad.ws" {}"#.into(),
        mac: Mac {
            panics: vec![3, 4, 5],
            ..Mac::default()
        },
        ..Case::default()
    })
    .await;
    let error = build.end.clone().unwrap_err();
    assert_eq!(error.matches("the guest panicked").count(), 3, "{error}");
    assert_eq!(build.hv.starts(), 5);
}

/// The mark of a panic is found also when two looks share it, and the
/// console is read from its start after vmlab-hv cut it.
#[test]
fn a_panic_is_found_across_two_looks_and_after_a_cut() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("serial.log");
    let mut console = Console::new(path.clone());
    assert!(!console.panicked());
    std::fs::write(&path, "x".repeat(70_000) + "pan").unwrap();
    assert!(!console.panicked());
    std::fs::write(&path, "x".repeat(70_000) + "panic(cpu 2").unwrap();
    assert!(console.panicked());

    let mut console = Console::new(path.clone());
    std::fs::write(&path, "a long console").unwrap();
    assert!(!console.panicked());
    std::fs::write(&path, "panic(cpu 0").unwrap();
    assert!(console.panicked());
}
