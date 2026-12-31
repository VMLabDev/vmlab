//! Lab configuration: WCL schema, typed model, extraction, validation
//! (PRD §5).

pub(crate) mod block;
mod extract;
pub mod host;
pub(crate) mod host_paths;
pub mod hypervisor;
mod imports;
pub mod model;
pub mod projection;
pub mod rate;
pub(crate) mod sources;
pub mod validate;

use std::path::{Path, PathBuf};

use miette::{Diagnostic, NamedSource};
use thiserror::Error;
use wcl_lang::Document;

pub(crate) use extract::extract_login;
pub(crate) use imports::open_schema;
pub use model::{LabFile, TemplateFile};
pub use validate::{ValidationContext, validate};

/// The embedded schema library, imported by user files as
/// `import <vmlab.wcl>`.
pub const SCHEMA_WCL: &str = include_str!("schema.wcl");

/// A single configuration problem with an optional source position.
// The `unused_assignments` allow silences a false positive raised inside the
// miette `Diagnostic` derive expansion.
#[allow(unused_assignments)]
#[derive(Debug, Clone, Error, Diagnostic)]
#[error("{message}")]
pub struct Issue {
    pub message: String,
    #[label]
    pub span: Option<miette::SourceSpan>,
    /// The imported file the issue is in, with the text an excerpt is taken
    /// from. `None` for the top file, whose text the list of issues carries.
    /// A loader sets it ([`sources::Sources::place`]): until then `span` is
    /// an address among all the files of the document.
    #[source_code]
    pub origin: Option<NamedSource<String>>,
}

impl Issue {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            span: None,
            origin: None,
        }
    }

    pub fn at(span: model::Span, message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            span: Some(miette::SourceSpan::new(
                span.0.into(),
                span.1.saturating_sub(span.0),
            )),
            origin: None,
        }
    }
}

pub type IssueList = Vec<Issue>;

/// All problems found in one lab file, renderable as miette diagnostics
/// against the original source.
#[allow(unused_assignments)]
#[derive(Debug, Error, Diagnostic)]
#[error("{} error(s) in {name}", issues.len())]
pub struct ConfigErrors {
    pub name: String,
    #[source_code]
    pub src: NamedSource<String>,
    #[related]
    pub issues: Vec<Issue>,
}

impl ConfigErrors {
    /// All of them for a person, each with its place in the file.
    pub(crate) fn report(self) -> String {
        let file = Path::new(&self.name);
        if crate::client_paths::Client::of(file).is_none() {
            return format!("{:?}", miette::Report::new(self));
        }
        // When the client is away, the report has nothing to add to that.
        let mut messages = self.issues.iter().map(|issue| issue.message.as_str());
        let away = messages.find_map(|text| crate::client_paths::away(file, text));
        // A wrapped report would cut the paths, and the client gets them in its
        // own form (§23.4).
        away.unwrap_or_else(|| self.unwrapped_report())
    }

    /// The report with no line wrapped.
    pub(crate) fn unwrapped_report(self) -> String {
        struct Unwrapped(ConfigErrors);

        impl std::fmt::Debug for Unwrapped {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                let handler = miette::MietteHandlerOpts::new().wrap_lines(false).build();
                miette::ReportHandler::debug(&handler, &self.0, f)
            }
        }
        format!("{:?}", Unwrapped(self))
    }
}

fn open(source: &str, name: &str, base_dir: Option<&Path>) -> Result<Document, ConfigErrors> {
    open_and_note(source, name, base_dir, imports::Imported::default())
}

fn open_and_note(
    source: &str,
    name: &str,
    base_dir: Option<&Path>,
    imported: imports::Imported,
) -> Result<Document, ConfigErrors> {
    let schema = "vmlab.wcl";
    imports::open_schema_and_note(source, name, base_dir, schema, SCHEMA_WCL, imported).map_err(
        |e| ConfigErrors {
            name: name.to_string(),
            src: NamedSource::new(name, blank_source(source)),
            issues: vec![Issue::new(e.to_string())],
        },
    )
}

/// The text a diagnostic about `source` renders its excerpts from: `source`
/// with every secret it declares starred out.
///
/// A miette report prints each source line a label covers, and many issues
/// are labelled with a whole `vm` block, so an unrelated mistake would print
/// the block's `login { password = … }` and `var { value = … secret = true }`
/// lines with it. Byte offsets and line breaks are kept, so every span still
/// points where it did. A file that does not parse has no field to find, and
/// is blanked whole.
pub fn diagnostic_source(source: &str, name: &str, root: &Path) -> String {
    match open(source, name, Some(root)) {
        Ok(doc) => redacted_source(&doc),
        Err(_) => blank_source(source),
    }
}

/// `source` with nothing left but its line breaks.
fn blank_source(source: &str) -> String {
    sources::blank(source)
}

/// [`diagnostic_source`] for a file that is open already.
fn redacted_source(doc: &Document) -> String {
    redacted_sources(doc, &sources::Sources::of(doc)).swap_remove(0)
}

/// The text of every file of `doc`, the top file first, with every secret
/// starred out in the file that declares it.
fn redacted_sources(doc: &Document, files: &sources::Sources) -> Vec<String> {
    let mut fields = Vec::new();
    for block in doc.blocks() {
        secret_fields(&block, &mut fields);
    }
    let texts = files.texts();
    let mut out: Vec<Vec<u8>> = texts.iter().map(|t| t.as_bytes().to_vec()).collect();
    for (name, span) in fields {
        // A field in no file of the document has no text to star.
        let Some((file, offset)) = files.locate(span.0) else {
            continue;
        };
        let local = (offset, offset + span.1.saturating_sub(span.0));
        let (start, end) = secret_value(&texts[file], name, local);
        let ranges = if name == "url" {
            url_secrets(&texts[file][start..end])
                .into_iter()
                .map(|(s, e)| (start + s, start + e))
                .collect()
        } else {
            vec![(start, end)]
        };
        for (start, end) in ranges {
            for b in &mut out[file][start..end] {
                if *b != b'\n' {
                    *b = b'*';
                }
            }
        }
    }
    // Whole characters were replaced by ASCII, so the conversion cannot fail.
    // A blank text is the safe answer if it ever does.
    out.into_iter()
        .zip(&texts)
        .map(|(bytes, text)| String::from_utf8(bytes).unwrap_or_else(|_| blank_source(text)))
        .collect()
}

/// The issues about the document `doc`, renderable: each one placed in the
/// file it is in, with no password and no secret value in any excerpt.
fn config_errors(name: &str, doc: &Document, mut issues: IssueList) -> ConfigErrors {
    let files = sources::Sources::of(doc);
    let mut shown = redacted_sources(doc, &files);
    files.place(&mut issues, &shown);
    ConfigErrors {
        name: name.to_string(),
        src: NamedSource::new(name, shown.swap_remove(0)),
        issues,
    }
}

/// Issues a later pass raised about the lab file `source` (the validation
/// pass, which works on the model), renderable against the files they are
/// in. A file that does not parse has no position to give and no field to
/// find: its issues lose their spans and its text is blanked whole.
pub fn diagnostic(source: &str, name: &str, root: &Path, issues: IssueList) -> ConfigErrors {
    match open(source, name, Some(root)) {
        Ok(doc) => config_errors(name, &doc, issues),
        Err(_) => ConfigErrors {
            name: name.to_string(),
            src: NamedSource::new(name, blank_source(source)),
            issues: issues
                .into_iter()
                .map(|issue| Issue::new(issue.message))
                .collect(),
        },
    }
}

/// The fields under `block` whose value a diagnostic must not print, by
/// name and span: any `password`, the `value` beside a `secret` that is not
/// plainly false, what a mistyped name hides from those two rules, and any
/// `url`, of which only the parts [`url_secrets`] names are starred.
///
/// The schema reports a field it does not know with a label on that field, so
/// a `password` written `passwd` would be printed by the diagnostic about the
/// mistake. Such a field's value is starred wherever it stands: the message
/// names the field, and nothing reads the value. A `secret` written `secrt`
/// is one of those fields, so beside any of them the `value` of a block that
/// could have declared a `secret` is starred too.
fn secret_fields<'a>(block: &wcl_lang::Block<'a>, out: &mut Vec<(&'a str, model::Span)>) {
    let mut unused = IssueList::new();
    let mut r = block::Reader::new(block, &mut unused);
    if let Some(span) = r.field_span("password") {
        out.push(("password", span));
    }
    // A `url` is printed but for what can carry a credential: see
    // [`url_secrets`].
    if let Some(span) = r.field_span("url") {
        out.push(("url", span));
    }
    // A `secret` that does not evaluate to a bool is an issue of its own,
    // and no reason to print the value.
    let mut secret = r.has("secret") && r.bool("secret").is_none_or(|s| s.value);
    if let Some(schema) = block.schema() {
        let declared: Vec<&str> = schema.fields().map(|f| f.name()).collect();
        let mut stray = false;
        for field in block.fields() {
            if !declared.contains(&field.name()) {
                stray = true;
                out.push((field.name(), (field.span().start, field.span().end)));
            }
        }
        secret |= stray && declared.contains(&"secret");
    }
    if secret && let Some(span) = r.field_span("value") {
        out.push(("value", span));
    }
    for child in block.blocks() {
        secret_fields(&child, out);
    }
}

/// The byte ranges of the URL text `value` (as written, quotes included)
/// that can carry a credential: the user information before the host's `@`,
/// and the query and the fragment, where a signed or token URL keeps its key.
/// Each range ends on a character boundary and stops short of a closing quote.
fn url_secrets(value: &str) -> Vec<(usize, usize)> {
    let end = value.len() - usize::from(value.len() > 1 && value.ends_with('"'));
    let start = usize::from(value.starts_with('"'));
    let after_scheme = value.find("://").map_or(start, |i| i + 3).min(end);
    let tail = value[after_scheme..end]
        .find(['?', '#'])
        .map_or(end, |i| after_scheme + i);
    let authority_end = value[after_scheme..tail]
        .find('/')
        .map_or(tail, |i| after_scheme + i);
    let mut ranges = Vec::new();
    if let Some(at) = value[after_scheme..authority_end].rfind('@') {
        ranges.push((after_scheme, after_scheme + at));
    }
    if tail < end {
        ranges.push((tail + 1, end));
    }
    ranges
}

/// The bytes of the field `name` at `span` to star out, on character
/// boundaries of `source`: what follows `name =` when the span starts with
/// that, so the excerpt still shows which field it was, else the whole span.
fn secret_value(source: &str, name: &str, span: model::Span) -> (usize, usize) {
    let mut end = span.1.min(source.len());
    while !source.is_char_boundary(end) {
        end += 1;
    }
    let mut start = span.0.min(end);
    while !source.is_char_boundary(start) {
        start -= 1;
    }
    let field = &source[start..end];
    if let Some(rest) = field.strip_prefix(name)
        && let Some(value) = rest.trim_start().strip_prefix('=')
    {
        start = end - value.trim_start().len();
    }
    (start, end)
}

/// Schema violations as positioned issues, so a caller can accumulate them
/// alongside the ones [`block::Reader`] raises.
pub(crate) fn schema_issues(doc: &Document) -> IssueList {
    let files = sources::Sources::of(doc);
    doc.schema_errors()
        .into_iter()
        .map(|e| {
            // The label counts in the file the error is in.
            let base = e.origin().map_or(0, |origin| files.base_of(&origin));
            let span = e
                .labels()
                .and_then(|mut it| it.next())
                .map(|l| miette::SourceSpan::new((l.offset() + base).into(), l.len()));
            Issue {
                message: e.to_string(),
                span,
                origin: None,
            }
        })
        .collect()
}

/// Replace the schema's issues about a field a release removed with the
/// issue saying where it went (`moved`): an unknown-field complaint at the
/// same text would only bury the instruction.
pub(crate) fn supersede(issues: &mut IssueList, moved: IssueList) {
    let overlaps = |a: &miette::SourceSpan, b: &miette::SourceSpan| {
        a.offset() < b.offset() + b.len().max(1) && b.offset() < a.offset() + a.len().max(1)
    };
    issues.retain(|i| {
        !i.span.is_some_and(|s| {
            moved
                .iter()
                .any(|m| m.span.is_some_and(|ms| overlaps(&s, &ms)))
        })
    });
    issues.extend(moved);
}

/// Parse + schema-check + extract a lab file. Semantic validation (§5.1) is
/// a separate pass — see [`validate`].
pub fn load_lab_source(source: &str, name: &str, root: &Path) -> Result<LabFile, ConfigErrors> {
    lab_of(&open(source, name, Some(root))?, name, root)
}

fn lab_of(doc: &Document, name: &str, root: &Path) -> Result<LabFile, ConfigErrors> {
    let mut issues = schema_issues(doc);
    supersede(&mut issues, extract::moved_fields(doc));
    let lab = extract::extract_lab_file(doc, root, &mut issues);
    match lab {
        Some(mut lab) if issues.is_empty() => {
            // Of the lab of a client on its server (§23.4).
            crate::client_paths::resolve_lab(&mut lab);
            Ok(lab)
        }
        _ => Err(config_errors(name, doc, issues)),
    }
}

/// Load the lab file from a lab root directory.
pub fn load_lab_root(root: &Path) -> Result<LabFile, ConfigErrors> {
    let (source, name) = read_lab_root(root)?;
    load_lab_source(&source, &name, root)
}

/// [`load_lab_root`], and the files that the lab file imports.
pub(crate) fn load_lab_root_with_imports(
    root: &Path,
) -> Result<(LabFile, Vec<PathBuf>), ConfigErrors> {
    let (source, name) = read_lab_root(root)?;
    let imported = imports::Imported::default();
    let doc = open_and_note(&source, &name, Some(root), imported.clone())?;
    let lab = lab_of(&doc, &name, root)?;
    let imported = std::mem::take(&mut *imported.lock().unwrap_or_else(|e| e.into_inner()));
    Ok((lab, imported))
}

/// The most that a lab file, or a file that one imports, may have.
const LARGEST: u64 = 16 << 20;

/// The text of an open lab file. It stops at [`LARGEST`], because a guest that
/// shares the lab folder can put anything in the place of the file.
fn read_text(file: impl std::io::Read) -> std::io::Result<String> {
    let mut text = String::new();
    std::io::Read::read_to_string(&mut std::io::Read::take(file, LARGEST + 1), &mut text)?;
    if text.len() as u64 > LARGEST {
        let error = format!("it has more than {} MiB", LARGEST >> 20);
        return Err(std::io::Error::other(error));
    }
    Ok(text)
}

/// The text of the lab file and its name for messages.
fn read_lab_root(root: &Path) -> Result<(String, String), ConfigErrors> {
    let path = crate::paths::lab_file(root);
    let name = path.display().to_string();
    match std::fs::File::open(&path).and_then(read_text) {
        Ok(source) => Ok((source, name)),
        Err(e) => Err(ConfigErrors {
            src: NamedSource::new(&name, String::new()),
            issues: vec![Issue::new(format!("cannot read {name}: {e}"))],
            name,
        }),
    }
}

/// A fingerprint of what a lab file *says*, for telling whether a lab daemon
/// is still running the file on disk.
///
/// A lab daemon loads `vmlab.wcl` once, when it starts, and outlives `down`
/// to keep serving status. `up` compares this digest of the file as it is now
/// against the one the daemon reports and restarts the daemon when they
/// differ, so a machine never boots from a configuration the user has since
/// edited away.
///
/// It hashes the typed model rather than the source bytes, so an import the
/// lab file pulls in counts and a comment does not. Source spans — byte
/// offsets kept for diagnostics — are blanked first: they move with every
/// edit, comments included, while what the lab declares stays the same. The
/// model holds no maps, so its rendering is deterministic across processes.
pub fn digest(lab: &LabFile) -> String {
    declaration_digest(lab)
}

/// [`digest`] of any part of the typed model — one machine, or the `lab`
/// block without the root it was loaded from — with the same span blanking.
///
/// `vmlab lab move` compares two checkouts' declarations machine by machine
/// with it: [`digest`] of a whole [`LabFile`] includes its root, so two
/// checkouts of one lab file never agree on that.
pub fn declaration_digest(value: &impl std::fmt::Debug) -> String {
    use sha2::{Digest, Sha256};
    use std::sync::OnceLock;
    static SPAN: OnceLock<regex::Regex> = OnceLock::new();
    let span = SPAN.get_or_init(|| {
        // Consume Debug string literals whole, including escaped quotes and
        // backslashes, so their contents cannot be mistaken for span fields.
        regex::Regex::new(
            r#""(?:[^"\\]|\\.)*"|\b(\w*span): (?:\(\d+, \d+\)|Some\(\(\d+, \d+\)\)|None)"#,
        )
        .expect("valid span regex")
    });
    let rendered = format!("{value:?}");
    let blanked = span.replace_all(&rendered, |matched: &regex::Captures<'_>| {
        match matched.get(1) {
            Some(field) => format!("{}: _", field.as_str()),
            None => matched[0].to_owned(),
        }
    });
    hex::encode(Sha256::digest(blanked.as_bytes()))
}

/// Quote a value for a WCL string literal. Every value vmlab writes into a
/// generated WCL file — a template build's lab, a playbook's variables file —
/// passes through here, so a `"` or `\` in one cannot produce a file that
/// fails to parse, a confusing error a long way from its cause.
pub fn wcl_str(value: impl std::fmt::Display) -> String {
    let raw = value.to_string();
    let mut out = String::with_capacity(raw.len() + 2);
    out.push('"');
    for c in raw.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Parse a dedicated template file (templates only, no lab required).
pub fn load_template_source(
    source: &str,
    name: &str,
    root: &Path,
) -> Result<TemplateFile, ConfigErrors> {
    let doc = open(source, name, Some(root))?;
    let mut issues = schema_issues(&doc);
    // A build VM's `gpu {}` (§6.1) earns the lab's migration words too.
    supersede(&mut issues, extract::moved_fields(&doc));
    let mut tf = extract::extract_template_file(&doc, &mut issues);
    if issues.is_empty() {
        crate::client_paths::resolve_templates(root, &mut tf.templates);
        Ok(tf)
    } else {
        Err(config_errors(name, &doc, issues))
    }
}

#[cfg(test)]
mod tests {
    use super::model::*;
    use super::*;

    const SAMPLE: &str = r#"import <vmlab.wcl>

lab "ad-lab" {

  segment "corp" {
    subnet = "10.50.0.0/24"
    dns { server = "10.50.0.10" }
    route { dest = "10.60.0.0/24" via = "10.50.0.254" }
  }

  segment "dmz" { mtu = 9000 }

  vm "dc01" {
    template = "x86_64/windows-server-2025"
    profile  = "windows-server"
    cpus     = 4
    memory   = 8GiB
    nic { segment = "corp"  ip = "10.50.0.10" }
  }

  vm "client01" {
    template   = "x86_64/windows-11@26100.1"
    depends_on = ["dc01"]
    nic { segment = "corp" }
  }

  vm "buildbox" {
    template = "x86_64/linux-modern"
    nic { nat = true }
    provision "scripts/setup.jrh" { }
    playbook "playbooks/base" {
      play = "baseline"
      var "tz" { value = "UTC" }
    }
  }

  vm "airgapped" { template = "x86_64/windows-11" }

  vm "installtest" {
    template = "scratch"
    arch     = "x86_64"
    profile  = "windows-11"
    disk     = 80GiB
    cdrom    = "./isos/win11-build.iso"
  }

  vm "router" {
    template = "aarch64/linux-router@1.2"
    nic { segment = "corp" ip = "10.50.0.254" }
    nic { segment = "dmz" }
  }

  on "vm.crashed"    { run = "scripts/collect-dumps.jrh" }
  on "host.disk_low" { run = "scripts/alert.jrh" }
}
"#;

    /// The lab file is in the mount of a client that is away (§23.4).
    #[test]
    fn a_lab_file_out_of_reach_names_the_client_and_its_path() {
        let file = "/state/clients/00112233445566778899aabbccddeeff/root/home/ann/web/vmlab.wcl";
        let read = |error: &str| {
            let issue = Issue::new(format!("cannot read {file}: {error}"));
            let error = diagnostic("", file, Path::new("/"), vec![issue]);
            error.report()
        };
        let shown = read("Input/output error (os error 5)");
        assert!(shown.contains("are out of reach"), "{shown}");
        assert!(shown.contains(" /home/ann/web/vmlab.wcl "), "{shown}");
        assert!(!shown.contains("/state/"), "{shown}");
        let shown = read("Permission denied (os error 13)");
        assert!(shown.contains("Permission denied"), "{shown}");
    }

    #[test]
    fn virtual_display_fields_extract_and_default_off() {
        for (fields, enabled, memory) in [
            ("", false, None),
            ("virtual_display = true", true, None),
            (
                "virtual_display = true virtual_display_memory = 256MiB",
                true,
                Some(256 << 20),
            ),
        ] {
            let source = format!(
                r#"import <vmlab.wcl> lab "l" {{ vm "w" {{ template = "x86_64/w" gpu {{ mode = "passthrough" {fields} }} }} }}"#
            );
            let file = load_lab_source(&source, "<test>", Path::new("/tmp")).unwrap();
            let gpu = file.lab.vms[0].gpu.as_ref().unwrap();
            assert_eq!(
                (gpu.virtual_display, gpu.virtual_display_memory),
                (enabled, memory)
            );
        }
    }

    #[test]
    fn parses_the_prd_example() {
        let lf = load_lab_source(SAMPLE, "<test>", Path::new("/tmp")).unwrap();
        let lab = &lf.lab;
        assert_eq!(lab.name, "ad-lab");
        assert_eq!(lab.segments.len(), 2);
        assert_eq!(lab.vms.len(), 6);
        assert_eq!(lab.handlers.len(), 2);

        // Configuration steps live inside the machine they configure.
        let buildbox = lab.vms.iter().find(|v| v.name == "buildbox").unwrap();
        assert_eq!(buildbox.provisions.len(), 1);
        assert_eq!(
            buildbox.provisions[0].script.display().to_string(),
            "scripts/setup.jrh"
        );
        assert_eq!(buildbox.playbooks.len(), 1);
        assert_eq!(buildbox.playbooks[0].play, "baseline");
        assert_eq!(buildbox.playbooks[0].vars.len(), 1);
        assert_eq!(buildbox.playbooks[0].vars[0].name, "tz");
        assert_eq!(buildbox.playbooks[0].vars[0].value, "UTC");

        let corp = &lab.segments[0];
        assert_eq!(corp.name, "corp");
        assert_eq!(corp.subnet.unwrap().to_string(), "10.50.0.0/24");
        assert_eq!(corp.dns.server.unwrap().to_string(), "10.50.0.10");
        assert!(corp.dhcp);
        assert!(!corp.nat);
        assert_eq!(corp.routes.len(), 1);

        let dmz = &lab.segments[1];
        assert!(dmz.subnet.is_none());
        assert_eq!(dmz.mtu, Some(9000));
        assert_eq!(corp.mtu, None); // unset → default resolved at assembly time

        let dc = &lab.vms[0];
        assert_eq!(dc.name, "dc01");
        assert_eq!(dc.cpus, Some(4));
        assert_eq!(dc.memory, Some(8 << 30));
        assert_eq!(dc.nics.len(), 1);
        assert_eq!(dc.nics[0].ip.unwrap().to_string(), "10.50.0.10");
        assert!(
            matches!(&dc.template, TemplateRef::Store { arch, version: None, .. } if arch == "x86_64")
        );

        let client = &lab.vms[1];
        assert_eq!(client.depends_on, vec!["dc01"]);
        assert!(
            matches!(&client.template, TemplateRef::Store { version: Some(v), .. } if v == "26100.1")
        );

        let buildbox = &lab.vms[2];
        assert!(buildbox.nics[0].nat);
        assert!(buildbox.nics[0].segment.is_none());

        let airgapped = &lab.vms[3];
        assert!(airgapped.nics.is_empty());

        let scratch = &lab.vms[4];
        assert_eq!(scratch.template, TemplateRef::Scratch);
        assert_eq!(scratch.disk, Some(80 << 30));
        assert_eq!(scratch.arch.as_deref(), Some("x86_64"));

        let router = &lab.vms[5];
        assert_eq!(router.nics.len(), 2);

        assert_eq!(lab.handlers[0].event, "vm.crashed");
    }

    #[test]
    fn container_blocks_extract() {
        let src = r#"import <vmlab.wcl>
lab "l" {
  segment "s" { subnet = "10.1.1.0/24" }
  container "web" {
    image      = "ghcr.io/owner/web:2.1"
    mode       = :workload
    entrypoint = ["/entry.sh"]
    command    = ["--serve"]
    workdir    = "/srv"
    user       = "33:33"
    cpus       = 2
    memory     = 512MiB
    depends_on = ["db"]
    nic { segment = "s" ip = "10.1.1.30" }
    env { name = "MODE" value = "prod" }
    volume { name = "data" target = "/var/lib/data" }
    volume { host = "./www" target = "/srv/www" read_only = true }
    port { host = 18080 container = 80 proto = "both" }
    healthcheck {
      command      = ["curl", "-fsS", "http://localhost/"]
      interval     = 5s
      timeout      = 2s
      retries      = 5
      start_period = 30s
    }
  }
  container "db" { image = "postgres:16" mode = :idle nic { segment = "s" } }
}
"#;
        let lf = load_lab_source(src, "<test>", Path::new("/tmp")).unwrap();
        let lab = &lf.lab;
        assert_eq!(lab.containers.len(), 2);

        let web = &lab.containers[0];
        assert_eq!(web.name, "web");
        assert_eq!(web.image.reference, "ghcr.io/owner/web:2.1");
        assert_eq!(web.mode, ContainerMode::Workload);
        assert_eq!(
            web.entrypoint.as_deref(),
            Some(&["/entry.sh".to_string()][..])
        );
        assert_eq!(web.command.as_deref(), Some(&["--serve".to_string()][..]));
        assert_eq!(web.workdir.as_deref(), Some("/srv"));
        assert_eq!(web.user.as_deref(), Some("33:33"));
        assert_eq!(web.cpus, Some(2));
        assert_eq!(web.memory, Some(512 << 20));
        assert_eq!(web.depends_on, vec!["db"]);
        assert_eq!(web.nics.len(), 1);
        assert_eq!(web.nics[0].ip.unwrap().to_string(), "10.1.1.30");
        assert_eq!(web.env.len(), 1);
        assert_eq!(
            (web.env[0].name.as_str(), web.env[0].value.as_str()),
            ("MODE", "prod")
        );
        assert_eq!(web.volumes.len(), 2);
        assert!(matches!(&web.volumes[0].source, VolumeSource::Named(n) if n == "data"));
        assert!(!web.volumes[0].read_only);
        assert!(matches!(&web.volumes[1].source, VolumeSource::Host(_)));
        assert!(web.volumes[1].read_only);
        assert_eq!(web.ports.len(), 1);
        assert_eq!(web.ports[0].host_port, Some(18080));
        assert_eq!(web.ports[0].container_port, 80);
        assert_eq!(web.ports[0].proto, Proto::Both);
        let hc = web.healthcheck.as_ref().unwrap();
        assert_eq!(hc.command[0], "curl");
        assert_eq!(hc.interval, std::time::Duration::from_secs(5));
        assert_eq!(hc.timeout, std::time::Duration::from_secs(2));
        assert_eq!(hc.retries, 5);
        assert_eq!(hc.start_period, std::time::Duration::from_secs(30));

        let db = &lab.containers[1];
        assert_eq!(db.mode, ContainerMode::Idle);
        assert!(db.entrypoint.is_none());
        assert!(db.command.is_none());
        assert!(db.healthcheck.is_none());
    }

    /// An omitted host port is automatic: the model carries `None`, and a
    /// declared one beside it still reads as given.
    #[test]
    fn omitted_host_ports_extract_as_auto() {
        let src = r#"import <vmlab.wcl>
lab "l" {
  segment "s" { nat = true
    forward { to = "web:80" }
    forward { host_port = 8080 to = "web:81" }
  }
  container "web" { image = "nginx" nic { segment = "s" }
    port { container = 80 }
    port { host = 9090 container = 81 }
  }
}
"#;
        let lf = load_lab_source(src, "<test>", Path::new("/tmp")).unwrap();
        let fwds = &lf.lab.segments[0].forwards;
        assert_eq!(fwds[0].host_port, None);
        assert_eq!(fwds[0].guest_port, 80);
        assert_eq!(fwds[1].host_port, Some(8080));
        let ports = &lf.lab.containers[0].ports;
        assert_eq!(ports[0].host_port, None);
        assert_eq!(ports[0].container_port, 80);
        assert_eq!(ports[1].host_port, Some(9090));
    }

    /// §19.2: identity is machine-level, so `login {}` reads the same on a VM
    /// and on a container, and a machine may declare several.
    #[test]
    fn login_blocks_extract_on_both_machine_kinds() {
        let src = r#"import <vmlab.wcl>
lab "l" {
  vm "dev01" {
    template = "x86_64/t"
    login "dev"   { user = "PROBE\\dev"   password = "vmlab123!" default = true }
    login "admin" { user = "PROBE\\admin" password = "vmlab123!" elevated = false }
  }
  container "buildbox" {
    image = "sdk:9.0"
    login "dev" { user = "dev" }
  }
}
"#;
        let lf = load_lab_source(src, "<test>", Path::new("/tmp")).unwrap();
        let vm = &lf.lab.vms[0];
        assert_eq!(vm.logins.len(), 2);
        assert_eq!(vm.logins[0].label, "dev");
        assert_eq!(vm.logins[0].user, r"PROBE\dev");
        assert_eq!(vm.logins[0].password.as_deref(), Some("vmlab123!"));
        assert_eq!(vm.logins[0].default, Some(true));
        // Unwritten `elevated` stays unwritten in the model: §19.2's Linux
        // rule is about the field being declared, not about its value, and
        // the default it would take depends on the guest family.
        assert_eq!(vm.logins[0].elevated, None);
        assert_eq!(vm.logins[1].elevated, Some(false));
        assert!(vm.logins[1].password.is_some());

        let container = &lf.lab.containers[0];
        assert_eq!(container.logins.len(), 1);
        assert_eq!(container.logins[0].user, "dev");
        assert!(container.logins[0].password.is_none());
        assert_eq!(container.logins[0].default, None);
    }

    /// §19.2: "a lone `login {}` is the default implicitly, matching `@dev`'s
    /// shape" — so a single declaration never has to meet the concept.
    #[test]
    fn a_lone_login_is_the_default_without_saying_so() {
        let src = r#"import <vmlab.wcl>
lab "l" {
  vm "one" { template = "x86_64/t"  login "dev" { user = "dev" } }
  vm "two" {
    template = "x86_64/t"
    login "dev"   { user = "dev" }
    login "admin" { user = "admin" default = true }
  }
  vm "none" { template = "x86_64/t" }
}
"#;
        let lf = load_lab_source(src, "<test>", Path::new("/tmp")).unwrap();
        let vms = &lf.lab.vms;
        assert_eq!(
            default_login(&vms[0].logins).map(|l| l.label.as_str()),
            Some("dev")
        );
        assert_eq!(
            default_login(&vms[1].logins).map(|l| l.label.as_str()),
            Some("admin")
        );
        assert!(default_login(&vms[2].logins).is_none());
    }

    /// The label is what `--user` and `as_login` select a login by (§19.2),
    /// so it is required — an unlabelled `login {}` is not a nameless
    /// identity, it is a mistake.
    #[test]
    fn a_login_needs_a_label_and_a_user() {
        let src = r#"import <vmlab.wcl>
lab "l" {
  vm "a" { template = "x86_64/t"  login { user = "dev" } }
  vm "b" { template = "x86_64/t"  login "dev" { } }
}
"#;
        let err = load_lab_source(src, "<test>", Path::new("/tmp")).unwrap_err();
        let messages: Vec<&str> = err.issues.iter().map(|i| i.message.as_str()).collect();
        assert!(
            messages
                .iter()
                .any(|m| m.contains("`login` requires a name label")),
            "{messages:?}"
        );
        assert!(
            messages
                .iter()
                .any(|m| m.contains("missing required field `user`")),
            "{messages:?}"
        );
    }

    #[test]
    fn rejects_unknown_attributes() {
        let src = "import <vmlab.wcl>\nlab \"x\" {\n  vm \"a\" { template = \"x86_64/t\" bogus_attr = 1 }\n}\n";
        let err = load_lab_source(src, "<test>", Path::new("/tmp")).unwrap_err();
        assert!(
            err.issues.iter().any(|i| i.message.contains("bogus_attr")),
            "expected unknown-attribute error, got: {:?}",
            err.issues
        );
    }

    #[test]
    fn ksm_is_opt_in_per_machine() {
        let src = r#"import <vmlab.wcl>
lab "x" {
  vm "a" { template = "x86_64/t" ksm = true }
  vm "b" { template = "x86_64/t" }
  container "c" { image = "nginx" ksm = true }
  container "d" { image = "nginx" }
}"#;
        let lab = load_lab_source(src, "<test>", Path::new("/tmp"))
            .unwrap()
            .lab;
        assert!(lab.vms[0].ksm);
        assert!(!lab.vms[1].ksm);
        assert!(lab.containers[0].ksm);
        assert!(!lab.containers[1].ksm);
    }

    /// `prevent_sleep` is the VM's own runtime policy: off unless declared,
    /// and read from the VM block alone.
    #[test]
    fn prevent_sleep_is_a_vm_option_off_by_default() {
        let src = "import <vmlab.wcl>\nlab \"x\" {\n  vm \"a\" { template = \"x86_64/t\" prevent_sleep = true }\n  vm \"b\" { template = \"x86_64/t\" }\n}\n";
        let lf = load_lab_source(src, "<test>", Path::new("/tmp")).unwrap();
        assert!(lf.lab.vms[0].prevent_sleep);
        assert!(!lf.lab.vms[1].prevent_sleep);
    }

    /// A container micro-VM never sleeps — vmlab's own init is its whole
    /// userland — so `prevent_sleep` on one is refused exactly as `gui` and
    /// `nested` are: the schema does not know the field there.
    #[test]
    fn rejects_prevent_sleep_on_a_container() {
        let src = "import <vmlab.wcl>\nlab \"x\" {\n  container \"web\" { image = \"nginx\" prevent_sleep = true }\n}\n";
        let err = load_lab_source(src, "<test>", Path::new("/tmp")).unwrap_err();
        assert!(
            err.issues
                .iter()
                .any(|i| i.message.contains("prevent_sleep")),
            "expected prevent_sleep to be refused on a container, got: {:?}",
            err.issues
        );
    }

    #[test]
    fn rejects_the_removed_container_restart_field_at_its_source_line() {
        let src = "import <vmlab.wcl>\nlab \"x\" {\n  container \"web\" { image = \"nginx\" restart = \"always\" }\n}\n";
        let err = load_lab_source(src, "<test>", Path::new("/tmp")).unwrap_err();
        let restart_offset = src.find("restart =").unwrap();

        assert!(
            err.issues.iter().any(|issue| {
                issue.message.contains("restart")
                    && issue.span.is_some_and(|span| {
                        let offset = span.offset();
                        offset >= restart_offset
                            && offset < src[restart_offset..].find('\n').unwrap() + restart_offset
                    })
            }),
            "expected an unknown restart-field error on its source line, got: {:?}",
            err.issues
        );
    }

    #[test]
    fn rejects_out_of_range_mtu() {
        let src = "import <vmlab.wcl>\nlab \"x\" {\n  segment \"s\" { mtu = 100 }\n}\n";
        let err = load_lab_source(src, "<test>", Path::new("/tmp")).unwrap_err();
        assert!(
            err.issues.iter().any(|i| i.message.contains("mtu")),
            "expected mtu range error, got: {:?}",
            err.issues
        );
    }

    /// A decorator nothing declares is a typo, not an annotation WCL ignores
    /// — `@dve` for the `@dev` the schema does declare (PRD §19.1).
    #[test]
    fn rejects_an_undeclared_decorator_on_a_block() {
        let src =
            "import <vmlab.wcl>\nlab \"x\" {\n  @dve\n  vm \"a\" { template = \"x86_64/t\" }\n}\n";
        let err = load_lab_source(src, "<test>", Path::new("/tmp")).unwrap_err();
        assert!(
            err.issues
                .iter()
                .any(|i| i.message.contains("'dve'") && i.message.contains("@decorator")),
            "expected the undeclared decorator to be named, got: {:?}",
            err.issues
        );
    }

    /// The schema's own metadata decorators say where they may be written, so
    /// one of them on a lab block is an error rather than a silent no-op.
    #[test]
    fn rejects_a_schema_metadata_decorator_on_a_block() {
        let src = "import <vmlab.wcl>\nlab \"x\" {\n  @options([\"a\"])\n  vm \"a\" { template = \"x86_64/t\" }\n}\n";
        let err = load_lab_source(src, "<test>", Path::new("/tmp")).unwrap_err();
        assert!(
            err.issues
                .iter()
                .any(|i| i.message.contains("'@options'")
                    && i.message.contains("'block' position")),
            "expected a position-applicability error, got: {:?}",
            err.issues
        );
    }

    /// v0.24's lab `gpu.address` and `gpu.vulkan_icd` moved to the host
    /// config (PRD §5.2): each is refused with the words that say where,
    /// in place of the schema's unknown-field complaint, at the field.
    #[test]
    fn a_lab_gpu_address_or_vulkan_icd_is_refused_with_the_migration() {
        let src = "import <vmlab.wcl>\nlab \"x\" {\n  vm \"a\" {\n    template = \"x86_64/t\"\n    \
                   gpu {\n      mode = \"vulkan\"\n      address = \"0000:72:00.0\"\n      \
                   vulkan_icd = \"/opt/icd.json\"\n    }\n  }\n}\n";
        let err = load_lab_source(src, "<test>", Path::new("/tmp")).unwrap_err();
        let messages: Vec<&str> = err.issues.iter().map(|i| i.message.as_str()).collect();
        assert_eq!(
            messages,
            [
                "gpu `address` moved to the host config: declare \
                 `gpu \"<name>\" { address = \"0000:01:00.0\" }` in ~/.config/vmlab/config.wcl \
                 and name it here with `host_gpu = \"<name>\"` (or mark it `default = true`) (PRD §5.2)",
                "gpu `vulkan_icd` moved to the host config: declare \
                 `gpu \"<name>\" { address = \"0000:01:00.0\"  vulkan_icd = \"/usr/share/vulkan/icd.d/<driver>_icd.json\" }` \
                 in ~/.config/vmlab/config.wcl and name it here with `host_gpu = \"<name>\"` \
                 (or mark it `default = true`) (PRD §5.2)",
            ],
            "{messages:#?}"
        );
        let span = err.issues[0].span.expect("positioned");
        assert_eq!(
            &src[span.offset()..span.offset() + span.len()],
            "address = \"0000:72:00.0\""
        );
        // `host_gpu` is the field that replaced them.
        let ok = "import <vmlab.wcl>\nlab \"x\" { vm \"a\" { template = \"x86_64/t\" \
                  gpu { mode = \"vulkan\" host_gpu = \"AMD1\" } } }\n";
        let file = load_lab_source(ok, "<test>", Path::new("/tmp")).unwrap();
        let gpu = file.lab.vms[0].gpu.as_ref().unwrap();
        assert_eq!(gpu.host_gpu.as_deref(), Some("AMD1"));
    }

    #[test]
    fn zero_resources_are_rejected_before_template_resolution() {
        let src = r#"import <vmlab.wcl>
lab "l" { vm "v" { template = "x86_64/t" memory = 0 } }"#;
        let err = load_lab_source(src, "<test>", Path::new("/tmp")).unwrap_err();
        assert!(
            err.issues
                .iter()
                .any(|i| i.message.contains("`memory` must"))
        );

        let src = r#"import <vmlab.wcl>
template "t" {
  arch = "x86_64" version = "1" source "scratch" {}
  cpus = 0 memory = 0 disk = 0
  variant "small" { cpus = 0 memory = 0 }
}"#;
        let err = load_template_source(src, "<test>", Path::new("/tmp")).unwrap_err();
        for (field, count) in [("cpus", 2), ("memory", 2), ("disk", 1)] {
            let message = format!("`{field}` must be at least 1, got 0");
            let found = err.issues.iter().filter(|i| i.message == message).count();
            assert_eq!(found, count, "{:?}", err.issues);
        }
    }

    /// A template's build VM takes a `gpu {}` as a lab VM does (PRD §6.1),
    /// and a variant's replaces the template's for its own build boot, the
    /// way `nic` does; a variant declaring none inherits the template's at
    /// build time (that is `BuildSpec`'s to do — here it is simply absent).
    #[test]
    fn a_template_and_its_variants_take_a_build_gpu() {
        let src = "import <vmlab.wcl>\n\
                   template \"t\" {\n  arch = \"x86_64\"  version = \"1\"  disk = 1GiB\n  \
                   source \"scratch\" { }\n  \
                   gpu { mode = \"virgl\" }\n  \
                   variant \"plain\" { default = true }\n  \
                   variant \"win3d\" { gpu { mode = \"vulkan\" host_gpu = \"AMD1\" } }\n\
                   }\n";
        let tf = load_template_source(src, "<test>", Path::new("/tmp")).unwrap();
        let t = &tf.templates[0];
        let gpu = t.gpu.as_ref().expect("the template's gpu");
        assert_eq!((gpu.mode, gpu.host_gpu.as_deref()), (GpuMode::Virgl, None));
        assert!(t.variants[0].gpu.is_none());
        let gpu = t.variants[1].gpu.as_ref().expect("the variant's gpu");
        assert_eq!(
            (gpu.mode, gpu.host_gpu.as_deref()),
            (GpuMode::Vulkan, Some("AMD1"))
        );
    }

    /// The build VM's `gpu {}` is the same block as a lab VM's, so it is
    /// validated by the same words: a mode it does not know, and the v0.24
    /// fields that moved to the host config, are refused in a template or a
    /// variant exactly as in a vm block.
    #[test]
    fn a_template_gpu_is_checked_like_a_vms() {
        let src = "import <vmlab.wcl>\n\
                   template \"t\" {\n  arch = \"x86_64\"  version = \"1\"  disk = 1GiB\n  \
                   source \"scratch\" { }\n  \
                   gpu { mode = \"cuda\" }\n  \
                   variant \"win3d\" { gpu { mode = \"vulkan\" address = \"0000:72:00.0\" } }\n\
                   }\n";
        let err = load_template_source(src, "<test>", Path::new("/tmp")).unwrap_err();
        let messages: Vec<&str> = err.issues.iter().map(|i| i.message.as_str()).collect();
        assert!(messages.iter().any(|m| m.contains("cuda")), "{messages:#?}");
        assert!(
            messages
                .iter()
                .any(|m| m.starts_with("gpu `address` moved to the host config")),
            "{messages:#?}"
        );
    }

    /// A declared decorator's arguments are typed, so a wrong-typed or
    /// unknown one is an error — `@dev`'s own, since the schema declares it
    /// (PRD §19.1).
    #[test]
    fn rejects_wrong_typed_and_unknown_decorator_arguments() {
        let wrong_type = "import <vmlab.wcl>\nlab \"x\" {\n  @dev(default = 42)\n  vm \"a\" { template = \"x86_64/t\" }\n}\n";
        let err = load_lab_source(wrong_type, "<test>", Path::new("/tmp")).unwrap_err();
        assert!(
            err.issues
                .iter()
                .any(|i| i.message.contains("'default'") && i.message.contains("bool")),
            "expected a typed-argument error, got: {:?}",
            err.issues
        );

        let unknown_arg = "import <vmlab.wcl>\nlab \"x\" {\n  @dev(worksapce = \"./src\")\n  vm \"a\" { template = \"x86_64/t\" }\n}\n";
        let err = load_lab_source(unknown_arg, "<test>", Path::new("/tmp")).unwrap_err();
        assert!(
            err.issues
                .iter()
                .any(|i| i.message.contains("'worksapce'") && i.message.contains("not declared")),
            "expected an unknown-argument error, got: {:?}",
            err.issues
        );
    }

    /// `@applies_to` narrows a decorator to the block kinds it is meant for,
    /// and the error points at the decorator rather than at the block. `@dev`
    /// names `vm` and `container`, so it is rejected on every other kind —
    /// `nic {}` is §19.1's own example.
    #[test]
    fn rejects_a_decorator_on_a_block_kind_it_does_not_apply_to() {
        let src = "import <vmlab.wcl>\n\
                   lab \"x\" {\n  \
                     vm \"a\" { template = \"x86_64/t\"\n    \
                       @dev\n    \
                       nic { nat = true }\n  \
                     }\n\
                   }\n";
        let err = load_lab_source(src, "<test>", Path::new("/tmp")).unwrap_err();
        let use_site = src.rfind("@dev").expect("the decorator use site");
        assert!(
            err.issues.iter().any(|issue| {
                issue.message.contains("nic")
                    && issue.span.is_some_and(|span| span.offset() == use_site + 1)
            }),
            "expected a kind-applicability error spanning the decorator, got: {:?}",
            err.issues
        );
    }

    /// A decorator that is not declared `repeatable` may appear once per node,
    /// so `@dev @dev` on one machine is an error rather than a second reading
    /// of the same declaration.
    #[test]
    fn rejects_a_repeated_at_most_once_decorator() {
        let src = "import <vmlab.wcl>\n\
                   lab \"x\" {\n  \
                     @dev\n  \
                     @dev\n  \
                     vm \"a\" { template = \"x86_64/t\" }\n\
                   }\n";
        let err = load_lab_source(src, "<test>", Path::new("/tmp")).unwrap_err();
        assert!(
            err.issues
                .iter()
                .any(|i| i.message.contains("at most once")),
            "expected a cardinality error, got: {:?}",
            err.issues
        );
    }

    /// The declaration itself: `@dev` on both machine kinds, every argument
    /// optional, and the arguments landing in the model (PRD §19.1).
    #[test]
    fn dev_decorators_extract_on_both_machine_kinds() {
        let src = r#"import <vmlab.wcl>
lab "x" {
  @dev(default = true, workspace = "./src", workspace_guest = "C:\\src")
  vm "dev01" { template = "x86_64/win" }
  @dev
  container "buildbox" { image = "sdk:9.0" }
  vm "dc01" { template = "x86_64/win" }
}
"#;
        let lf = load_lab_source(src, "<test>", Path::new("/tmp")).unwrap();
        let dev01 = lf.lab.vms[0].dev.as_ref().expect("@dev on the vm");
        assert!(dev01.default);
        assert_eq!(dev01.workspace.as_deref(), Some(Path::new("./src")));
        assert_eq!(dev01.workspace_guest.as_deref(), Some("C:\\src"));
        // The span is the decorator's, so a diagnostic points at `@dev(…)`
        // rather than at the machine block around it.
        assert_eq!(dev01.span.0, src.find("@dev(").unwrap());

        // A bare `@dev` carries nothing and is still a dev machine.
        let bare = lf.lab.containers[0]
            .dev
            .as_ref()
            .expect("@dev on the container");
        assert!(!bare.default);
        assert!(bare.workspace.is_none());
        assert!(bare.workspace_guest.is_none());

        // And an undecorated machine is not one.
        assert!(lf.lab.vms[1].dev.is_none());
    }

    #[test]
    fn requires_schema_import() {
        let err = load_lab_source("lab \"x\" {}\n", "<t>", Path::new("/tmp")).unwrap_err();
        assert!(err.issues[0].message.contains("import <vmlab.wcl>"));
    }

    #[test]
    fn schema_import_must_be_a_top_level_system_declaration() {
        for source in [
            "// import <vmlab.wcl>\nlab \"x\" {}",
            "lab \"import <vmlab.wcl>\" {}",
            "lab \"x\" { import <vmlab.wcl> }",
            "import \"vmlab.wcl\"\nlab \"x\" {}",
        ] {
            let err = open(source, "<test>", None).unwrap_err();
            assert!(err.issues[0].message.contains("missing schema import"));
        }
        open("import   <vmlab.wcl>\nlab \"x\" {}", "<test>", None).unwrap();
    }

    #[test]
    fn disk_imports_stay_under_the_entry_directory() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("lab");
        let sub = root.join("parts");
        std::fs::create_dir_all(&sub).unwrap();
        let outside = dir.path().join("outside.wcl");
        std::fs::write(&outside, "// outside").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("link.wcl")).unwrap();
        let read = |path: &str| {
            let source = format!("import <vmlab.wcl>\nimport \"{path}\"\nlab \"x\" {{}}");
            open(&source, "main.wcl", Some(&root))
        };
        let part = sub.join("part.wcl");
        std::fs::write(&part, "import \"../common.wcl\"\n").unwrap();
        std::fs::write(root.join("common.wcl"), "// inside").unwrap();
        read("parts/part.wcl").unwrap();
        std::fs::write(&part, "import \"../../outside.wcl\"\n").unwrap();
        for path in [
            "../outside.wcl",
            outside.to_str().unwrap(),
            "link.wcl",
            "parts/part.wcl",
        ] {
            let err = read(path).unwrap_err();
            assert!(err.issues[0].message.contains("outside WCL import root"));
        }
    }

    #[test]
    fn template_blocks_extract() {
        let src = r#"import <vmlab.wcl>
lab "l" { vm "a" { template = "x86_64/base" } }
template "base" {
  arch    = "x86_64"
  version = "1.0"
  profile = "linux-modern"
  disk    = 20GiB
  source "iso" { url = "https://example.com/x.iso" sha256 = "00000000000000000000000000000000000000000000000000000000000000ab" }
  media { kind = "iso" from = "./unattend/" }
  provision "scripts/install.jrh" { }
}
"#;
        let lf = load_lab_source(src, "<test>", Path::new("/tmp")).unwrap();
        assert_eq!(lf.templates.len(), 1);
        let t = &lf.templates[0];
        assert_eq!(t.name, "base");
        assert_eq!(t.version, "1.0");
        assert!(matches!(
            &t.source,
            TemplateSource::Iso(ArtefactSource::Url { .. })
        ));
        assert_eq!(t.media.len(), 1);
        assert_eq!(t.provisions.len(), 1);
    }

    /// Review template-build F2: the `sha256` pins the content and nothing
    /// else about the answer, so a `url` is fetched over HTTPS only.
    #[test]
    fn a_url_source_is_https_only() {
        let load = |url: &str| {
            let src = format!(
                r#"import <vmlab.wcl>
lab "l" {{ vm "a" {{ template = "x86_64/base" }} }}
template "base" {{
  arch    = "x86_64"
  version = "1.0"
  profile = "linux-modern"
  disk    = 20GiB
  source "iso" {{ url = "{url}" sha256 = "{}" }}
}}
"#,
                "0".repeat(64)
            );
            load_lab_source(&src, "<test>", Path::new("/tmp"))
        };
        for good in ["https://example.com/x.iso", "HTTPS://example.com/x.iso"] {
            assert!(load(good).is_ok(), "`{good}` must validate");
        }
        for bad in [
            "http://example.com/x.iso",
            "ftp://example.com/x.iso",
            "file:///etc/passwd",
            "example.com/x.iso",
        ] {
            let err = match load(bad) {
                Ok(_) => panic!("`{bad}` must not validate"),
                Err(e) => e,
            };
            assert!(
                err.issues.iter().any(|i| i.message.contains("https://")),
                "{bad}: {:?}",
                err.issues.iter().map(|i| &i.message).collect::<Vec<_>>()
            );
        }
        // Review config-2 N30: the message names the scheme, never the URL.
        let err = match load("http://user:hunter2@example.com/x.iso?sig=t0ken") {
            Ok(_) => panic!("a plain HTTP URL must not validate"),
            Err(e) => e,
        };
        let messages: Vec<_> = err.issues.iter().map(|i| &i.message).collect();
        assert!(
            messages.iter().any(|m| m.contains("the scheme `http`")),
            "{messages:?}"
        );
        for secret in ["hunter2", "t0ken", "example.com"] {
            assert!(!messages.iter().any(|m| m.contains(secret)), "{messages:?}");
        }
    }

    /// Review F15: the artefact cache names its files by this value, so it
    /// must be a digest and nothing else.
    #[test]
    fn a_url_source_needs_a_64_digit_hex_sha256() {
        let load = |sha256: &str| {
            let src = format!(
                r#"import <vmlab.wcl>
lab "l" {{ vm "a" {{ template = "x86_64/base" }} }}
template "base" {{
  arch    = "x86_64"
  version = "1.0"
  profile = "linux-modern"
  disk    = 20GiB
  source "iso" {{ url = "https://example.com/x.iso" sha256 = "{sha256}" }}
}}
"#
            );
            load_lab_source(&src, "<test>", Path::new("/tmp"))
        };
        for bad in ["../x", "abc123", &"g".repeat(64), &"a".repeat(65)] {
            let err = match load(bad) {
                Ok(_) => panic!("`{bad}` must not validate"),
                Err(e) => e,
            };
            assert!(
                err.issues
                    .iter()
                    .any(|i| i.message.contains("64 hex digits")),
                "{bad}: {:?}",
                err.issues.iter().map(|i| &i.message).collect::<Vec<_>>()
            );
        }
        // Either case is a digest. The model holds it in lower case.
        let lf = load(&"AB".repeat(32)).unwrap();
        match &lf.templates[0].source {
            TemplateSource::Iso(ArtefactSource::Url { sha256, .. }) => {
                assert_eq!(sha256, &"ab".repeat(32));
            }
            other => panic!("{other:?}"),
        }
    }

    /// Every shipped example template's `vmlab.wcl` must parse (keeps the
    /// examples/templates/ definitions honest, like the Jarrah script test).
    #[test]
    fn shipped_example_templates_parse() {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/examples/templates");
        let mut checked = 0usize;
        for entry in std::fs::read_dir(root).unwrap() {
            let dir = entry.unwrap().path();
            let wcl = dir.join("vmlab.wcl");
            if !wcl.is_file() {
                continue;
            }
            let src = std::fs::read_to_string(&wcl).unwrap();
            let tf = load_template_source(&src, "vmlab.wcl", &dir)
                .unwrap_or_else(|e| panic!("{}: {e:?}", wcl.display()));
            assert!(!tf.templates.is_empty(), "{}: no templates", wcl.display());
            checked += 1;
        }
        assert!(checked >= 4, "expected example templates, found {checked}");
    }

    /// Every shipped example **lab** must parse into the typed model, for the
    /// same reason: an example nobody can run is documentation that lies.
    ///
    /// This is the parse half only — resolving a `template` needs a store,
    /// which a unit test has no business having. The Jarrah half of the same
    /// promise is `scripting::example_tests::shipped_examples_compile`.
    #[test]
    fn shipped_example_labs_parse() {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/examples");
        let mut checked = 0usize;
        for entry in std::fs::read_dir(root).unwrap() {
            let dir = entry.unwrap().path();
            let wcl = dir.join(crate::paths::LAB_FILE);
            if !wcl.is_file() {
                continue;
            }
            let src = std::fs::read_to_string(&wcl).unwrap();
            let lf = load_lab_source(&src, "vmlab.wcl", &dir)
                .unwrap_or_else(|e| panic!("{}: {e:?}", wcl.display()));
            assert!(
                !lf.lab.name.is_empty(),
                "{}: the lab has no name",
                wcl.display()
            );
            checked += 1;
        }
        assert!(checked >= 6, "expected example labs, found {checked}");
    }

    /// The §19.8 worked example carries the declarations it exists to
    /// demonstrate: a `@dev` machine with a workspace and a `login {}` its
    /// provisioning writes into.
    #[test]
    fn the_worked_example_declares_a_dev_machine() {
        let dir = std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/examples"))
            .join("dev-container");
        let src = std::fs::read_to_string(dir.join(crate::paths::LAB_FILE)).unwrap();
        let lab = load_lab_source(&src, "vmlab.wcl", &dir).unwrap().lab;

        let m = lab
            .machine("dev01")
            .expect("dev-container declares no machine `dev01`");
        let dev = m.dev().expect("dev-container/dev01 carries no @dev");
        assert!(
            dev.workspace.is_some(),
            "a worked example without a workspace demonstrates half of §19"
        );
        // The identity the provisioning lands as — without it the provision
        // runs as the machine and §19.8's guarantee is untested.
        assert!(
            m.logins().iter().any(|l| l.label == "dev"),
            "dev-container/dev01 declares no `dev` login"
        );
    }

    const DIGEST_LAB: &str = r#"import <vmlab.wcl>

lab "web" {
  segment "lan" { subnet = "10.70.0.0/24" }
  vm "web" {
    template  = "x86_64/linux-modern"
    qemu_args = ["-no-hpet"]
    nic { segment = "lan" }
  }
}
"#;

    fn digest_of(source: &str) -> String {
        digest(&load_lab_source(source, "<test>", Path::new("/tmp")).unwrap())
    }

    /// The digest is a pure function of the file: a daemon and the CLI that
    /// load the same bytes agree on it.
    #[test]
    fn the_same_lab_file_digests_the_same() {
        assert_eq!(digest_of(DIGEST_LAB), digest_of(DIGEST_LAB));
    }

    /// A comment moves every span after it but declares nothing, so `up`
    /// does not replace a daemon over it.
    #[test]
    fn a_comment_does_not_change_the_digest() {
        let commented = DIGEST_LAB.replace(
            "lab \"web\" {",
            "// a note that shifts every byte offset below it\nlab \"web\" {",
        );
        assert_eq!(digest_of(DIGEST_LAB), digest_of(&commented));
    }

    /// Both edits from the reported bug — a VM's template and its
    /// `qemu_args` — are a configuration a daemon loaded earlier no longer
    /// matches.
    #[test]
    fn an_edited_declaration_changes_the_digest() {
        let template = DIGEST_LAB.replace("x86_64/linux-modern", "x86_64/linux-other");
        let args = DIGEST_LAB.replace("-no-hpet", "-no-reboot");
        assert_ne!(digest_of(DIGEST_LAB), digest_of(&template));
        assert_ne!(digest_of(DIGEST_LAB), digest_of(&args));
    }

    #[test]
    fn a_string_that_looks_like_a_span_still_counts() {
        let first = DIGEST_LAB.replace("-no-hpet", "span: (1, 2)");
        let second = DIGEST_LAB.replace("-no-hpet", "span: (3, 4)");
        assert_ne!(digest_of(&first), digest_of(&second));
    }

    /// A load error renders against the source too (config review F5): the
    /// line of a mistake in a `login` block holds its password.
    #[test]
    fn a_load_error_does_not_show_a_secret_value() {
        let source = r#"import <vmlab.wcl>
lab "l" {
  vm "a" {
    template = "x86_64/t"
    login "dev" { user = "dev" password = "hunter2-login" elevated = "yes" }
  }
}
"#;
        let err = load_lab_source(source, "<test>", &std::env::temp_dir())
            .expect_err("`elevated` is not a bool");
        assert!(err.issues.iter().any(|i| i.span.is_some()), "{err:?}");
        let shown = format!("{:?}", miette::Report::new(err));
        assert!(shown.contains("elevated"), "{shown}");
        assert!(!shown.contains("hunter2-login"), "{shown}");
    }

    /// A field the schema does not know is reported with a label on that
    /// field (config review 2, F27): a `password` written `passwd` is such a
    /// field, and a `secret` written `secrt` leaves a `value` nothing marks.
    #[test]
    fn a_mistyped_field_name_does_not_show_a_secret_value() {
        let source = r#"import <vmlab.wcl>
lab "l" {
  vm "a" {
    template = "x86_64/t"
    login "dev" { user = "dev" passwd = "hunter2-login" }
    playbook "pb" {
      play = "base"
      var "token" { value = "hunter2-var" secrt = true }
      var "domain" { value = "plain-var" }
    }
  }
}
"#;
        let err = load_lab_source(source, "<test>", &std::env::temp_dir())
            .expect_err("`passwd` and `secrt` are not fields");
        assert!(err.issues.iter().any(|i| i.span.is_some()), "{err:?}");
        let shown = format!("{:?}", miette::Report::new(err));
        // Which field it was is still in the excerpt.
        assert!(shown.contains("passwd"), "{shown}");
        assert!(shown.contains("secrt"), "{shown}");
        assert!(!shown.contains("hunter2-login"), "{shown}");
        assert!(!shown.contains("hunter2-var"), "{shown}");
    }

    #[test]
    fn redaction_stars_a_field_the_schema_does_not_know() {
        let source = r#"import <vmlab.wcl>
lab "l" {
  vm "a" {
    template = "x86_64/t"
    login "dev" { user = "dev" passwd = "pässwörd=1" }
    playbook "pb" {
      var "a" { value = "s3cret" secrt = true }
      var "b" { value = "plain" }
    }
  }
}
"#;
        let out = redacted(source);
        assert_eq!(out.len(), source.len());
        for secret in ["pässwörd", "s3cret"] {
            assert!(!out.contains(secret), "{out}");
        }
        for kept in [
            r#"user = "dev" passwd = *"#,
            r#"var "a" { value = *"#,
            r#"var "b" { value = "plain" }"#,
            r#"template = "x86_64/t""#,
        ] {
            assert!(out.contains(kept), "{kept}: {out}");
        }
    }

    fn redacted(source: &str) -> String {
        let doc = open(source, "<test>", None).expect("the source parses");
        redacted_source(&doc)
    }

    #[test]
    fn redaction_stars_the_value_and_keeps_every_offset() {
        let source = r#"import <vmlab.wcl>
lab "l" {
  vm "a" {
    template = "x86_64/t"
    login "dev" { user = "dév" password = "pässwörd=1" }
    playbook "pb" {
      var "a" { value = "s3cret" secret = true }
      var "b" { secret = true value = "also=s3cret" }
      var "c" { value = "shown" secret = false }
      var "d" { value = "plain" }
    }
  }
}
"#;
        let out = redacted(source);
        assert_eq!(out.len(), source.len());
        let lines = |s: &str| s.match_indices('\n').map(|(i, _)| i).collect::<Vec<_>>();
        assert_eq!(lines(&out), lines(source));
        for secret in ["pässwörd", "s3cret"] {
            assert!(!out.contains(secret), "{out}");
        }
        for kept in [
            r#"user = "dév" password = *"#,
            r#"var "a" { value = *"#,
            "secret = true value = *",
            r#"value = "shown" secret = false"#,
            r#"value = "plain""#,
        ] {
            assert!(out.contains(kept), "{kept}: {out}");
        }
    }

    /// Review config-2 N30: a `url` in an excerpt keeps its scheme, host and
    /// path, and loses its user information, query and fragment.
    #[test]
    fn redaction_stars_the_credentials_of_a_url() {
        let source = r#"import <vmlab.wcl>
lab "l" { vm "a" { template = "x86_64/base" } }
template "base" {
  arch    = "x86_64"
  version = "1.0"
  profile = "linux-modern"
  disk    = 20GiB
  source "iso" { url = "http://üser:hunter2@example.com/x.iso?sig=t0ken#frag" sha256 = "abc" }
}
"#;
        let out = redacted(source);
        assert_eq!(out.len(), source.len());
        for secret in ["üser", "hunter2", "t0ken", "frag"] {
            assert!(!out.contains(secret), "{out}");
        }
        assert!(out.contains(r#"url = "http://"#), "{out}");
        assert!(out.contains(r#"@example.com/x.iso?"#), "{out}");
        assert!(out.contains(r#"" sha256 = "abc""#), "{out}");
    }

    #[test]
    fn url_secrets_leave_a_plain_url_alone() {
        assert!(url_secrets(r#""https://example.com/a@b/x.iso""#).is_empty());
        assert_eq!(url_secrets(r#""u:p@h/x""#), vec![(1, 4)]);
        assert_eq!(url_secrets(r#""https://h/x?k""#), vec![(13, 14)]);
        assert!(url_secrets("\"").is_empty());
    }

    #[test]
    fn a_source_that_does_not_parse_is_blanked_whole() {
        let source = "import <vmlab.wcl>\nlab \"l\" { password = \"hunter2\"\n";
        let out = diagnostic_source(source, "<test>", &std::env::temp_dir());
        assert_eq!(out.len(), source.len());
        assert!(out.chars().all(|c| c == ' ' || c == '\n'), "{out}");
        assert_eq!(out.matches('\n').count(), 2);
    }

    /// A lab file that imports `inc.wcl`, which declares a template with a
    /// mistake and a password, far past the length of the lab file.
    fn lab_with_a_faulty_import(root: &Path) -> String {
        let pad = "// pad pad pad pad pad pad pad pad pad pad\n".repeat(40);
        std::fs::write(
            root.join("inc.wcl"),
            format!(
                "import <vmlab.wcl>\n{pad}template \"t\" {{ arch = \"bogus\" version = \"1\" source \"scratch\" {{ }} login \"d\" {{ user = \"u\" password = \"hunter2-import\" }} }}\n"
            ),
        )
        .unwrap();
        format!(
            "import <vmlab.wcl>\nimport \"inc.wcl\"\nlab \"l\" {{ vm \"a\" {{ template = \"x86_64/t\" login \"d\" {{ user = \"u\" password = \"hunter2-main\" }} }} }}\n// {}\n",
            "\u{e9}".repeat(20)
        )
    }

    /// Review finding F18: an issue in an imported file carries offsets of
    /// that file. Every issue must be inside the text of the file it names.
    #[test]
    fn an_issue_in_an_imported_lab_file_is_placed_in_that_file() {
        let root = tempfile::tempdir().unwrap();
        let src = lab_with_a_faulty_import(root.path());
        let err = load_lab_source(&src, "vmlab.wcl", root.path()).unwrap_err();
        assert!(!err.issues.is_empty());
        for issue in &err.issues {
            let Some(span) = issue.span else { continue };
            let text = match &issue.origin {
                Some(origin) => origin.inner().as_str(),
                None => err.src.inner().as_str(),
            };
            assert!(
                span.offset() + span.len() <= text.len(),
                "{} at {span:?} is outside its file of {} bytes",
                issue.message,
                text.len()
            );
        }
        let bogus = err
            .issues
            .iter()
            .find(|i| i.message.contains("bogus"))
            .expect("the mistake in the imported file is reported");
        let origin = bogus.origin.as_ref().expect("placed in the imported file");
        assert!(origin.name().ends_with("inc.wcl"), "{}", origin.name());
        let span = bogus.span.expect("positioned");
        assert!(
            origin.inner()[span.offset()..].starts_with("arch = "),
            "{:?}",
            &origin.inner()[span.offset()..]
        );
        // The report shows the imported file, and no password of either file.
        let report = format!("{:?}", miette::Report::new(err));
        assert!(report.contains("inc.wcl"), "{report}");
        assert!(report.contains("arch = \"bogus\""), "{report}");
        assert!(!report.contains("OutOfBounds"), "{report}");
        assert!(!report.contains("hunter2"), "{report}");
    }

    /// The same for an issue a later pass raises from a span the model kept:
    /// the validation pass reports against a second open of the lab file.
    #[test]
    fn a_span_the_model_kept_from_an_imported_file_is_placed_in_that_file() {
        let root = tempfile::tempdir().unwrap();
        let src = lab_with_a_faulty_import(root.path());
        let inc = root.path().join("inc.wcl");
        let fixed = std::fs::read_to_string(&inc)
            .unwrap()
            .replace("bogus", "x86_64");
        std::fs::write(&inc, &fixed).unwrap();
        let lab = load_lab_source(&src, "vmlab.wcl", root.path()).expect("loads");
        let template = lab.templates.first().expect("the imported template");
        let issues = vec![
            Issue::at(template.span, "about the template"),
            Issue::at(lab.lab.span, "about the lab"),
        ];
        let err = diagnostic(&src, "vmlab.wcl", root.path(), issues);
        let origin = err.issues[0].origin.as_ref().expect("in the imported file");
        assert!(origin.name().ends_with("inc.wcl"), "{}", origin.name());
        let span = err.issues[0].span.expect("positioned");
        assert_eq!(span.offset(), fixed.find("template \"t\"").unwrap());
        assert!(!origin.inner().contains("hunter2"), "{}", origin.inner());
        // An issue in the top file stays where it was.
        assert!(err.issues[1].origin.is_none());
        let span = err.issues[1].span.expect("positioned");
        assert_eq!(span.offset(), src.find("lab \"l\"").unwrap());
    }

    #[test]
    fn a_lab_file_that_is_too_large_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join(crate::paths::LAB_FILE);
        let file = std::fs::File::create(&path).unwrap();
        file.set_len(super::LARGEST + 1).unwrap();
        let error = super::load_lab_root(root.path()).unwrap_err().report();
        assert!(error.contains("16 MiB"), "{error}");
        let text = "import <vmlab.wcl>\nlab \"a\" {}\nimport \"./b.wcl\"\n";
        std::fs::write(&path, text).unwrap();
        let file = std::fs::File::create(root.path().join("b.wcl")).unwrap();
        file.set_len(super::LARGEST + 1).unwrap();
        let error = super::load_lab_root(root.path()).unwrap_err().report();
        assert!(error.contains("16 MiB"), "{error}");
    }
}
