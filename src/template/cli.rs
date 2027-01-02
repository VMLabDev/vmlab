//! `vmlab template ...` — store management, builds, OCI distribution (PRD
//! §6, §12), as a client of the supervisor.
//!
//! Nothing here opens the template store or dials a registry. PRD §3 gives
//! the supervisor "serialised writes to the template store (pulls, builds,
//! imports …)", so every verb below is a request over the supervisor socket
//! and this file is presentation: parse the flags, ask, render the answer.
//! That is what makes a build started from a terminal visible to the console
//! and stoppable from either, instead of the two surfaces each running their
//! own copy.
//!
//! Reading the caller's own surroundings stays here, because only the caller
//! has them: which lab file the shell is standing in, and the git `origin` a
//! pushed package should be linked to.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::mpsc;

use crate::cli::daemon::{abs_path, ensure_supervisor, remote};
use crate::proto::WireRequest;
use crate::proto::client::SupClient;
use crate::proto::{Event, SupRequest};
use crate::template::catalog::CatalogSearch;
use crate::template::registries::RegistryEntry;
use crate::template::store_view::{
    ForgottenUses, InstalledVersion, NeededVersion, PrunePlan, PushStarted, RunningOp, ScannedUses,
    StoreEntry, StoredVersion, TemplateScript, TemplateScripts, TemplateUse,
};

/// The two fields a build needs from `template.list`: which templates the
/// file declares, and how each is addressed.
#[derive(serde::Deserialize)]
struct DeclaredTemplate {
    arch: String,
    name: String,
}

#[derive(clap::Subcommand)]
pub enum TemplateCmd {
    /// Build templates defined in a lab/template file
    Build {
        /// File containing `template {}` blocks (default: ./vmlab.wcl)
        #[arg(short, long)]
        file: Option<PathBuf>,
        /// Build only the named template (default: all in the file);
        /// `<name>@<version>` is the same as `--version`
        name: Option<String>,
        /// Pin an explicit version instead of auto-incrementing (requires a
        /// single target template); with `--variant`, the installed version
        /// to build the variants onto
        #[arg(long)]
        version: Option<String>,
        /// Build or rebuild only these variants, comma-separated, onto the
        /// newest installed version (or the pinned one), leaving the base and
        /// every other variant as they are
        #[arg(long, value_delimiter = ',', value_name = "VARIANT")]
        variant: Vec<String>,
    },
    /// Stop a build or push running for a template — one this terminal
    /// started, or one the console did
    Stop {
        /// Template name, as the file declares it
        name: String,
        /// Architecture, when the name is declared for more than one
        #[arg(long)]
        arch: Option<String>,
    },
    /// Show running builds and pushes, with the `<lab>/<vm>` reference
    /// that reaches a build's VM (`vmlab vm screenshot`, `vmlab console`,
    /// `vmlab vm sendkeys`)
    Status {
        /// Emit a JSON array instead of a table
        #[arg(long)]
        json: bool,
    },
    /// List templates in the store
    List {
        /// Emit a JSON array instead of a table
        #[arg(long)]
        json: bool,
        /// Also check each template's registry to show whether it's uploaded
        /// (adds a REMOTE column: yes/no/local). Requires network access.
        #[arg(long)]
        remote: bool,
    },
    /// Search a registry for published templates (name substring + arch filter)
    Search {
        /// Case-insensitive substring to match the template name (default: all)
        query: Option<String>,
        /// Registry namespace to search (default: the vmlab registry)
        #[arg(long)]
        registry: Option<String>,
        /// Only show templates that have this arch
        #[arg(long)]
        arch: Option<String>,
        /// Search VM templates or container images
        #[arg(long, value_enum, default_value_t = CatalogKind::Vm)]
        kind: CatalogKind,
        /// Emit a JSON array instead of a table
        #[arg(long)]
        json: bool,
    },
    /// Remove a template version (`<arch>/<name>@<version>`) with all its
    /// variants, or one variant (`…#<variant>`)
    Rm {
        reference: String,
        /// Remove even if it backs existing clones
        #[arg(long)]
        force: bool,
        /// With `--force`, also when this account needs it. The refusal
        /// names the accounts.
        #[arg(long, value_name = "ACCOUNT", requires = "force")]
        used_by: Vec<String>,
    },
    /// List the templates that disks of your labs need, also of stopped labs
    Uses {
        /// Emit a JSON array instead of a table
        #[arg(long)]
        json: bool,
        /// Drop what the lab in this folder needs, after you deleted the
        /// folder. Not for a folder that you moved
        #[arg(long, value_name = "LAB FOLDER", conflicts_with = "json")]
        forget: Option<PathBuf>,
        /// Find the labs below this folder, and then ask whether to drop the
        /// reason "moved", which a move to the shared store leaves
        #[arg(long, value_name = "FOLDER", conflicts_with_all = ["json", "forget"])]
        scan: Option<PathBuf>,
        /// With `--scan`, drop it without a question
        #[arg(long, requires = "scan")]
        yes: bool,
    },
    /// Prune superseded builds, keeping the latest usable builds. Dry-run
    /// unless `--yes`; builds still backing a clone are skipped unless `--force`.
    Clean {
        /// Limit to a family: `<arch>/<name>`, `<arch>/` (all names in an arch),
        /// or `<name>` (that name in any arch). Default: every template.
        filter: Option<String>,
        /// Most-recent usable builds to keep per template (by version order)
        #[arg(long, default_value_t = 1)]
        keep: usize,
        /// Actually delete; without this, only prints what would be removed
        #[arg(long, short = 'y')]
        yes: bool,
        /// Also remove builds that still back existing clones
        #[arg(long)]
        force: bool,
    },
    /// Export a template to a portable archive
    Export {
        reference: String,
        /// Output archive path (.tar.zst)
        out: PathBuf,
    },
    /// Import a template from an archive
    Import {
        archive: PathBuf,
        /// Overwrite an existing version
        #[arg(long)]
        overwrite: bool,
        /// Accept embedded host-side scripts from this archive
        #[arg(long)]
        trust_scripts: bool,
    },
    /// Show the first-boot scripts of a template that another member put into
    /// the shared store, and agree to run them on this computer as your account
    Trust {
        /// `<arch>/<name>[@<version>]`
        reference: String,
        /// Agree without a question
        #[arg(long, short = 'y')]
        yes: bool,
    },
    /// Push a template to an OCI registry
    Push {
        /// Local template `<arch>/<name>[@<version>]`
        reference: String,
        /// Registry repo, e.g. ghcr.io/owner/name. Defaults to the template's
        /// own `registry` field when omitted.
        target: Option<String>,
        /// Source repository URL to link the package to (e.g.
        /// https://github.com/owner/repo). Defaults to the git `origin`
        /// remote of the current directory when it resolves to a web URL.
        #[arg(long)]
        source: Option<String>,
        /// Publish as a pre-release: move `latest-prerelease` instead of
        /// `latest`.
        #[arg(long)]
        prerelease: bool,
        /// Allow the moving tag to drop architectures absent from this version.
        #[arg(long)]
        allow_arch_removal: bool,
        /// Speed limit of this push, a rate per second such as `50Mbit` or
        /// `6MiB` (a bare number is bits). Default: the host's
        /// `oci_upload_limit`, else no limit.
        #[arg(long, value_name = "RATE", value_parser = crate::config::rate::parse)]
        limit: Option<u64>,
    },
    /// Pull a template from an OCI registry, with its default variant
    Pull {
        /// Registry reference, e.g. ghcr.io/owner/name:version; `#<variant>`
        /// also pulls that variant
        target: String,
        /// Architecture to pull (required for multi-arch indexes)
        #[arg(long)]
        arch: Option<String>,
        /// Overwrite an existing version in the store
        #[arg(long)]
        overwrite: bool,
        /// Pull every variant, not just the default and the one named
        #[arg(long)]
        all_variants: bool,
    },
    /// Log in to an OCI registry
    #[command(group(clap::ArgGroup::new("secret").required(true).args(["password", "password_stdin"])))]
    Login {
        registry: String,
        #[arg(short, long)]
        username: String,
        /// The password or token. Every local user can read a command line
        /// while it runs, and the shell keeps it in its history: prefer
        /// `--password-stdin`.
        #[arg(short, long)]
        password: Option<String>,
        /// Read the password or token from standard input (one trailing
        /// newline is dropped)
        #[arg(long)]
        password_stdin: bool,
    },
    /// Manage OCI namespaces shared by CLI and web search
    Registry {
        #[command(subcommand)]
        command: RegistryCmd,
    },
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub enum CatalogKind {
    Vm,
    Container,
}

#[derive(clap::Subcommand)]
pub enum RegistryCmd {
    /// List configured registry namespaces
    List {
        #[arg(long)]
        json: bool,
    },
    /// Add or update a searchable namespace
    Add {
        namespace: String,
        #[arg(long, value_enum, default_value_t = super::registries::RegistryUse::Both)]
        use_for: super::registries::RegistryUse,
    },
    /// Remove a searchable namespace
    Remove { namespace: String },
}

/// Send one request and decode its answer into the view the supervisor
/// promised.
///
/// Decoding rather than indexing is what keeps the two halves of `store.*`
/// honest: a field renamed on one side stops the other compiling, where
/// `v["freed"].as_u64().unwrap_or(0)` would have printed a confident zero.
async fn ask<T: DeserializeOwned>(sup: &SupClient, req: SupRequest) -> Result<T> {
    let cmd = req.cmd();
    let answer = sup.send(req).await.map_err(remote)?;
    serde_json::from_value(answer).with_context(|| {
        format!("the supervisor answered `{cmd}` in a shape this build cannot read")
    })
}

pub fn cmd_template(cmd: TemplateCmd) -> Result<()> {
    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(async {
        let sup = ensure_supervisor().await?;
        match cmd {
            TemplateCmd::Build {
                file,
                name,
                version,
                variant,
            } => build(&sup, file, name, version, variant).await,
            TemplateCmd::Stop { name, arch } => stop(&sup, name, arch).await,
            TemplateCmd::List { json, remote } => list(&sup, json, remote).await,
            TemplateCmd::Status { json } => status(&sup, json).await,
            TemplateCmd::Search {
                query,
                registry,
                arch,
                kind,
                json,
            } => search(&sup, query, registry, arch, kind, json).await,
            TemplateCmd::Rm {
                reference,
                force,
                used_by,
            } => rm(&sup, reference, force, used_by).await,
            TemplateCmd::Uses {
                forget: Some(lab), ..
            } => forget_uses(&sup, lab).await,
            TemplateCmd::Uses {
                scan: Some(folder),
                yes,
                ..
            } => scan_uses(&sup, folder, yes).await,
            TemplateCmd::Uses { json, .. } => uses(&sup, json).await,
            TemplateCmd::Clean {
                filter,
                keep,
                yes,
                force,
            } => clean(&sup, filter, keep, yes, force).await,
            TemplateCmd::Export { reference, out } => export(&sup, reference, out).await,
            TemplateCmd::Import {
                archive,
                overwrite,
                trust_scripts,
            } => import(&sup, archive, overwrite, trust_scripts).await,
            TemplateCmd::Trust { reference, yes } => trust(&sup, reference, yes).await,
            TemplateCmd::Push {
                reference,
                target,
                source,
                prerelease,
                allow_arch_removal,
                limit,
            } => {
                push(
                    &sup,
                    reference,
                    target,
                    source,
                    prerelease,
                    allow_arch_removal,
                    limit,
                )
                .await
            }
            TemplateCmd::Pull {
                target,
                arch,
                overwrite,
                all_variants,
            } => pull(&sup, target, arch, overwrite, all_variants).await,
            TemplateCmd::Login {
                registry,
                username,
                password,
                password_stdin,
            } => {
                let password = login_password(password, password_stdin, std::io::stdin().lock())?;
                login(&sup, registry, username, password).await
            }
            TemplateCmd::Registry { command } => registry_command(&sup, command).await,
        }
    })
}

// ---------------------------------------------------------------------------
// Long-running operations
// ---------------------------------------------------------------------------

/// How far a followed operation got.
#[derive(Debug)]
enum OpOutcome {
    Done,
    Failed(String),
    Cancelled,
}

impl OpOutcome {
    /// The verb's result: `what` names the operation for the error message
    /// ("building x86_64/base", "pushing to registry").
    fn into_result(self, what: &str) -> Result<()> {
        match self {
            OpOutcome::Done => Ok(()),
            OpOutcome::Cancelled => bail!("{what}: cancelled"),
            OpOutcome::Failed(e) => bail!("{what}: {e}"),
        }
    }
}

/// Follow one template operation to its end, printing its log as it arrives.
///
/// This is the same `template.op.*` stream the console renders, which is the
/// point: there is one progress mechanism, and a terminal reads it as text
/// where a browser draws it.
///
/// `stop` is what an interrupt sends. The operation is then followed to its
/// end anyway, so the supervisor has finished clearing up before this process
/// exits — and because tokio's handler has replaced SIGINT's default, a second
/// interrupt has to be honoured here or an upload that will not die leaves the
/// user with no way out.
async fn follow_op(
    sup: &SupClient,
    events: &mut mpsc::Receiver<Event>,
    lab: &str,
    arch: &str,
    template: &str,
    stop: SupRequest,
) -> Result<OpOutcome> {
    let mut interrupt = Box::pin(tokio::signal::ctrl_c());
    let mut stopping = false;
    loop {
        tokio::select! {
            _ = &mut interrupt => {
                if stopping {
                    bail!("interrupted a second time — {arch}/{template} may still be stopping");
                }
                stopping = true;
                eprintln!("interrupted — stopping {arch}/{template}");
                let _ = sup.send(stop.clone()).await;
                interrupt = Box::pin(tokio::signal::ctrl_c());
            }
            received = events.recv() => {
                let Some(ev) = received else {
                    bail!("lost the supervisor connection while it was running");
                };
                if ev.lab != lab
                    || ev.data["arch"] != *arch
                    || ev.data["template"] != *template
                {
                    continue;
                }
                match ev.event.as_str() {
                    "template.op.log" => {
                        if let Some(line) = ev.data["line"].as_str() {
                            println!("{}", crate::cli::text::report(line));
                        }
                    }
                    "template.op.console" if ev.data["gui"] == true => {
                        if let Some((build_lab, vm)) = ev.data["machine"].as_str()
                            .and_then(|reference| reference.split_once('/'))
                            && let Ok(hypervisor) =
                                serde_json::from_value(ev.data["hypervisor"].clone())
                            && let Err(error) = crate::viewer::open_for(build_lab, vm, hypervisor)
                        {
                            eprintln!("gui: could not open the viewer for {build_lab}/{vm}: {error:#}");
                        }
                    }
                    "template.op.done" => return Ok(OpOutcome::Done),
                    "template.op.cancelled" => return Ok(OpOutcome::Cancelled),
                    "template.op.error" => {
                        return Ok(OpOutcome::Failed(
                            ev.data["error"].as_str().unwrap_or("failed").to_string(),
                        ));
                    }
                    _ => {}
                }
            }
        }
    }
}

/// The lab the shell is standing in, or the empty lab when it is not in one.
fn lab_here() -> String {
    crate::cli::lab::lab_root_here()
        .ok()
        .map(|root| lab_of(&root))
        .unwrap_or_default()
}

/// The lab a template file belongs to, so its build is filed where a console
/// watching that lab will see it. A file that declares no lab — a bare
/// template file — belongs to the store, spelled as the empty lab.
fn lab_of(root: &Path) -> String {
    if let Some(lab) = crate::cli::lab::lab_of_client() {
        return lab.name.clone();
    }
    crate::instance::load(root)
        .map(|f| f.lab.name)
        .unwrap_or_default()
}

// Report only files the selected builds use, once across all targets.
// The supervisor remains responsible for errors in the build inputs.
fn build_script_warnings(
    root: &Path,
    path: &Path,
    targets: &[DeclaredTemplate],
    variants: Option<&[String]>,
) -> Vec<String> {
    let mut lines = Vec::new();
    let warnings = crate::scripting::files::Warnings::default();
    let mut check = |script: &Path| {
        if super::build::assets::file(root, "script", script).is_ok()
            && let Some(line) = warnings.message(&root.join(script))
        {
            lines.push(line);
        }
    };
    let Ok(defs) = crate::supervisor::templates::load_defs(root, Some(path)) else {
        return lines;
    };
    for def in defs {
        if !targets
            .iter()
            .any(|t| t.arch == def.arch && t.name == def.name)
        {
            continue;
        }
        if variants.is_none() {
            for p in &def.provisions {
                check(&p.script);
            }
            if def.variants.is_empty()
                && let Some(path) = &def.first_boot
            {
                check(path);
            }
        }
        for v in &def.variants {
            if variants.is_some_and(|names| !names.contains(&v.name)) {
                continue;
            }
            for p in &v.provisions {
                check(&p.script);
            }
            if let Some(path) = v.first_boot.as_ref().or(def.first_boot.as_ref()) {
                check(path);
            }
        }
    }
    lines
}

async fn build(
    sup: &SupClient,
    file: Option<PathBuf>,
    only: Option<String>,
    version: Option<String>,
    variants: Vec<String>,
) -> Result<()> {
    let (only, version) = split_build_target(only, version)?;
    if !variants.is_empty() && only.is_none() {
        bail!(
            "--variant needs the template it belongs to: `vmlab template build <name> --variant …`"
        );
    }
    let variants = (!variants.is_empty()).then_some(variants);
    let cwd = std::env::current_dir()?;
    let path = match file {
        // Absolutize: a bare `-f vmlab.wcl` has an EMPTY parent(), which used
        // to silently break every root-relative resolution (media, scripts,
        // playbooks) once the build ran from its work dir.
        Some(p) if p.is_relative() => cwd.join(p),
        Some(p) => p,
        None => crate::cli::lab::lab_root_here()?.join(crate::paths::LAB_FILE),
    };
    let root = path.parent().unwrap_or(&cwd).to_path_buf();
    let lab = lab_of(&root);

    let declared: Vec<DeclaredTemplate> = ask(
        sup,
        SupRequest::TemplateList {
            lab: lab.clone(),
            root: root.clone(),
            file: Some(path.clone()),
        },
    )
    .await?;
    if declared.is_empty() {
        bail!("no `template {{}}` blocks in {}", path.display());
    }
    crate::wsl::words::say_if_on_windows_drive(&root).await;
    let targets: Vec<DeclaredTemplate> = declared
        .into_iter()
        .filter(|t| only.as_deref().is_none_or(|n| n == t.name))
        .collect();
    if targets.is_empty() {
        bail!(
            "no template named \"{}\" in {}",
            only.unwrap_or_default(),
            path.display()
        );
    }
    if version.is_some() && targets.len() > 1 {
        bail!("--version needs a single target template; pass a template name too");
    }

    for line in build_script_warnings(&root, &path, &targets, variants.as_deref()) {
        use std::io::Write;
        let _ = writeln!(std::io::stderr(), "{line}");
    }
    for DeclaredTemplate { arch, name } in targets {
        // Subscribe before asking, so no line of the build's output can be
        // emitted between the request and the first thing we listen to.
        let mut events = sup.subscribe().await.map_err(remote)?;
        let what = format!("building {arch}/{name}");
        ask::<Value>(
            sup,
            SupRequest::TemplateBuild {
                lab: lab.clone(),
                root: root.clone(),
                template: name.clone(),
                arch: Some(arch.clone()),
                version: version.clone(),
                file: Some(path.clone()),
                variants: variants.clone(),
                // This process follows the build to its end, so the build
                // ends with it: killed or interrupted twice, the supervisor
                // cancels the build when this connection closes.
                attached: true,
            },
        )
        .await
        .context(what.clone())?;
        let stop = SupRequest::TemplateStopBuild {
            lab: lab.clone(),
            arch: arch.clone(),
            template: name.clone(),
        };
        follow_op(sup, &mut events, &lab, &arch, &name, stop)
            .await?
            .into_result(&what)?;
    }
    Ok(())
}

/// Split `<name>@<version>` into the name and a pinned version, which is the
/// same pin `--version` gives; both at once is refused rather than guessed
/// between.
fn split_build_target(
    name: Option<String>,
    version: Option<String>,
) -> Result<(Option<String>, Option<String>)> {
    let Some(name) = name else {
        return Ok((None, version));
    };
    match name.split_once('@') {
        None => Ok((Some(name), version)),
        Some((n, v)) if n.is_empty() || v.is_empty() => {
            bail!("malformed template `{name}`: expected `<name>[@<version>]`")
        }
        Some(_) if version.is_some() => {
            bail!("`{name}` pins a version and so does --version — give one")
        }
        Some((n, v)) => Ok((Some(n.to_string()), Some(v.to_string()))),
    }
}

/// `vmlab template stop`: cancel an operation somebody else started — from
/// another terminal, or from the console.
///
/// Build and push are stopped by different commands because they are
/// different requests; a user with one running operation should not have to
/// know which. So this asks to stop the build, and takes the supervisor's
/// "that one is a push" as the answer to which command to send instead.
/// The arch a template name is declared for in the lab file here, when
/// `stop` was not told one: the only one, or an error naming them all.
async fn declared_arch(sup: &SupClient, root: &Path, name: &str) -> Result<String> {
    let path = root.join(crate::paths::LAB_FILE);
    let declared: Vec<DeclaredTemplate> = ask(
        sup,
        SupRequest::TemplateList {
            lab: lab_of(root),
            root: root.to_path_buf(),
            file: Some(path.clone()),
        },
    )
    .await?;
    let arches: Vec<String> = declared
        .into_iter()
        .filter(|t| t.name == name)
        .map(|t| t.arch)
        .collect();
    match arches.as_slice() {
        [arch] => Ok(arch.clone()),
        [] => bail!(
            "no template named \"{name}\" in {}; pass --arch",
            path.display()
        ),
        _ => bail!(
            "\"{name}\" is declared for {}; pass --arch",
            arches.join(", ")
        ),
    }
}

async fn stop(sup: &SupClient, name: String, arch: Option<String>) -> Result<()> {
    let arch = match arch {
        Some(arch) => arch,
        None => {
            let root = crate::cli::lab::lab_root_here()
                .context("no lab file here to find the template's arch in; pass --arch")?;
            declared_arch(sup, &root, &name).await?
        }
    };
    let lab = lab_here();
    let build = SupRequest::TemplateStopBuild {
        lab: lab.clone(),
        arch: arch.clone(),
        template: name.clone(),
    };
    let is_push = match sup.send(build).await {
        Ok(_) => false,
        Err(e) => {
            let e = crate::proto::CommandError::from(e);
            if e.code != crate::proto::ErrorCode::Conflict {
                return Err(anyhow::Error::new(e));
            }
            true
        }
    };
    if is_push {
        ask::<Value>(
            sup,
            SupRequest::StoreStopPush {
                lab,
                arch: arch.clone(),
                template: name.clone(),
            },
        )
        .await?;
    }
    println!("stopping {arch}/{name}");
    Ok(())
}

async fn push(
    sup: &SupClient,
    reference: String,
    target: Option<String>,
    source: Option<String>,
    prerelease: bool,
    allow_arch_removal: bool,
    upload_limit: Option<u64>,
) -> Result<()> {
    // The git origin of the directory the user is standing in — a fact only
    // this process has, so it travels with the request. For a client of a server
    // the client has looked for it.
    let source = match source {
        None if !crate::client_paths::is_served() => detect_git_source(),
        source => source,
    };
    // File the push under the lab the shell is in, when it is in one, so a
    // console watching that lab sees it and can stop it.
    let lab = lab_here();

    let mut events = sup.subscribe().await.map_err(remote)?;
    let started: PushStarted = ask(
        sup,
        SupRequest::StorePush {
            reference,
            target,
            source,
            prerelease,
            allow_arch_removal,
            lab: lab.clone(),
            upload_limit,
        },
    )
    .await
    .context("pushing to registry")?;

    let pushed = &started.pushing;
    let stop = SupRequest::StoreStopPush {
        lab: lab.clone(),
        arch: pushed.arch.clone(),
        template: pushed.name.clone(),
    };
    follow_op(sup, &mut events, &lab, &pushed.arch, &pushed.name, stop)
        .await?
        .into_result("pushing to registry")?;
    let src_note = started
        .source
        .map(|s| format!(", source {s}"))
        .unwrap_or_default();
    println!("pushed {pushed} to {}{src_note}", started.target);
    Ok(())
}

// ---------------------------------------------------------------------------
// The store
// ---------------------------------------------------------------------------

/// `vmlab template status`: the running operations, from every lab.
async fn status(sup: &SupClient, json: bool) -> Result<()> {
    let rows: Vec<RunningOp> = ask(sup, SupRequest::TemplateStatus {}).await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&rows)?);
    } else {
        print!("{}", status_table(&rows));
    }
    Ok(())
}

/// The `template status` table. A build whose VM the machine verbs cannot
/// reach yet (still downloading, seeding, or sealing) shows `-`.
fn status_table(rows: &[RunningOp]) -> String {
    if rows.is_empty() {
        return "no template build or push is running\n".into();
    }
    let what = |r: &RunningOp| match &r.variant {
        Some(v) => format!("{}/{}#{v}", r.arch, r.template),
        None => format!("{}/{}", r.arch, r.template),
    };
    let lab = |r: &RunningOp| {
        if r.lab.is_empty() {
            "-".to_string()
        } else {
            r.lab.clone()
        }
    };
    let what_w = rows.iter().map(|r| what(r).len()).max().unwrap_or(0).max(8);
    let lab_w = rows.iter().map(|r| lab(r).len()).max().unwrap_or(0).max(3);
    let limit = |r: &RunningOp| {
        r.upload_limit
            .map_or_else(|| "-".to_string(), crate::config::rate::describe)
    };
    let limit_w = rows
        .iter()
        .map(|r| limit(r).len())
        .max()
        .unwrap_or(0)
        .max(5);
    let mut out = format!(
        "{:<what_w$} {:<5} {:<lab_w$} {:<20} {:<limit_w$} MACHINE\n",
        "TEMPLATE", "OP", "LAB", "STARTED", "LIMIT"
    );
    for r in rows {
        let started = chrono::DateTime::parse_from_rfc3339(&r.started)
            .map(|t| {
                t.with_timezone(&chrono::Local)
                    .format("%Y-%m-%d %H:%M:%S")
                    .to_string()
            })
            .unwrap_or_else(|_| r.started.clone());
        out.push_str(&format!(
            "{:<what_w$} {:<5} {:<lab_w$} {:<20} {:<limit_w$} {}\n",
            what(r),
            r.kind,
            lab(r),
            started,
            limit(r),
            r.machine.as_deref().unwrap_or("-"),
        ));
    }
    out
}

async fn list(sup: &SupClient, json: bool, check_remote: bool) -> Result<()> {
    let rows: Vec<StoreEntry> = ask(
        sup,
        SupRequest::StoreList {
            remote: check_remote,
        },
    )
    .await?;

    if json {
        // `--json` prints the metadata alone, with the registry check folded
        // in as one more field when it was asked for.
        let entries: Vec<Value> = rows
            .iter()
            .map(|row| {
                let mut meta = serde_json::to_value(&row.meta).unwrap_or(Value::Null);
                meta["variants"] = serde_json::to_value(&row.variants).unwrap_or(Value::Null);
                if row.private {
                    meta["private"] = Value::Bool(true);
                }
                if let Some(status) = row.remote {
                    meta["remote"] = Value::String(status.as_str().into());
                }
                meta
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&entries)?);
        return Ok(());
    }
    if rows.is_empty() {
        println!("no templates in the store");
        return Ok(());
    }
    // Show the full registry path when known, else the bare store name.
    fn name_of(row: &StoreEntry) -> &str {
        row.meta.registry.as_deref().unwrap_or(&row.meta.name)
    }
    // A variant sits on its own line under its version, `  #<name>` in the
    // TEMPLATE column and its marks in the VERSION one (§6.6).
    fn variant_label(v: &crate::template::store_view::VariantSummary) -> String {
        format!("  #{}", v.name)
    }
    fn variant_marks(v: &crate::template::store_view::VariantSummary) -> String {
        match (v.default, v.stale) {
            (true, true) => "default, STALE".into(),
            (true, false) => "default".into(),
            (false, true) => "STALE".into(),
            (false, false) => String::new(),
        }
    }
    let name_w = rows
        .iter()
        .flat_map(|row| {
            std::iter::once(name_of(row).len())
                .chain(row.variants.iter().map(|v| variant_label(v).len()))
        })
        .max()
        .unwrap_or(0)
        .max(8);
    if check_remote {
        println!(
            "{:<8} {:<name_w$} {:<16} {:<8} {:<7} CREATED",
            "ARCH", "TEMPLATE", "VERSION", "SIZE", "REMOTE"
        );
    } else {
        println!(
            "{:<8} {:<name_w$} {:<16} {:<8} CREATED",
            "ARCH", "TEMPLATE", "VERSION", "SIZE"
        );
    }
    for row in &rows {
        let meta = &row.meta;
        let size = human_size(row.size);
        // The wire carries RFC 3339; the table has always shown the date.
        let mut created: String = meta.created.chars().take(10).collect();
        if row.private {
            created.push_str("  private");
        }
        if let Some(note) = unbuilt_note(row) {
            created.push_str("  ");
            created.push_str(note);
        }
        match row.remote {
            Some(status) => println!(
                "{:<8} {:<name_w$} {:<16} {:<8} {:<7} {created}",
                meta.arch,
                name_of(row),
                meta.version,
                size,
                status.as_str(),
            ),
            None => println!(
                "{:<8} {:<name_w$} {:<16} {:<8} {created}",
                meta.arch,
                name_of(row),
                meta.version,
                size,
            ),
        }
        for v in &row.variants {
            let created: String = v.created.chars().take(10).collect();
            let remote = if check_remote { "        " } else { "" };
            println!(
                "{:<8} {:<name_w$} {:<16} {:<8} {remote}{created}",
                "",
                variant_label(v),
                variant_marks(v),
                human_size(v.size),
            );
        }
    }
    if rows.iter().flat_map(|r| &r.variants).any(|v| v.stale) {
        println!();
        println!("a STALE variant was built on an earlier base and is refused until it is rebuilt");
    }
    if rows.iter().any(|r| unbuilt_note(r).is_some()) {
        println!();
        println!(
            "a version whose variants are not built holds only its unsealed base, which a lab \
             refuses — build them with `vmlab template build <name>@<version> --variant <variant>`"
        );
    }
    Ok(())
}

/// What `template list` says of a variant-bearing version a lab would refuse
/// (§6.6): one with no default variant installed.
fn unbuilt_note(row: &StoreEntry) -> Option<&'static str> {
    if !row.meta.variants_expected || row.variants.iter().any(|v| v.default) {
        return None;
    }
    Some(if row.variants.is_empty() {
        "variants not built"
    } else {
        "default variant not built"
    })
}

async fn rm(sup: &SupClient, reference: String, force: bool, used_by: Vec<String>) -> Result<()> {
    let removed: StoredVersion = ask(
        sup,
        SupRequest::StoreRemove {
            reference,
            force,
            used_by,
        },
    )
    .await?;
    println!("removed {removed}");
    Ok(())
}

async fn uses(sup: &SupClient, json: bool) -> Result<()> {
    let rows: Vec<TemplateUse> = ask(sup, SupRequest::StoreUses {}).await?;
    if json {
        return crate::cli::print_json(&serde_json::to_value(rows)?);
    }
    if rows.is_empty() {
        println!("no disk of your labs needs a template");
        return Ok(());
    }
    print!("{}", crate::client_paths::shown(&uses_table(&rows)));
    Ok(())
}

fn uses_table(rows: &[TemplateUse]) -> String {
    let lines: Vec<[String; 3]> = rows
        .iter()
        .map(|row| {
            if row.moved {
                let reason = "moved to the shared store, use not known (--scan finds the labs)";
                return [row.template.clone(), "-".into(), reason.into()];
            }
            let disk = row.disk.strip_prefix(&row.lab).unwrap_or(&row.disk);
            let reason = if row.there {
                format!("disk {}", disk.display())
            } else {
                format!(
                    "disk {}, and the folder cannot be read (deleted? use --forget)",
                    disk.display()
                )
            };
            [row.template.clone(), row.lab.display().to_string(), reason]
        })
        .collect();
    let width = |column: usize, head: &str| {
        let widest = lines.iter().map(|line| line[column].len()).max();
        widest.unwrap_or(0).max(head.len())
    };
    let (template, lab) = (width(0, "TEMPLATE"), width(1, "LAB"));
    let mut out = format!("{:template$}  {:lab$}  REASON\n", "TEMPLATE", "LAB");
    for [t, l, reason] in &lines {
        out += &format!("{t:template$}  {l:lab$}  {reason}\n");
    }
    out
}

async fn forget_uses(sup: &SupClient, lab: PathBuf) -> Result<()> {
    let lab = abs_path(&lab)?;
    let request = SupRequest::StoreForgetUses { lab: lab.clone() };
    let done: ForgottenUses = ask(sup, request).await?;
    for gone in &done.dropped {
        println!("{} no longer needs {}", gone.disk.display(), gone.template);
    }
    if let Some(kept) = done.kept.first() {
        bail!(
            "{} is still there and needs {}. To delete the disks of the lab: vmlab destroy",
            kept.disk.display(),
            kept.template
        );
    }
    if done.dropped.is_empty() {
        bail!(
            "no template is recorded for a lab in {} (`vmlab template uses` lists them)",
            lab.display()
        );
    }
    Ok(())
}

/// `vmlab template uses --scan` (V8).
async fn scan_uses(sup: &SupClient, folder: PathBuf, yes: bool) -> Result<()> {
    let folder = abs_path(&folder)?;
    let found: ScannedUses = ask(sup, SupRequest::StoreScanUses { folder }).await?;
    for (lab, disks) in &found.labs {
        println!("{}: {disks} disk(s)", lab.display());
    }
    println!("{} lab(s) found", found.labs.len());
    for path in &found.unread {
        println!("not read: {}", path.display());
    }
    for disk in &found.unread_disks {
        println!(
            "could not read the full backing chain of {}",
            disk.display()
        );
    }
    if found.moved.is_empty() {
        return Ok(());
    }
    println!("\nHeld because of their move alone, or for the labs above too:");
    for version in &found.moved {
        println!("  {version}");
    }
    if !found.can_forget_moved() {
        println!("All moved versions stay held. Restore access to the disks and scan again.");
        return Ok(());
    }
    let question = "Does your account have no other lab from before the move? With yes, only the \
                    labs that vmlab knows hold these templates from now on.";
    if !yes && !crate::cli::confirm(question)? {
        println!("They stay held.");
        return Ok(());
    }
    let dropped: Vec<StoredVersion> = ask(sup, SupRequest::StoreForgetMoved {}).await?;
    println!(
        "dropped the reason \"moved\" from {} version(s)",
        dropped.len()
    );
    Ok(())
}

/// `vmlab template clean`: per `<arch>/<name>` family, keep the `keep` newest
/// usable builds (by version order) and remove older ones. Dry-run unless
/// `yes`; a build still backing a clone is skipped unless `force`.
async fn clean(
    sup: &SupClient,
    filter: Option<String>,
    keep: usize,
    yes: bool,
    force: bool,
) -> Result<()> {
    if keep == 0 {
        bail!("--keep must be >= 1 (use `template rm` to remove specific versions)");
    }
    let plan: PrunePlan = ask(
        sup,
        SupRequest::StorePrune {
            filter,
            keep,
            apply: yes,
            force,
        },
    )
    .await?;
    if plan.remove.is_empty() && plan.skipped.is_empty() && plan.needed.is_empty() {
        println!("nothing to clean — every template is within --keep {keep}");
        return Ok(());
    }
    let verb = if plan.applied {
        "removing"
    } else {
        "would remove"
    };
    for t in &plan.remove {
        println!("{verb} {t}");
    }
    for t in &plan.skipped {
        println!("skipping {t} — backs a clone (use --force)");
    }
    for NeededVersion { version, why } in &plan.needed {
        println!("skipping {version} — {why}");
    }

    let freed = human_size(plan.freed);
    let count = plan.remove.len();
    if plan.applied {
        println!("\nremoved {count} build(s), freed {freed}");
    } else {
        println!("\n{count} build(s), {freed} — dry run; re-run with --yes to remove");
    }
    Ok(())
}

async fn export(sup: &SupClient, reference: String, out: PathBuf) -> Result<()> {
    ask::<Value>(
        sup,
        SupRequest::StoreExport {
            reference,
            out: abs_path(&out)?,
        },
    )
    .await?;
    println!(
        "exported to {}",
        crate::client_paths::shown(&out.display().to_string())
    );
    Ok(())
}

/// `vmlab template trust`. The agreement is to the texts shown here, so one
/// that changes while it is read stays refused.
async fn trust(sup: &SupClient, reference: String, yes: bool) -> Result<()> {
    let request = |agree| SupRequest::StoreTrust {
        reference: reference.clone(),
        agree,
    };
    let found: TemplateScripts = ask(sup, request(Vec::new())).await?;
    let template = &found.template;
    if found.scripts.is_empty() {
        println!("{template} has no script that runs on this computer");
        return Ok(());
    }
    if !found.shared {
        println!("{template} is from a store of your account alone, so its scripts run already");
        return Ok(());
    }
    let new: Vec<_> = found.scripts.iter().filter(|s| !s.agreed).collect();
    if new.is_empty() {
        println!("you agreed to each script of {template} already");
        return Ok(());
    }
    for script in &new {
        print!("{}", script_report(template, script));
    }
    let question = "Run this on this computer as your account at the first start of a machine?";
    if !yes && !crate::cli::confirm(question)? {
        bail!("no agreement, so the scripts of {template} do not run");
    }
    let agree: Vec<String> = new.iter().map(|s| s.sha256.clone()).collect();
    let now: TemplateScripts = ask(sup, request(agree)).await?;
    if now.template != *template || now.scripts.iter().any(|s| !s.agreed) {
        bail!("{template} changed while you read it. Run the command again");
    }
    println!("agreed to the scripts of {template}. A changed script asks again");
    Ok(())
}

/// One script for reading. Each line has a mark that the script cannot
/// remove, so no text of it looks like a message of vmlab.
fn script_report(template: &str, script: &TemplateScript) -> String {
    let of = match &script.variant {
        Some(variant) => format!("{template}#{variant}"),
        None => template.to_owned(),
    };
    let mut out = format!("first-boot script of {of}, SHA-256 {}:\n", script.sha256);
    for line in crate::cli::text::report(&script.text).lines() {
        out.push_str(&format!("  | {line}\n"));
    }
    out
}

async fn import(
    sup: &SupClient,
    archive: PathBuf,
    overwrite: bool,
    trust_scripts: bool,
) -> Result<()> {
    let archive = abs_path(&archive)?;
    #[derive(serde::Deserialize)]
    struct Imported {
        #[serde(flatten)]
        version: InstalledVersion,
        #[serde(default)]
        script_paths: Vec<String>,
    }
    let imported: Imported = ask(
        sup,
        SupRequest::StoreImport {
            archive,
            overwrite,
            trust_scripts,
        },
    )
    .await?;
    for path in imported.script_paths {
        eprintln!("{}", script_trust_warning(&path));
    }
    let imported = imported.version;
    println!("imported {imported}");
    Ok(())
}

fn script_trust_warning(path: &str) -> String {
    format!(
        "warning: trusted host-side script {path} from archive; it runs with your user's host and lab scripting rights"
    )
}

async fn pull(
    sup: &SupClient,
    target: String,
    arch: Option<String>,
    overwrite: bool,
    all_variants: bool,
) -> Result<()> {
    let pulled: InstalledVersion = ask(
        sup,
        SupRequest::StorePull {
            target,
            arch,
            overwrite,
            all_variants,
        },
    )
    .await?;
    println!("pulled {pulled} into the store");
    Ok(())
}

// ---------------------------------------------------------------------------
// Registries
// ---------------------------------------------------------------------------

async fn search(
    sup: &SupClient,
    query: Option<String>,
    registry: Option<String>,
    arch: Option<String>,
    kind: CatalogKind,
    json: bool,
) -> Result<()> {
    let found: CatalogSearch = ask(
        sup,
        SupRequest::RegistrySearch {
            query,
            namespace: registry,
            arch,
            containers: matches!(kind, CatalogKind::Container),
        },
    )
    .await?;
    for warning in &found.warnings {
        eprintln!("warning: {warning}");
    }

    if json {
        println!("{}", serde_json::to_string_pretty(&found.rows)?);
        return Ok(());
    }
    if found.rows.is_empty() {
        println!(
            "no results found in {} configured registries",
            found.namespaces
        );
        return Ok(());
    }
    let name_w = found
        .rows
        .iter()
        .map(|r| r.repo.len())
        .max()
        .unwrap_or(0)
        .max(8);
    println!("{:<name_w$} {:<24} VERSION", "TEMPLATE", "ARCH");
    for r in &found.rows {
        println!(
            "{:<name_w$} {:<24} {}",
            r.repo,
            r.arches.join(","),
            r.version
        );
    }
    Ok(())
}

/// The password `template login` sends: the one on the command line, or
/// the whole of `stdin` less one trailing newline (`echo "$TOKEN" |` and a
/// here-string both add one) when `--password-stdin` asks for it.
fn login_password(
    password: Option<String>,
    from_stdin: bool,
    mut stdin: impl std::io::Read,
) -> Result<String> {
    if !from_stdin {
        return password.ok_or_else(|| anyhow!("give --password or --password-stdin"));
    }
    let mut text = String::new();
    stdin
        .read_to_string(&mut text)
        .context("reading the password from stdin")?;
    if let Some(rest) = text.strip_suffix('\n') {
        text = rest.strip_suffix('\r').unwrap_or(rest).to_string();
    }
    if text.is_empty() {
        bail!("--password-stdin read an empty password");
    }
    Ok(text)
}

async fn login(
    sup: &SupClient,
    registry: String,
    username: String,
    password: String,
) -> Result<()> {
    ask::<Value>(
        sup,
        SupRequest::RegistryLogin {
            registry: registry.clone(),
            username,
            password,
        },
    )
    .await?;
    println!("logged in to {registry}");
    Ok(())
}

async fn registry_command(sup: &SupClient, command: RegistryCmd) -> Result<()> {
    match command {
        RegistryCmd::List { json } => {
            let entries: Vec<RegistryEntry> = ask(sup, SupRequest::RegistryNamespaces {}).await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&entries)?);
            } else {
                println!("{:<52} USE", "NAMESPACE");
                for entry in entries {
                    println!("{:<52} {}", entry.namespace, entry.use_for.as_str());
                }
            }
        }
        RegistryCmd::Add { namespace, use_for } => {
            let entry: RegistryEntry =
                ask(sup, SupRequest::RegistryNamespaceAdd { namespace, use_for }).await?;
            println!("added {}", entry.namespace);
        }
        RegistryCmd::Remove { namespace } => {
            let removed: String =
                ask(sup, SupRequest::RegistryNamespaceRemove { namespace }).await?;
            println!("removed {removed}");
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Rendering, and the caller's own surroundings
// ---------------------------------------------------------------------------

/// Round a byte count to a short human string (`1.8G`, `456M`, `512B`).
pub(crate) fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "K", "M", "G", "T"];
    if bytes == 0 {
        return "-".to_string();
    }
    let mut size = bytes as f64;
    let mut unit = 0;
    while size >= 1024.0 && unit < UNITS.len() - 1 {
        size /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes}{}", UNITS[0])
    } else {
        format!("{size:.1}{}", UNITS[unit])
    }
}

/// Best-effort source-repo URL for the package link: the git `origin` remote
/// of the current directory, normalised to a web URL. Returns `None` when
/// there is no git, no `origin`, or it isn't a URL we can normalise.
pub(crate) fn detect_git_source() -> Option<String> {
    let out = std::process::Command::new("git")
        .args(["config", "--get", "remote.origin.url"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let url = String::from_utf8(out.stdout).ok()?;
    normalize_git_url(&url)
}

/// Normalise a git remote URL to an `https://host/owner/repo` web URL. Handles
/// scp-like (`git@host:owner/repo.git`), `ssh://`, and `http(s)://` forms;
/// returns `None` for anything else (e.g. a local path).
fn normalize_git_url(raw: &str) -> Option<String> {
    let s = raw.trim();
    let s = s.strip_suffix(".git").unwrap_or(s);
    if s.is_empty() {
        return None;
    }
    if let Some(rest) = s.strip_prefix("git@") {
        // scp-like: host:owner/repo
        return rest
            .split_once(':')
            .map(|(h, p)| format!("https://{h}/{p}"));
    }
    if let Some(rest) = s.strip_prefix("ssh://") {
        let rest = rest.strip_prefix("git@").unwrap_or(rest);
        return Some(format!("https://{rest}"));
    }
    if s.starts_with("https://") || s.starts_with("http://") {
        return Some(s.to_string());
    }
    None
}

#[cfg(test)]
mod tests {
    #[test]
    fn build_warnings_follow_selected_templates_and_first_boot_overrides() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = root.join("vmlab.wcl");
        std::fs::write(
            &path,
            r#"import <vmlab.wcl>
template "base" {
  arch = "x86_64" version = "1" disk = 1GiB
  source "scratch" {}
  provision "shared.ws" {}
  first_boot = "inherited.wscript"
  variant "one" { default = true provision "one.ws" {} }
  variant "two" { first_boot = "override.ws" provision "two.jrh" {} }
}
template "plain" {
  arch = "x86_64" version = "1" disk = 1GiB
  source "scratch" {}
  provision "shared.ws" {}
  first_boot = "plain.ws"
}"#,
        )
        .unwrap();
        for file in [
            "shared.ws",
            "inherited.wscript",
            "one.ws",
            "override.ws",
            "two.jrh",
            "plain.ws",
        ] {
            std::fs::write(root.join(file), "fn main(lab: Lab) {}").unwrap();
        }
        let targets = ["base", "plain"].map(|name| DeclaredTemplate {
            arch: "x86_64".into(),
            name: name.into(),
        });
        let check = |count, variants: Option<&[String]>, expected: &[&str]| {
            let lines = build_script_warnings(root, &path, &targets[..count], variants);
            assert_eq!(lines.len(), expected.len(), "{lines:?}");
            for name in expected {
                assert!(lines.iter().any(|line| line.contains(*name)), "{lines:?}");
            }
        };
        check(1, Some(&["one".into()]), &["one.ws", "inherited.wscript"]);
        check(1, Some(&["two".into()]), &["override.ws"]);
        check(
            2,
            None,
            &[
                "shared.ws",
                "inherited.wscript",
                "one.ws",
                "override.ws",
                "plain.ws",
            ],
        );
    }

    #[test]
    fn import_script_consent_is_explicit_and_warns_by_path() {
        use clap::Parser;
        #[derive(Parser)]
        struct Args {
            #[command(subcommand)]
            cmd: super::TemplateCmd,
        }
        for trusted in [false, true] {
            let mut args = vec!["template", "import", "archive.tar.zst"];
            if trusted {
                args.push("--trust-scripts");
            }
            let parsed = Args::try_parse_from(args).unwrap();
            assert!(
                matches!(parsed.cmd, super::TemplateCmd::Import { trust_scripts, .. } if trust_scripts == trusted)
            );
        }
        let warning = super::script_trust_warning("template.wcl:variant/desktop/first_boot_script");
        assert!(warning.contains("template.wcl:variant/desktop/first_boot_script"));
        assert!(warning.contains("host and lab scripting rights"));
    }

    #[test]
    fn a_need_of_another_account_is_passed_over_by_name_and_with_force() {
        use clap::Parser;
        #[derive(Parser)]
        struct Args {
            #[command(subcommand)]
            cmd: super::TemplateCmd,
        }
        let parse = |line: &str| Args::try_parse_from(line.split(' ')).map(|a| a.cmd);
        assert!(parse("template rm x86_64/t@1 --used-by ben").is_err());
        let both = parse("template rm x86_64/t@1 --force --used-by ben --used-by 1005");
        assert!(
            matches!(both, Ok(super::TemplateCmd::Rm { force: true, used_by, .. }) if used_by == ["ben", "1005"])
        );
        assert!(parse("template uses --json --forget lab").is_err());
        assert!(parse("template clean --used-by ben").is_err());
    }

    #[test]
    fn template_login_reads_the_password_from_stdin() {
        use clap::Parser;
        #[derive(Parser)]
        struct Args {
            #[command(subcommand)]
            cmd: super::TemplateCmd,
        }
        let parse = |args: &[&str]| Args::try_parse_from(args).map(|a| a.cmd);
        let parsed = parse(&[
            "template",
            "login",
            "ghcr.io",
            "-u",
            "me",
            "--password-stdin",
        ])
        .unwrap();
        let super::TemplateCmd::Login {
            password,
            password_stdin,
            ..
        } = parsed
        else {
            panic!("not a login");
        };
        assert!(password_stdin);
        assert_eq!(password, None);
        assert_eq!(
            super::login_password(password, password_stdin, &b"tok\n"[..]).unwrap(),
            "tok"
        );
        // Only one trailing newline is the shell's; the rest is the secret's.
        assert_eq!(
            super::login_password(None, true, &b" a b\r\n\n"[..]).unwrap(),
            " a b\r\n"
        );
        assert!(super::login_password(None, true, &b"\n"[..]).is_err());
        // The argv form still parses; neither form, or both, is refused.
        assert!(parse(&["template", "login", "ghcr.io", "-u", "me", "-p", "tok"]).is_ok());
        assert!(parse(&["template", "login", "ghcr.io", "-u", "me"]).is_err());
        assert!(
            parse(&[
                "template",
                "login",
                "ghcr.io",
                "-u",
                "me",
                "-p",
                "t",
                "--password-stdin"
            ])
            .is_err()
        );
    }
    use std::sync::{Arc, Mutex};

    use serde_json::json;

    use super::*;
    use crate::proto::server::{Handler, Server, Streamer};
    use crate::proto::{CommandError, SupRequest};

    /// A supervisor that answers everything and says nothing, so a test can
    /// drive `follow_op` purely from the events it emits.
    struct Quiet;

    #[async_trait::async_trait]
    impl Handler<SupRequest> for Quiet {
        async fn handle(&self, _req: SupRequest, _s: &Streamer) -> Result<Value, CommandError> {
            Ok(Value::Bool(true))
        }
    }

    async fn supervisor() -> (tempfile::TempDir, Server<SupRequest>, SupClient) {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("vmlabd.sock");
        let server = Server::bind(&sock, Arc::new(Quiet)).await.unwrap();
        let client = SupClient::connect(&sock).await.unwrap();
        (dir, server, client)
    }

    fn op_event(event: &str, arch: &str, template: &str, extra: Value) -> Event {
        let mut data = json!({"arch": arch, "template": template, "kind": "build"});
        for (k, v) in extra.as_object().cloned().unwrap_or_default() {
            data[k] = v;
        }
        Event::new(event, "demo", data)
    }

    fn stop_request() -> SupRequest {
        SupRequest::TemplateStopBuild {
            lab: "demo".into(),
            arch: "x86_64".into(),
            template: "base".into(),
        }
    }

    async fn follow(sup: &SupClient, events: &mut mpsc::Receiver<Event>) -> Result<OpOutcome> {
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            follow_op(sup, events, "demo", "x86_64", "base", stop_request()),
        )
        .await
        .expect("the operation should have ended")
    }

    /// A build ends where its own `template.op.*` stream ends — and another
    /// template's failure, arriving on the same broadcast, is not its.
    #[tokio::test]
    async fn a_followed_build_ends_on_its_own_done_event() {
        let (_dir, server, sup) = supervisor().await;
        let mut events = sup.subscribe().await.unwrap();
        server.emit(op_event(
            "template.op.error",
            "x86_64",
            "other",
            json!({"error": "somebody else's problem"}),
        ));
        server.emit(op_event("template.op.log", "x86_64", "base", json!({})));
        server.emit(op_event("template.op.done", "x86_64", "base", json!({})));
        assert!(matches!(
            follow(&sup, &mut events).await.unwrap(),
            OpOutcome::Done
        ));
    }

    /// The supervisor's own wording reaches the terminal, so a failed build says
    /// what went wrong rather than that something did.
    #[tokio::test]
    async fn a_failed_build_carries_the_supervisors_reason() {
        let (_dir, server, sup) = supervisor().await;
        let mut events = sup.subscribe().await.unwrap();
        server.emit(op_event(
            "template.op.error",
            "x86_64",
            "base",
            json!({"error": "no such ISO"}),
        ));
        let OpOutcome::Failed(reason) = follow(&sup, &mut events).await.unwrap() else {
            panic!("the build failed");
        };
        assert_eq!(reason, "no such ISO");
    }

    /// A build cancelled from anywhere — this terminal, another one, or the
    /// console — is a cancellation here, not a success.
    #[tokio::test]
    async fn a_cancelled_build_is_not_a_finished_one() {
        let (_dir, server, sup) = supervisor().await;
        let mut events = sup.subscribe().await.unwrap();
        server.emit(op_event(
            "template.op.cancelled",
            "x86_64",
            "base",
            json!({}),
        ));
        assert!(matches!(
            follow(&sup, &mut events).await.unwrap(),
            OpOutcome::Cancelled
        ));
    }

    /// A supervisor that records what it was asked and answers the way a real
    /// one would when the running operation is a push.
    #[derive(Default)]
    struct Busy {
        asked: Mutex<Vec<&'static str>>,
    }

    #[async_trait::async_trait]
    impl Handler<SupRequest> for Busy {
        async fn handle(&self, req: SupRequest, _s: &Streamer) -> Result<Value, CommandError> {
            self.asked.lock().unwrap().push(req.cmd());
            match req {
                SupRequest::TemplateStopBuild { .. } => Err(CommandError::conflict(
                    "the operation running for `x86_64/base` is a push",
                )),
                _ => Ok(Value::Bool(true)),
            }
        }
    }

    /// `vmlab template stop` means "stop whatever is running for this
    /// template". Build and push are stopped by different commands, so it asks
    /// for the build and takes the conflict as the answer to which to send.
    #[tokio::test]
    async fn stopping_falls_through_to_the_push_command() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("vmlabd.sock");
        let handler = Arc::new(Busy::default());
        let _server = Server::bind(&sock, handler.clone()).await.unwrap();
        let sup = SupClient::connect(&sock).await.unwrap();

        stop(&sup, "base".into(), Some("x86_64".into()))
            .await
            .unwrap();
        assert_eq!(
            *handler.asked.lock().unwrap(),
            ["template.stop_build", "store.stop_push"]
        );
    }

    /// A supervisor whose lab file declares one template for one arch, and
    /// that records the arch each stop request names.
    #[derive(Default)]
    struct Declares {
        stopped: Mutex<Vec<String>>,
    }

    #[async_trait::async_trait]
    impl Handler<SupRequest> for Declares {
        async fn handle(&self, req: SupRequest, _s: &Streamer) -> Result<Value, CommandError> {
            match req {
                SupRequest::TemplateList { .. } => Ok(json!([
                    {"arch": "x86", "name": "windows-95"},
                    {"arch": "x86_64", "name": "base"},
                    {"arch": "aarch64", "name": "base"},
                ])),
                SupRequest::TemplateStopBuild { arch, .. } => {
                    self.stopped.lock().unwrap().push(arch);
                    Ok(Value::Bool(true))
                }
                _ => Ok(Value::Bool(true)),
            }
        }
    }

    /// Without `--arch`, `stop` takes the arch the lab file declares the
    /// template for, and refuses to guess between two.
    #[tokio::test]
    async fn stopping_without_an_arch_takes_the_declared_one() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(crate::paths::LAB_FILE), "").unwrap();
        let sock = dir.path().join("vmlabd.sock");
        let handler = Arc::new(Declares::default());
        let _server = Server::bind(&sock, handler.clone()).await.unwrap();
        let sup = SupClient::connect(&sock).await.unwrap();

        let arch = declared_arch(&sup, dir.path(), "windows-95").await.unwrap();
        assert_eq!(arch, "x86");
        let err = declared_arch(&sup, dir.path(), "base").await.unwrap_err();
        assert!(err.to_string().contains("x86_64, aarch64"), "{err}");
        let err = declared_arch(&sup, dir.path(), "nope").await.unwrap_err();
        assert!(err.to_string().contains("pass --arch"), "{err}");
    }

    /// The reason the answers are typed: a supervisor of a different build
    /// answering a shape this one cannot read is an error, not a table of
    /// zeroes and blanks.
    #[tokio::test]
    async fn an_unreadable_answer_is_a_failure_not_an_empty_render() {
        struct Nonsense;
        #[async_trait::async_trait]
        impl Handler<SupRequest> for Nonsense {
            async fn handle(&self, _r: SupRequest, _s: &Streamer) -> Result<Value, CommandError> {
                Ok(json!({"remove": "all of them"}))
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("vmlabd.sock");
        let _server = Server::bind(&sock, Arc::new(Nonsense)).await.unwrap();
        let sup = SupClient::connect(&sock).await.unwrap();

        let err = ask::<PrunePlan>(
            &sup,
            SupRequest::StorePrune {
                filter: None,
                keep: 1,
                apply: false,
                force: false,
            },
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("store.prune"), "{err}");
    }

    /// The acceptance test of the whole change: nothing on the CLI's template
    /// surface opens the store or dials a registry. Every one of these used
    /// to appear in this file, and each is now the supervisor's.
    fn running(kind: &str, machine: Option<&str>) -> RunningOp {
        RunningOp {
            lab: String::new(),
            arch: "x86_64".into(),
            template: "alpine".into(),
            kind: kind.into(),
            started: "2026-10-30T10:00:00+00:00".into(),
            variant: None,
            machine: machine.map(str::to_string),
            upload_limit: None,
        }
    }

    #[test]
    fn the_status_table_names_the_build_machine() {
        assert_eq!(status_table(&[]), "no template build or push is running\n");
        let table = status_table(&[
            running("build", Some("build-x86_64-alpine/build")),
            RunningOp {
                variant: Some("cloud".into()),
                lab: "templates".into(),
                upload_limit: Some(6_250_000),
                ..running("push", None)
            },
        ]);
        let lines: Vec<&str> = table.lines().collect();
        assert_eq!(lines.len(), 3, "{table}");
        assert!(lines[0].starts_with("TEMPLATE"), "{table}");
        assert!(lines[0].ends_with("MACHINE"), "{table}");
        assert!(lines[1].starts_with("x86_64/alpine "), "{table}");
        assert!(lines[1].ends_with("build-x86_64-alpine/build"), "{table}");
        // Filed outside a lab, and not reachable yet: both say so with `-`.
        assert!(lines[1].contains(" - "), "{table}");
        assert!(lines[2].starts_with("x86_64/alpine#cloud"), "{table}");
        assert!(lines[2].contains("templates"), "{table}");
        // The push's limit, and none on the build.
        assert!(lines[0].contains(" LIMIT "), "{table}");
        assert!(lines[2].contains(" 50 Mbit/s "), "{table}");
        assert!(lines[2].ends_with(" -"), "{table}");
    }

    #[test]
    fn the_template_verbs_reach_the_store_only_through_the_supervisor() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/template/cli.rs");
        let source = std::fs::read_to_string(&path).unwrap();
        // Everything before the first `#[cfg(test)]` is the surface itself;
        // the needles below would otherwise match this very test.
        let surface = source.split("#[cfg(test)]").next().unwrap();
        for needle in [
            "TemplateStore",
            "oci_bridge",
            "crate::oci",
            "build_template",
            "registries::list",
            "registries::add",
            "registries::remove",
        ] {
            assert!(
                !surface.contains(needle),
                "`{needle}` is back in the template CLI — it belongs to the supervisor"
            );
        }
    }

    #[test]
    fn byte_counts_render_short() {
        assert_eq!(human_size(0), "-");
        assert_eq!(human_size(512), "512B");
        assert_eq!(human_size(2 * 1024), "2.0K");
        assert_eq!(human_size(3 * 1024 * 1024 * 1024), "3.0G");
    }

    #[test]
    fn normalizes_git_remote_forms() {
        assert_eq!(
            normalize_git_url("git@github.com:wiltaylor/vmlab-templates.git").as_deref(),
            Some("https://github.com/wiltaylor/vmlab-templates")
        );
        assert_eq!(
            normalize_git_url("https://github.com/wiltaylor/vmlab-templates.git\n").as_deref(),
            Some("https://github.com/wiltaylor/vmlab-templates")
        );
        assert_eq!(
            normalize_git_url("ssh://git@github.com/o/r.git").as_deref(),
            Some("https://github.com/o/r")
        );
        // a local path is not a web URL
        assert_eq!(normalize_git_url("/srv/git/repo.git"), None);
        assert_eq!(normalize_git_url(""), None);
    }

    /// `<name>@<version>` pins like `--version`; both at once is refused.
    #[test]
    fn a_build_target_may_carry_its_version() {
        let split = |n: Option<&str>, v: Option<&str>| {
            super::split_build_target(n.map(Into::into), v.map(Into::into))
        };
        assert_eq!(
            split(Some("win"), None).unwrap(),
            (Some("win".into()), None)
        );
        assert_eq!(
            split(Some("win@1.2"), None).unwrap(),
            (Some("win".into()), Some("1.2".into()))
        );
        assert_eq!(
            split(Some("win"), Some("1.2")).unwrap(),
            (Some("win".into()), Some("1.2".into()))
        );
        assert!(split(Some("win@1"), Some("2")).is_err());
        assert!(split(Some("win@"), None).is_err());
        assert_eq!(split(None, Some("3")).unwrap(), (None, Some("3".into())));
    }
}
