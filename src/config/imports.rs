//! Schema and disk imports for lab, template definition, host and profile files.

use std::borrow::Cow;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Result, anyhow, ensure};
use rustix::fs::{Mode, OFlags, ResolveFlags, open, openat2};
use wcl_lang::ast::{ImportDecl, Item};
use wcl_lang::{Document, Environment, FileLoader, Registry, parse_for_edit};

use crate::client_paths::{self, Client};

/// The files that a document has imported so far. One can come late, when a
/// value that needs it is read.
pub(crate) type Imported = Arc<Mutex<Vec<PathBuf>>>;

pub(crate) fn open_schema(
    source: &str,
    name: &str,
    base: Option<&Path>,
    schema: &'static str,
    text: &'static str,
) -> Result<Document> {
    open_schema_and_note(source, name, base, schema, text, Imported::default())
}

pub(crate) fn open_schema_and_note(
    source: &str,
    name: &str,
    base: Option<&Path>,
    schema: &'static str,
    text: &'static str,
    imported: Imported,
) -> Result<Document> {
    let parse_error = |e| anyhow!("parse error in {name}: {e}");
    // Check the entry file before following any imports. A dependency's
    // schema declaration cannot stand in for the entry file's own.
    let parsed = parse_for_edit(source, name).map_err(parse_error)?;
    ensure!(
        parsed
            .items
            .iter()
            .any(|item| matches!(item, Item::Import(i) if i.system && i.path == schema)),
        "missing schema import in {name} — add `import <{schema}>` at the top of the file"
    );
    let source = with_real_paths(source, &parsed.items, base);
    let mut registry = Registry::new();
    registry.register(schema, text);
    Document::open_at_with_loader(
        &source,
        name,
        base.map(Path::to_path_buf),
        &Environment::new(),
        registry.loader(scoped_loader(base, imported)),
    )
    .map_err(parse_error)
}

/// The text of a file in this folder, where each import of a client that leads over a
/// link names the real file. WCL resolves an import with `readlink`, and this does
/// not work in the mount (F6 in section 6.2 of `docs/plans/server-mode/DESIGN.md`).
/// Any other text stays as it is. So does the number of lines.
fn with_real_paths<'a>(text: &'a str, items: &[Item], folder: Option<&Path>) -> Cow<'a, str> {
    let mut text = Cow::Borrowed(text);
    let Some(folder) = folder.filter(|folder| Client::of(folder).is_some()) else {
        return text;
    };
    let mut imports = Vec::new();
    disk_imports(items, &mut imports);
    // From the last one, so that the places of the others stay right.
    imports.sort_by_key(|import| std::cmp::Reverse(import.path_span.start));
    for import in imports {
        let written = Path::new(&import.path);
        let real = client_paths::resolve(folder, written);
        if real != folder.join(written) {
            let place = import.path_span.start..import.path_span.end;
            let real = super::wcl_str(real.display());
            text.to_mut().replace_range(place, &real);
        }
    }
    text
}

/// Those with a path of a file, also inside of blocks.
fn disk_imports<'a>(items: &'a [Item], found: &mut Vec<&'a ImportDecl>) {
    for item in items {
        match item {
            Item::Import(import) if !import.system => found.push(import),
            Item::Block(block) => disk_imports(&block.items, found),
            _ => {}
        }
    }
}

fn scoped_loader(base: Option<&Path>, imported: Imported) -> FileLoader {
    // In-memory sources can have a fictional base. Only disk imports need
    // a real directory. Pin it for the lifetime of all imports, even lazy ones.
    let root = base.and_then(|dir| {
        let dir = dir.join(".").canonicalize().ok()?;
        let flags = OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC;
        let fd = open(&dir, flags, Mode::empty()).ok()?;
        Some((dir, fd))
    });
    Arc::new(move |path| {
        let denied = || io::Error::new(io::ErrorKind::PermissionDenied, "outside WCL import root");
        let (dir, fd) = root.as_ref().ok_or_else(denied)?;
        // WCL passes canonical paths. Enforce containment again at open
        // so a concurrent symlink replacement cannot redirect the read.
        let relative = path.strip_prefix(dir).map_err(|_| denied())?;
        let file = openat2(
            fd,
            relative,
            OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK | OFlags::NOCTTY,
            Mode::empty(),
            ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS,
        )?;
        let file = std::fs::File::from(file);
        if !file.metadata()?.is_file() {
            return Err(io::Error::other("WCL imports require a regular file"));
        }
        let mut text = io::read_to_string(file)?;
        let folder = path.parent();
        if folder.and_then(Client::of).is_some()
            // What is wrong in it, WCL says itself.
            && let Ok(parsed) = parse_for_edit(&text, "")
        {
            text = with_real_paths(&text, &parsed.items, folder).into_owned();
        }
        let mut imported = imported.lock().unwrap_or_else(|e| e.into_inner());
        imported.push(path.to_owned());
        Ok(text)
    })
}
