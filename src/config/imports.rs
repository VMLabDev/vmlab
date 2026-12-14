//! Schema and disk imports for lab, template definition, host and profile files.

use std::io;
use std::path::Path;
use std::sync::Arc;

use anyhow::{Result, anyhow, ensure};
use rustix::fs::{Mode, OFlags, ResolveFlags, open, openat2};
use wcl_lang::{Document, Environment, FileLoader, Registry, ast::Item, parse_for_edit};

pub(crate) fn open_schema(
    source: &str,
    name: &str,
    base: Option<&Path>,
    schema: &'static str,
    text: &'static str,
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
    drop(parsed);
    let mut registry = Registry::new();
    registry.register(schema, text);
    Document::open_at_with_loader(
        source,
        name,
        base.map(Path::to_path_buf),
        &Environment::new(),
        registry.loader(scoped_loader(base)),
    )
    .map_err(parse_error)
}

fn scoped_loader(base: Option<&Path>) -> FileLoader {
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
        io::read_to_string(file)
    })
}
