//! Tests with a real mount. They need `/dev/fuse` and `fusermount3`, and say so
//! when these are not there. Between the two sides is a network that can be cut.

use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read as _, Seek as _, SeekFrom, Write as _};
use std::os::unix::fs::{FileExt as _, MetadataExt as _, OpenOptionsExt as _, symlink};
use std::os::unix::process::ExitStatusExt as _;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use rand::{RngExt as _, SeedableRng as _};
use tokio::task::JoinHandle;
use tokio::time::sleep;
use vmlab_link::conn::Connection;
use vmlab_link::mux::{Kind, Side};

use super::remote::Owner as _;
use super::*;
use crate::client_files::fuzzing::{WAIT, World};
use crate::client_files::server::{self, FileServer};
use crate::client_files::watch;

/// A client with one lab, its mount on the server, and the network.
struct Both {
    world: World,
    _state: tempfile::TempDir,
    mounts: Arc<Mounts>,
    mount: Arc<Client>,
    program: Arc<FileServer>,
    wire: Option<Wire>,
    has_changes: bool,
}

struct Wire {
    copies: Vec<JoinHandle<()>>,
    /// Nothing passes, and nobody is told.
    silent: tokio::sync::watch::Sender<bool>,
    /// Each piece of what the client says comes so late.
    late: tokio::sync::watch::Sender<Duration>,
    ends: Vec<Connection>,
    serve: JoinHandle<()>,
}

pub(crate) fn can_mount() -> bool {
    let in_path = |name: &str| {
        let path = std::env::var_os("PATH").unwrap_or_default();
        std::env::split_paths(&path).any(|folder| folder.join(name).is_file())
    };
    if !Path::new("/dev/fuse").exists() || !in_path("fusermount3") {
        eprintln!("skipped: this machine has no /dev/fuse or no fusermount3");
        return false;
    }
    if let Err(error) = check_fusermount() {
        eprintln!("skipped: {error:#}");
        return false;
    }
    true
}

async fn pass(
    mut from: tokio::io::ReadHalf<tokio::io::DuplexStream>,
    mut to: tokio::io::WriteHalf<tokio::io::DuplexStream>,
    mut silent: tokio::sync::watch::Receiver<bool>,
    late: tokio::sync::watch::Receiver<Duration>,
) {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    let mut buffer = vec![0; 1 << 16];
    while let Ok(count @ 1..) = from.read(&mut buffer).await {
        let _ = silent.wait_for(|silent| !silent).await;
        let late = *late.borrow();
        if !late.is_zero() {
            sleep(late).await;
        }
        if to.write_all(&buffer[..count]).await.is_err() {
            break;
        }
    }
}

impl Both {
    /// `None` when this machine cannot mount.
    async fn new() -> Option<Self> {
        Self::with(WAIT, true).await
    }

    async fn with(wait: Duration, has_changes: bool) -> Option<Self> {
        if !can_mount() {
            return None;
        }
        let world = World::new();
        let state = tempfile::tempdir().unwrap();
        let mounts = Arc::new(Mounts::open(state.path()));
        let mount = mounts.client(ClientNumber([7; 16])).await.unwrap();
        let mut both = Self {
            program: Arc::new(FileServer::new(world.served.clone(), wait)),
            world,
            _state: state,
            mounts,
            mount,
            wire: None,
            has_changes,
        };
        both.connect().await;
        Some(both)
    }

    /// The network is back.
    async fn connect(&mut self) {
        assert!(self.wire.is_none());
        let silent = tokio::sync::watch::Sender::new(false);
        let late = tokio::sync::watch::Sender::new(Duration::ZERO);
        let in_time = tokio::sync::watch::Sender::new(Duration::ZERO).subscribe();
        let (near, near_wire) = tokio::io::duplex(1 << 18);
        let (far, far_wire) = tokio::io::duplex(1 << 18);
        let (near_from, near_to) = tokio::io::split(near_wire);
        let (far_from, far_to) = tokio::io::split(far_wire);
        let copies = vec![
            tokio::spawn(pass(
                near_from,
                far_to,
                silent.subscribe(),
                late.subscribe(),
            )),
            tokio::spawn(pass(far_from, near_to, silent.subscribe(), in_time)),
        ];
        let client = Connection::start(near, Side::Client);
        let server = Connection::start(far, Side::Server);
        let mut channels = Vec::new();
        for kind in [Kind::Files, Kind::Changes] {
            let taken = async { server.next().await.unwrap().accept() };
            let (own, other) = tokio::join!(client.open(kind, b""), taken);
            channels.push((own.unwrap(), other));
        }
        let (own_changes, changes) = channels.pop().unwrap();
        let (own_files, files) = channels.pop().unwrap();
        let (program, mount) = (self.program.clone(), self.mount.clone());
        let mount2 = mount.clone();
        let has_changes = self.has_changes;
        let serve = tokio::spawn(async move {
            let tell = async {
                if has_changes {
                    let told = watch::serve(own_changes, program.clone());
                    let _ = tokio::join!(told, mount2.serve_changes(changes));
                }
            };
            let _ = tokio::join!(
                server::serve(own_files, program.clone()),
                mount.serve_files(files),
                tell
            );
        });
        self.wire = Some(Wire {
            copies,
            silent,
            late,
            ends: vec![client, server],
            serve,
        });
        // Until the first requests can go out.
        self.at("lab").await;
    }

    async fn at(&self, path: &str) {
        let path = self.path(path);
        in_thread(move || drop(fs::symlink_metadata(path))).await;
    }

    async fn cut(&mut self) {
        let wire = self.wire.take().expect("it was up");
        for copy in wire.copies {
            copy.abort();
            let _ = copy.await;
        }
        for end in &wire.ends {
            end.ended().await;
        }
        wire.serve.await.unwrap();
    }

    /// Another client program takes over.
    fn start_again(&mut self, wait: Duration) {
        self.program = Arc::new(FileServer::new(self.world.served.clone(), wait));
    }

    /// The place on the server of a path of the client.
    fn path(&self, path: &str) -> PathBuf {
        let own = self.world.path(path);
        self.mount.root().join(own.strip_prefix("/").unwrap())
    }
}

impl Drop for Both {
    fn drop(&mut self) {
        self.mount.files.remote.remove();
        assert!(self.mount.unmount(true));
    }
}

/// A program of the server. It must not run on a thread that the mount needs.
async fn in_thread<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(work).await.unwrap()
}

/// Waits until this holds, and gives the time that it took.
fn until(what: &str, holds: impl Fn() -> bool) -> Duration {
    let start = Instant::now();
    while !holds() {
        assert!(start.elapsed() < Duration::from_secs(20), "{what}");
        std::thread::sleep(Duration::from_millis(1));
    }
    start.elapsed()
}

fn code(error: &std::io::Error) -> i32 {
    error.raw_os_error().unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread")]
async fn f1_the_mount_shows_the_paths_of_the_client() {
    let Some(both) = Both::new().await else {
        return;
    };
    let own = both.world.path("lab/src/a.txt");
    let (root, lab) = (both.path(""), both.path("lab"));
    in_thread(move || {
        let names = |path: &Path| {
            let entries = fs::read_dir(path).unwrap();
            let names = entries.map(|entry| entry.unwrap().file_name().into_string().unwrap());
            let mut names: Vec<_> = names.collect();
            names.sort();
            names
        };
        // Only what the list has (F1), without what is hidden (F8).
        assert_eq!(names(&root), ["iso", "lab"]);
        assert_eq!(names(&root.join("iso")), ["win.iso"]);
        assert_eq!(
            names(&lab),
            ["in", "out", "ro", "scripts", "src", "vmlab.wcl"]
        );
        let file = lab.join("src/a.txt");
        assert_eq!(fs::read(&file).unwrap(), b"hello");
        // The link leads there too.
        assert_eq!(fs::read(lab.join("in/a.txt")).unwrap(), b"hello");
        let (here, there) = (fs::metadata(&file).unwrap(), fs::metadata(&own).unwrap());
        assert_eq!(here.uid(), rustix::process::geteuid().as_raw());
        assert_eq!((here.mode(), here.mtime()), (there.mode(), there.mtime()));
        assert_eq!(here.mtime_nsec(), there.mtime_nsec());

        for refused in ["ro/new", ".vmlab/new", "../new", "config/new"] {
            assert!(fs::write(lab.join(refused), "x").is_err(), "{refused}");
        }
        assert_eq!(code(&fs::read(lab.join("none")).unwrap_err()), 2);
        // D13.
        let set = nix::libc::EOPNOTSUPP;
        let done = std::process::Command::new("setfattr")
            .args(["-n", "user.x", "-v", "1"])
            .arg(&file)
            .stderr(Stdio::null())
            .status();
        assert!(!done.is_ok_and(|status| status.success()), "{set}");
        let space = nix::sys::statvfs::statvfs(&lab).unwrap();
        assert!(space.blocks() > 0);
    })
    .await;
}

// ---- Random calls --------------------------------------------------------

/// The same calls here and there, with the same results.
struct Twice {
    here: PathBuf,
    there: PathBuf,
    open: Vec<(File, File)>,
}

const NAMES: [&str; 8] = ["a", "b", "c", "d", "sub", "sub/a", "sub/b", "deep"];

impl Twice {
    fn same<T: PartialEq + std::fmt::Debug>(
        &self,
        what: &str,
        call: impl Fn(&Path) -> std::io::Result<T>,
    ) {
        let results = [&self.here, &self.there].map(|root| call(root).map_err(|e| code(&e)));
        assert_eq!(results[0], results[1], "{what}");
    }

    fn step(&mut self, random: &mut rand::rngs::StdRng) {
        let name = NAMES[random.random_range(0..NAMES.len())];
        let other = NAMES[random.random_range(0..NAMES.len())];
        let size = random.random_range(0..3) * 3000 + random.random_range(0..200);
        let place: u64 = random.random_range(0..150_000);
        let byte: u8 = random.random_range(1..=255);
        let content = vec![byte; size];
        let which = random.random_range(0..self.open.len().max(1));
        let call = random.random_range(0..22);
        let what = format!("{call}: {name} {other} {size} {place} {which}");
        match call {
            0 | 1 => self.same(&what, |root| fs::write(root.join(name), &content)),
            2 | 3 => self.same(&what, |root| fs::read(root.join(name))),
            4 => self.same(&what, |root| {
                let mut file = OpenOptions::new().append(true).open(root.join(name))?;
                file.write_all(&content)?;
                file.write_all(b"end")
            }),
            5 => self.same(&what, |root| fs::remove_file(root.join(name))),
            6 => self.same(&what, |root| fs::create_dir(root.join(name))),
            7 => self.same(&what, |root| fs::remove_dir(root.join(name))),
            8 | 9 => self.same(&what, |root| fs::rename(root.join(name), root.join(other))),
            // The client gives a link no second name (F8).
            10 if !self.there.join(name).is_symlink() => {
                self.same(&what, |root| {
                    fs::hard_link(root.join(name), root.join(other))
                });
            }
            11 => self.same(&what, |root| symlink(other, root.join(name))),
            12 => self.same(&what, |root| {
                let file = OpenOptions::new().write(true).open(root.join(name))?;
                file.set_len(place)
            }),
            13 => self.same(&what, |root| {
                let entries = fs::read_dir(root.join(name))?;
                let mut names = entries
                    .map(|entry| Ok(entry?.file_name()))
                    .collect::<std::io::Result<Vec<_>>>()?;
                names.sort();
                Ok(names)
            }),
            14 => self.same(&what, |root| {
                let of = fs::symlink_metadata(root.join(name))?;
                let is_folder = of.is_dir();
                let size = if is_folder { 0 } else { of.len() };
                Ok((of.mode(), size, is_folder || of.nlink() > 0))
            }),
            15 if self.open.len() < 8 => {
                let open = |root: &Path| {
                    OpenOptions::new()
                        .read(true)
                        .write(true)
                        .create(byte.is_multiple_of(2))
                        .open(root.join(name))
                };
                self.same(&what, |root| open(root).map(drop));
                if let (Ok(here), Ok(there)) = (open(&self.here), open(&self.there)) {
                    self.open.push((here, there));
                }
            }
            16 | 17 if !self.open.is_empty() => {
                let (here, there) = &self.open[which];
                here.write_all_at(&content, place).unwrap();
                there.write_all_at(&content, place).unwrap();
            }
            18 | 19 if !self.open.is_empty() => {
                let (here, there) = &self.open[which];
                let read = |mut file: &File| {
                    let mut all = Vec::new();
                    file.seek(SeekFrom::Start(place / 2)).unwrap();
                    file.read_to_end(&mut all).unwrap();
                    (all, file.metadata().unwrap().len())
                };
                assert!(read(here) == read(there), "{what}");
            }
            20 if !self.open.is_empty() => {
                let (here, there) = self.open.swap_remove(which);
                here.sync_all().unwrap();
                there.sync_all().unwrap();
            }
            _ => self.same(&what, |root| {
                let rights = std::fs::Permissions::from_mode(0o700 | u32::from(byte) & 0o77);
                fs::set_permissions(root.join(name), rights)
            }),
        }
    }

    fn finish(mut self) {
        self.open.clear();
        let there = self.there.clone();
        compare(&self.here, &there);
    }
}

fn compare(here: &Path, there: &Path) {
    let list = |root: &Path| {
        let mut names: Vec<_> = fs::read_dir(root)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        names.sort();
        names
    };
    let names = list(here);
    assert_eq!(names, list(there));
    for name in names {
        let (here, there) = (here.join(&name), there.join(&name));
        let kind = fs::symlink_metadata(&here).unwrap().file_type();
        assert_eq!(kind, fs::symlink_metadata(&there).unwrap().file_type());
        if kind.is_dir() {
            compare(&here, &there);
        } else if kind.is_symlink() {
            assert_eq!(
                fs::read_link(&here).unwrap(),
                fs::read_link(&there).unwrap()
            );
        } else {
            assert!(
                fs::read(&here).unwrap() == fs::read(&there).unwrap(),
                "{here:?}"
            );
        }
    }
}

async fn random_calls(has_changes: bool, seed: u64) {
    let Some(both) = Both::with(WAIT, has_changes).await else {
        return;
    };
    let (mount, own) = (both.path("lab/src"), both.world.path("lab/src"));
    in_thread(move || {
        let threads: Vec<_> = (0..4)
            .map(|number| {
                let (mount, own) = (mount.join(number.to_string()), own.join(number.to_string()));
                std::thread::spawn(move || {
                    let local = tempfile::tempdir().unwrap();
                    fs::create_dir(&mount).unwrap();
                    let mut twice = Twice {
                        here: mount,
                        there: local.path().into(),
                        open: Vec::new(),
                    };
                    let mut random = rand::rngs::StdRng::seed_from_u64(seed + number);
                    for _ in 0..1500 {
                        twice.step(&mut random);
                    }
                    twice.finish();
                    // The client has the same.
                    compare(&own, local.path());
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn random_calls_do_the_same_as_in_a_local_folder() {
    random_calls(true, 3664).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn random_calls_do_the_same_without_messages_about_changes() {
    random_calls(false, 4663).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn d8_a_mapped_file_and_appends_keep_their_places() {
    let Some(both) = Both::new().await else {
        return;
    };
    let (path, own) = (both.path("lab/src/log"), both.world.path("lab/src/log"));
    in_thread(move || {
        let mut writers = Vec::new();
        for number in 0..4 {
            let path = path.clone();
            writers.push(std::thread::spawn(move || {
                let mut options = OpenOptions::new();
                let mut file = options.create(true).append(true).open(path).unwrap();
                for line in 0..200 {
                    file.write_all(format!("{number} {line:4}\n").as_bytes())
                        .unwrap();
                }
            }));
        }
        for writer in writers {
            writer.join().unwrap();
        }
        let text = fs::read_to_string(own).unwrap();
        let mut lines: Vec<_> = text.lines().collect();
        assert_eq!(lines.len(), 800);
        lines.sort_unstable();
        lines.dedup();
        assert_eq!(lines.len(), 800);
    })
    .await;
}

// ---- Cuts ----------------------------------------------------------------

/// Programs that read, write and sync until `stop`. Each checks what it did.
fn busy(both: &Both, stop: &Arc<AtomicBool>) -> Vec<std::thread::JoinHandle<usize>> {
    let folder = both.path("lab/src");
    let own = both.world.path("lab/src");
    let large = vec![7_u8; 3 << 20];
    fs::write(own.join("large"), &large).unwrap();
    let mut programs = Vec::new();
    for number in 0..3 {
        let (folder, own, stop) = (folder.clone(), own.clone(), stop.clone());
        programs.push(std::thread::spawn(move || {
            let mut rounds = 0;
            while !stop.load(Ordering::SeqCst) {
                let name = format!("{number}-{rounds}");
                let content = vec![rounds as u8 + 1; 300_000];
                let mut file = File::create_new(folder.join(&name)).unwrap();
                file.write_all(&content).unwrap();
                if number == 0 {
                    file.sync_all().unwrap();
                }
                drop(file);
                // Reported as finished, so the client has it.
                assert!(fs::read(own.join(&name)).unwrap() == content, "{name}");
                let new = folder.join(format!("{name}.new"));
                fs::rename(folder.join(&name), &new).unwrap();
                assert!(fs::read(&new).unwrap() == content, "{name}");
                fs::remove_file(new).unwrap();
                assert!(!own.join(format!("{name}.new")).exists());
                rounds += 1;
            }
            rounds
        }));
    }
    let stop = stop.clone();
    programs.push(std::thread::spawn(move || {
        let mut rounds = 0;
        while !stop.load(Ordering::SeqCst) {
            let mut file = File::options()
                .read(true)
                .custom_flags(nix::libc::O_DIRECT)
                .open(folder.join("large"))
                .unwrap();
            let mut all = Vec::new();
            file.read_to_end(&mut all).unwrap();
            assert!(all == large);
            rounds += 1;
        }
        rounds
    }));
    programs
}

async fn finish(stop: Arc<AtomicBool>, programs: Vec<std::thread::JoinHandle<usize>>) {
    stop.store(true, Ordering::SeqCst);
    in_thread(|| {
        for program in programs {
            assert!(program.join().unwrap() > 0);
        }
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn d5_cuts_in_the_middle_of_reads_writes_and_syncs_lose_nothing() {
    let Some(mut both) = Both::new().await else {
        return;
    };
    let stop = Arc::new(AtomicBool::new(false));
    let programs = busy(&both, &stop);
    for round in 0..15 {
        tokio::time::sleep(Duration::from_millis(40 + round * 7)).await;
        both.cut().await;
        tokio::time::sleep(Duration::from_millis(30)).await;
        both.connect().await;
    }
    finish(stop, programs).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn d6_a_silent_network_is_found_and_everything_goes_on() {
    let Some(mut both) = Both::new().await else {
        return;
    };
    let stop = Arc::new(AtomicBool::new(false));
    let programs = busy(&both, &stop);
    tokio::time::sleep(Duration::from_millis(100)).await;
    both.wire.as_ref().unwrap().silent.send_replace(true);
    let start = Instant::now();
    // The sign of life is missing (W1).
    both.wire.as_ref().unwrap().ends[1].ended().await;
    assert!(
        start.elapsed() < Duration::from_secs(9),
        "{:?}",
        start.elapsed()
    );
    both.cut().await;
    both.connect().await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    finish(stop, programs).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn w4_after_the_limit_there_is_an_error_and_later_it_works_again() {
    let wait = Duration::from_secs(2);
    let Some(mut both) = Both::with(wait, true).await else {
        return;
    };
    let (path, own) = (both.path("lab/src/kept"), both.world.path("lab/src/kept"));
    let mut file = in_thread(move || {
        let mut file = File::create(path).unwrap();
        file.write_all(b"first").unwrap();
        file.sync_all().unwrap();
        file
    })
    .await;
    both.cut().await;
    let other = both.path("lab/src/other");
    let file = in_thread(move || {
        let start = Instant::now();
        // It is taken, and nobody can know yet that it gets lost.
        file.write_all(b" second").unwrap();
        // It waits, and then it says so.
        let error = file.sync_all().unwrap_err();
        assert_eq!(code(&error), nix::libc::EIO);
        let waited = start.elapsed();
        assert!((1500..4000).contains(&waited.as_millis()), "{waited:?}");
        // From now on at once.
        let start = Instant::now();
        assert_eq!(code(&fs::read(&other).unwrap_err()), nix::libc::EIO);
        assert!(start.elapsed() < Duration::from_millis(500));
        file
    })
    .await;
    both.connect().await;
    in_thread(move || {
        // It was reported one time, and the file goes on (W5).
        assert_eq!(fs::read(&own).unwrap(), b"first");
        file.write_all_at(b"third", 0).unwrap();
        file.sync_all().unwrap();
        drop(file);
        assert_eq!(fs::read(&own).unwrap(), b"third");
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn w7_a_killed_program_ends_during_the_loss() {
    let Some(mut both) = Both::new().await else {
        return;
    };
    both.cut().await;
    let path = both.path("lab/src/a.txt");
    in_thread(move || {
        let mut child = std::process::Command::new("cat")
            .arg(path)
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        std::thread::sleep(Duration::from_millis(300));
        assert!(
            child.try_wait().unwrap().is_none(),
            "it waits for the client"
        );
        let start = Instant::now();
        child.kill().unwrap();
        assert_eq!(child.wait().unwrap().signal(), Some(9));
        assert!(
            start.elapsed() < Duration::from_secs(1),
            "{:?}",
            start.elapsed()
        );
    })
    .await;
    both.connect().await;
}

// ---- A crash of each side ------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn d5_open_files_go_on_with_a_new_client_program() {
    let Some(mut both) = Both::new().await else {
        return;
    };
    let folder = both.path("lab/src");
    let own = both.world.path("lab/src");
    let (kept, replaced) = in_thread(move || {
        let open = |name: &str| {
            fs::write(folder.join(name), "old").unwrap();
            let file = File::options()
                .read(true)
                .write(true)
                .open(folder.join(name));
            file.unwrap()
        };
        (open("kept"), open("replaced"))
    })
    .await;
    both.cut().await;
    fs::write(own.join("new"), "new").unwrap();
    fs::rename(own.join("new"), own.join("replaced")).unwrap();
    both.start_again(WAIT);
    both.connect().await;
    in_thread(move || {
        kept.write_all_at(b"new", 0).unwrap();
        kept.sync_all().unwrap();
        assert_eq!(fs::read(own.join("kept")).unwrap(), b"new");
        // Another file has the name now, and it must not get this content.
        let written = replaced
            .write_all_at(b"bad", 0)
            .and_then(|()| replaced.sync_all());
        assert!(written.is_err());
        assert_eq!(fs::read(own.join("replaced")).unwrap(), b"new");
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn d5_work_goes_on_with_new_client_programs() {
    let Some(mut both) = Both::new().await else {
        return;
    };
    let (folder, own) = (both.path("lab/src/log"), both.world.path("lab/src/log"));
    let stop = Arc::new(AtomicBool::new(false));
    let program = {
        let stop = stop.clone();
        std::thread::spawn(move || {
            let file = File::create(folder).unwrap();
            let mut count = 0_u64;
            while !stop.load(Ordering::SeqCst) {
                file.write_all_at(&count.to_le_bytes(), count * 8).unwrap();
                if count.is_multiple_of(10) {
                    file.sync_data().unwrap();
                }
                count += 1;
            }
            file.sync_data().unwrap();
            count
        })
    };
    for _ in 0..5 {
        tokio::time::sleep(Duration::from_millis(80)).await;
        both.cut().await;
        both.start_again(WAIT);
        both.connect().await;
    }
    stop.store(true, Ordering::SeqCst);
    let count = in_thread(|| program.join().unwrap()).await;
    let content = fs::read(own).unwrap();
    let numbers = content
        .chunks(8)
        .map(|part| u64::from_le_bytes(part.try_into().unwrap()));
    assert!(numbers.eq(0..count));
}

#[tokio::test(flavor = "multi_thread")]
async fn d5_a_new_start_of_the_client_is_an_error_for_what_was_not_synced() {
    let Some(mut both) = Both::new().await else {
        return;
    };
    let folder = both.path("lab/src");
    let (synced, open) = in_thread(move || {
        let make = |name: &str| {
            let mut file = File::create(folder.join(name)).unwrap();
            file.write_all(b"content").unwrap();
            file
        };
        let (synced, open) = (make("synced"), make("open"));
        synced.sync_all().unwrap();
        // The client has it, but maybe not on its disk.
        open.metadata().unwrap();
        (synced, open)
    })
    .await;
    both.cut().await;
    let program = FileServer::new(both.world.served.clone(), WAIT);
    both.program = Arc::new(program.with_boot([9; 16]));
    both.connect().await;
    in_thread(move || {
        synced.sync_all().unwrap();
        assert_eq!(code(&open.sync_all().unwrap_err()), nix::libc::EIO);
        // Said one time.
        open.sync_all().unwrap();
    })
    .await;
}

/// The new start can take longer than the client needs to write to its disk. What
/// counts is how long it ran before.
#[tokio::test(flavor = "multi_thread")]
async fn d5_only_what_the_client_had_for_long_outlives_its_new_start() {
    let Some(both) = Both::new().await else {
        return;
    };
    let (path, files) = (both.path("lab/src/new"), both.mount.files.clone());
    in_thread(move || {
        let mut file = File::create(path).unwrap();
        for (ran_on, is_lost) in [(61, false), (59, true), (0, true)] {
            file.write_all(b"content").unwrap();
            // The client has it now.
            file.metadata().unwrap();
            files.restarted((Instant::now() + Duration::from_secs(ran_on)).into());
            assert_eq!(file.sync_all().is_err(), is_lost, "{ran_on}");
        }
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn f2_d15_a_mount_of_an_earlier_run_goes_and_its_folder_takes_no_writes() {
    if !can_mount() {
        return;
    }
    let state = tempfile::tempdir().unwrap();
    let folder = state.path().join(CLIENTS);
    let own = folder.join("left");
    fs::create_dir(&folder).unwrap();
    let runtime = tokio::runtime::Handle::current();
    // Its program does not answer any more, as after a crash.
    let left = in_thread(move || Client::mount(&own, runtime).unwrap()).await;
    let path = state.path().to_owned();
    let mounts = in_thread(move || Mounts::open(&path)).await;
    assert!(mounts.folder.is_ok());
    let real = folder.canonicalize().unwrap();
    assert_eq!(mounts_in(&real).unwrap(), Vec::<PathBuf>::new());
    let below = left.root().to_owned();
    assert!(until("its end is seen", || left.is_over()) < Duration::from_secs(5));
    if !rustix::process::geteuid().is_root() {
        assert_eq!(
            fs::write(below.join("lost"), "x").unwrap_err().kind(),
            ErrorKind::PermissionDenied
        );
    }
    // Only one link daemon has mounts.
    let second = Mounts::open(state.path());
    assert!(
        second
            .folder
            .as_ref()
            .is_err_and(|error| error.contains("runs already"))
    );
    let mount = mounts.client(ClientNumber([1; 16])).await.unwrap();
    assert!(in_thread(move || mount.unmount(true)).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn a6_the_files_of_a_removed_client_end_at_once() {
    let Some(mut both) = Both::new().await else {
        return;
    };
    let path = both.path("lab/src/a.txt");
    let file = in_thread(move || File::open(path).unwrap()).await;
    both.cut().await;
    let mounts = both.mounts.clone();
    let removal = tokio::spawn(async move { mounts.remove(ClientNumber([7; 16])).await });
    let path = both.path("lab/src/new");
    in_thread(move || {
        let start = Instant::now();
        until("an error", || fs::metadata(&path).is_err());
        assert!(start.elapsed() < Duration::from_secs(3));
    })
    .await;
    // A program has a file open, so the mount stays for it.
    assert!(!removal.is_finished());
    drop(file);
    tokio::time::timeout(2 * AGAIN, removal)
        .await
        .unwrap()
        .unwrap();
}

// ---- Changes at the client -----------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn d1_a_change_at_the_client_is_seen_at_once() {
    let Some(both) = Both::new().await else {
        return;
    };
    let (folder, own) = (both.path("lab/src"), both.world.path("lab/src"));
    in_thread(move || {
        let read = |name: &str| fs::read_to_string(folder.join(name)).unwrap_or_default();
        let names = || fs::read_dir(&folder).unwrap().count();
        let mut slowest = Duration::ZERO;
        let mut see = |what: &str, holds: &dyn Fn() -> bool| {
            slowest = slowest.max(until(what, holds));
        };
        assert_eq!((read("a.txt").as_str(), names()), ("hello", 1));
        assert_eq!(read("new"), "");
        // An open file, whose pages the kernel has.
        let open = File::open(folder.join("a.txt")).unwrap();
        for round in 0..20 {
            // The same length.
            fs::write(own.join("a.txt"), format!("{round:5}")).unwrap();
            see("content", &|| read("a.txt") == format!("{round:5}"));
            see("content of an open file", &|| {
                let mut all = [0; 5];
                open.read_exact_at(&mut all, 0).unwrap();
                all == format!("{round:5}").as_bytes()
            });
            fs::write(own.join("new"), "n").unwrap();
            see("a new file", &|| read("new") == "n" && names() == 2);
            fs::remove_file(own.join("new")).unwrap();
            see("a removed file", &|| {
                !folder.join("new").exists() && names() == 1
            });
            fs::create_dir(own.join("old")).unwrap();
            fs::write(own.join("old/x"), "x").unwrap();
            see("a new folder", &|| read("old/x") == "x");
            fs::rename(own.join("old"), own.join("moved")).unwrap();
            see("a moved folder", &|| {
                read("moved/x") == "x" && read("old/x").is_empty()
            });
            fs::write(own.join("moved/x"), "y").unwrap();
            see("a change in it", &|| read("moved/x") == "y");
            fs::remove_dir_all(own.join("moved")).unwrap();
            see("its end", &|| names() == 1);
        }
        // Without the messages it can be one second.
        assert!(slowest < Duration::from_millis(900), "{slowest:?}");
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn d1_a_change_at_the_client_during_a_read_never_mixes_with_later_reads() {
    let Some(both) = Both::new().await else {
        return;
    };
    let (path, own) = (both.path("lab/src/busy"), both.world.path("lab/src/busy"));
    let new = both.world.path("lab/src/busy.new");
    let stop = Arc::new(AtomicBool::new(false));
    let is_over = stop.clone();
    fs::write(&own, vec![0; 200_000]).unwrap();
    let writer = std::thread::spawn(move || {
        for round in 1..=100_u8 {
            // Replaced as a whole, so a reader sees one of them.
            fs::write(&new, vec![round; 200_000]).unwrap();
            fs::rename(&new, &own).unwrap();
            std::thread::sleep(Duration::from_millis(5));
        }
        is_over.store(true, Ordering::SeqCst);
    });
    in_thread(move || {
        let mut last = 0;
        while !stop.load(Ordering::SeqCst) {
            // It can be replaced between the look at it and the opening.
            let all = fs::read(&path).unwrap();
            assert_eq!(all.len(), 200_000);
            assert!(
                all.iter().all(|byte| *byte == all[0]),
                "two states in one file"
            );
            assert!(all[0] >= last, "{} after {last}", all[0]);
            last = all[0];
        }
        writer.join().unwrap();
        until("the last state", || fs::read(&path).unwrap()[0] == 100);
    })
    .await;
}

/// The kernel keeps the list of a folder, also while other programs read it.
#[tokio::test(flavor = "multi_thread")]
async fn d1_a_kept_list_follows_the_changes() {
    let Some(mut both) = Both::new().await else {
        return;
    };
    let (folder, own) = (both.path("lab/src"), both.world.path("lab/src"));
    let names = |folder: &Path| {
        let name = |entry: std::io::Result<fs::DirEntry>| entry.unwrap().file_name();
        let mut names: Vec<_> = fs::read_dir(folder).unwrap().map(name).collect();
        names.sort();
        names
    };
    let work = move || {
        let is_over = AtomicBool::new(false);
        std::thread::scope(|scope| {
            for _ in 0..3 {
                scope.spawn(|| {
                    while !is_over.load(Ordering::SeqCst) {
                        names(&folder);
                    }
                });
            }
            for round in 0..60 {
                let file = own.join(format!("n{}", round % 7));
                match round % 3 {
                    0 => fs::write(&file, "x").unwrap(),
                    1 => fs::rename(own.join(format!("n{}", (round - 1) % 7)), &file).unwrap(),
                    // One by a program of the server.
                    _ => fs::remove_file(folder.join(format!("n{}", (round - 1) % 7))).unwrap(),
                }
                until("the list", || names(&folder) == names(&own));
                // An answer that is on its way now must not put the old one back.
                std::thread::sleep(Duration::from_millis(30));
                assert_eq!(names(&folder), names(&own), "{round}");
            }
            is_over.store(true, Ordering::SeqCst);
        });
        (folder, own)
    };
    let (folder, own) = in_thread(work).await;
    // Nobody tells of this one.
    both.cut().await;
    fs::write(own.join("in the cut"), "x").unwrap();
    both.connect().await;
    in_thread(move || {
        until("the list after the cut", || names(&folder) == names(&own));
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn d1_after_a_cut_the_changes_in_between_are_seen() {
    let Some(mut both) = Both::new().await else {
        return;
    };
    let (folder, own) = (both.path("lab/src"), both.world.path("lab/src"));
    fs::write(own.join("gone"), "x").unwrap();
    let look = |folder: PathBuf| {
        let names = fs::read_dir(&folder).unwrap().count();
        let text = fs::read_to_string(folder.join("a.txt")).unwrap();
        (names, text, folder.join("gone").exists())
    };
    let first = folder.clone();
    let before = in_thread(move || look(first)).await;
    assert_eq!(before, (2, "hello".into(), true));
    both.cut().await;
    fs::write(own.join("a.txt"), "other").unwrap();
    fs::remove_file(own.join("gone")).unwrap();
    both.connect().await;
    in_thread(move || {
        let took = until("the changes", || {
            look(folder.clone()) == (1, "other".into(), false)
        });
        assert!(took < Duration::from_millis(900), "{took:?}");
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn f16_without_room_for_watches_it_is_only_slower() {
    let Some(mut both) = Both::new().await else {
        return;
    };
    both.cut().await;
    both.start_again(WAIT);
    both.program.watcher.set_most(0);
    both.connect().await;
    let (folder, own) = (both.path("lab/src"), both.world.path("lab/src"));
    in_thread(move || {
        let read = || fs::read_to_string(folder.join("a.txt")).unwrap();
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
        assert_eq!(read(), "hello");
        fs::write(own.join("a.txt"), "other").unwrap();
        // Each `open` asks.
        assert_eq!(read(), "other");
        fs::write(own.join("new"), "x").unwrap();
        let took = until("the new file", || folder.join("new").exists());
        assert!(took < Duration::from_millis(1500), "{took:?}");
    })
    .await;
    let warning = both.program.watcher.take_warning().unwrap();
    assert!(warning.contains("fs.inotify.max_user_watches"), "{warning}");
    assert_eq!(both.program.watcher.take_warning(), None);
}

/// The list is older than a second when it arrives. It is good for the program that
/// has asked for it, or a slow folder that is not watched could never be read.
#[tokio::test(flavor = "multi_thread")]
async fn f16_a_slow_list_of_a_folder_that_is_not_watched_is_read() {
    let Some(mut both) = Both::new().await else {
        return;
    };
    both.cut().await;
    both.start_again(WAIT);
    both.program.watcher.set_most(0);
    both.connect().await;
    let (folder, own) = (both.path("lab/src"), both.world.path("lab/src"));
    for number in 0..300 {
        fs::write(own.join(format!("n{number}")), "x").unwrap();
    }
    let late = &both.wire.as_ref().unwrap().late;
    late.send_replace(Duration::from_millis(1100));
    let count = in_thread(move || fs::read_dir(folder).map(|names| names.count()));
    assert_eq!(count.await.unwrap(), 301);
}

/// The channel for changes makes the mount, and the one for files never comes.
#[tokio::test(flavor = "multi_thread")]
async fn w4_a_client_that_was_never_there_is_not_waited_for_without_an_end() {
    if !can_mount() {
        return;
    }
    let state = tempfile::tempdir().unwrap();
    let mounts = Mounts::open(state.path());
    let mount = mounts.client(ClientNumber([7; 16])).await.unwrap();
    let path = mount.root().join("lab");
    let look = in_thread(move || (Instant::now(), fs::symlink_metadata(path)));
    let look = tokio::time::timeout(Duration::from_secs(20), look).await;
    let (_, look) = look.expect("it has an end");
    assert_eq!(code(&look.unwrap_err()), nix::libc::EIO);
    mount.files.remote.remove();
    assert!(mount.unmount(true));
}

/// The client watches `below` and not the folder that it is in. So nobody says that
/// the messages about it have another path now.
#[test]
fn f16_a_watched_folder_is_asked_for_again_when_one_above_it_was_moved() {
    use crate::client_files::message::{Attributes, FileKind, Now, Time};
    use tree::{ROOT, To, Tree};

    let folder = |inode| Attributes {
        kind: FileKind::Folder,
        mode: 0o755,
        links: 2,
        size: 0,
        blocks: 0,
        device: 1,
        inode,
        accessed: Time::default(),
        modified: Time::default(),
        changed: Time::default(),
        created: Time::default(),
    };
    let now = tokio::time::Instant::now();
    let asked = Some(now);
    for is_own in [false, true] {
        let mut tree = Tree::new();
        tree.forget(5);
        let above = tree.learn(folder(10), 1, now);
        tree.bind(ROOT, "above".as_ref(), To::Node(above), 1, asked, false);
        let below = tree.learn(folder(11), 1, now);
        tree.bind(above, "below".as_ref(), To::Node(below), 1, asked, false);
        assert!(tree.listed(below, Vec::new(), 5, folder(11), 2, now));
        // A program works in it, so nothing of this is dropped.
        tree.show(above, folder(10), (ROOT, "above".as_ref()));
        tree.show(below, folder(11), (above, "below".as_ref()));
        assert!(tree.open_folder(below));
        let (old, new) = ("above".as_ref(), "moved".as_ref());
        if is_own {
            tree.renamed((ROOT, old), (ROOT, new), false, 3);
        } else {
            tree.told(3, Path::new("/"), old, Now::Gone);
            tree.told(4, Path::new("/"), new, Now::There(folder(10)));
        }
        assert!(!tree.open_folder(below), "{is_own}");
        assert_eq!(tree.list(below), None, "{is_own}");
    }
}

/// What the kernel lets go of is not kept here either.
#[tokio::test(flavor = "multi_thread")]
async fn removed_files_leave_nothing_behind() {
    let Some(both) = Both::new().await else {
        return;
    };
    let folder = both.path("lab/src");
    in_thread(move || {
        for number in 0..200 {
            let path = folder.join(number.to_string());
            fs::write(&path, "x").unwrap();
            fs::remove_file(path).unwrap();
        }
    })
    .await;
    let files = both.mount.files.clone();
    in_thread(move || until("the end of the nodes", || files.count() < 40)).await;
}
