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
    /// The script, by its name, that ends with 3.
    fails: Option<&'static str>,
    /// The scripts, by name, that get no answer the first time.
    silent: Vec<&'static str>,
    /// The loads that the samples show first, one for each pair of them.
    loads: Vec<f64>,
    /// The boots, from 1, in which macOS works without an end.
    restless: Vec<usize>,
    /// The passwords that come before the login window can take one.
    logins_lost: usize,
    /// Login probes after the first success. The last answer repeats.
    session: Vec<Option<i32>>,
    desktop_late: usize,
    read_errors: usize,
    /// The looks at the window for the type of the keyboard before it comes.
    window_late: usize,
    /// The rounds of keys that this window does not take.
    rounds_lost: usize,
    /// The pages of the setup that this macOS shows before its desktop, by
    /// the text on each, and the choices of them that are on.
    pages: Vec<&'static str>,
    on: Mutex<Vec<(u32, u32)>>,
    /// This choice stays as it is.
    stuck: bool,
    /// The clicks that are lost.
    clicks_lost: usize,
    /// The blank places of the Dock, by how often its icons were made
    /// again; the last stays. `None` is a screen without a Dock.
    blank: Vec<Option<Vec<u32>>>,
    /// The programs that show no window, and those whose icons stay blank.
    no_window: Vec<&'static str>,
    blank_apps: Vec<&'static str>,
}

/// From the end of the agent to the reset of a guest that panicked, and from
/// the reset to its next answer.
const RESET: Duration = Duration::from_millis(150);

/// Something that never comes.
const NEVER: usize = usize::MAX;

#[derive(Default)]
struct State {
    boots: usize,
    /// What each boot found as the key bags' state, on a macOS that has one.
    sep: Vec<Option<String>>,
    /// What each boot has for the state of a session.
    sep_session: Vec<Option<String>>,
    /// The backing file of the disk of each boot.
    from: Vec<String>,
    nics: Vec<usize>,
    /// The name of each script that ran, in order.
    ran: Vec<&'static str>,
    /// What came over the standard input of each script that got some.
    stdin: Vec<String>,
    samples: usize,
    /// The keys of each boot, those pressed together with a `+`.
    keys: Vec<Vec<String>>,
    window_looks: usize,
    desktop_looks: usize,
    probes: Vec<Instant>,
    moves: Vec<(Instant, (u32, u32))>,
    pictures: Vec<Instant>,
    clicks: Vec<(u32, u32)>,
    /// The pages that are answered.
    answered: usize,
    /// The arguments of the script for the icons.
    icons: Vec<String>,
    /// The program that is open, and all that were.
    open: Option<String>,
    opened: Vec<String>,
    /// How often a step had the guest reset itself.
    resets: usize,
}

impl State {
    /// How often this boot got `keys`, one after the other.
    fn typed(&self, keys: &[&str]) -> usize {
        let Some(typed) = self.keys.last() else {
            return 0;
        };
        typed.windows(keys.len()).filter(|w| *w == keys).count()
    }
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
        state.samples = 0;
        state.window_looks = 0;
        state.desktop_looks = 0;
        state.probes.clear();
        state.keys.push(Vec::new());
        let backing = crate::template::store::qcow2_backing_file(&paths.primary_disk).unwrap();
        let name = Path::new(&backing.unwrap()).file_name().unwrap().to_owned();
        state.from.push(name.into_string().unwrap());
        state.nics.push(paths.nics.len());
        assert!(paths.macos_boot.is_some() && paths.m1n1.is_none());
        let session = paths.apple_sep_session.as_ref();
        let session = session.map(|path| std::fs::read_to_string(path).unwrap());
        state.sep_session.push(session);
        // The SEP of the made-up Mac adds the number of the boot to its state.
        if let Some(path) = &paths.apple_sep_state {
            let found = std::fs::read_to_string(path).ok();
            let kept = format!("{}{}", found.clone().unwrap_or_default(), state.boots);
            std::fs::write(path, kept).unwrap();
            state.sep.push(found);
        }
        assert!(paths.synced_by_build, "TB7, in each boot of a build");
        std::fs::write(&spec.log, format!("{HV_LOG}\n")).unwrap();
        let panic = match self.panics.contains(&state.boots) {
            true => "panic(cpu 1 caller 0x0)",
            false => "",
        };
        let console = paths.serial_log.as_ref().unwrap();
        std::fs::write(console, format!("{CONSOLE}\n{panic}\n")).unwrap();
    }

    fn exec(&self, argv: &[String], stdin: &[u8]) -> Option<(i32, String)> {
        if argv[0].starts_with("/bin/sh") {
            return self.script(argv, stdin);
        }
        if argv[0] == "cat" {
            // The identity of this boot, as the agent of the fake is asked.
            let resets = self.state().resets;
            return Some((0, format!("00000000-0000-0000-0000-{resets:012}\n")));
        }
        Some((i32::from(argv.iter().any(|a| a == "/fail")), String::new()))
    }

    fn resets_after(&self, argv: &[String]) -> Option<Duration> {
        (argv[0] == "/reset").then(|| {
            self.state().resets += 1;
            RESET
        })
    }

    fn keys(&self, keys: &[&str]) {
        let mut state = self.state();
        let chord = keys.join("+");
        if chord == "meta_l+w" {
            state.open = None;
        }
        state.keys.last_mut().unwrap().push(chord);
    }

    fn moved(&self, at: (u32, u32)) {
        self.state().moves.push((Instant::now(), at));
    }

    fn click(&self, at: (u32, u32)) {
        let mut state = self.state();
        state.clicks.push(at);
        if state.clicks.len() <= self.clicks_lost {
            return;
        }
        let Some(page) = self.page(&state) else {
            return;
        };
        if at == page.button {
            state.answered += 1;
        } else if !self.stuck {
            let mut on = self.on.lock().unwrap();
            match on.iter().position(|o| *o == at) {
                Some(place) => drop(on.remove(place)),
                None => on.push(at),
            }
        }
    }

    /// The number of the page of the setup is in the first pixel, from 1.
    /// The words of the test read it there.
    fn screen(&self) -> Option<image::RgbImage> {
        let mut state = self.state();
        state.pictures.push(Instant::now());
        if self.page(&state).is_some() {
            let mut image = image::RgbImage::new(1920, 1080);
            image.put_pixel(0, 0, image::Rgb([state.answered as u8 + 1; 3]));
            for (x, y) in self.on.lock().unwrap().iter() {
                for (x, y) in (y - 9..y + 9).flat_map(|y| (x - 9..x + 9).map(move |x| (x, y))) {
                    image.put_pixel(x, y, image::Rgb([0, 100, 250]));
                }
            }
            return Some(image);
        }
        let again = state.icons.iter().filter(|word| *word == "again").count();
        let blank = self.blank.get(again).or(self.blank.last());
        let mut image = match blank {
            None => screen::tests::dock(&[], 1),
            Some(Some(blank)) => screen::tests::dock(blank, 1),
            Some(None) => image::RgbImage::new(1920, 1080),
        };
        if let Some(open) = &state.open
            && !self.blank_apps.contains(&&open[..])
        {
            for (x, y) in (WINDOW_AT.1..868).flat_map(|y| (WINDOW_AT.0..1510).map(move |x| (x, y)))
            {
                image.put_pixel(x, y, image::Rgb([(x * 23 % 256) as u8; 3]));
            }
        }
        Some(image)
    }
}

/// The corner of the window of each program.
const WINDOW_AT: (u32, u32) = (590, 243);

/// What the tools of the guest print, which no message may repeat.
const PRINTED: &str = "a line of a tool";

impl Mac {
    /// The page of the setup that is on the screen.
    fn page(&self, state: &State) -> Option<&'static screen::Page> {
        let text = self.pages.get(state.answered)?;
        screen::page(screen::pages(Version::V27_3_1), text)
    }

    fn script(&self, argv: &[String], stdin: &[u8]) -> Option<(i32, String)> {
        let [_, _, text, _, arguments @ ..] = argv else {
            panic!("a script of the build");
        };
        let all = [
            guest::AWAKE,
            guest::SAMPLE,
            guest::REPORTS,
            guest::LOGGED_IN,
            guest::DESKTOP,
            guest::KEYBOARD_RUNS,
            guest::KEYBOARD_FRONT,
            guest::KEYBOARD_DONE,
            guest::UPDATES_OFF,
            guest::ICONS_EMPTY,
            guest::APP_OPEN,
            guest::APP_WINDOW,
            guest::APP_CLOSE,
        ];
        let mut all = all.iter().chain(&guest::ACCOUNT);
        let script = all.find(|s| s.text == text).expect("a known script");
        let mut state = self.state();
        let first = !state.ran.contains(&script.name);
        state.ran.push(script.name);
        if !stdin.is_empty() {
            assert_eq!(arguments, ["lab"]);
            state.stdin.push(String::from_utf8(stdin.to_vec()).unwrap());
        }
        if first && self.silent.contains(&script.name) {
            return None;
        }
        if self.fails == Some(script.name) {
            return Some((3, PRINTED.into()));
        }
        let logged_in = state.typed(&LOGIN) > self.logins_lost;
        let window = state.window_looks >= self.window_late;
        let through = window && state.typed(&WINDOW) > self.rounds_lost;
        let not = |shown: bool| Some((i32::from(!shown), PRINTED.to_string()));
        let output = match script.name {
            "login" if state.desktop_looks > 0 && !self.session.is_empty() => {
                let index = state.probes.len().min(self.session.len() - 1);
                state.probes.push(Instant::now());
                return self.session[index].map(|code| (code, PRINTED.into()));
            }
            "login" => return not(logged_in),
            "desktop" => {
                state.desktop_looks += 1;
                let ready = state.desktop_looks > self.desktop_late;
                return not(logged_in && ready && self.page(&state).is_none());
            }
            "icons" => {
                state.icons.push(arguments[0].clone());
                PRINTED.into()
            }
            "program open" => {
                state.opened.push(arguments[1].clone());
                state.open = Some(arguments[1].clone());
                PRINTED.into()
            }
            "program window" => {
                let shown = !self.no_window.contains(&&arguments[1][..]);
                if state.open.as_ref() != Some(&arguments[1]) || !shown {
                    return not(false);
                }
                format!("{} {} 740 625\n", WINDOW_AT.0, WINDOW_AT.1)
            }
            "program close" => {
                state.open = None;
                PRINTED.into()
            }
            "keyboard window" => {
                state.window_looks += 1;
                return not(window && !through);
            }
            "keyboard type" => return not(through),
            "sample" => {
                state.samples += 1;
                let n = state.samples;
                let restless = self.restless.contains(&state.boots);
                let load = |n| {
                    if restless {
                        1.0
                    } else {
                        self.loads.get(n).copied().unwrap_or(0.0)
                    }
                };
                let used: f64 = (0..n - 1).map(|n| load(n) * 20.0).sum();
                let (minutes, seconds) = (used as u64 / 60, used % 60.0);
                format!(
                    "{}\nPID TIME COMM\n1 {minutes}:{seconds:05.2} /x/one\n",
                    1000 + 20 * n
                )
            }
            "reports" => "  11 309\n   1 409\n".into(),
            _ => PRINTED.into(),
        };
        Some((0, output))
    }
}

/// A clock for a guest that answers at once.
fn times() -> Times {
    Times {
        look: Duration::from_millis(20),
        limit: Duration::from_secs(20),
        shutdown: Duration::from_secs(10),
        ask: Duration::from_millis(20),
        sample: Duration::from_millis(5),
        command: Duration::from_millis(500),
        login_from: Duration::ZERO,
        login_again: Duration::from_millis(60),
        poll: Duration::from_millis(5),
        key: Duration::ZERO,
        window: Duration::from_millis(400),
        window_draws: Duration::from_millis(20),
        window_page: Duration::ZERO,
        kept: Duration::from_secs(19),
        reset: Duration::from_secs(10),
        first_work: Duration::from_secs(1),
        page_look: Duration::from_millis(5),
        page_choice: Duration::from_millis(60),
        page_again: Duration::from_millis(150),
        click: Duration::ZERO,
        dock_look: Duration::ZERO,
        dock: Duration::from_millis(500),
        icons: Duration::ZERO,
        apps: Duration::from_secs(10),
        app: Duration::from_millis(500),
        app_look: Duration::from_millis(5),
    }
}

pub(crate) fn rig() -> Rig {
    Rig {
        times: times(),
        free: Arc::new(|_| None),
        sync: Arc::new(|_| Ok(())),
        words: Arc::new(|_| Box::pin(async { Ok(String::new()) })),
    }
}

/// The marked password of the tests. It needs Shift.
const PASSWORD: &str = "vmlab123!";

/// The keys of one login: over what the field holds, then the password, its
/// `!` with Shift and 1, and Return.
const LOGIN: [&str; 12] = [
    "meta_l+a",
    "backspace",
    "v",
    "m",
    "l",
    "a",
    "b",
    "1",
    "2",
    "3",
    "shift+1",
    "ret",
];

/// The keys of one round for the window that asks for the type of the
/// keyboard.
const WINDOW: [&str; 4] = ["ret", "z", "slash", "ret"];

/// Every machine of this thread is a made-up Mac, until the guard goes.
pub(crate) fn select(mac: &Arc<Mac>, runs: Vec<Run>) -> (Arc<FakeHypervisor>, Selected) {
    select_with(mac, runs, true, false)
}

fn select_with(
    mac: &Arc<Mac>,
    runs: Vec<Run>,
    agent: bool,
    vmlab_hv: bool,
) -> (Arc<FakeHypervisor>, Selected) {
    let hv = FakeHypervisor::new(Script {
        agent,
        runs,
        guest: Some(Played(mac.clone())),
        vmlab_hv,
        capabilities: fake::Capabilities::all(),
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
    events: Arc<Mutex<String>>,
    end: Result<(), String>,
}

/// What a case changes in a build that ends well.
struct Case {
    mac: Mac,
    runs: Vec<Run>,
    agent: bool,
    /// The machine speaks the control protocol of vmlab-hv. It takes no
    /// keys.
    vmlab_hv: bool,
    /// The blocks of the template beside the `login`.
    blocks: String,
    /// The macOS of the template.
    version: &'static str,
    rig: Rig,
    cancel: CancellationToken,
}

impl Default for Case {
    fn default() -> Self {
        Self {
            mac: Mac::default(),
            runs: Vec::new(),
            agent: true,
            vmlab_hv: false,
            blocks: String::new(),
            version: "13.5",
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
        // Steps under which the guest resets itself: one that fails, one
        // that does not notice, and one that waits for it.
        let reset = "let m = lab.vm(\"build\").unwrap()\n  let before = m.boot_id().unwrap()\n  \
                     let r = m.exec(\"/reset\", []).unwrap()\n  ";
        for (name, rest) in [
            ("reset-fails.ws", "bad().unwrap()"),
            (
                "reset-unseen.ws",
                "while m.boot_id().unwrap_or(before) == before { vmlab::sleep_ms(20) }",
            ),
            ("reset-waited.ws", "m.wait_rebooted(before, 20).unwrap()"),
        ] {
            let text = format!(
                "use vmlab\nfn bad() -> Result[unit, string] {{ Err(\"the step is bad\") }}\n\
                 fn main(lab: Lab) {{\n  {reset}{rest}\n}}\n"
            );
            std::fs::write(root.join(name), text).unwrap();
        }
        // The runtime folder of a build has the name of its template.
        let number = NEXT.fetch_add(1, Ordering::SeqCst);
        let source = format!(
            r#"import <vmlab.wcl>
            template "mac-{}-{number}" {{ arch = "aarch64" version = "{}" board = "j274"
              profile = "macos-m1" source "image" {{ path = "restore.ipsw" }}
              login "user" {{ user = "lab" password = "{PASSWORD}" }} {} }}"#,
            std::process::id(),
            case.version,
            case.blocks
        );
        let def = crate::config::load_template_source(&source, "<test>", &root)
            .unwrap()
            .templates
            .remove(0);
        let version = case.version;
        let prepare: macos::Prepare = Arc::new(move |_, _, work, _| {
            let boot = BootSet::of_version(&work.join("boot-set"), version);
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
        let pages = case.mac.pages.clone();
        let mut boots = case.rig;
        if case.mac.read_errors > 0 {
            let errors = case.mac.read_errors;
            let reads = AtomicUsize::new(0);
            boots.words = Arc::new(move |_| {
                let failed = reads.fetch_add(1, Ordering::Relaxed) < errors;
                Box::pin(async move {
                    if failed {
                        bail!("reader failed");
                    }
                    Ok(String::new())
                })
            });
        } else if !pages.is_empty() {
            boots.words = Arc::new(move |image| {
                // Its number is in the first pixel, see `Mac::screen`.
                let number = usize::from(image.get_pixel(0, 0)[0]).checked_sub(1);
                let text = number.and_then(|n| pages.get(n)).unwrap_or(&"");
                let text = text.to_string();
                Box::pin(async move { Ok(text) })
            });
        }
        let mac = Arc::new(case.mac);
        let (hv, _selected) = select_with(&mac, case.runs, case.agent, case.vmlab_hv);
        let store = TemplateStore::new(dir.path().join("templates"));
        let profiles = crate::profiles::ProfileSet::shipped().unwrap();
        let text = Arc::new(Mutex::new(String::new()));
        let sink = text.clone();
        let log: OutputSink = Arc::new(move |line| sink.lock().unwrap().push_str(&line));
        let events = Arc::new(Mutex::new(String::new()));
        let heard = events.clone();
        let control = BuildControl {
            on_event: Some(Arc::new(move |event| {
                heard.lock().unwrap().push_str(&format!("{event:?}"));
            })),
            cancel: case.cancel,
            ..Default::default()
        };
        let run = BuildRun {
            version: case.version,
            control: &control,
            macos: Some(prepare),
            boots,
        };
        let end = run_build(&def, &root, &work, &store, &profiles, &log, run).await;
        let _ = std::fs::remove_dir_all(sockets);
        Build {
            dir,
            mac,
            hv,
            log: text,
            events,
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

/// Card #3678: the key bags' state goes with the disk. Each boot gets the one
/// of the last good boot, a try that fails leaves nothing of its own, and the
/// template has the last one, for its owner only. 13.5 has none.
#[tokio::test]
async fn the_state_of_the_key_bags_goes_with_the_disk() {
    use std::os::unix::fs::PermissionsExt as _;
    let sealed = |build: &Build| {
        let files = walk(&build.dir.path().join("templates"));
        let state = files.into_iter().find(|f| f.ends_with("sep-state"));
        state.map(|f| {
            let mode = std::fs::metadata(&f).unwrap().permissions().mode() & 0o777;
            (std::fs::read_to_string(&f).unwrap(), mode)
        })
    };
    let build = Build::of(Case {
        version: "27.3.1",
        mac: Mac {
            panics: vec![2],
            ..Mac::default()
        },
        ..Case::default()
    })
    .await;
    assert_eq!(build.end, Ok(()), "{}", build.log.lock().unwrap());
    // The second boot panics, and the third is its next try.
    let found = [None, Some("1".to_string()), Some("1".to_string())];
    assert_eq!(build.mac.state().sep, found);
    assert_eq!(sealed(&build), Some(("13".to_string(), 0o600)));

    let build = Build::of(Case::default()).await;
    assert_eq!(build.end, Ok(()));
    assert!(build.mac.state().sep.is_empty());
    assert_eq!(sealed(&build), None);
}

/// Card #3694: the fields for the state of a session, from a file outside the
/// folder of the template, are there at each boot of the build and beside the
/// template's disk, for its owner only. No log, event or record has a word of
/// them, and neither `export` nor `push` lets the template go.
#[tokio::test]
async fn the_fields_for_a_session_stay_with_the_template() {
    use std::os::unix::fs::PermissionsExt as _;
    let own = tempfile::tempdir().unwrap();
    let file = own.path().join("session.txt");
    std::fs::write(&file, "# sesame\nsesame-shut  locked\n").unwrap();
    let build = Build::of(Case {
        version: "27.3.1",
        blocks: format!("sep_session = \"{}\"", file.display()),
        ..Case::default()
    })
    .await;
    assert_eq!(build.end, Ok(()), "{}", build.log.lock().unwrap());
    let kept = "sesame-shut locked\n";
    let boots = build.mac.state().sep_session.clone();
    assert_eq!(boots, vec![Some(kept.to_string()); 2]);

    let root = build.dir.path().join("templates");
    let sealed: Vec<_> = walk(&root)
        .into_iter()
        .filter(|f| std::fs::read(f).unwrap().windows(6).any(|w| w == b"sesame"))
        .collect();
    let [sealed] = &sealed[..] else {
        panic!("one file has the fields: {sealed:?}");
    };
    assert!(sealed.ends_with("sep-session"));
    assert_eq!(std::fs::read_to_string(sealed).unwrap(), kept);
    let mode = std::fs::metadata(sealed).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    for said in [&build.log, &build.events] {
        assert!(!said.lock().unwrap().contains("sesame"));
    }

    let dir = sealed.parent().unwrap();
    let meta = crate::template::store::read_meta(dir).unwrap();
    let out = own.path().join("out.tar");
    let err = TemplateStore::new(root)
        .export(&meta.arch, &meta.name, None, &out)
        .unwrap_err();
    assert!(format!("{err:#}").contains("does not export"), "{err:#}");
    assert!(!out.exists());
    // Port 9 of this host: the refusal comes before any connection.
    let err = crate::oci::Registry::new("127.0.0.1:9/lab/mac:27.3.1")
        .unwrap()
        .push(dir, 1024, "aarch64", &own.path().join("push"), None, None)
        .await
        .map(|_| ())
        .unwrap_err();
    assert!(format!("{err:#}").contains("does not push"), "{err:#}");
    assert!(!own.path().join("push").exists());

    // Without the setting there is none.
    let build = Build::of(Case {
        version: "27.3.1",
        ..Case::default()
    })
    .await;
    assert_eq!(build.end, Ok(()));
    assert_eq!(build.mac.state().sep_session, [None, None]);
}

/// TS4, the table of section 2: whatever ends a boot, its disk is removed
/// and nothing is in the store. A boot gets three tries, and the error names
/// the boot and the cause of each. It has the log of vmlab-hv, and never the
/// console of the guest.
#[tokio::test]
async fn a_boot_that_does_not_end_well_gets_three_tries() {
    let soon = Duration::from_millis(60);
    // No sample comes in the time of these boots.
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
                vmlab_hv: true,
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

/// Stop G2531: a machine that misses a time limit of its start, on a busy
/// host, gets a new try as well.
#[tokio::test]
async fn a_start_that_fails_is_one_more_try() {
    let fails = Run {
        start_fails: Some("no control socket in time".into()),
        ..Run::forever()
    };
    let build = Build::of(Case {
        runs: vec![fails.clone(), Run::forever()],
        ..Case::default()
    })
    .await;
    assert_eq!(build.end, Ok(()), "{}", build.log.lock().unwrap());
    assert!(build.installed());

    let build = Build::of(Case {
        runs: vec![fails],
        ..Case::default()
    })
    .await;
    let error = build.end.clone().unwrap_err();
    let cause = "the build VM did not start: ";
    assert_eq!(error.matches(cause).count(), TRIES, "{error}");
    assert!(build.left().is_empty() && !build.installed());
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

/// TB6 in the boot of the steps, where a panic shows as a reset only: before
/// the agent answered, under a step that fails, also when it fails before the
/// watchdog resets the guest, and under steps that go well. Each is one more
/// try, and no disk of a guest that was cut off gets into the store.
#[tokio::test]
async fn a_reset_in_the_boot_of_the_steps_is_one_more_try() {
    let soon = Duration::from_millis(100);
    let early = Run {
        agent_answers_after: Some(Duration::from_secs(20)),
        ..Run::guest_resets(soon, soon)
    };
    let good = Run::forever;
    let cases = [
        ("good.ws", vec![good(), good(), early]),
        ("reset-fails.ws", vec![]),
        ("reset-unseen.ws", vec![]),
    ];
    for (step, runs) in cases {
        let build = Build::of(Case {
            blocks: format!(r#"provision "{step}" {{}}"#),
            runs,
            ..Case::default()
        })
        .await;
        let error = build.end.clone().unwrap_err();
        assert_eq!(
            error.matches("the guest reset itself").count(),
            3,
            "{step}: {error}"
        );
        assert!(!error.contains("the step is bad"), "{step}: {error}");
        assert_eq!(build.hv.starts(), 5, "{step}");
        assert_eq!(build.stages().len(), 3, "{step}");
        assert!(build.left().is_empty() && !build.installed(), "{step}");
    }

    // One bad boot does not cost the build.
    let early = Run {
        agent_answers_after: Some(Duration::from_secs(20)),
        ..Run::guest_resets(soon, soon)
    };
    let build = Build::of(Case {
        blocks: r#"provision "good.ws" {}"#.into(),
        runs: vec![good(), good(), early, good()],
        ..Case::default()
    })
    .await;
    assert_eq!(build.end, Ok(()), "{}", build.log.lock().unwrap());
    assert_eq!(build.hv.starts(), 4);
    assert!(build.installed());
}

/// A step may restart the guest when it waits for it: the build goes on in
/// the same boot.
#[tokio::test]
async fn a_restart_that_a_step_waits_for_is_no_panic() {
    let build = Build::of(Case {
        blocks: r#"provision "reset-waited.ws" {}"#.into(),
        ..Case::default()
    })
    .await;
    assert_eq!(build.end, Ok(()), "{}", build.log.lock().unwrap());
    assert_eq!((build.hv.starts(), build.mac.state().resets), (3, 1));
    assert!(build.installed());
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

/// TS5: the steps of the first boot in their order, and each of the account
/// with the hash of the record and the password on its standard input. The
/// samples decide when the work is over: a busy one starts the count again.
#[tokio::test(start_paused = true)]
async fn the_first_boot_settles_and_makes_the_account() {
    // Tokio advances to the next watchdog tick while the fake agent's
    // socket is idle. Keep that tick shorter than the sample interval.
    let mut rig = rig();
    rig.times.look = Duration::from_millis(1);
    let build = Build::of(Case {
        rig,
        mac: Mac {
            loads: vec![1.0, 0.1, 0.1, 0.1, 0.25, 0.2, 0.24, 0.0, 0.1],
            silent: vec!["sample", "home"],
            ..Mac::default()
        },
        ..Case::default()
    })
    .await;
    assert_eq!(build.end, Ok(()));
    let state = build.mac.state();
    let ran: Vec<_> = state.ran.iter().filter(|s| **s != "sample").collect();
    let account = ["record", "password", "home", "home", "check"];
    let first = [&["no sleep"], &account[..], &["reports"]].concat();
    assert_eq!(ran[..first.len()], first.iter().collect::<Vec<_>>()[..]);
    // Nine pairs of samples have the load of the list.
    assert_eq!(state.samples, 10, "in each of the two boots");
    for stdin in &state.stdin {
        let lines: Vec<_> = stdin.split('\n').collect();
        assert_eq!(lines[1..], [PASSWORD, ""]);
        assert_eq!(lines[0], state.stdin[0].split('\n').next().unwrap());
    }
    assert_eq!(state.stdin.len(), account.len());
    let log = build.log.lock().unwrap().clone();
    assert!(log.contains("macOS is through its work"), "{log}");
    assert!(log.contains("11 problem reports of type 309"), "{log}");
}

/// TS5, the test of TB9: whichever step fails, its name and its code are in
/// the error, and the password, its hash and what the tools of the guest
/// printed are in no log, event, error or file of the work folder.
#[tokio::test]
async fn no_step_that_fails_shows_the_password() {
    for step in ["no sleep", "record", "password", "home", "check", "reports"] {
        let build = Build::of(Case {
            mac: Mac {
                fails: Some(step),
                ..Mac::default()
            },
            ..Case::default()
        })
        .await;
        let error = build.end.clone().unwrap_err();
        let wanted = format!("the step \"{step}\" in the guest ended with 3");
        assert_eq!(error.matches(&wanted).count(), 3, "{error}");
        assert_eq!(build.hv.starts(), 3);
        assert!(!build.installed() && build.left().is_empty());
        build.keeps_the_password(&error);
    }
    // Nor does a build that ends well.
    let build = Build::of(Case::default()).await;
    assert!(build.installed());
    build.keeps_the_password("");
}

impl Build {
    /// Search for the password, its hash and the words of the guest.
    fn keeps_the_password(&self, error: &str) {
        let state = self.mac.state();
        let hash = state.stdin.first().map(|s| s.split('\n').next().unwrap());
        let mut places = vec![
            ("the error".to_string(), error.as_bytes().to_vec()),
            ("the log".into(), self.log.lock().unwrap().clone().into()),
            (
                "the events".into(),
                self.events.lock().unwrap().clone().into(),
            ),
        ];
        for file in walk(&self.dir.path().join("work")) {
            places.push((file.display().to_string(), std::fs::read(&file).unwrap()));
        }
        for (place, bytes) in places {
            for secret in [Some(PASSWORD), hash, Some(PRINTED)].into_iter().flatten() {
                let found = bytes.windows(secret.len()).any(|w| w == secret.as_bytes());
                assert!(!found, "{place} has {secret:?}");
            }
        }
    }
}

/// TS6: the password goes over what the field holds, again while the console
/// is not the user's, and the window for the type of the keyboard gets its
/// keys until macOS has an answer. A password can have a character that
/// needs Shift.
#[tokio::test(start_paused = true)]
async fn the_first_login_types_the_password_and_answers_the_keyboard_window() {
    let cases = [
        // The second password opens the window, and the first round is lost.
        (1, 0, 1, [&LOGIN[..], &LOGIN, &WINDOW, &WINDOW].concat()),
        // The window comes late.
        (0, 5, 0, [&LOGIN[..], &WINDOW].concat()),
    ];
    for (logins_lost, window_late, rounds_lost, keys) in cases {
        let build = Build::of(Case {
            mac: Mac {
                logins_lost,
                window_late,
                rounds_lost,
                ..Mac::default()
            },
            ..Case::default()
        })
        .await;
        assert_eq!(build.end, Ok(()), "{}", build.log.lock().unwrap());
        let state = build.mac.state();
        assert_eq!(state.keys[1], keys);
        assert!(state.keys[0].is_empty(), "no key in the first boot");
        assert!(build.installed());
    }
}

/// TS6: a login that never comes, and a window that never comes or never
/// goes, make a try that does not count. The password is typed five times.
#[tokio::test(start_paused = true)]
async fn a_login_without_its_window_does_not_count() {
    let lost = |logins_lost, window_late, rounds_lost| Mac {
        logins_lost,
        window_late,
        rounds_lost,
        ..Mac::default()
    };
    for (mac, cause, logins) in [
        (lost(NEVER, 0, 0), "typed 5 times", LOGINS),
        (lost(0, NEVER, 0), "the keyboard did not come", 1),
        (lost(0, 0, NEVER), "the keyboard stayed open", 1),
    ] {
        let build = Build::of(Case {
            mac,
            ..Case::default()
        })
        .await;
        let error = build.end.clone().unwrap_err();
        assert!(error.contains("did not get through the first login"));
        assert_eq!(error.matches(cause).count(), TRIES, "{error}");
        assert_eq!(build.mac.state().typed(&LOGIN), logins);
        assert_eq!(build.mac.state().boots, 1 + TRIES);
        assert_eq!(build.stages(), ["stage-0.qcow2", "stage-1.qcow2"]);
        assert!(build.left().is_empty() && !build.installed());
        build.keeps_the_password(&error);
    }
}

/// TS6: the work after the login may go on until the boot has to end, and
/// the log says so. The disk is good.
#[tokio::test(start_paused = true)]
async fn the_work_after_the_login_may_go_on() {
    let build = Build::of(Case {
        mac: Mac {
            restless: vec![2],
            ..Mac::default()
        },
        ..Case::default()
    })
    .await;
    assert_eq!(build.end, Ok(()));
    let log = build.log.lock().unwrap().clone();
    assert!(
        log.contains("macOS still works (\"one\" uses 1 CPUs)"),
        "{log}"
    );
    assert!(build.installed());
}

#[tokio::test(start_paused = true)]
async fn an_ended_session_costs_a_try_without_another_password() {
    let mac = Mac {
        session: vec![Some(1)],
        desktop_late: NEVER,
        ..Mac::default()
    };
    let mut case = Case {
        mac,
        ..Case::default()
    };
    case.rig.times.limit = Duration::from_secs(90);
    case.rig.times.poll = Duration::from_secs(3);
    let build = Build::of(case).await;
    let error = build.end.unwrap_err();
    assert_eq!(error.matches("the login session ended").count(), TRIES);
    let state = build.mac.state();
    assert!(state.probes.len() >= 3);
    let span = *state.probes.last().unwrap() - state.probes[0];
    assert!((30..60).contains(&span.as_secs()));
    for keys in &state.keys[1..] {
        assert_eq!(keys, &LOGIN);
    }
}

#[tokio::test(start_paused = true)]
async fn a_late_session_answer_costs_no_try() {
    let mac = Mac {
        session: vec![Some(1), None, Some(0)],
        desktop_late: 3,
        ..Mac::default()
    };
    let build = Build::of(Case {
        mac,
        ..Case::default()
    })
    .await;
    assert_eq!(build.end, Ok(()));
    let state = build.mac.state();
    assert_eq!(state.boots, 2);
    assert_eq!(state.probes.len(), 4);
    assert_eq!(state.typed(&LOGIN), 1);
}

#[tokio::test(start_paused = true)]
async fn only_repeated_read_errors_cost_a_try() {
    for read_errors in [1, NEVER] {
        let mac = Mac {
            read_errors,
            desktop_late: 4,
            ..Mac::default()
        };
        let build = build_27(mac, times()).await;
        let log = build.log.lock().unwrap();
        if read_errors == 1 {
            assert_eq!(build.end, Ok(()));
            assert_eq!(build.mac.state().boots, 2);
            assert!(log.contains("reading the pages"));
        } else {
            let error = build.end.unwrap_err();
            assert_eq!(error.matches("reading the pages").count(), TRIES);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn long_desktop_waits_keep_the_pointer_active() {
    let mac = Mac {
        restless: vec![2],
        window_late: 120,
        ..Mac::default()
    };
    let build = build_27(mac, Times::default()).await;
    assert_eq!(build.end, Ok(()));
    let state = build.mac.state();
    assert!(state.clicks.is_empty());
    assert!(state.moves.len() >= 4);
    for pair in state.moves.windows(2) {
        assert!(pair[1].0 - pair[0].0 < Duration::from_secs(600));
        assert_ne!(pair[0].1, pair[1].1);
    }
    let last = state.moves.last().unwrap().0;
    assert!(last - state.moves[0].0 > Duration::from_secs(1800));
    assert!(state.pictures[0] - last <= Times::default().dock);
    assert_eq!(state.pictures.len(), SAME_DOCK);
}

/// A build of 27.3.1 with this guest.
async fn build_27(mac: Mac, mut times: Times) -> Build {
    // With Tokio time paused, rendering a frame costs no simulated time.
    // Allow four looks per round, including when the Dock never appears.
    times.dock_look = times.dock / 4;
    let rig = Rig { times, ..rig() };
    Build::of(Case {
        version: "27.3.1",
        mac,
        rig,
        ..Case::default()
    })
    .await
}

/// TU4: the setup of 27.3.1 shows pages before the desktop. Each gets its
/// answer, with the button pressed only when each choice is as it must be,
/// again when the press was lost, and the updates are turned off after them.
#[tokio::test(start_paused = true)]
async fn the_pages_of_the_setup_are_answered_before_the_desktop() {
    let shown = [
        "does not connect to the internet",
        "Analytics",
        "FileVault",
        "FileVault?",
        "Only Download Automatically",
        "Liquid Glass",
    ];
    let mac = |clicks_lost, stuck| Mac {
        pages: shown.to_vec(),
        // One box of the page about the analytics is on, and one is off.
        on: Mutex::new(vec![(744, 524)]),
        clicks_lost,
        stuck,
        ..Mac::default()
    };
    let answers = [
        (744, 473),
        (1276, 797),
        (744, 524),
        (1276, 797),
        (1136, 797),
        (1018, 603),
        (682, 803),
        (1276, 797),
    ];
    for lost in [0, 2] {
        let build = build_27(mac(lost, false), times()).await;
        assert_eq!(build.end, Ok(()), "{}", build.log.lock().unwrap());
        let state = build.mac.state();
        // A click on a choice that was lost comes again.
        assert_eq!(state.clicks[lost..], answers);
        assert_eq!(state.clicks[..lost], vec![answers[0]; lost]);
        assert_eq!(state.ran.iter().filter(|s| **s == "no updates").count(), 1);
        assert_eq!(*build.mac.on.lock().unwrap(), [(744, 473)]);
    }

    // The button is not pressed over a choice that stays wrong.
    let build = build_27(mac(0, true), times()).await;
    let error = build.end.clone().unwrap_err();
    let cause = "a choice on the page \"network\" of the setup does not take its state";
    assert_eq!(error.matches(cause).count(), TRIES, "{error}");
    assert!(build.mac.state().clicks.iter().all(|c| *c == answers[0]));
    assert!(!build.installed());
}

/// G1612: the first-boot work of 27.3.1 has a longest time, and the log
/// names the program that still works.
#[tokio::test(start_paused = true)]
async fn the_first_work_of_27_3_1_may_go_on() {
    let mac = Mac {
        restless: vec![1],
        ..Mac::default()
    };
    let build = build_27(mac, times()).await;
    assert_eq!(build.end, Ok(()));
    let log = build.log.lock().unwrap().clone();
    assert!(
        log.contains("macOS still works (\"one\" uses 1 CPUs)"),
        "{log}"
    );
    assert_eq!(build.hv.starts(), 2);
}

/// A tile of the Dock without a picture has the icons made again. When it
/// does not help, the store of icons stays empty and the log has a warning.
#[tokio::test(start_paused = true)]
async fn blank_icons_are_drawn_again_and_never_kept() {
    let (blank, full) = (|| Some(vec![1, 10]), || Some(vec![]));
    let never = [vec!["again"; ICON_ROUNDS], vec!["leave"]].concat();
    let cases = [
        (vec![full()], vec![]),
        (vec![blank(), blank(), full()], vec!["again", "again"]),
        (vec![blank()], never.clone()),
        (vec![None], never),
    ];
    for (blank, icons) in cases {
        let mac = Mac {
            blank: blank.clone(),
            ..Mac::default()
        };
        // Time for each round.
        let times = Times {
            kept: Duration::from_secs(5),
            ..times()
        };
        let build = build_27(mac, times).await;
        assert_eq!(build.end, Ok(()), "{}", build.log.lock().unwrap());
        assert_eq!(build.mac.state().icons, icons);
        let log = build.log.lock().unwrap().clone();
        let warned = log.contains("the template has no finished icons");
        assert_eq!(warned, icons.contains(&"leave"), "{log}");
        let named = log.contains("2 of 19 programs in the Dock have no picture, by their");
        assert_eq!(named, blank.contains(&Some(vec![1, 10])), "{log}");
        assert!(build.installed());
    }
}

/// The programs that the step opens, in their order.
const PROGRAMS: [&str; 7] = [
    "Finder",
    "System Settings",
    "Safari",
    "Preview",
    "Terminal",
    "Calculator",
    "TextEdit",
];

/// A build with `open_apps`, on this guest.
async fn build_with_apps(mac: Mac, mut times: Times) -> Build {
    // Time for the Dock after the programs.
    times.kept = Duration::from_secs(5);
    let rig = Rig { times, ..rig() };
    Build::of(Case {
        version: "27.3.1",
        blocks: "open_apps = true".into(),
        mac,
        rig,
        ..Case::default()
    })
    .await
}

/// Card #3772: a recipe that asks for it has each program opened once after
/// the first login, and the pages of System Settings pressed. No other
/// recipe has, on 27.3.1 and on 13.5.
#[tokio::test(start_paused = true)]
async fn the_programs_are_opened_only_when_the_recipe_asks() {
    let build = build_with_apps(Mac::default(), times()).await;
    let log = build.log.lock().unwrap().clone();
    assert_eq!(build.end, Ok(()), "{log}");
    let state = build.mac.state();
    assert_eq!((state.boots, &state.open), (2, &None));
    assert_eq!(state.opened, PROGRAMS);
    assert_eq!(state.icons, [] as [String; 0]);
    let pages = [346, 410, 442, 474].map(|y| (WINDOW_AT.0 + 110, WINDOW_AT.1 + y));
    assert_eq!(state.clicks, pages);
    assert_eq!(log.matches("\" is drawn after ").count(), 7, "{log}");

    for version in ["13.5", "27.3.1"] {
        let build = Build::of(Case {
            version,
            ..Case::default()
        })
        .await;
        assert_eq!(build.end, Ok(()));
        let state = build.mac.state();
        assert!(!state.ran.iter().any(|name| name.starts_with("program ")));
    }
}

/// A blank icon in a window that the step opened empties the store of icons
/// before the disk is kept. A program without a window, and a step without
/// time, are warnings.
#[tokio::test(start_paused = true)]
async fn a_program_costs_no_boot_and_its_blank_icons_are_not_kept() {
    for (app, count) in [("Finder", "18 of 18"), ("System Settings", "14 of 14")] {
        let mac = Mac {
            blank_apps: vec![app],
            ..Mac::default()
        };
        let build = build_with_apps(mac, times()).await;
        let log = build.log.lock().unwrap().clone();
        assert_eq!(build.end, Ok(()), "{log}");
        assert_eq!(build.mac.state().icons, ["again"]);
        let says = format!("icons without a picture in \"{app}\" ({count})");
        assert!(log.contains(&says), "{log}");
    }

    let mac = Mac {
        no_window: vec!["Finder", "Safari"],
        ..Mac::default()
    };
    let build = build_with_apps(mac, times()).await;
    let log = build.log.lock().unwrap().clone();
    assert_eq!(build.end, Ok(()), "{log}");
    assert_eq!(build.mac.state().boots, 2);
    assert!(log.contains("\"Safari\" showed no window"), "{log}");
    assert!(log.contains("\"TextEdit\" is drawn after"), "{log}");

    let none = Times {
        apps: Duration::ZERO,
        ..times()
    };
    let build = build_with_apps(Mac::default(), none).await;
    assert_eq!(build.end, Ok(()));
    assert!(build.mac.state().opened.is_empty() && build.installed());

    // A blank tile of the Dock empties the store, so the programs come after
    // it, and not at all when it stays.
    for (blank, opened) in [
        (vec![Some(vec![1]), Some(vec![])], 7),
        (vec![Some(vec![1])], 0),
    ] {
        let mac = Mac {
            blank,
            ..Mac::default()
        };
        let build = build_with_apps(mac, times()).await;
        assert_eq!(build.end, Ok(()));
        let state = build.mac.state();
        assert_eq!(state.opened.len(), opened);
        let last = state.ran.iter().rposition(|name| *name == "icons");
        let first = state.ran.iter().position(|name| *name == "program open");
        assert!(first.is_none() || last < first, "{:?}", state.ran);
    }
}

/// macOS protects some folders with icons. A store that does not get empty is
/// a warning, and the login of a user who waited for it is kept.
#[tokio::test(start_paused = true)]
async fn icons_that_stay_do_not_throw_a_boot_away() {
    let mac = Mac {
        blank: vec![Some(vec![10])],
        fails: Some("icons"),
        ..Mac::default()
    };
    let times = Times {
        kept: Duration::from_secs(5),
        ..times()
    };
    let build = build_27(mac, times).await;
    let log = build.log.lock().unwrap().clone();
    assert_eq!(build.end, Ok(()), "{log}");
    assert!(log.contains("the store of icons in the guest is not empty (the step ended with 3)"));
    assert_eq!(build.mac.state().boots, 2);
    assert!(build.installed());
}

/// TS7: each boot that counts has one real sync of its disk. One that fails
/// ends the build: the boot does not count, there is no new try, and the
/// store has nothing.
#[tokio::test]
async fn a_real_sync_that_fails_ends_the_build() {
    for fails in [1, 2, NEVER] {
        let syncs = Arc::new(AtomicUsize::new(0));
        let made = syncs.clone();
        let build = Build::of(Case {
            rig: Rig {
                sync: Arc::new(move |file| {
                    assert!(file.metadata()?.len() > 0);
                    match made.fetch_add(1, Ordering::SeqCst) + 1 {
                        n if n == fails => Err(std::io::Error::other("a bad disk")),
                        _ => Ok(()),
                    }
                }),
                ..rig()
            },
            ..Case::default()
        })
        .await;
        let boots = build.mac.state().boots;
        assert_eq!(
            (syncs.load(Ordering::SeqCst), boots),
            (fails.min(2), fails.min(2))
        );
        if fails == NEVER {
            assert!(build.end.is_ok() && build.installed());
            continue;
        }
        let error = build.end.clone().unwrap_err();
        assert!(error.contains("did not reach the storage of the host: a bad disk"));
        assert_eq!(build.stages().len(), fails);
        assert!(build.left().is_empty() && !build.installed());
    }
}
