//! The paths of a client on its server (F3 to F7 in section 6 of
//! `docs/plans/server-mode/DESIGN.md`, PRD §23.4). Unfinished, and in no
//! release.
//!
//! The root of a lab that a client has started lies in the mount of the files
//! of this client ([`crate::client_mount`]). A path that a user wrote means the
//! client, and this turns it into one in the mount: an absolute path, a link and
//! `..` never lead out of it. The root alone says if a lab is one of a client, so
//! each process gets the same answer. For any other lab nothing here changes a
//! path.
//!
//! The kernel follows no link in the mount, for no program (F6). So a path that
//! was resolved here and got a link after that leads nowhere, and never to a file
//! of the server.

use std::borrow::Cow;
use std::os::unix::fs::{DirBuilderExt as _, symlink};
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

use anyhow::{Context as _, Result, ensure};
use serde::{Deserialize, Serialize};

use crate::client_files::list;
use crate::config::LabFile;

/// In the state folder, with a folder for each client.
pub(crate) const CLIENTS: &str = "clients";
/// The mount, in the folder of its client.
pub(crate) const ROOT: &str = "root";
/// What is known of the client, beside its mount.
const ABOUT: &str = "client.json";

/// The extended attribute with what a link in the mount says. A mount that has to
/// hide this from the kernel gives it only here (F6). No path is ever walked with
/// it. The kernel lets a file system decide about names with `system.`, also for
/// a link.
pub(crate) const LINK: &str = "system.vmlab_link";

/// Digits in the number of a client.
const DIGITS: usize = 32;

/// The folder of one client: `<state>/clients/<number>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Client {
    folder: PathBuf,
}

/// The link daemon writes it with each command of the client.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct About {
    /// The name that the server has for it.
    pub name: String,
    /// What `~` is there.
    pub home: PathBuf,
}

impl Client {
    pub fn new(folder: PathBuf) -> Self {
        Self { folder }
    }

    /// The client whose mount this path is in. It looks at the text alone: a look
    /// at the files would wait for the client.
    pub fn of(path: &Path) -> Option<Self> {
        let folders = path.ancestors().filter(|above| above.ends_with(ROOT));
        let folders = folders.filter_map(|root| {
            let folder = root.parent()?;
            let is_one = is_number(folder.file_name()?.to_str()?)
                && folder.parent()?.file_name()? == CLIENTS;
            is_one.then_some(folder)
        });
        // The one nearest to `/`: what is below it are names of the client.
        folders.last().map(|folder| Self::new(folder.to_owned()))
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    pub fn mount(&self) -> PathBuf {
        self.folder.join(ROOT)
    }

    /// Its number, as text.
    fn number(&self) -> &Path {
        Path::new(self.folder.file_name().unwrap_or_default())
    }

    /// This path of the client in the mount. It must be absolute and without `..`.
    pub fn place(&self, path: &Path) -> PathBuf {
        // Without a `/` at the end, for the root itself.
        self.mount()
            .join(path.strip_prefix("/").unwrap_or(path))
            .components()
            .collect()
    }

    /// The path at the client of one in the mount.
    pub fn at_client(&self, path: &Path) -> Option<PathBuf> {
        let inside = path.strip_prefix(self.mount()).ok()?;
        Some(Path::new("/").join(inside))
    }

    /// Where the disks and the state of the lab with this root are (F3). They
    /// hang on the number of the client and the path there (F4).
    pub fn lab_dir(&self, base: &Path, root: &Path) -> PathBuf {
        let at_client = self.at_client(root).unwrap_or_else(|| root.to_owned());
        base.join(CLIENTS)
            .join(self.number())
            .join("labs")
            .join(crate::paths::name_and_hash(root, &at_client))
    }

    /// The real path in the mount of a path at the client: absolute, and without
    /// links and `..`. One that is not there stays as it is written, behind the
    /// last part that is there.
    pub fn resolve(&self, path: &Path) -> PathBuf {
        let path = Path::new("/").join(path);
        match list::resolve_in(&self.mount(), &path) {
            Ok(found) => self.place(&found.real),
            // Links that go round. The first of them stays in the path, so the one
            // who opens it hears of that.
            Err(_) => self.place(&without_dots(&path)),
        }
    }

    pub fn about(&self) -> Result<About> {
        let file = self.folder.join(ABOUT);
        let text = std::fs::read(&file).with_context(|| format!("reading {}", file.display()))?;
        Ok(serde_json::from_slice(&text)?)
    }

    /// Keeps what is known of the client, when it is new.
    pub fn keep(&self, about: &About) -> Result<()> {
        if self.about().is_ok_and(|kept| kept == *about) {
            return Ok(());
        }
        crate::durable_json::save(&self.folder.join(ABOUT), about)
    }

    /// The name of the client for messages.
    pub fn name(&self) -> String {
        match self.about() {
            Ok(About { name, .. }) => name,
            Err(_) => self.number().display().to_string(),
        }
    }
}

/// What this link in a mount says.
pub(crate) fn read_link(path: &Path) -> std::io::Result<PathBuf> {
    use rustix::io::Errno;
    use std::os::unix::ffi::OsStringExt as _;

    if !std::fs::symlink_metadata(path)?.is_symlink() {
        return Err(Errno::INVAL.into());
    }
    let mut target = vec![0; nix::libc::PATH_MAX as usize];
    match rustix::fs::lgetxattr(path, LINK, &mut target[..]) {
        Ok(count) => {
            target.truncate(count);
            Ok(std::ffi::OsString::from_vec(target).into())
        }
        // A folder that is no such mount, as in the tests.
        Err(Errno::OPNOTSUPP | Errno::NODATA) => std::fs::read_link(path),
        Err(error) => Err(error.into()),
    }
}

fn is_number(text: &str) -> bool {
    let is_digit = |byte: u8| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte);
    text.len() == DIGITS && text.bytes().all(is_digit)
}

fn without_dots(path: &Path) -> PathBuf {
    let mut out = PathBuf::from("/");
    for part in path.components() {
        match part {
            Component::Normal(name) => out.push(name),
            Component::ParentDir => {
                out.pop();
            }
            _ => {}
        }
    }
    out
}

/// The path that `path` means when it is written in the folder `base`: a script,
/// for example. For the lab of a client it means the client. Else it is what the
/// system makes of the two.
pub(crate) fn resolve(base: &Path, path: &Path) -> PathBuf {
    resolve_for(Client::of(base).as_ref(), base, path)
}

/// User results are visible in the lab. The client's .vmlab stays private.
pub(crate) fn results(root: &Path, local: &Path) -> PathBuf {
    if Client::of(root).is_some() {
        resolve(root, Path::new("vmlab-results"))
    } else {
        local.to_owned()
    }
}

pub(crate) fn visible(path: &Path) -> PathBuf {
    Client::of(path)
        .and_then(|client| client.at_client(path))
        .unwrap_or_else(|| path.to_owned())
}

/// Bundled scripts read references beside themselves in the template
/// store, but write to the client lab like a script from the lab folder.
pub(crate) fn script_result(root: &Path, script_dir: &Path, path: &Path) -> PathBuf {
    let base = if Client::of(root).is_some() && Client::of(script_dir).is_none() {
        root
    } else {
        script_dir
    };
    resolve(base, path)
}

/// The same for a lab of this client, whose script can be from the server.
pub(crate) fn resolve_for(client: Option<&Client>, base: &Path, path: &Path) -> PathBuf {
    let joined = base.join(path);
    let Some(client) = client else {
        return joined;
    };
    match client.at_client(&joined) {
        Some(path) => client.resolve(&path),
        None if path.is_absolute() => client.resolve(path),
        // Beside a script of the server.
        None => joined,
    }
}

/// The real path of this absolute one, also in the mount of a client, where the
/// system cannot tell it. There it is no error when nothing is at the path.
pub(crate) fn canonicalize(path: &Path) -> std::io::Result<PathBuf> {
    let client = Client::of(path);
    match client.and_then(|client| Some(client.resolve(&client.at_client(path)?))) {
        Some(real) => Ok(real),
        None => path.canonicalize(),
    }
}

/// Makes the host paths of a lab file mean the client, when its root is in a
/// mount. Those of any other lab file stay as they are.
pub(crate) fn resolve_lab(file: &mut LabFile) {
    let root = file.root.clone();
    if let Some(client) = Client::of(&root) {
        crate::config::host_paths::each(file, &mut |named| resolve_named(&client, &root, named));
    }
}

/// The same for the templates of a definition file.
pub(crate) fn resolve_templates(root: &Path, templates: &mut [crate::config::model::TemplateDef]) {
    if let Some(client) = Client::of(root) {
        crate::config::host_paths::each_of_templates(templates, &mut |named| {
            resolve_named(&client, root, named);
        });
    }
}

fn resolve_named(
    client: &Client,
    root: &Path,
    crate::config::host_paths::Named { path, has_home, .. }: crate::config::host_paths::Named<'_>,
) {
    *path = named(client, root, path, has_home);
}

/// A path that somebody writes again as it is in the lab file, to name what has it
/// there: in the form of the model of the lab with this root.
pub(crate) fn as_in_model(root: &Path, path: &Path) -> PathBuf {
    match Client::of(root) {
        Some(client) => named(&client, root, path, false),
        None => path.to_owned(),
    }
}

fn named(client: &Client, root: &Path, path: &Path, has_home: bool) -> PathBuf {
    let home = has_home.then(|| client.about().map(|about| about.home).ok());
    let written =
        crate::labd::share_plan::resolve_share_host(root, home.flatten().as_deref(), path);
    let real = resolve_for(Some(client), root, &written);
    // Inside of the lab folder it keeps the short form, which is also the one of
    // a template (§6.1). Not for a folder with the name `~`: that would be read
    // as the home folder of the account on the server.
    match real.strip_prefix(root) {
        Ok(inside) if !inside.as_os_str().is_empty() && !inside.starts_with("~") => {
            inside.to_owned()
        }
        _ => real,
    }
}

// ---- Folders with links --------------------------------------------------

/// A folder whose links can be followed by any program.
pub(crate) enum Followed<'a> {
    AsItIs(&'a Path),
    /// A folder of the server with the same names. Each file in it is a link to
    /// the real path in the mount.
    Copied(tempfile::TempDir),
}

impl Followed<'_> {
    pub fn path(&self) -> &Path {
        match self {
            Self::AsItIs(path) => path,
            Self::Copied(folder) => folder.path(),
        }
    }
}

/// Folders inside of each other in one tree, as for a push into a guest.
const DEEP: usize = 64;

/// The tools for images follow the links in a folder, and the kernel does not do
/// that in the mount of a client. So a folder of a client that has links gets a
/// stand-in, where each one is resolved. No content is copied.
pub(crate) fn followed(folder: &Path) -> Result<Followed<'_>> {
    let Some(client) = Client::of(folder) else {
        return Ok(Followed::AsItIs(folder));
    };
    if !folder.is_dir() || !has_links(folder, 0)? {
        return Ok(Followed::AsItIs(folder));
    }
    let stand_in = tempfile::tempdir().context("making a folder for the links")?;
    copy_names(&client, folder, stand_in.path(), 0)?;
    Ok(Followed::Copied(stand_in))
}

fn entries(folder: &Path, depth: usize) -> Result<Vec<std::fs::DirEntry>> {
    ensure!(
        depth <= DEEP,
        "{} is more than {DEEP} folders deep. Is there a link to a folder above it?",
        folder.display()
    );
    let read = || std::fs::read_dir(folder)?.collect::<std::io::Result<Vec<_>>>();
    read().with_context(|| format!("reading {}", folder.display()))
}

fn has_links(folder: &Path, depth: usize) -> Result<bool> {
    for entry in entries(folder, depth)? {
        let kind = entry.file_type()?;
        if kind.is_symlink() || kind.is_dir() && has_links(&entry.path(), depth + 1)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn copy_names(client: &Client, from: &Path, to: &Path, depth: usize) -> Result<()> {
    use std::os::unix::fs::PermissionsExt as _;

    for entry in entries(from, depth)? {
        let mut real = entry.path();
        if entry.file_type()?.is_symlink()
            && let Some(path) = client.at_client(&real)
        {
            real = client.resolve(&path);
        }
        let found = std::fs::symlink_metadata(&real)
            .with_context(|| format!("reading {}", entry.path().display()))?;
        let new = to.join(entry.file_name());
        if found.is_dir() {
            std::fs::DirBuilder::new().mode(0o700).create(&new)?;
            copy_names(client, &real, &new, depth + 1)?;
        } else {
            symlink(&real, &new)?;
        }
    }
    // An ISO image has the rights too.
    let rights = std::fs::metadata(from)?.permissions().mode() & 0o777;
    std::fs::set_permissions(to, std::fs::Permissions::from_mode(rights | 0o700))?;
    Ok(())
}

// ---- Messages ------------------------------------------------------------

/// The client that the command of this process is for.
static SERVED: OnceLock<Client> = OnceLock::new();

pub(crate) fn serve(client: Client) {
    let _ = SERVED.set(client);
}

/// This process works for a client.
pub(crate) fn is_served() -> bool {
    SERVED.get().is_some()
}

/// Text for the client of this process: a path in its mount becomes the one that
/// it has there. One of another client gets its name before it. Without a client
/// the text stays as it is.
pub(crate) fn shown(text: &str) -> Cow<'_, str> {
    match SERVED.get() {
        Some(client) => shown_to(client, text),
        None => Cow::Borrowed(text),
    }
}

fn shown_to<'a>(client: &Client, text: &'a str) -> Cow<'a, str> {
    let Some(clients) = client.folder.parent().and_then(Path::to_str) else {
        return Cow::Borrowed(text);
    };
    let clients = format!("{clients}/");
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find(&clients) {
        let after = &rest[start + clients.len()..];
        let found = after
            .get(..DIGITS)
            .filter(|number| is_number(number))
            .and_then(|number| Some((number, after[DIGITS..].strip_prefix("/root")?)))
            .filter(|(_, path)| !path.starts_with(|c: char| c.is_alphanumeric()));
        let Some((number, path)) = found else {
            let end = start + clients.len();
            out.push_str(&rest[..end]);
            rest = &rest[end..];
            continue;
        };
        out.push_str(&rest[..start]);
        let other = Client::new(Path::new(&clients).join(number));
        if other != *client {
            out.push_str(&other.name());
            out.push(':');
        }
        if !path.starts_with('/') {
            out.push('/');
        }
        rest = path;
    }
    // Then it has found nothing.
    if rest.len() == text.len() {
        return Cow::Borrowed(text);
    }
    out.push_str(rest);
    Cow::Owned(out)
}

/// What glibc and musl call `EIO`. A tool that vmlab starts can have either.
const IO_ERRORS: [&str; 2] = ["Input/output error", "I/O error"];

/// Says that the client of the lab with this root is away, when that is why
/// something could not be read. `None` for any other error.
pub(crate) fn away(root: &Path, error: &str) -> Option<String> {
    let client = Client::of(root)?;
    let lost = IO_ERRORS.iter().find_map(|text| error.find(text))?;
    let mount = format!("{}/", client.mount().display());
    // The file is the last one before the reason: a script can be named before it.
    let before = error[..lost].rfind(&mount);
    let start = before.or_else(|| error.find(&mount))?;
    let file = &error[start + mount.len() - 1..];
    let end = [": ", "`", "'", "\"", "\n"]
        .iter()
        .filter_map(|end| file.find(end));
    let file = &file[..end.min().unwrap_or(file.len())];
    let name = client.name();
    Some(format!(
        "The files of the client \"{name}\" are out of reach, and {file} was still needed. So this \
         has stopped. Run the command again when \"{name}\" is connected."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NUMBER: &str = "00112233445566778899aabbccddeeff";

    fn client(state: &Path) -> Client {
        let folder = state.join(CLIENTS).join(NUMBER);
        std::fs::create_dir_all(folder.join(ROOT)).unwrap();
        Client::new(folder)
    }

    #[test]
    fn script_inputs_outputs_and_unnamed_results_use_the_client() {
        let state = tempfile::tempdir().unwrap();
        let client = client(state.path());
        let root = client.mount().join("lab");
        let script = root.join("scripts");
        let local = state.path().join("state");
        let bundled = state.path().join("store");
        for (method, name) in [
            ("copy_to", "../input"),
            ("find_image", "../input"),
            ("wait_for_image", "/lab/input"),
            ("wait_for_image_opts", "/lab/input"),
            ("wait_for_any", "../input"),
        ] {
            assert_eq!(
                resolve_for(Some(&client), &script, Path::new(name)),
                root.join("input"),
                "{method}"
            );
        }
        for name in ["image.png", "guest.log"] {
            assert_eq!(
                script_result(&root, &script, Path::new(name)),
                script.join(name)
            );
            assert_eq!(
                script_result(&root, &bundled, Path::new(name)),
                root.join(name)
            );
            assert_eq!(
                script_result(&local, &script, Path::new(name)),
                script.join(name)
            );
        }
        let out = results(&root, &local);
        assert_eq!(
            visible(&out.join("screenshots/a.png")),
            Path::new("/lab/vmlab-results/screenshots/a.png")
        );
        let video = crate::record::default_output(&out, "a");
        assert!(visible(&video).starts_with("/lab/vmlab-results/recordings"));
        assert_eq!(
            visible(&resolve(&root, Path::new("a.mp4"))),
            Path::new("/lab/a.mp4")
        );
        assert_eq!(results(&bundled, &local), local);
    }

    #[test]
    fn f3_the_root_alone_says_whose_lab_it_is() {
        let mount = format!("/state/clients/{NUMBER}/root");
        let found = Client::of(Path::new(&mount).join("home/ann/lab").as_path()).unwrap();
        assert_eq!(found.mount(), Path::new(&mount));
        assert_eq!(
            found.at_client(&Path::new(&mount).join("home/ann")),
            Some("/home/ann".into())
        );
        // A client can have a folder with such a name too.
        let inner = format!("{mount}/clients/{}/root/x", "f".repeat(DIGITS));
        assert_eq!(Client::of(Path::new(&inner)), Some(found));
        for other in [
            "/home/ann/lab".to_owned(),
            "/root/lab".to_owned(),
            "/clients/7/root/lab".to_owned(),
            format!("/clients/{}/root/lab", NUMBER.to_uppercase()),
            format!("/clients/{NUMBER}/labs/lab"),
            format!("/other/{NUMBER}/root/lab"),
        ] {
            assert_eq!(Client::of(Path::new(&other)), None, "{other}");
        }
    }

    #[test]
    fn f3_the_state_of_the_lab_of_a_client_is_not_in_its_mount() {
        let place = |number: &str, path: &str| {
            let client = Client::new(format!("/state/clients/{number}").into());
            client.lab_dir(Path::new("/data"), &client.place(Path::new(path)))
        };
        let one = place(NUMBER, "/home/ann/web");
        assert!(one.starts_with(format!("/data/clients/{NUMBER}/labs")));
        let name = one.file_name().unwrap().to_str().unwrap();
        assert!(name.starts_with("web-") && name.len() == 16, "{name}");
        assert_ne!(one, place(NUMBER, "/home/bob/web"));
        assert_ne!(one, place(&NUMBER.replace('0', "1"), "/home/ann/web"));
        // It hangs on the path at the client and not on where the mount is (F4).
        let moved = Client::new(format!("/other/clients/{NUMBER}").into());
        let root = moved.place(Path::new("/home/ann/web"));
        assert_eq!(one, moved.lab_dir(Path::new("/data"), &root));
    }

    #[test]
    fn a_lab_without_a_server_gets_each_path_as_before() {
        for path in ["a/b.jrh", "../x", "/abs/y", "~/z", "./w/../v"] {
            let base = Path::new("/home/ann/lab");
            assert_eq!(resolve(base, Path::new(path)), base.join(path));
        }
        let folder = tempfile::tempdir().unwrap();
        symlink("/etc", folder.path().join("link")).unwrap();
        let same = followed(folder.path()).unwrap();
        assert!(matches!(same, Followed::AsItIs(path) if path == folder.path()));
        assert!(matches!(shown("/x"), Cow::Borrowed("/x")));
        assert_eq!(away(Path::new("/home/ann"), "x (os error 5)"), None);
    }

    /// The same files as in a mount, but the kernel follows links here. So this
    /// looks at the paths only. `client_mount::tests` has the real thing.
    #[test]
    fn f5_no_path_leads_out_of_the_mount() {
        let state = tempfile::tempdir().unwrap();
        let client = client(state.path());
        let mount = client.mount();
        std::fs::create_dir_all(mount.join("home/ann/lab/files")).unwrap();
        std::fs::create_dir_all(mount.join("iso")).unwrap();
        for (target, link) in [
            ("/iso", "home/ann/lab/isos"),
            ("../../../../../../../etc", "home/ann/lab/up"),
            ("/etc/passwd", "home/ann/lab/passwd"),
            ("/iso/../home/ann", "home/ann/lab/me"),
            ("round", "home/ann/lab/round"),
        ] {
            symlink(target, mount.join(link)).unwrap();
        }
        let base = client.place(Path::new("/home/ann/lab"));
        for (written, real) in [
            ("files/a", "home/ann/lab/files/a"),
            ("./files/../b", "home/ann/lab/b"),
            ("/iso/win.iso", "iso/win.iso"),
            ("isos/win.iso", "iso/win.iso"),
            ("/etc/passwd", "etc/passwd"),
            ("../../../../../../../../etc/passwd", "etc/passwd"),
            ("up/passwd", "etc/passwd"),
            ("passwd", "etc/passwd"),
            ("me/lab/files", "home/ann/lab/files"),
            ("round/x", "home/ann/lab/round/x"),
        ] {
            assert_eq!(
                resolve(&base, Path::new(written)),
                mount.join(real),
                "{written}"
            );
        }
        // One that is in the mount already, as a script gets it back.
        let there = mount.join("iso/win.iso");
        assert_eq!(resolve(&base, &there), there);
        // Beside a script of the server a name means the server, and an absolute
        // path the client.
        let own = Path::new("/srv/work");
        assert_eq!(
            resolve_for(Some(&client), own, Path::new("a")),
            own.join("a")
        );
        assert_eq!(
            resolve_for(Some(&client), own, Path::new("/iso")),
            mount.join("iso")
        );
    }

    #[test]
    fn a_path_that_is_written_again_names_the_same_playbook() {
        let state = tempfile::tempdir().unwrap();
        let client = client(state.path());
        let root = client.place(Path::new("/home/ann/lab"));
        std::fs::create_dir_all(&root).unwrap();
        for written in ["plays/web", "./plays/web", "../shared/web", "/srv/web"] {
            let text = format!(
                "import <vmlab.wcl>\nlab \"demo\" {{ vm \"a\" {{ template = \"x86_64/a\" \
                 playbook \"{written}\" {{ play = \"p\" }} }} }}\n"
            );
            let file = crate::config::load_lab_source(&text, "<test>", &root).unwrap();
            let path = &file.lab.vms[0].playbooks[0].path;
            assert_eq!(&as_in_model(&root, written.as_ref()), path, "{written}");
            // As `playbook list` shows it.
            let shown = visible(path);
            assert_eq!(&as_in_model(&root, &shown), path, "{written}");
        }
        // Without a server it is compared as it is.
        let own = Path::new("/home/ann/lab");
        assert_eq!(as_in_model(own, "./a".as_ref()), Path::new("./a"));
    }

    #[test]
    fn f5_a_share_is_always_in_the_mount() {
        let state = tempfile::tempdir().unwrap();
        let client = client(state.path());
        let about = About {
            name: "laptop".into(),
            home: "/home/ann".into(),
        };
        client.keep(&about).unwrap();
        let root = client.place(Path::new("/home/ann/lab"));
        std::fs::create_dir_all(root.join("~/x")).unwrap();
        for (written, real) in [
            (".", "home/ann/lab"),
            ("src", "home/ann/lab/src"),
            ("~/src", "home/ann/src"),
            // A folder with this name, and not the home folder.
            ("./~/x", "home/ann/lab/~/x"),
            ("/data", "data"),
        ] {
            let text = format!(
                "import <vmlab.wcl>\nlab \"demo\" {{ vm \"a\" {{ template = \"x86_64/a\" nic \
                 {{ nat = true }} share {{ host = \"{written}\" guest = \"/s\" }} }} }}\n"
            );
            let file = crate::config::load_lab_source(&text, "<test>", &root).unwrap();
            let host = &file.lab.vms[0].shares[0].host;
            let own_home = Some(Path::new("/home/of/server"));
            let served = crate::labd::share_plan::resolve_share_host(&root, own_home, host);
            assert_eq!(served, client.mount().join(real), "{written}");
        }
    }

    #[test]
    fn a_folder_with_links_gets_a_stand_in_without_leaving_the_mount() {
        let state = tempfile::tempdir().unwrap();
        let client = client(state.path());
        let mount = client.mount();
        for folder in ["lab/media/sub", "shared/tools"] {
            std::fs::create_dir_all(mount.join(folder)).unwrap();
        }
        std::fs::write(mount.join("lab/media/own"), "own").unwrap();
        std::fs::write(mount.join("shared/tools/a"), "tool").unwrap();
        let media = mount.join("lab/media");
        assert!(matches!(followed(&media).unwrap(), Followed::AsItIs(_)));
        symlink("/shared/tools", media.join("sub/tools")).unwrap();
        let stand_in = followed(&media).unwrap();
        let read = |path: &str| std::fs::read_to_string(stand_in.path().join(path)).unwrap();
        assert_eq!(read("own"), "own");
        assert_eq!(read("sub/tools/a"), "tool");
        // One that leads to a file which only the server has is an error.
        symlink("/etc/hostname", media.join("host")).unwrap();
        assert!(followed(&media).is_err());
        std::fs::remove_file(media.join("host")).unwrap();
        symlink("/lab/media", media.join("round")).unwrap();
        let error = format!("{:#}", followed(&media).err().unwrap());
        assert!(error.contains("a link to a folder above it"), "{error}");
    }

    #[test]
    fn f19_messages_have_the_paths_of_the_client() {
        let state = tempfile::tempdir().unwrap();
        let client = client(state.path());
        let about = About {
            name: "laptop".into(),
            home: "/home/ann".into(),
        };
        client.keep(&about).unwrap();
        assert_eq!(client.about().unwrap(), about);
        let mount = client.mount().display().to_string();
        let text =
            format!("cannot read {mount}/home/ann/lab/a b.jrh: gone, or {mount} is not there");
        assert_eq!(
            shown_to(&client, &text),
            "cannot read /home/ann/lab/a b.jrh: gone, or / is not there"
        );
        assert_eq!(shown_to(&client, &format!("{mount}/home/x")), "/home/x");
        assert_eq!(shown_to(&client, &mount), "/");
        // For another client of the same account the name says whose path it is.
        let other = Client::new(state.path().join(CLIENTS).join("f".repeat(DIGITS)));
        assert_eq!(shown_to(&other, &format!("at {mount}/x")), "at laptop:/x");
        for same in ["no path", "/home/ann/lab", &format!("{mount}s/x")] {
            assert_eq!(shown_to(&client, same), same);
        }
    }

    #[test]
    fn w4_the_message_names_the_client_and_the_file() {
        let state = tempfile::tempdir().unwrap();
        let client = client(state.path());
        let about = About {
            name: "laptop".into(),
            home: "/home/ann".into(),
        };
        client.keep(&about).unwrap();
        let root = client.place(Path::new("/home/ann/lab"));
        let file = root.join("scripts/my setup.jrh");
        let io = std::io::Error::from_raw_os_error(nix::libc::EIO);
        let text = format!("{}/a.jrh: reading {}: {io}", root.display(), file.display());
        let text = away(&root, &text).unwrap();
        assert!(text.contains("\"laptop\""), "{text}");
        assert!(
            text.contains(" /home/ann/lab/scripts/my setup.jrh was"),
            "{text}"
        );
        let of_musl = format!("{}: I/O error", file.display());
        assert!(away(&root, &of_musl).is_some());
        let gone = std::io::Error::from_raw_os_error(nix::libc::ENOENT);
        assert_eq!(away(&root, &format!("{}: {gone}", file.display())), None);
        assert_eq!(away(&root, &format!("/dev/sda: {io}")), None);
    }
}
