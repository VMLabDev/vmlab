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
use rustix::io::Errno;
use tokio::task::JoinHandle;
use tokio::time::sleep;
use vmlab_link::conn::Connection;
use vmlab_link::mux::{Kind, Side};

use super::remote::Owner as _;
use super::*;
use crate::client_files::fuzzing::{WAIT, World};
use crate::client_files::list;
use crate::client_files::message::{How, Now, Replace};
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
    let can = Path::new("/dev/fuse").exists() && in_path("fusermount3");
    if !can {
        eprintln!("skipped: this machine has no /dev/fuse or no fusermount3");
    }
    can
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
        Some(Self::over(World::new(), wait, has_changes).await)
    }

    async fn over(world: World, wait: Duration, has_changes: bool) -> Self {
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
        both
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

/// Stops this mount of the test: each request that waits gets an error.
fn abort(root: &Path) -> std::io::Result<()> {
    let list = fs::read_to_string("/proc/self/mountinfo")?;
    let device = list.lines().find_map(|line| {
        let fields: Vec<_> = line.split(' ').collect();
        (Path::new(fields[4]) == root).then(|| fields[2].to_owned())
    });
    let device = device.ok_or(ErrorKind::NotFound)?;
    let (_, minor) = device.split_once(':').ok_or(ErrorKind::InvalidData)?;
    fs::write(format!("/sys/fs/fuse/connections/{minor}/abort"), "1")
}

/// Sets it when a thread ends, also by a panic.
struct Stop<'a>(&'a AtomicBool);

impl Drop for Stop<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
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
async fn results_and_private_timelines_land_on_the_client() {
    use crate::record::{Finished, delivery::Capture, timeline_path};

    let Some(both) = Both::new().await else {
        return;
    };
    let lab = both.path("lab");
    let own = both.world.path("lab");
    in_thread(move || {
        let client = client_paths::Client::of(&lab).unwrap();
        let results = client_paths::results(&lab, Path::new("/unused"));
        let target = crate::record::default_output(&results, "box");
        let visible = client_paths::visible(&target);
        assert!(visible.starts_with(own.join("vmlab-results/recordings")));
        let capture = Capture::new(&client, &lab, &target).unwrap();
        fs::write(&capture.video, b"video").unwrap();
        let side = timeline_path(&capture.video);
        fs::write(&side, b"events").unwrap();
        let done = Finished {
            path: capture.video.clone(),
            duration: Duration::from_secs(1),
            timeline: Some(side),
            ended_by: None,
        };
        let done = capture.finish(done).unwrap();
        assert_eq!(done.path, visible);
        assert_eq!(fs::read(&visible).unwrap(), b"video");
        let timeline = done.timeline.unwrap();
        assert_eq!(fs::read(&timeline).unwrap(), b"events");
        assert_eq!(fs::metadata(timeline).unwrap().mode() & 0o777, 0o600);
        let local = own.join("local.mp4");
        fs::write(&local, b"local").unwrap();
        let expected = fs::metadata(local).unwrap();
        let got = fs::metadata(visible).unwrap();
        assert_eq!((got.uid(), got.mode()), (expected.uid(), expected.mode()));
        for path in ["ro/test.mp4", ".vmlab/test.mp4"] {
            assert!(Capture::new(&client, &lab, &lab.join(path)).is_err());
        }
    })
    .await;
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
        // A link is there as it is, and the kernel does not follow it (F6).
        assert_eq!(
            client_paths::read_link(&lab.join("in")).unwrap(),
            Path::new("src")
        );
        // Also not when it has asked before, and no program learns what it says.
        for _ in 0..2 {
            let error = fs::read(lab.join("in/a.txt")).unwrap_err();
            assert_eq!(code(&error), nix::libc::ELOOP);
            let error = fs::read_link(lab.join("in")).unwrap_err();
            assert_eq!(code(&error), nix::libc::ELOOP);
        }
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

// ---- Paths of a lab ------------------------------------------------------

/// The paths of the lab file of the client, as the server loads it: what names
/// each one, and where it is there.
fn loaded(lab: &Path) -> Vec<(String, PathBuf)> {
    let mut file = crate::config::load_lab_root(lab).unwrap();
    let mut paths = Vec::new();
    crate::config::host_paths::each(&mut file, &mut |named| {
        paths.push((named.by, lab.join(&*named.path)));
    });
    paths
}

#[tokio::test(flavor = "multi_thread")]
async fn f7_each_kind_of_path_in_a_lab_file_means_the_client() {
    if !can_mount() {
        return;
    }
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().canonicalize().unwrap();
    // What names each one, how the lab file has it, and its real path.
    let absolute = root.join("iso/abs.iso").display().to_string();
    let data = root.join("data").display().to_string();
    let named = [
        ("vm \"a\": cdrom", absolute.as_str(), "iso/abs.iso"),
        ("vm \"a\": floppy", "./files/../b.img", "lab/b.img"),
        (
            "vm \"a\": boot_logo",
            "round/logo.png",
            "lab/files/logo.png",
        ),
        (
            "vm \"a\": secure_boot_vars",
            "../iso/vars.fd",
            "iso/vars.fd",
        ),
        ("vm \"a\": media", "far/media", "iso/media"),
        ("vm \"a\": disk", "disk", "lab/disk"),
        ("vm \"a\": share", "~/shared", "home/shared"),
        ("vm \"a\": provision", "far/setup.jrh", "iso/setup.jrh"),
        ("vm \"a\": playbook", "book", "lab/book"),
        ("container \"c\": volume", data.as_str(), "data"),
        ("on \"vm.crashed\"", "event.jrh", "lab/event.jrh"),
        ("template \"t\": first_boot", "first.jrh", "lab/first.jrh"),
        ("template \"t\": source", "far/base.iso", "iso/base.iso"),
    ];
    for (_, _, real) in named {
        let file = match real.contains('.') {
            true => root.join(real),
            false => root.join(real).join("file"),
        };
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, real).unwrap();
    }
    // An absolute link and a relative one.
    symlink(root.join("iso"), root.join("lab/far")).unwrap();
    symlink("files", root.join("lab/round")).unwrap();
    let [
        cdrom,
        floppy,
        logo,
        vars,
        media,
        disk,
        share,
        provision,
        book,
        volume,
        event,
        first,
        source,
    ] = named.map(|(_, written, _)| written);
    let text = format!(
        r#"import <vmlab.wcl>
import "more.wcl"
lab "demo" {{
  vm "a" {{
    template = "x86_64/a"
    cdrom = "{cdrom}"
    floppy = "{floppy}"
    boot_logo = "{logo}"
    secure_boot_vars = "{vars}"
    nic {{ nat = true }}
    disk "d" {{ from = "{disk}" }}
    media {{ kind = "iso" from = "{media}" }}
    share {{ host = "{share}" guest = "/s" }}
    provision "{provision}" {{ }}
    playbook "{book}" {{ play = "p" }}
  }}
  container "c" {{
    image = "x"
    volume {{ host = "{volume}" target = "/d" }}
  }}
  on "vm.crashed" {{ run = "{event}" }}
}}
template "t" {{
  arch = "x86_64"
  version = "1"
  first_boot = "{first}"
  source "iso" {{ path = "{source}" }}
}}
"#
    );
    fs::write(root.join("lab/vmlab.wcl"), text).unwrap();
    fs::write(root.join("lab/more.wcl"), "let unused = 1\n").unwrap();
    let list = list::of_lab_in(
        &root.join("lab"),
        &root.join("home"),
        &[root.join("lab/config")],
    );
    let world = World::with(folder, list.unwrap());
    let both = Both::over(world, WAIT, true).await;
    let client = client_paths::Client::of(both.mount.root()).unwrap();
    let about = client_paths::About {
        name: "laptop".into(),
        home: root.join("home"),
    };
    client.keep(&about).unwrap();

    let mount = both.path("");
    let lab = both.path("lab");
    let mut expected = named
        .map(|(by, _, real)| (by.to_owned(), mount.join(real)))
        .to_vec();
    in_thread(move || {
        let mut paths = loaded(&lab);
        paths.sort();
        expected.sort();
        assert_eq!(paths, expected);
        for (by, path) in paths {
            let real = path.strip_prefix(&mount).unwrap().to_str().unwrap();
            let file = if path.is_dir() {
                path.join("file")
            } else {
                path.clone()
            };
            assert_eq!(fs::read_to_string(file).unwrap(), real, "{by}");
        }
        // What a script names, beside it and absolute.
        let scripts = mount.join("iso");
        for (written, real) in [
            ("abs.iso", "iso/abs.iso"),
            ("../lab/far/setup.jrh", "iso/setup.jrh"),
            (absolute.as_str(), "iso/abs.iso"),
        ] {
            let found = client_paths::resolve(&scripts, written.as_ref());
            assert_eq!(found, mount.join(real), "{written}");
            assert_eq!(fs::read_to_string(found).unwrap(), real);
        }
        // The state of the lab is not in the files of the client (F3).
        let state = crate::paths::lab_local_dir(&lab);
        assert!(!state.starts_with(&mount), "{}", state.display());
        assert!(state.to_str().unwrap().contains("/clients/07070707"));
    })
    .await;
}

/// A client with these files and links, and its lab in `lab`.
async fn with_files(files: &[(&str, &str)], links: &[(&str, &str)]) -> Both {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().canonicalize().unwrap();
    for (file, text) in files {
        let file = root.join(file);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text.replace("ROOT", root.to_str().unwrap())).unwrap();
    }
    for (link, target) in links {
        symlink(
            target.replace("ROOT", root.to_str().unwrap()),
            root.join(link),
        )
        .unwrap();
    }
    let own = [root.join("lab/config")];
    let list = list::of_lab_in(&root.join("lab"), &root.join("home"), &own);
    Both::over(World::with(folder, list.unwrap()), WAIT, true).await
}

/// Puts another link in the place of this one, and waits until the server has it.
async fn change_link(both: &Both, link: &str, target: &str) {
    let own = both.world.path(link);
    fs::remove_file(&own).unwrap();
    symlink(target, &own).unwrap();
    let (link, target) = (both.path(link), PathBuf::from(target));
    in_thread(move || {
        until("the link", || {
            client_paths::read_link(&link).is_ok_and(|now| now == target)
        });
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn f7_an_import_can_lead_over_links() {
    if !can_mount() {
        return;
    }
    let machine = |name: &str| format!("vm \"{name}\" {{ template = \"x86_64/{name}\" }}\n");
    let text = "import <vmlab.wcl>\nimport \"one.wcl\" import \"parts/two.wcl\"\nimport \"ROOT/lab/three.wcl\"\n\
                // é\nlab \"demo\" { import \"machines.wcl\" }\n";
    let template = |name: &str| {
        format!(
            "template \"{name}\" {{ arch = \"x86_64\" version = \"1\" source \"scratch\" {{ }} }}\n"
        )
    };
    let both = with_files(
        &[
            ("lab/vmlab.wcl", text),
            // Beside the real file, and not beside the link.
            (
                "lab/parts/one.wcl",
                &format!("import \"deep.wcl\"\n{}", template("one")),
            ),
            ("lab/parts/more/a \"deep\".wcl", &template("deep")),
            ("lab/parts/two.wcl", &template("two")),
            ("lab/three.wcl", &template("three")),
            ("lab/parts/machines.wcl", &machine("inside")),
            ("other/out.wcl", &template("out")),
        ],
        &[
            ("lab/one.wcl", "parts/one.wcl"),
            ("lab/parts/deep.wcl", "ROOT/lab/parts/more/a \"deep\".wcl"),
            ("lab/machines.wcl", "parts/machines.wcl"),
        ],
    )
    .await;
    let (lab, own) = (both.path("lab"), both.world.path("lab"));
    let names = |lab: &Path| {
        let file = crate::config::load_lab_root(lab).map_err(|error| format!("{error:?}"));
        file.map(|file| {
            let machines = file.lab.vms.iter().map(|vm| vm.name.clone());
            let templates = file.templates.iter().map(|it| it.name.clone());
            machines.chain(templates).collect::<Vec<_>>()
        })
    };
    let there = lab.clone();
    in_thread(move || {
        let found = names(&there).unwrap();
        assert_eq!(found, names(&own).unwrap());
        assert_eq!(found.len(), 5, "{found:?}");
    })
    .await;
    // One that leads out of the lab is refused: the client does not even serve it.
    change_link(&both, "lab/one.wcl", "../other/out.wcl").await;
    in_thread(move || {
        let error = names(&lab).unwrap_err();
        assert!(error.contains("other/out.wcl"), "{error}");
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn f7_the_files_of_a_template_can_be_links_in_its_folder() {
    if !can_mount() {
        return;
    }
    let text = r#"import <vmlab.wcl>
lab "demo" { }
template "t" {
  arch = "x86_64"
  version = "1"
  first_boot = "first.jrh"
  source "scratch" { }
  disk "d" { from = "far" }
  media { kind = "iso" from = "media" }
  playbook "media/sub" { play = "p" }
}
"#;
    let both = with_files(
        &[
            ("lab/vmlab.wcl", text),
            ("lab/parts/first.jrh", ""),
            ("lab/parts/data/file", "data"),
            ("lab/media/own", "own"),
            ("other/file", "other"),
        ],
        &[
            ("lab/first.jrh", "parts/first.jrh"),
            ("lab/far", "ROOT/lab/parts/data"),
            ("lab/media/file", "../parts/data/file"),
            ("lab/media/sub", "../parts/data"),
            // Round, which is no fault for a check.
            ("lab/parts/data/up", ".."),
        ],
    )
    .await;
    let lab = both.path("lab");
    let check = || {
        let (lab, runtime) = (lab.clone(), tokio::runtime::Handle::current());
        in_thread(move || {
            let file = crate::config::load_lab_root(&lab).unwrap();
            let check = crate::template::build::assets::check(&file.templates[0], &lab, true, &[]);
            runtime
                .block_on(check)
                .map_err(|error| format!("{error:#}"))
        })
    };
    check().await.unwrap();
    change_link(&both, "lab/media/file", "../../other/file").await;
    let error = check().await.unwrap_err();
    assert!(
        error.contains("lab/media/file resolves outside the template root"),
        "{error}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn f5_a_folder_with_links_becomes_an_image() {
    let Some(both) = Both::new().await else {
        return;
    };
    symlink("../ro", both.world.path("lab/src/more")).unwrap();
    let src = both.path("lab/src");
    let own = both.world.path("lab/src");
    let cache = tempfile::tempdir().unwrap();
    in_thread(move || {
        until("the link", || {
            client_paths::read_link(&src.join("more")).is_ok()
        });
        let image = |folder: &Path| {
            let cache = crate::media::MediaCache::new(cache.path().join("cache"));
            let kind = crate::config::model::MediaKind::Floppy;
            fs::read(cache.ensure(kind, folder, None).unwrap()).unwrap()
        };
        // The content of the link is in it, as for a local folder.
        let has = |image: &[u8], text: &[u8]| image.windows(text.len()).any(|part| part == text);
        for image in [image(&src), image(&own)] {
            assert!(has(&image, b"hello") && has(&image, b"fixed"));
        }
    })
    .await;
}

/// What each program does with a path in the mount: whether it gets the content.
struct Programs {
    port: u16,
    account: String,
    smbd: Option<crate::smb::server::SmbServer>,
}

impl Programs {
    /// `smbd` serves these folders.
    fn new(state: &Path, shares: &[(&str, &Path)]) -> Self {
        use crate::smb::{config, server::SmbServer};

        let user = config::current_unix_user().unwrap();
        let password = "TestPass123abc";
        let has = |name: &str| {
            let has = Command::new(name).arg("--version").output().is_ok();
            if !has {
                eprintln!("skipped: this machine has no {name}");
            }
            has
        };
        let can_serve = has("smbd") && has("smbclient");
        let start = |_| {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            drop(listener);
            let config = config::SmbConfig {
                listen_port: port,
                run_dir: crate::paths::smb_runtime_dir_in(state, state),
                lab_dir: state.join("smb"),
                any_smb1: false,
                shares: shares
                    .iter()
                    .map(|(name, path)| config::ShareDef {
                        name: (*name).to_owned(),
                        host_path: (*path).to_owned(),
                        readonly: false,
                        smb1: false,
                        allowed_user: user.clone(),
                    })
                    .collect(),
            };
            let accounts = HashMap::from([(user.clone(), password.to_owned())]);
            SmbServer::spawn(config, accounts)
                .inspect_err(|error| eprintln!("smbd: {error:#}"))
                .ok()
                .map(|smbd| (port, smbd))
        };
        let smbd = can_serve.then(|| (0..5).find_map(start).expect("smbd starts"));
        let (port, smbd) = smbd.unzip();
        Self {
            port: port.unwrap_or_default(),
            account: format!("{user}%{password}"),
            smbd,
        }
    }

    /// What `smbclient` prints for this command. `None` without `smbd`.
    fn guest(&self, share: &str, command: &str) -> Option<String> {
        self.smbd.as_ref()?;
        let output = Command::new("smbclient")
            .arg(format!("//127.0.0.1/{share}"))
            .args([
                "-p",
                &self.port.to_string(),
                "-U",
                &self.account,
                "-c",
                command,
            ])
            .output()
            .unwrap();
        let text = [output.stdout, output.stderr].concat();
        Some(String::from_utf8_lossy(&text).into_owned())
    }

    /// `None` when this machine has no `ffmpeg`.
    fn ffmpeg(&self, from: &Path, to: &Path) -> Option<bool> {
        let output = Command::new("ffmpeg")
            .args([
                "-v", "error", "-nostdin", "-y", "-f", "rawvideo", "-pix_fmt", "gray",
            ])
            .args(["-s", "8x8", "-i"])
            .arg(from)
            .args(["-f", "rawvideo"])
            .arg(to)
            .output();
        match output {
            Ok(output) => Some(output.status.success()),
            Err(_) => {
                eprintln!("skipped: this machine has no ffmpeg");
                None
            }
        }
    }
}

/// vmlab checks a path and gives it to a program as text. In between, a guest with
/// a share can put a link to a file of the server into it.
#[tokio::test(flavor = "multi_thread")]
async fn f6_a_link_that_comes_after_the_check_leads_no_program_to_the_server() {
    let Some(both) = Both::new().await else {
        return;
    };
    let folder = tempfile::tempdir().unwrap();
    let state = folder.path().canonicalize().unwrap();
    // The same names and sizes here and there.
    let (own, secret) = (vec![b'c'; 4096], vec![b's'; 4096]);
    let server = state.join("server");
    fs::create_dir(&server).unwrap();
    fs::write(server.join("image"), &secret).unwrap();
    let client = both.world.path("lab/src");
    for disk in ["one", "two"] {
        fs::create_dir(client.join(disk)).unwrap();
        fs::write(client.join(disk).join("image"), &own).unwrap();
    }
    let lab = both.path("lab");
    in_thread(move || {
        let images = ["one", "two"].map(|disk| {
            until("the file", || {
                lab.join("src").join(disk).join("image").exists()
            });
            client_paths::resolve(&lab, &Path::new("src").join(disk).join("image"))
        });
        let programs = Programs::new(
            &state,
            &[
                ("src", &lab.join("src")),
                ("one", images[0].parent().unwrap()),
            ],
        );
        let out = state.join("out");
        // vmlab-hv opens its disks with this.
        let open = |path: &Path, read_only| {
            let mut content = vec![0; 512];
            let mut disk = vmlab_disk::open(path, vmlab_disk::Format::Raw, read_only)?;
            disk.read_at(0, &mut content)?;
            vmlab_disk::Result::Ok(content)
        };
        for image in &images {
            assert_eq!(open(image, true).unwrap(), own[..512]);
            assert_eq!(open(image, false).unwrap(), own[..512]);
            assert_ne!(programs.ffmpeg(image, &out), Some(false));
        }
        for (share, name) in [("src", "one\\image"), ("one", "image")] {
            let said = programs.guest(share, &format!("get {name} {}", out.display()));
            assert!(said.is_none() || fs::read(&out).unwrap() == own, "{said:?}");
        }

        // A folder on the way, and the last part.
        fs::rename(client.join("one"), client.join("old")).unwrap();
        symlink(&server, client.join("one")).unwrap();
        fs::remove_file(client.join("two/image")).unwrap();
        symlink(server.join("image"), client.join("two/image")).unwrap();
        until("the links", || {
            [images[0].parent().unwrap(), &images[1]]
                .iter()
                .all(|link| client_paths::read_link(link).is_ok())
        });
        for image in &images {
            let error = fs::read(image).unwrap_err();
            assert_eq!(code(&error), nix::libc::ELOOP, "{error}");
            for read_only in [true, false] {
                assert!(open(image, read_only).is_err(), "{}", image.display());
            }
            let _ = fs::remove_file(&out);
            assert_ne!(programs.ffmpeg(image, &out), Some(true));
            // Nor does it write there.
            assert_ne!(
                programs.ffmpeg(&client.join("old/image"), image),
                Some(true)
            );
        }
        assert_ne!(
            programs.ffmpeg(&client.join("old/image"), &images[0].with_file_name("new")),
            Some(true)
        );
        for (share, name) in [
            ("src", "one\\image"),
            ("src", "two\\image"),
            ("one", "image"),
        ] {
            let _ = fs::remove_file(&out);
            let said = programs.guest(share, &format!("get {name} {}", out.display()));
            let got = fs::read(&out).unwrap_or_default();
            assert!(got != secret, "{share} {name}: {said:?}");
            let put = format!("put {} {name}-new", client.join("old/image").display());
            programs.guest(share, &put);
        }
        // Nothing has changed at the server.
        assert_eq!(fs::read(server.join("image")).unwrap(), secret);
        assert_eq!(fs::read_dir(&server).unwrap().count(), 1);
    })
    .await;
}

/// The same, where the link comes and goes all the time while programs of the server
/// open the path, so that it comes at each moment of a walk too.
#[tokio::test(flavor = "multi_thread")]
async fn f6_a_link_that_comes_and_goes_leads_no_program_to_the_server() {
    let Some(both) = Both::new().await else {
        return;
    };
    let folder = tempfile::tempdir().unwrap();
    let server = folder.path().canonicalize().unwrap().join("server");
    fs::create_dir(&server).unwrap();
    fs::write(server.join("image"), vec![b's'; 4096]).unwrap();
    let client = both.world.path("lab/src");
    fs::create_dir(client.join("one")).unwrap();
    fs::write(client.join("one/image"), vec![b'c'; 4096]).unwrap();
    symlink(&server, client.join("other")).unwrap();
    let place = both.path("lab/src/one");
    let work = in_thread(move || {
        let stop = AtomicBool::new(false);
        let (mut own, mut refused, mut made) = (0, 0, 0);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let cwd = rustix::fs::CWD;
                let [one, other] = ["one", "other"].map(|name| client.join(name));
                while !stop.load(Ordering::Relaxed) {
                    let flags = rustix::fs::RenameFlags::EXCHANGE;
                    rustix::fs::renameat_with(cwd, &one, cwd, &other, flags).unwrap();
                    std::thread::sleep(Duration::from_millis(1));
                }
            });
            let _stop = Stop(&stop);
            let end = Instant::now() + Duration::from_secs(20);
            for round in 0.. {
                if own >= 100 && refused >= 100 && made > 0 || Instant::now() > end {
                    break;
                }
                let image = place.join("image");
                let mut disk = [0; 512];
                let read = [
                    fs::read(&image).ok(),
                    vmlab_disk::open(&image, vmlab_disk::Format::Raw, false)
                        .and_then(|mut opened| opened.read_at(0, &mut disk))
                        .ok()
                        .map(|_| disk.to_vec()),
                ];
                for content in read {
                    match content {
                        Some(content) => {
                            assert!(content.iter().all(|byte| *byte == b'c'));
                            own += 1;
                        }
                        None => refused += 1,
                    }
                }
                made += usize::from(fs::write(place.join(format!("new-{round}")), "x").is_ok());
                let _ = fs::create_dir(place.join(format!("folder-{round}")));
                let _ = fs::rename(&image, &image);
            }
        });
        assert!(own > 0 && refused > 0 && made > 0, "{own} {refused} {made}");
        assert_eq!(fs::read_dir(&server).unwrap().count(), 1);
        assert_eq!(fs::read(server.join("image")).unwrap(), vec![b's'; 4096]);
    });
    // Its loop ends after 20 s. A request without an answer would hold it for ever.
    let limit = Duration::from_secs(120);
    if tokio::time::timeout(limit, work).await.is_err() {
        let waiting = both.mount.files.pending.all();
        // Else the end of the test would wait for its thread.
        let aborted = abort(both.mount.root());
        panic!("no end after {limit:?}. Requests without an answer: {waiting:?}. {aborted:?}");
    }
}

/// The number of what has this path at the client.
async fn find(both: &Both, path: &Path) -> u64 {
    // The kernel has it, so what is known of it stays.
    let here = both.mount.root().join(path.strip_prefix("/").unwrap());
    in_thread(move || drop(fs::symlink_metadata(here))).await;
    let mut node = super::tree::ROOT;
    for name in path.iter().skip(1) {
        let found = both.mount.files.look_up(node, name).await;
        node = found.unwrap().unwrap().number;
    }
    node
}

/// The numbers of these files, when a message will tell about each change of them.
async fn known<const N: usize>(both: &Both, folder: &Path, names: [&str; N]) -> [u64; N] {
    let files = &both.mount.files;
    let number = find(both, folder).await;
    let mut numbers = [0; N];
    for (number, name) in numbers.iter_mut().zip(names) {
        *number = find(both, &folder.join(name)).await;
    }
    let start = Instant::now();
    while !files.change(|tree| numbers.iter().all(|number| tree.is_sure(*number))) {
        assert!(start.elapsed() < Duration::from_secs(20), "nobody watches");
        files.list(number).await.unwrap();
        sleep(Duration::from_millis(5)).await;
    }
    numbers
}

/// A small file that is known is open for the program before the client has opened it.
/// When its folder is gone by then, the client cannot open it, and that must have an
/// end for all that waits for the file.
#[tokio::test]
async fn f6_a_known_file_in_a_folder_that_is_gone_lets_nobody_wait() {
    let Some(both) = Both::new().await else {
        return;
    };
    let folder = both.world.path("lab/src/one");
    fs::create_dir(&folder).unwrap();
    for name in ["image", "kept"] {
        fs::write(folder.join(name), "content").unwrap();
    }
    let [image, kept] = known(&both, &folder, ["image", "kept"]).await;
    let files = &both.mount.files;
    let how = How {
        read: true,
        ..How::default()
    };
    let (before, _) = files.open(kept, how, false).await.unwrap();
    files.seek(&before, 0, false).await.unwrap();
    // Its content is here after this.
    let (first, _) = files.open(image, how, false).await.unwrap();
    assert_eq!(files.read(&first, 0, 100).await.unwrap(), b"content");
    files.seek(&first, 0, false).await.unwrap();
    files.release(first);

    // As the client says it when a link takes the place of the folder.
    let (parent, name) = (folder.parent().unwrap(), folder.file_name().unwrap());
    files.change(|tree| tree.told(u64::MAX, parent, name, Now::Gone));
    // This test has one thread, so both are there before the client is asked.
    let (one, _) = files.open(image, how, false).await.unwrap();
    let (two, _) = files.open(image, how, false).await.unwrap();
    for handle in [&one, &two] {
        assert_eq!(files.read(handle, 0, 100).await.unwrap(), b"content");
        let seek = files.seek(handle, 0, false);
        let done = tokio::time::timeout(Duration::from_secs(10), seek).await;
        assert_eq!(done.expect("it waits for itself"), Err(Errno::STALE));
    }
    // A file that was open before leads there still.
    let (after, _) = files.open(kept, how, false).await.unwrap();
    assert_eq!(files.seek(&after, 0, false).await, Ok(0));
}

/// A program reads a small file that is known and closes it before the client has
/// opened it. Its name must not lead to another file until then, or the late open
/// finds that one, and a removed file is there again or cannot be opened.
#[tokio::test(flavor = "multi_thread")]
async fn d11_a_name_is_not_lost_before_a_late_open_has_ended() {
    let Some(both) = Both::new().await else {
        return;
    };
    let src = both.world.path("lab/src");
    for folder in ["beside", "above"].map(|name| src.join(name)) {
        fs::create_dir(&folder).unwrap();
        for name in ["image", "other"] {
            fs::write(folder.join(name), "content").unwrap();
        }
    }
    let files = &both.mount.files;
    let how = How {
        read: true,
        ..How::default()
    };
    // The name itself, and the name of the folder above it.
    for name in ["beside", "above"] {
        let folder = src.join(name);
        let [file] = known(&both, &folder, ["image"]).await;
        let (from, to) = match name {
            "beside" => (folder.join("other"), folder.join("image")),
            _ => (folder, src.join("moved")),
        };
        let parent = find(&both, from.parent().unwrap()).await;
        let [from, to] = [&from, &to].map(|path| (parent, path.file_name().unwrap()));
        // Its content is here after this.
        let (first, _) = files.open(file, how, false).await.unwrap();
        files.read(&first, 0, 100).await.unwrap();
        files.seek(&first, 0, false).await.unwrap();
        files.release(first);

        both.program.holds_opens.store(true, Ordering::SeqCst);
        let (late, _) = files.open(file, how, false).await.unwrap();
        assert_eq!(files.read(&late, 0, 100).await.unwrap(), b"content");
        files.release(late);
        let mut rename = std::pin::pin!(files.rename(from, to, Replace::Yes));
        let early = tokio::time::timeout(Duration::from_secs(1), &mut rename).await;
        both.program.holds_opens.store(false, Ordering::SeqCst);
        assert!(early.is_err(), "{to:?} came before the open: {early:?}");
        rename.await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn f9_the_server_names_the_labs_and_releases_one() {
    let Some(both) = Both::new().await else {
        return;
    };
    let lab = both.world.path("lab");
    let labs = both.mount.labs().await.unwrap();
    let [(folder, stamp)] = &labs[..] else {
        panic!("{labs:?}");
    };
    assert_eq!(folder, &lab);
    // A newer list is there already.
    both.world.serve(both.world.list.clone());
    both.mount.release(lab.clone(), *stamp).await.unwrap();
    let labs = both.mount.labs().await.unwrap();
    assert!(labs[0].1 > *stamp, "{labs:?}");
    both.mount.release(lab, labs[0].1).await.unwrap();
    assert!(both.world.served.is_empty());
    assert!(both.mount.labs().await.unwrap().is_empty());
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

    /// The kernel follows no link in the mount (F6). So a call that would do it
    /// here is an error there, and the local folder is left alone too.
    fn ends_at_link(&self, name: &str, with_last: bool) -> bool {
        let is_link = |name: &str| self.there.join(name).is_symlink();
        let parent = name.split_once('/').map(|(parent, _)| parent);
        if !(parent.is_some_and(is_link) || with_last && is_link(name)) {
            return false;
        }
        let error = fs::metadata(self.here.join(name)).unwrap_err();
        assert_eq!(code(&error), nix::libc::ELOOP, "{name}");
        true
    }

    fn step(&mut self, random: &mut rand::rngs::StdRng) {
        let name = NAMES[random.random_range(0..NAMES.len())];
        let other = NAMES[random.random_range(0..NAMES.len())];
        let size = random.random_range(0..3) * 3000 + random.random_range(0..200);
        let place: u64 = random.random_range(0..150_000);
        let byte: u8 = random.random_range(1..=255);
        let content = vec![byte; size];
        let which = random.random_range(0..self.open.len().max(1));
        let call = match random.random_range(0..22) {
            // The client gives a link no second name (F8).
            10 if self.there.join(name).is_symlink() => 21,
            15 if self.open.len() >= 8 => 21,
            16..=20 if self.open.is_empty() => 21,
            call => call,
        };
        let what = format!("{call}: {name} {other} {size} {place} {which}");
        // These calls work on the link itself, and 16 to 20 on open files.
        let with_last = !matches!(call, 5..=11 | 14);
        let has_other = matches!(call, 8..=10);
        if !matches!(call, 16..=20)
            && (self.ends_at_link(name, with_last) || has_other && self.ends_at_link(other, false))
        {
            return;
        }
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
            10 => {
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
            15 => {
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
            16 | 17 => {
                let (here, there) = &self.open[which];
                here.write_all_at(&content, place).unwrap();
                there.write_all_at(&content, place).unwrap();
            }
            18 | 19 => {
                let (here, there) = &self.open[which];
                let read = |mut file: &File| {
                    let mut all = Vec::new();
                    file.seek(SeekFrom::Start(place / 2)).unwrap();
                    file.read_to_end(&mut all).unwrap();
                    (all, file.metadata().unwrap().len())
                };
                assert!(read(here) == read(there), "{what}");
            }
            20 => {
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
                client_paths::read_link(&here).unwrap(),
                client_paths::read_link(&there).unwrap()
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

/// Windows tells no program that a `close` has failed, so `smbd` gets the error at the
/// write itself, and one that has ended well is at the client.
#[tokio::test(flavor = "multi_thread")]
async fn g8_a_write_of_samba_ends_when_the_client_has_it() {
    let wait = Duration::from_secs(2);
    let Some(mut both) = Both::with(wait, true).await else {
        return;
    };
    let (path, own) = (both.path("lab/src/kept"), both.world.path("lab/src/kept"));
    // The name of a thread is what the mount sees of a program.
    let as_smbd = |work: Box<dyn FnOnce() + Send>| {
        let named = std::thread::Builder::new().name("smbd[10.0.0.2]".into());
        named.spawn(work).unwrap()
    };
    let (send, files) = std::sync::mpsc::channel();
    let before = as_smbd(Box::new(move || {
        let mut made = File::create(&path).unwrap();
        for n in 0..50 {
            made.write_all(b"content").unwrap();
            assert_eq!(fs::read(&own).unwrap().len(), 7 * (n + 1));
        }
        let opened = OpenOptions::new().write(true).open(&path).unwrap();
        send.send([made, opened]).unwrap();
    }));
    in_thread(move || before.join().unwrap()).await;
    let files = files.recv().unwrap();
    both.cut().await;
    in_thread(move || {
        for file in files {
            let error = file.write_all_at(b"lost", 0).unwrap_err();
            assert_eq!(code(&error), nix::libc::EIO);
        }
    })
    .await;
    both.connect().await;
    let own = both.world.path("lab/src/kept");
    assert_eq!(fs::read(own).unwrap(), b"content".repeat(50));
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
#[tokio::test(start_paused = true)]
async fn w4_a_client_that_was_never_there_is_not_waited_for_without_an_end() {
    if !can_mount() {
        return;
    }
    let state = tempfile::tempdir().unwrap();
    let mounts = Mounts::open(state.path());
    let mount = mounts.client(ClientNumber([7; 16])).await.unwrap();
    // The initial wait covers setup too. Skip most of W4 on the runtime clock,
    // then use real time for the kernel request and the end of the wait.
    sleep(Duration::from_secs(19)).await;
    assert_eq!(mount.files.remote.failures(), 0);
    tokio::time::resume();
    let path = mount.root().join("lab");
    let look = in_thread(move || fs::symlink_metadata(path));
    let look = tokio::time::timeout(Duration::from_secs(20), look).await;
    let look = look.expect("it has an end");
    assert_eq!(code(&look.unwrap_err()), nix::libc::EIO);
    mount.files.remote.remove();
    assert!(mount.unmount(true));
}

/// What the client says of a folder.
fn a_folder(inode: u64) -> crate::client_files::message::Attributes {
    use crate::client_files::message::{Attributes, FileKind, Time};

    Attributes {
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
    }
}

/// What the client says of the names can come before the answer to the rename: a
/// message about the old name only, or a list that it read between the rename and the
/// time of it, which is older then. What was moved has its new name after that.
#[test]
fn d10_news_of_the_names_before_the_answer_to_their_rename() {
    use crate::client_files::message::Now;
    use tree::{ROOT, To, Tree};

    let now = tokio::time::Instant::now();
    let (from, to) = ((ROOT, "from".as_ref()), (ROOT, "to".as_ref()));
    let list = |tree: &mut Tree, names: &[(&str, u64)], order| {
        let names = names.iter();
        let names = names.map(|(name, inode)| (name.into(), a_folder(*inode)));
        assert!(tree.listed(ROOT, names.collect(), 5, a_folder(1), order, now));
    };
    for news in ["nothing", "message", "list", "exchange", "list of exchange"] {
        let mut tree = Tree::new();
        list(&mut tree, &[("from", 10), ("to", 11)], 1);
        // The kernel has both.
        tree.show(tree::number(&a_folder(10)), a_folder(10), from);
        tree.show(tree::number(&a_folder(11)), a_folder(11), to);
        let before = (tree.leads_to(from), tree.leads_to(to));
        let (To::Node(moved), To::Node(_)) = before else {
            panic!("{before:?}");
        };
        match news {
            "message" => tree.told(4, Path::new("/"), from.1, Now::Gone),
            "list" => list(&mut tree, &[("to", 10)], 2),
            "list of exchange" => list(&mut tree, &[("from", 11), ("to", 10)], 2),
            _ => {}
        }
        let is_exchange = news.ends_with("exchange");
        tree.renamed(from, to, before, is_exchange, 3);
        let left = if is_exchange { before.1 } else { To::Gone };
        let present = (tree.leads_to(from), tree.leads_to(to));
        assert_eq!(present, (left, before.0), "{news}");
        assert_eq!(tree.path(moved), Some("/to".into()), "{news}");
    }
}

/// A message names its folder by the path that it had then. When another one has the
/// path by now, the message says nothing of what is in that one.
#[test]
fn d10_a_late_message_about_a_path_that_leads_to_another_folder_now() {
    use crate::client_files::message::Now;
    use tree::{ROOT, To, Tree};

    let now = tokio::time::Instant::now();
    let (sub, moved) = ((ROOT, "sub".as_ref()), (ROOT, "moved".as_ref()));
    let mut tree = Tree::new();
    let old = tree.learn(a_folder(10), 1, now);
    tree.bind(ROOT, sub.1, To::Node(old), 1, Some(now), false);
    tree.show(old, a_folder(10), sub);
    let before = (To::Node(old), To::Unknown);
    tree.renamed(sub, moved, before, false, 5);
    let new = tree.made(a_folder(20), 6, now);
    tree.bind(ROOT, sub.1, To::Node(new), 6, Some(now), true);
    tree.show(new, a_folder(20), sub);

    let (name, path) = ("a".as_ref(), Path::new("/sub"));
    for late in [Now::There(a_folder(30)), Now::Gone] {
        tree.told(4, path, name, late);
        assert_eq!(tree.leads_to((new, name)), To::Unknown);
    }
    // A newer message that changes nothing does not make the others late.
    tree.told(8, Path::new("/"), sub.1, Now::There(a_folder(20)));
    tree.told(7, path, name, Now::There(a_folder(30)));
    let below = tree::number(&a_folder(30));
    assert_eq!(tree.leads_to((new, name)), To::Node(below));
    assert_eq!(tree.path(below), Some("/sub/a".into()));
}

/// The client watches `below` and not the folder that it is in. So nobody says that
/// the messages about it have another path now.
#[test]
fn f16_a_watched_folder_is_asked_for_again_when_one_above_it_was_moved() {
    use crate::client_files::message::Now;
    use tree::{ROOT, To, Tree};

    let now = tokio::time::Instant::now();
    let asked = Some(now);
    for is_own in [false, true] {
        let mut tree = Tree::new();
        tree.forget(5);
        let above = tree.learn(a_folder(10), 1, now);
        tree.bind(ROOT, "above".as_ref(), To::Node(above), 1, asked, false);
        let below = tree.learn(a_folder(11), 1, now);
        tree.bind(above, "below".as_ref(), To::Node(below), 1, asked, false);
        assert!(tree.listed(below, Vec::new(), 5, a_folder(11), 2, now));
        // A program works in it, so nothing of this is dropped.
        tree.show(above, a_folder(10), (ROOT, "above".as_ref()));
        tree.show(below, a_folder(11), (above, "below".as_ref()));
        assert!(tree.open_folder(below));
        let (old, new) = ("above".as_ref(), "moved".as_ref());
        if is_own {
            let before = (To::Node(above), To::Unknown);
            tree.renamed((ROOT, old), (ROOT, new), before, false, 3);
        } else {
            tree.told(3, Path::new("/"), old, Now::Gone);
            tree.told(4, Path::new("/"), new, Now::There(a_folder(10)));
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
