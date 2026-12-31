//! Local Jarrah entry files and the closed set of sources a template carries.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use jarrah::{CompiledUnit, Context, FsResolver, ImportSpec, ResolvedSource, SourceResolver};

use super::{ScriptEntry, runner};
use crate::sync::LockRecover;

fn legacy(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|e| e.to_str()),
        Some("ws" | "wscript")
    )
}

pub(crate) fn rename_hint(path: &Path) -> String {
    let new = path.with_extension("jrh");
    if legacy(path) && !path.exists() && new.is_file() {
        format!(" (did you mean {}?)", new.display())
    } else {
        String::new()
    }
}

/// One set per CLI invocation. Daemons never emit migration warnings.
#[derive(Default)]
pub(crate) struct Warnings(Mutex<HashSet<PathBuf>>);

impl Warnings {
    fn warn(&self, path: &Path) {
        if legacy(path)
            && self
                .0
                .lock_recover()
                .insert(path.canonicalize().unwrap_or_else(|_| path.to_owned()))
        {
            eprintln!(
                "warning: {:?} uses a legacy Jarrah extension. Rename it to .jrh together with its imports and update the use paths.",
                path
            );
        }
    }

    pub(crate) fn check(&self, path: &Path, entry: ScriptEntry) -> Result<(), String> {
        let source = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        self.warn(path);
        let result =
            super::context().compile_entry(&path.to_string_lossy(), &source, &FsResolver::new());
        let sources = match &result {
            Ok(c) => &c.sources,
            Err(e) => &e.sources,
        };
        for (name, _) in sources.iter().skip(1) {
            self.warn(Path::new(name));
        }
        super::check_compiled_entry(&mut result.map_err(errors)?.unit, entry)
    }
}

// Jarrah also diagnoses .wscript (W0003), including on failed compiles.
fn errors(failure: jarrah::CompileFailure) -> String {
    let mut diags = failure.diags;
    diags.retain(|d| d.severity == jarrah::Severity::Error);
    runner::compile_error(jarrah::Error::Compile(diags))
}

pub(super) fn compile_file(ctx: &Context, name: &str, src: &str) -> Result<CompiledUnit, String> {
    ctx.compile_entry(name, src, &FsResolver::new())
        .map(|c| c.unit)
        .map_err(errors)
}

// Keep single-file metadata as plain source. For multi-file first boots,
// record each resolved use by file number, without publishing build paths.
const PREFIX: &str = "vmlab-jarrah-v1:";

#[derive(serde::Serialize, serde::Deserialize)]
struct File {
    source: String,
    imports: BTreeMap<String, usize>,
}

fn import_key(spec: &ImportSpec<'_>) -> String {
    match spec {
        ImportSpec::Name(n) => format!("name:{n}"),
        ImportSpec::Path(p) => format!("path:{p}"),
    }
}

struct Capture<'a> {
    entry: &'a str,
    files: Mutex<Vec<(String, String, File)>>,
}

impl SourceResolver for Capture<'_> {
    fn resolve(&self, from: &str, spec: ImportSpec<'_>) -> Result<ResolvedSource, String> {
        let key = import_key(&spec);
        let mut files = self.files.lock_recover();
        let parent = files.iter().position(|(_, path, _)| path == from).unwrap();
        let resolved = FsResolver::new().resolve_in(self.entry, from, spec)?;
        let index = files
            .iter()
            .position(|(id, _, _)| id == &resolved.key)
            .unwrap_or_else(|| {
                files.push((
                    resolved.key.clone(),
                    resolved.path.clone(),
                    File {
                        source: resolved.src.clone(),
                        imports: BTreeMap::new(),
                    },
                ));
                files.len() - 1
            });
        files[parent].2.imports.insert(key, index);
        Ok(resolved)
    }
}

pub(crate) fn embed(path: &Path) -> anyhow::Result<String> {
    let source = std::fs::read_to_string(path)?;
    let entry = path.to_string_lossy();
    let capture = Capture {
        entry: &entry,
        files: Mutex::new(vec![(
            String::new(),
            entry.to_string(),
            File {
                source: source.clone(),
                imports: BTreeMap::new(),
            },
        )]),
    };
    super::context()
        .compile_entry(&entry, &source, &capture)
        .map_err(|e| anyhow::anyhow!(errors(e)))?;
    let mut files = capture.files.lock_recover();
    if files.len() == 1 {
        return Ok(source);
    }
    let bundle: Vec<_> = files.drain(..).map(|(_, _, file)| file).collect();
    Ok(format!("{PREFIX}{}", serde_json::to_string(&bundle)?))
}

struct Bundle(Vec<File>);

impl SourceResolver for Bundle {
    fn resolve(&self, from: &str, spec: ImportSpec<'_>) -> Result<ResolvedSource, String> {
        let (index, file) = from
            .parse::<usize>()
            .ok()
            .and_then(|i| self.0.get(i))
            .and_then(|f| f.imports.get(&import_key(&spec)))
            .and_then(|i| self.0.get(*i).map(|f| (i, f)))
            .ok_or("missing embedded script")?;
        Ok(ResolvedSource {
            key: index.to_string(),
            path: index.to_string(),
            src: file.source.clone(),
        })
    }
}

pub(super) fn compile_embedded(ctx: &Context, source: &str) -> Result<CompiledUnit, String> {
    let Some(json) = source.strip_prefix(PREFIX) else {
        return ctx.compile(source).map_err(runner::compile_error);
    };
    let bundle = Bundle(serde_json::from_str(json).map_err(|e| e.to_string())?);
    let entry = bundle.0.first().ok_or("missing embedded entry")?;
    ctx.compile_entry("0", &entry.source, &bundle)
        .map(|c| c.unit)
        .map_err(errors)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn entry_extension_and_directory_bound_imports() {
        let dir = tempfile::tempdir().unwrap();
        let sub = dir.path().join("sub");
        fs::create_dir(&sub).unwrap();
        let src = "use \"./shared.ws\" as lib\nfn main(lab: Lab) { lib::work() }";
        fs::write(sub.join("shared.ws"), "fn work() {}").unwrap();
        fs::write(dir.path().join("shared.ws"), "fn work() {}").unwrap();
        let warnings = Warnings::default();
        let check = |name: &str, source: &str| {
            let path = sub.join(name);
            fs::write(&path, source).unwrap();
            warnings.check(&path, ScriptEntry::Main)
        };
        check("main.ws", src).unwrap();
        assert!(check("main.jrh", src).is_err());
        assert!(check("main.ws", &src.replace("./", "../")).is_err());
        let err = check("main.wscript", "fn main(").unwrap_err();
        assert!(!err.contains("W0003"), "{err}");
    }

    #[test]
    fn first_boot_runs_from_metadata_alone() {
        let ctx = super::super::context();
        for ext in ["ws", "wscript", "jrh"] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join(format!("boot.{ext}"));
            let plain = "fn main(lab: Lab) {}";
            fs::write(&path, plain).unwrap();
            assert_eq!(embed(&path).unwrap(), plain);
            compile_embedded(&ctx, plain).unwrap();
            fs::write(&path, "use helper\nfn answer() -> int { helper::value() }").unwrap();
            fs::write(
                dir.path().join("helper.jrh"),
                format!(
                    "use \"./nested.{ext}\" as nested\nfn value() -> int {{ nested::value() }}"
                ),
            )
            .unwrap();
            fs::write(
                dir.path().join(format!("nested.{ext}")),
                "fn value() -> int { 42 }",
            )
            .unwrap();
            let source = embed(&path).unwrap();
            assert!(!source.contains(&dir.path().display().to_string()));
            drop(dir);
            let unit = compile_embedded(&ctx, &source).unwrap();
            let answer = jarrah::Vm::new(&ctx)
                .call_unit::<_, i64>(&unit, "answer", ())
                .unwrap();
            assert_eq!(answer, 42);
        }
    }
}
