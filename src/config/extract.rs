//! Walk a parsed WCL document into the typed model. Structural legality
//! (unknown fields, wrong types) is the schema's job; here we convert values
//! and report anything the schema cannot express as positioned issues.
//!
//! Field access, coercion, spans and issue wording all come from
//! [`super::block`] (ADR-0006); what is left here is the field mapping —
//! which block carries which field, and what the typed model calls it.

use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

use wcl_lang::{Block, Document};

use super::block::{Reader, Spanned, Unspan};
use super::hypervisor::HypervisorKind;
use super::model::*;
use super::{Issue, IssueList};

pub fn extract_lab_file(doc: &Document, root: &Path, issues: &mut IssueList) -> Option<LabFile> {
    let mut labs = Vec::new();
    let mut templates = Vec::new();
    for block in doc.blocks() {
        match block.kind() {
            "lab" => {
                if let Some(lab) = extract_lab(&block, issues) {
                    labs.push(lab);
                }
            }
            "template" => {
                if let Some(t) = extract_template(&block, issues) {
                    templates.push(t);
                }
            }
            _ => {} // schema already rejected unknown kinds
        }
    }
    match labs.len() {
        0 => {
            issues.push(Issue::new("no `lab` block found in vmlab.wcl"));
            None
        }
        1 => Some(LabFile {
            root: root.to_path_buf(),
            lab: labs.remove(0),
            templates,
        }),
        _ => {
            issues.push(Issue::at(
                labs[1].span,
                "multiple `lab` blocks in one file — a lab file defines exactly one lab",
            ));
            None
        }
    }
}

/// Extract only template definitions (for dedicated template files).
pub fn extract_template_file(doc: &Document, issues: &mut IssueList) -> TemplateFile {
    let mut templates = Vec::new();
    for block in doc.blocks() {
        if block.kind() == "template"
            && let Some(t) = extract_template(&block, issues)
        {
            templates.push(t);
        }
    }
    TemplateFile { templates }
}

// ---- block extractors ------------------------------------------------------

fn extract_lab(b: &Block, issues: &mut IssueList) -> Option<Lab> {
    let mut r = Reader::new(b, issues);
    // Read the label, but keep reading: a nameless block should not swallow
    // the diagnostics for everything else wrong inside it.
    let name = r.label();
    let mut lab = Lab {
        name: String::new(),
        span: r.span(),
        gui: r.bool("gui").unspan(),
        agent_update: r.bool("agent_update").unspan(),
        segments: Vec::new(),
        vms: Vec::new(),
        containers: Vec::new(),
        handlers: Vec::new(),
        records: Vec::new(),
        sinkholes: Vec::new(),
    };
    for child in r.children() {
        match child.kind() {
            "segment" => {
                if let Some(s) = extract_segment(&child, r.issues()) {
                    lab.segments.push(s);
                }
            }
            "vm" => {
                if let Some(v) = extract_vm(&child, r.issues()) {
                    lab.vms.push(v);
                }
            }
            "container" => {
                if let Some(c) = extract_container(&child, r.issues()) {
                    lab.containers.push(c);
                }
            }
            "on" => {
                if let Some(h) = extract_handler(&child, r.issues()) {
                    lab.handlers.push(h);
                }
            }
            "record" => {
                if let Some(rec) = extract_record(&child, r.issues()) {
                    lab.records.push(rec);
                }
            }
            "sinkhole" => {
                if let Some(s) = extract_sinkhole(&child, r.issues()) {
                    lab.sinkholes.push(s);
                }
            }
            _ => {}
        }
    }
    Some(Lab { name: name?, ..lab })
}

fn extract_segment(b: &Block, issues: &mut IssueList) -> Option<Segment> {
    let mut r = Reader::new(b, issues);
    let name = r.label();
    let mut seg = Segment {
        name: String::new(),
        span: r.span(),
        subnet: r.parse_as("subnet", "CIDR").unspan(),
        global: r.bool("global").unspan().unwrap_or(false),
        dhcp: r.bool("dhcp").unspan().unwrap_or(true),
        nat: r.bool("nat").unspan().unwrap_or(false),
        mtu: r.int_in("mtu", 576, u16::MAX as i64).unspan(),
        routes_to: r.string_list("routes_to"),
        dns: SegmentDns {
            server: None,
            enabled: true,
            declared: false,
            span: None,
        },
        connect: None,
        routes: Vec::new(),
        records: Vec::new(),
        forwards: Vec::new(),
        block_rules: Vec::new(),
        redirect_rules: Vec::new(),
        sinkholes: Vec::new(),
    };
    for child in r.children() {
        match child.kind() {
            "dns" => {
                let mut c = Reader::new(&child, r.issues());
                seg.dns = SegmentDns {
                    server: c.parse_as("server", "IP address").unspan(),
                    enabled: c.bool("enabled").unspan().unwrap_or(true),
                    declared: true,
                    span: Some(c.span()),
                };
            }
            "connect" => {
                let mut c = Reader::new(&child, r.issues());
                if let Some(host) = c.required_string("host") {
                    seg.connect = Some(Connect {
                        host: host.value,
                        span: c.span(),
                    });
                }
            }
            "route" => {
                let mut c = Reader::new(&child, r.issues());
                let dest = c.required("dest", |c, n| c.parse_as(n, "CIDR"));
                let via = c.required("via", |c, n| c.parse_as(n, "IP address"));
                if let (Some(dest), Some(via)) = (dest, via) {
                    seg.routes.push(Route {
                        dest: dest.value,
                        via: via.value,
                        span: c.span(),
                    });
                }
            }
            "record" => {
                if let Some(rec) = extract_record(&child, r.issues()) {
                    seg.records.push(rec);
                }
            }
            "forward" => {
                if let Some(f) = extract_forward(&child, r.issues()) {
                    seg.forwards.push(f);
                }
            }
            "block" => {
                let mut c = Reader::new(&child, r.issues());
                let cidr = c.required("cidr", |c, n| c.parse_as(n, "CIDR"));
                let proto = c.keyword("proto", L4_PROTOS).unspan();
                let port = c.port("port");
                if let Some(port) = &port
                    && !matches!(proto, Some(L4Proto::Tcp | L4Proto::Udp))
                {
                    c.issue_at(port.span, "`port` requires `proto` to be `tcp` or `udp`");
                }
                if let Some(cidr) = cidr {
                    seg.block_rules.push(BlockRule {
                        cidr: cidr.value,
                        proto,
                        port: port.unspan(),
                        span: c.span(),
                    });
                }
            }
            "redirect" => {
                let mut c = Reader::new(&child, r.issues());
                let from = c.required("from", |c, n| c.parsed(n, parse_host_port));
                let to = c.required("to", |c, n| c.parsed(n, parse_host_port));
                let proto = c
                    .keyword("proto", &[("tcp", L4Proto::Tcp), ("udp", L4Proto::Udp)])
                    .unspan();
                if let (Some(from), Some(to)) = (from, to) {
                    seg.redirect_rules.push(RedirectRule {
                        from: from.value,
                        to: to.value,
                        proto,
                        span: c.span(),
                    });
                }
            }
            "sinkhole" => {
                if let Some(s) = extract_sinkhole(&child, r.issues()) {
                    seg.sinkholes.push(s);
                }
            }
            _ => {}
        }
    }
    Some(Segment { name: name?, ..seg })
}

const L4_PROTOS: &[(&str, L4Proto)] = &[
    ("tcp", L4Proto::Tcp),
    ("udp", L4Proto::Udp),
    ("icmp", L4Proto::Icmp),
];

const PROTOS: &[(&str, Proto)] = &[
    ("tcp", Proto::Tcp),
    ("udp", Proto::Udp),
    ("both", Proto::Both),
];

fn extract_record(b: &Block, issues: &mut IssueList) -> Option<DnsRecord> {
    let mut r = Reader::new(b, issues);
    let name = r.required_string("name");
    let ip = r.required("ip", |r, n| r.parse_as(n, "IP address"));
    match (name, ip) {
        (Some(name), Some(ip)) => Some(DnsRecord {
            name: name.value,
            ip: ip.value,
            span: r.span(),
        }),
        _ => None,
    }
}

fn extract_sinkhole(b: &Block, issues: &mut IssueList) -> Option<SinkholeRule> {
    let mut r = Reader::new(b, issues);
    let pattern = r.required_string("pattern")?;
    let mode = r
        .keyword(
            "mode",
            &[
                ("nxdomain", SinkholeMode::Nxdomain),
                ("zero", SinkholeMode::Zero),
            ],
        )
        .unspan()
        .unwrap_or(SinkholeMode::Nxdomain);
    Some(SinkholeRule {
        pattern: pattern.value,
        mode,
        span: r.span(),
    })
}

fn extract_forward(b: &Block, issues: &mut IssueList) -> Option<Forward> {
    let mut r = Reader::new(b, issues);
    let span = r.span();
    let host_port = r.port("host_port").unspan();
    let bind = r.parsed("bind", |s| parse_bind("forward", s)).unspan();
    let to = r.required_string("to")?;
    let Some((vm, port_s)) = to.value.split_once(':') else {
        r.issue_at(
            to.span,
            format!("`to` must be \"vm:port\", got `{}`", to.value),
        );
        return None;
    };
    let Ok(guest_port) = port_s.parse::<std::num::NonZeroU16>() else {
        r.issue_at(to.span, format!("malformed guest port in `{}`", to.value));
        return None;
    };
    let proto = r.keyword("proto", PROTOS).unspan().unwrap_or(Proto::Tcp);
    Some(Forward {
        host_port,
        bind,
        vm: vm.to_string(),
        guest_port: guest_port.get(),
        proto,
        span,
    })
}

fn extract_nic(b: &Block, issues: &mut IssueList) -> Nic {
    let mut r = Reader::new(b, issues);
    Nic {
        span: r.span(),
        segment: r.string("segment").unspan(),
        nat: r.bool("nat").unspan().unwrap_or(false),
        ip: r.parse_as("ip", "IP address").unspan(),
        gateway: r.bool("gateway").unspan().unwrap_or(false),
        mac: r.parse_as("mac", "MAC address").unspan(),
        isolated: r.bool("isolated").unspan().unwrap_or(false),
    }
}

fn extract_share(b: &Block, issues: &mut IssueList) -> Option<Share> {
    let mut r = Reader::new(b, issues);
    let span = r.span();
    let host = r.required_path("host")?;
    let guest = r.required_string("guest")?;
    let name = match r.string("name") {
        Some(n) => n.value,
        None => derive_share_name(&guest.value),
    };
    let smb1 = r.bool("smb1").unspan().unwrap_or(false);
    let transport = r
        .keyword(
            "transport",
            &[
                ("auto", ShareTransport::Auto),
                ("virtiofs", ShareTransport::Virtiofs),
                ("smb", ShareTransport::Smb),
            ],
        )
        .unspan()
        .unwrap_or(ShareTransport::Auto);
    if smb1 && transport == ShareTransport::Virtiofs {
        r.issue(
            "`smb1 = true` conflicts with `transport = \"virtiofs\"` — SMB1 guests have no \
             virtiofs client",
        );
    }
    Some(Share {
        span,
        host: host.value,
        guest: guest.value,
        readonly: r.bool("readonly").unspan().unwrap_or(false),
        smb1,
        name,
        transport,
    })
}

/// Derive an SMB share name from the guest mount path: alphanumeric runs
/// joined by `_`, e.g. `/mnt/src` → `mnt_src`, `D:\data` → `d_data`.
pub fn derive_share_name(guest: &str) -> String {
    let mut out = String::new();
    let mut last_sep = true;
    for c in guest.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
            last_sep = false;
        } else if !last_sep {
            out.push('_');
            last_sep = true;
        }
    }
    out.trim_matches('_').to_string()
}

fn extract_media(b: &Block, issues: &mut IssueList) -> Option<Media> {
    let mut r = Reader::new(b, issues);
    let kind = r.required("kind", |r, n| {
        r.keyword(n, &[("iso", MediaKind::Iso), ("floppy", MediaKind::Floppy)])
    })?;
    let from = r.required_path("from")?;
    Some(Media {
        span: r.span(),
        kind: kind.value,
        from: from.value,
        label: r.string("label").unspan(),
    })
}

/// A machine's `login {}` block (§19.2). `elevated` and `default` stay
/// optional in the model: both rules that read them ask whether the author
/// *wrote* the field, not what it would resolve to.
pub(crate) fn extract_login(b: &Block, issues: &mut IssueList) -> Option<Login> {
    let mut r = Reader::new(b, issues);
    let label = r.label();
    let span = r.span();
    let user = r.required_string("user");
    Some(Login {
        label: label?,
        user: user?.value,
        password: r.string("password").unspan(),
        elevated: r.bool("elevated").unspan(),
        default: r.bool("default").unspan(),
        autologon: r.bool("autologon").unspan().unwrap_or(false),
        origin: LoginOrigin::Machine,
        span,
    })
}

fn extract_disk_block(b: &Block, issues: &mut IssueList) -> Option<DiskBlock> {
    let mut r = Reader::new(b, issues);
    let name = r.label();
    let size = r.size("size").unspan();
    let from = r.path("from").unspan();
    Some(DiskBlock {
        name: name?,
        span: r.span(),
        size,
        from,
    })
}

fn extract_gpu(b: &Block, issues: &mut IssueList) -> Option<Gpu> {
    let mut r = Reader::new(b, issues);
    let mode = r.required("mode", |r, n| {
        r.keyword(
            n,
            &[
                ("passthrough", GpuMode::Passthrough),
                ("virgl", GpuMode::Virgl),
                ("vulkan", GpuMode::Vulkan),
                ("agx", GpuMode::Agx),
            ],
        )
    })?;
    Some(Gpu {
        mode: mode.value,
        vram: r.size("vram").unspan(),
        virtual_display: r.bool("virtual_display").unspan().unwrap_or(false),
        virtual_display_memory: r.size("virtual_display_memory").unspan(),
        host_gpu: r.string("host_gpu").unspan(),
        span: r.span(),
    })
}

/// A lab `gpu {}` field v0.24 had and the host config now owns, with the
/// words that say so. The value as written is not to hand — the schema does
/// not declare the field — so the example is generic.
fn gpu_field_moved(field: &str) -> String {
    let example = match field {
        "address" => "gpu \"<name>\" { address = \"0000:01:00.0\" }",
        _ => {
            "gpu \"<name>\" { address = \"0000:01:00.0\"  vulkan_icd = \"/usr/share/vulkan/icd.d/<driver>_icd.json\" }"
        }
    };
    format!(
        "gpu `{field}` moved to the host config: declare `{example}` in \
         ~/.config/vmlab/config.wcl and name it here with `host_gpu = \"<name>\"` \
         (or mark it `default = true`) (PRD §5.2)"
    )
}

/// Every lab `gpu {}` field that moved to the host config (PRD §5.2), as the
/// issue saying where it went; [`super::supersede`] puts these in place of
/// the schema's unknown-field complaint about the same text. A template's
/// and a variant's build-VM `gpu {}` (§6.1) is the same block, so it earns
/// the same words.
pub fn moved_fields(doc: &Document) -> IssueList {
    fn walk(b: &Block, in_vm: bool, out: &mut IssueList) {
        if in_vm && b.kind() == "gpu" {
            let mut scratch = IssueList::new();
            let r = Reader::new(b, &mut scratch);
            for field in ["address", "vulkan_icd"] {
                if let Some(span) = r.field_span(field) {
                    out.push(Issue::at(span, gpu_field_moved(field)));
                }
            }
        }
        for child in b.blocks() {
            walk(
                &child,
                matches!(b.kind(), "vm" | "template" | "variant"),
                out,
            );
        }
    }
    let mut out = IssueList::new();
    for block in doc.blocks() {
        walk(&block, false, &mut out);
    }
    out
}

fn extract_provision(b: &Block, issues: &mut IssueList) -> Option<Provision> {
    let mut r = Reader::new(b, issues);
    let script = r.label()?;
    Some(Provision {
        script: PathBuf::from(script),
        span: r.span(),
    })
}

fn extract_playbook(b: &Block, issues: &mut IssueList) -> Option<Playbook> {
    let mut r = Reader::new(b, issues);
    let path = r.label();
    let play = r.required_string("play");
    let timeout = positive_duration(&mut r, "timeout", Playbook::DEFAULT_TIMEOUT);
    let guest_dir = r.string("guest_dir").unspan();
    let guest_bin = r.string("guest_bin").unspan();
    let span = r.span();
    let mut vars = Vec::new();
    for child in r.children() {
        if child.kind() == "var"
            && let Some(v) = extract_playbook_var(&child, r.issues())
        {
            vars.push(v);
        }
    }
    Some(Playbook {
        path: PathBuf::from(path?),
        play: play?.value,
        timeout,
        vars,
        guest_dir,
        guest_bin,
        span,
    })
}

/// A duration that must be greater than zero, else `default`.
fn positive_duration(
    r: &mut Reader,
    name: &str,
    default: std::time::Duration,
) -> std::time::Duration {
    match r.duration(name).unspan() {
        Some(d) if d.is_zero() => {
            r.issue(format!("`{name}` must be greater than zero"));
            default
        }
        Some(d) => d,
        None => default,
    }
}

fn extract_playbook_var(b: &Block, issues: &mut IssueList) -> Option<PlaybookVar> {
    let mut r = Reader::new(b, issues);
    let name = r.label();
    let value = r.required_string("value");
    let secret = r.bool("secret").unspan().unwrap_or(false);
    Some(PlaybookVar {
        name: name?,
        value: value?.value,
        secret,
        span: r.span(),
    })
}

fn extract_handler(b: &Block, issues: &mut IssueList) -> Option<Handler> {
    let mut r = Reader::new(b, issues);
    let event = r.label();
    let run = r.required_path("run");
    let targets = r.string_list("targets");
    Some(Handler {
        event: event?,
        run: run?.value,
        targets,
        span: r.span(),
    })
}

const FIRMWARES: &[(&str, Firmware)] = &[("ovmf", Firmware::Ovmf), ("seabios", Firmware::Seabios)];

fn extract_vm(b: &Block, issues: &mut IssueList) -> Option<Vm> {
    let mut r = Reader::new(b, issues);
    let name = r.label();
    let span = r.span();
    let template = r.required("template", |r, n| r.parsed(n, parse_template_ref));
    let arch = r.string("arch").unspan();
    let profile = r.string("profile").unspan();
    let cpus = r.int_at_least("cpus", 1).unspan();
    let memory = r.int_at_least("memory", 1).unspan();
    let ksm = r.bool("ksm").unspan().unwrap_or(false);
    let balloon = r.bool("balloon").unspan().unwrap_or(false);
    let memory_min = r.size("memory_min").unspan();
    let disk = r.size("disk").unspan();
    let cdrom = r.path("cdrom").unspan();
    let floppy = r.path("floppy").unspan();
    let depends_on = r.string_list("depends_on");
    let depends_on_provision = r.string_list("depends_on_provision");
    let nested = r.bool("nested").unspan().unwrap_or(false);
    let gui = r.bool("gui").unspan();
    let agent_update = r.bool("agent_update").unspan();
    let prevent_sleep = r.bool("prevent_sleep").unspan().unwrap_or(false);
    let clock = r.parsed("clock", parse_clock).unspan().unwrap_or_default();
    let display = r.string("display").unspan();
    let cpu_model = r.parsed("cpu_model", parse_cpu_model).unspan();
    let hyperv = r.bool("hyperv").unspan();
    let apple_smc = r.bool("apple_smc").unspan();
    let input = r.keyword("input", INPUTS).unspan();
    let tsc = r.keyword("tsc", TSCS).unspan();
    let accel = r.keyword("accel", ACCELS).unspan();
    let board = r.keyword("board", BOARDS).unspan();
    let m1n1 = r.path("m1n1").unspan();
    let sep_session = r.path("sep_session").unspan();
    let boot_logo = r.path("boot_logo").unspan();
    let firmware = r.keyword("firmware", FIRMWARES).unspan();
    let firmware_network_stack = r.bool("firmware_network_stack").unspan().unwrap_or(false);
    let firmware_debug = r.bool("firmware_debug").unspan().unwrap_or(false);
    let firmware_width = r.int_at_least("firmware_width", 320).unspan();
    let firmware_height = r.int_at_least("firmware_height", 200).unspan();
    let tpm = r.bool("tpm").unspan();
    let usb = r.bool("usb").unspan();
    let audio = r.bool("audio").unspan().unwrap_or(false);
    let microphone = r.bool("microphone").unspan().unwrap_or(false);
    let window_device = r.bool("window_device").unspan();
    let window_device_memory = r.size("window_device_memory").unspan();
    let secure_boot = r.bool("secure_boot").unspan();
    let secure_boot_keys = r.keyword("secure_boot_keys", SECURE_BOOT_KEYS).unspan();
    let secure_boot_vars = r.path("secure_boot_vars").unspan();
    let qemu_args = r.string_list("qemu_args");
    let hypervisor = r.keyword("hypervisor", HypervisorKind::NAMES).unspan();
    let dev = extract_dev(&mut r);
    let mut root_ramdisk = None;
    let mut gpu = None;
    let mut nics = Vec::new();
    let mut extra_disks = Vec::new();
    let mut shares = Vec::new();
    let mut media = Vec::new();
    let mut logins = Vec::new();
    let mut provisions = Vec::new();
    let mut playbooks = Vec::new();
    for child in r.children() {
        match child.kind() {
            "nic" => nics.push(extract_nic(&child, r.issues())),
            "root_ramdisk" => {
                let mut c = Reader::new(&child, r.issues());
                let image = c.required_path("image").unspan();
                let trust_cache = c.required_path("trust_cache").unspan();
                if let (Some(image), Some(trust_cache)) = (image, trust_cache) {
                    root_ramdisk = Some(RootRamDisk { image, trust_cache });
                }
            }
            "gpu" => gpu = extract_gpu(&child, r.issues()),
            "disk" => {
                if let Some(d) = extract_disk_block(&child, r.issues()) {
                    extra_disks.push(d);
                }
            }
            "share" => {
                if let Some(s) = extract_share(&child, r.issues()) {
                    shares.push(s);
                }
            }
            "media" => {
                if let Some(m) = extract_media(&child, r.issues()) {
                    media.push(m);
                }
            }
            "login" => {
                if let Some(l) = extract_login(&child, r.issues()) {
                    logins.push(l);
                }
            }
            "provision" => {
                if let Some(p) = extract_provision(&child, r.issues()) {
                    provisions.push(p);
                }
            }
            "playbook" => {
                if let Some(p) = extract_playbook(&child, r.issues()) {
                    playbooks.push(p);
                }
            }
            _ => {}
        }
    }
    let template = template?;
    Some(Vm {
        name: name?,
        span,
        template: template.value,
        template_span: template.span,
        arch,
        profile,
        cpus,
        memory,
        ksm,
        balloon,
        memory_min,
        disk,
        cdrom,
        floppy,
        depends_on,
        depends_on_provision,
        nested,
        gui,
        agent_update,
        prevent_sleep,
        clock,
        display,
        cpu_model,
        hyperv,
        apple_smc,
        input,
        tsc,
        accel,
        board,
        m1n1,
        sep_session,
        boot_logo,
        root_ramdisk,
        firmware,
        firmware_network_stack,
        firmware_debug,
        firmware_width,
        firmware_height,
        tpm,
        usb,
        audio,
        microphone,
        window_device,
        window_device_memory,
        secure_boot,
        secure_boot_keys,
        secure_boot_vars,
        qemu_args,
        hypervisor,
        gpu,
        nics,
        extra_disks,
        shares,
        media,
        logins,
        provisions,
        playbooks,
        dev,
    })
}

/// The `@dev` decorator on a machine block (§19.1). One mapping for both
/// kinds: `@dev` says the same thing on a `vm` as on a `container`, and the
/// difference between the two guests is absorbed by the profile the
/// arguments resolve against, never by a branch here.
fn extract_dev(r: &mut Reader) -> Option<DevDecl> {
    let mut d = r.decorator("dev")?;
    Some(DevDecl {
        span: d.span(),
        default: d.bool("default").unspan().unwrap_or(false),
        workspace: d.path("workspace").unspan(),
        workspace_guest: d.string("workspace_guest").unspan(),
    })
}

fn extract_container(b: &Block, issues: &mut IssueList) -> Option<Container> {
    let mut r = Reader::new(b, issues);
    let name = r.label();
    let span = r.span();
    let image = r.required("image", |r, n| r.parsed(n, parse_image_ref));
    let mode = r
        .symbol(
            "mode",
            &[
                ("workload", ContainerMode::Workload),
                ("idle", ContainerMode::Idle),
            ],
        )
        .unspan()
        .unwrap_or_default();
    let clock = r.parsed("clock", parse_clock).unspan().unwrap_or_default();
    let entrypoint = r.opt_string_list("entrypoint");
    let command = r.opt_string_list("command");
    // cinit enters the workdir after `chroot`, where a relative path would
    // resolve against the micro-VM's own tree and not the image's.
    let workdir = match r.string("workdir") {
        Some(w) if !w.value.starts_with('/') => {
            r.issue_at(
                w.span,
                format!(
                    "workdir `{}` must be an absolute path inside the container",
                    w.value
                ),
            );
            None
        }
        w => w.unspan(),
    };
    let user = r.string("user").unspan();
    let profile = r.string("profile").unspan();
    let cpus = r.int_at_least("cpus", 1).unspan();
    let memory = r.size("memory").unspan();
    let ksm = r.bool("ksm").unspan().unwrap_or(false);
    let hypervisor = r.keyword("hypervisor", HypervisorKind::NAMES).unspan();
    let depends_on = r.string_list("depends_on");
    let depends_on_provision = r.string_list("depends_on_provision");
    let dev = extract_dev(&mut r);
    let mut nics = Vec::new();
    let mut env = Vec::new();
    let mut volumes = Vec::new();
    let mut ports = Vec::new();
    let mut healthcheck = None;
    let mut logins = Vec::new();
    let mut provisions = Vec::new();
    let mut playbooks = Vec::new();
    for child in r.children() {
        match child.kind() {
            "nic" => nics.push(extract_nic(&child, r.issues())),
            "env" => {
                if let Some(e) = extract_env(&child, r.issues()) {
                    env.push(e);
                }
            }
            "volume" => {
                if let Some(v) = extract_volume(&child, r.issues()) {
                    volumes.push(v);
                }
            }
            "port" => {
                if let Some(p) = extract_port(&child, r.issues()) {
                    ports.push(p);
                }
            }
            "healthcheck" => healthcheck = extract_healthcheck(&child, r.issues()),
            "login" => {
                if let Some(l) = extract_login(&child, r.issues()) {
                    logins.push(l);
                }
            }
            "provision" => {
                if let Some(p) = extract_provision(&child, r.issues()) {
                    provisions.push(p);
                }
            }
            "playbook" => {
                if let Some(p) = extract_playbook(&child, r.issues()) {
                    playbooks.push(p);
                }
            }
            _ => {}
        }
    }
    let image = image?;
    Some(Container {
        name: name?,
        span,
        image: image.value,
        image_span: image.span,
        mode,
        clock,
        entrypoint,
        command,
        workdir,
        user,
        profile,
        cpus,
        memory,
        ksm,
        hypervisor,
        depends_on,
        depends_on_provision,
        nics,
        env,
        volumes,
        ports,
        healthcheck,
        logins,
        provisions,
        playbooks,
        dev,
    })
}

fn extract_env(b: &Block, issues: &mut IssueList) -> Option<EnvVar> {
    let mut r = Reader::new(b, issues);
    let name = r.required_string("name")?;
    if name.value.is_empty() || name.value.contains('=') {
        r.issue_at(
            name.span,
            format!("malformed environment variable name `{}`", name.value),
        );
        return None;
    }
    let value = r.required_string("value")?;
    Some(EnvVar {
        name: name.value,
        value: value.value,
        span: r.span(),
    })
}

fn extract_volume(b: &Block, issues: &mut IssueList) -> Option<Volume> {
    let mut r = Reader::new(b, issues);
    let span = r.span();
    let host = r.path("host").unspan();
    let name = r.string("name").unspan();
    let source = match (host, name) {
        (Some(h), None) => VolumeSource::Host(h),
        (None, Some(n)) => {
            let ok =
                !n.is_empty() && n != "." && n != ".." && !n.contains('/') && !n.contains('\\');
            if !ok {
                r.issue(format!(
                    "malformed volume name `{n}` — it becomes a directory name"
                ));
                return None;
            }
            VolumeSource::Named(n)
        }
        (Some(_), Some(_)) => {
            r.issue("volume has both `host` and `name` — pick one");
            return None;
        }
        (None, None) => {
            r.issue("volume needs `host = ...` (bind mount) or `name = ...` (named volume)");
            return None;
        }
    };
    let target = r.required_string("target")?;
    if !target.value.starts_with('/') {
        r.issue_at(
            target.span,
            format!(
                "volume target `{}` must be an absolute path inside the container",
                target.value
            ),
        );
        return None;
    }
    Some(Volume {
        source,
        target: target.value,
        read_only: r.bool("read_only").unspan().unwrap_or(false),
        span,
    })
}

/// A forward's `bind` (PRD §9.8): an IPv4 address literal and nothing else —
/// no hostname, no IPv6, no port. Whether the host owns it is found out when
/// the forward is installed.
fn parse_bind(block: &str, s: &str) -> Result<Ipv4Addr, String> {
    s.parse().map_err(|_| {
        format!("{block} {{}}: bind \"{s}\" is not an IPv4 address literal (e.g. \"127.0.0.1\")")
    })
}

fn extract_port(b: &Block, issues: &mut IssueList) -> Option<PortMap> {
    let mut r = Reader::new(b, issues);
    let span = r.span();
    let host_port = r.port("host").unspan();
    let bind = r.parsed("bind", |s| parse_bind("port", s)).unspan();
    let container_port = r.required("container", |r, n| r.port(n))?.value;
    let proto = r.keyword("proto", PROTOS).unspan().unwrap_or(Proto::Tcp);
    Some(PortMap {
        host_port,
        bind,
        container_port,
        proto,
        span,
    })
}

fn extract_healthcheck(b: &Block, issues: &mut IssueList) -> Option<Healthcheck> {
    let mut r = Reader::new(b, issues);
    let span = r.span();
    let command = r.string_list("command");
    if command.is_empty() {
        r.issue("healthcheck requires a non-empty `command`");
        return None;
    }
    let interval = positive_duration(&mut r, "interval", std::time::Duration::from_secs(10));
    let timeout = positive_duration(&mut r, "timeout", std::time::Duration::from_secs(5));
    let start_period = r
        .duration("start_period")
        .unspan()
        .unwrap_or(std::time::Duration::from_secs(10));
    let retries = r.int_at_least("retries", 1).unspan().unwrap_or(3);
    Some(Healthcheck {
        command,
        interval,
        timeout,
        retries,
        start_period,
        span,
    })
}

fn extract_template(b: &Block, issues: &mut IssueList) -> Option<TemplateDef> {
    let mut r = Reader::new(b, issues);
    let name = r.label();
    let span = r.span();
    let arch = r.required("arch", |r, n| r.one_of(n, KNOWN_ARCHES));
    let version = r.required_string("version");
    let mut source = None;
    let mut media = Vec::new();
    let mut provisions = Vec::new();
    let mut playbooks = Vec::new();
    let mut nics = Vec::new();
    let mut extra_disks = Vec::new();
    let mut variants = Vec::new();
    let mut logins = Vec::new();
    let mut gpu = None;
    for child in r.children() {
        match child.kind() {
            "source" => source = extract_source(&child, r.issues()),
            "login" => {
                if let Some(login) = extract_login(&child, r.issues()) {
                    logins.push(login);
                }
            }
            "gpu" => gpu = extract_gpu(&child, r.issues()),
            "media" => {
                if let Some(m) = extract_media(&child, r.issues()) {
                    media.push(m);
                }
            }
            "provision" => {
                if let Some(p) = extract_provision(&child, r.issues()) {
                    provisions.push(p);
                }
            }
            "playbook" => {
                if let Some(p) = extract_playbook(&child, r.issues()) {
                    playbooks.push(p);
                }
            }
            "nic" => nics.push(extract_nic(&child, r.issues())),
            "disk" => {
                if let Some(d) = extract_disk_block(&child, r.issues()) {
                    extra_disks.push(d);
                }
            }
            "variant" => {
                if let Some(v) = extract_template_variant(&child, r.issues()) {
                    variants.push(v);
                }
            }
            _ => {}
        }
    }
    let registry = r.string("registry").unspan();
    let profile = r.string("profile").unspan();
    let cpus = r.int_at_least("cpus", 1).unspan();
    let memory = r.int_at_least("memory", 1).unspan();
    let disk = r.int_at_least("disk", 1).unspan();
    let display = r.string("display").unspan();
    let cpu_model = r.parsed("cpu_model", parse_cpu_model).unspan();
    let hyperv = r.bool("hyperv").unspan();
    let apple_smc = r.bool("apple_smc").unspan();
    let input = r.keyword("input", INPUTS).unspan();
    let tsc = r.keyword("tsc", TSCS).unspan();
    let accel = r.keyword("accel", ACCELS).unspan();
    let board = r.keyword("board", BOARDS).unspan();
    let firmware = r.keyword("firmware", FIRMWARES).unspan();
    let tpm = r.bool("tpm").unspan();
    let secure_boot = r.bool("secure_boot").unspan();
    let secure_boot_keys = r.keyword("secure_boot_keys", SECURE_BOOT_KEYS).unspan();
    let secure_boot_vars = r.path("secure_boot_vars").unspan();
    let m1n1 = r.path("m1n1").unspan();
    let sep_session = r.path("sep_session").unspan();
    let open_apps = r.bool("open_apps").unspan().unwrap_or(false);
    let boot_logo = r.path("boot_logo").unspan();
    let nested = r.bool("nested").unspan().unwrap_or(false);
    let gui = r.bool("gui").unspan().unwrap_or(false);
    let qemu_args = r.string_list("qemu_args");
    let first_boot = r.path("first_boot").unspan();
    let agent = r.bool("agent").unspan().unwrap_or(true);
    // A missing `source` block is a schema error already (`@child("source")`
    // is not optional); saying so again here would just double the report.
    Some(TemplateDef {
        name: name?,
        span,
        arch: arch?.value,
        version: version?.value,
        source: source?,
        logins,
        registry,
        profile,
        cpus,
        memory,
        disk,
        display,
        cpu_model,
        hyperv,
        apple_smc,
        input,
        tsc,
        accel,
        board,
        firmware,
        tpm,
        secure_boot,
        secure_boot_keys,
        secure_boot_vars,
        m1n1,
        sep_session,
        open_apps,
        boot_logo,
        nested,
        gui,
        qemu_args,
        gpu,
        first_boot,
        agent,
        media,
        provisions,
        playbooks,
        nics,
        extra_disks,
        variants,
    })
}

fn extract_template_variant(b: &Block, issues: &mut IssueList) -> Option<TemplateVariantDef> {
    let mut r = Reader::new(b, issues);
    let name = r.label();
    let span = r.span();
    let mut media = Vec::new();
    let mut provisions = Vec::new();
    let mut playbooks = Vec::new();
    let mut nics = Vec::new();
    let mut gpu = None;
    for child in r.children() {
        match child.kind() {
            "media" => {
                if let Some(m) = extract_media(&child, r.issues()) {
                    media.push(m);
                }
            }
            "provision" => {
                if let Some(p) = extract_provision(&child, r.issues()) {
                    provisions.push(p);
                }
            }
            "playbook" => {
                if let Some(p) = extract_playbook(&child, r.issues()) {
                    playbooks.push(p);
                }
            }
            "nic" => nics.push(extract_nic(&child, r.issues())),
            "gpu" => gpu = extract_gpu(&child, r.issues()),
            _ => {}
        }
    }
    let default = r.bool("default").unspan();
    let description = r.string("description").unspan();
    let first_boot = r.path("first_boot").unspan();
    let profile = r.string("profile").unspan();
    let cpus = r.int_at_least("cpus", 1).unspan();
    let memory = r.int_at_least("memory", 1).unspan();
    let display = r.string("display").unspan();
    let cpu_model = r.parsed("cpu_model", parse_cpu_model).unspan();
    let hyperv = r.bool("hyperv").unspan();
    let apple_smc = r.bool("apple_smc").unspan();
    let input = r.keyword("input", INPUTS).unspan();
    let tsc = r.keyword("tsc", TSCS).unspan();
    let accel = r.keyword("accel", ACCELS).unspan();
    let firmware = r.keyword("firmware", FIRMWARES).unspan();
    let tpm = r.bool("tpm").unspan();
    let secure_boot = r.bool("secure_boot").unspan();
    let secure_boot_keys = r.keyword("secure_boot_keys", SECURE_BOOT_KEYS).unspan();
    let qemu_args = r.opt_string_list("qemu_args");
    Some(TemplateVariantDef {
        name: name?,
        span,
        default,
        description,
        first_boot,
        profile,
        cpus,
        memory,
        display,
        cpu_model,
        hyperv,
        apple_smc,
        input,
        tsc,
        accel,
        firmware,
        tpm,
        secure_boot,
        secure_boot_keys,
        qemu_args,
        gpu,
        media,
        provisions,
        playbooks,
        nics,
    })
}

/// The scheme of `url`, when what comes before its `://` is one.
fn url_scheme(url: &str) -> Option<&str> {
    let (scheme, _) = url.split_once("://")?;
    let mut chars = scheme.chars();
    let first = chars.next()?;
    (first.is_ascii_alphabetic()
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')))
    .then_some(scheme)
}

fn extract_source(b: &Block, issues: &mut IssueList) -> Option<TemplateSource> {
    let mut r = Reader::new(b, issues);
    let kind = r.label()?;
    let span = r.span();
    let path = r.path("path").unspan();
    let url = r.string("url").unspan();
    let sha256 = r.string("sha256").unspan();
    let artefact = |r: &mut Reader| -> Option<ArtefactSource> {
        match (path.clone(), url.clone()) {
            (Some(p), None) => Some(ArtefactSource::Path { path: p, span }),
            (None, Some(u)) if !crate::template::artefact::is_https(&u) => {
                // The scheme alone: the rest of a URL can carry credentials.
                let got = url_scheme(&u).map_or_else(
                    || "no scheme".to_string(),
                    |scheme| format!("the scheme `{scheme}`"),
                );
                r.issue(format!(
                    "`url` must start with `https://`, got {got} — `sha256` pins the \
                     content, not who answers (PRD §6.1)"
                ));
                None
            }
            (None, Some(u)) => match sha256.clone() {
                // The artefact cache names its files by this value.
                Some(h) => match crate::template::artefact::digest_name(&h) {
                    Ok(h) => Some(ArtefactSource::Url {
                        url: u,
                        sha256: h,
                        span,
                    }),
                    Err(e) => {
                        r.issue(format!("{e} (PRD §6.1)"));
                        None
                    }
                },
                None => {
                    r.issue("URL sources require `sha256 = ...` (PRD §6.1)");
                    None
                }
            },
            (Some(_), Some(_)) => {
                r.issue("source has both `path` and `url` — pick one");
                None
            }
            (None, None) => {
                r.issue("source requires `path` or `url`");
                None
            }
        }
    };
    match kind.as_str() {
        "iso" => artefact(&mut r).map(TemplateSource::Iso),
        "qcow2" => artefact(&mut r).map(TemplateSource::Qcow2),
        "image" => artefact(&mut r).map(TemplateSource::Image),
        "template" => {
            let Spanned {
                value: from,
                span: from_span,
            } = r.required("from", |r, n| r.parsed(n, parse_template_ref))?;
            match from {
                t @ TemplateRef::Store { .. } => Some(TemplateSource::Template { from: t, span }),
                _ => {
                    r.issue_at(
                        from_span,
                        "layered builds take a local store reference `<arch>/<name>[@<version>]`",
                    );
                    None
                }
            }
        }
        "scratch" => Some(TemplateSource::Scratch { span }),
        other => {
            r.issue(format!(
                "unknown source kind `{other}` (expected iso, qcow2, template, scratch)"
            ));
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Extract `body` as the contents of one lab, returning what survived
    /// alongside every issue raised. Goes through the real schema, so what
    /// the schema rejects shows up here too — which is the point: these
    /// tests are about the field mapping, and the mapping's job stops where
    /// the schema's begins.
    fn lab(body: &str) -> (Option<Lab>, Vec<String>) {
        let src = format!("import <vmlab.wcl>\nlab \"l\" {{\n{body}\n}}\n");
        let doc = super::super::open(&src, "<test>", Some(Path::new("/tmp")))
            .unwrap_or_else(|e| panic!("{body} should parse: {e:?}"));
        let mut issues = super::super::schema_issues(&doc);
        let block = doc.blocks().next().expect("the lab block");
        let lab = extract_lab(&block, &mut issues);
        (lab, issues.iter().map(|i| i.message.clone()).collect())
    }

    #[test]
    fn ports_that_can_never_match_are_refused() {
        let cases = [
            (r#"forward { to = "web:0" }"#, "guest port"),
            (
                r#"redirect { from = "10.0.0.1:0" to = "10.0.0.2:80" }"#,
                "port",
            ),
            (
                r#"redirect { from = "10.0.0.1:80" to = "10.0.0.2:0" }"#,
                "port",
            ),
            (
                r#"block { cidr = "192.0.2.0/24" proto = "icmp" port = 80 }"#,
                "`proto`",
            ),
            (r#"block { cidr = "192.0.2.0/24" port = 80 }"#, "`proto`"),
        ];
        let mut accepted = Vec::new();
        for (rule, expected) in cases {
            let (_, issues) = lab(&format!(r#"segment "s" {{ {rule} }}"#));
            if !issues.iter().any(|issue| issue.contains(expected)) {
                accepted.push((rule, issues));
            }
        }
        assert!(
            accepted.is_empty(),
            "expected port diagnostics for {accepted:?}"
        );
    }

    /// Fields the schema declares required but does not itself check for
    /// (wcl enforces required *child blocks* only). Before ADR-0006 each of
    /// these silently dropped the block it was in and the file still loaded.
    #[test]
    fn a_missing_required_field_is_reported_rather_than_dropped() {
        let cases = [
            (
                "vm \"a\" { template = \"x86_64/t\" media { } }",
                "missing required field `kind`",
            ),
            (
                "vm \"a\" { template = \"x86_64/t\" media { kind = \"iso\" } }",
                "missing required field `from`",
            ),
            (
                "vm \"a\" { template = \"x86_64/t\" share { guest = \"/mnt/x\" } }",
                "missing required field `host`",
            ),
            (
                "record { ip = \"10.0.0.1\" }",
                "missing required field `name`",
            ),
            ("record { name = \"a\" }", "missing required field `ip`"),
            ("on \"vm.crashed\" { }", "missing required field `run`"),
            (
                "vm \"a\" { template = \"x86_64/t\" playbook \"p\" { } }",
                "missing required field `play`",
            ),
            (
                "segment \"s\" { route { via = \"10.0.0.1\" } }",
                "missing required field `dest`",
            ),
            (
                "container \"c\" { image = \"nginx\" port { host = 8080 } }",
                "missing required field `container`",
            ),
        ];
        for (body, expected) in cases {
            let (_, issues) = lab(body);
            assert!(
                issues.iter().any(|m| m == expected),
                "{body}: expected `{expected}`, got {issues:?}"
            );
        }
    }

    /// A playbook run is bounded by `timeout`, one hour when left out, and a
    /// non-positive value is refused rather than defaulted silently.
    #[test]
    fn playbook_timeout_defaults_to_an_hour_and_must_be_positive() {
        let timeout_of = |attr: &str| {
            let (lab_out, issues) = lab(&format!(
                "vm \"a\" {{ template = \"x86_64/t\" playbook \"p\" {{ play = \"x\" {attr} }} }}"
            ));
            (lab_out.unwrap().vms[0].playbooks[0].timeout, issues)
        };

        let (t, issues) = timeout_of("");
        assert_eq!(t, std::time::Duration::from_secs(3600), "{issues:?}");
        assert!(issues.is_empty(), "{issues:?}");

        let (t, issues) = timeout_of("timeout = 2h");
        assert_eq!(t, std::time::Duration::from_secs(7200), "{issues:?}");
        assert!(issues.is_empty(), "{issues:?}");

        for bad in ["timeout = 0s", "timeout = -1"] {
            let (_, issues) = lab(&format!(
                "vm \"a\" {{ template = \"x86_64/t\" playbook \"p\" {{ play = \"x\" {bad} }} }}"
            ));
            assert!(
                issues.iter().any(|m| m.contains("`timeout`")),
                "{bad}: expected a `timeout` issue, got {issues:?}"
            );
        }
    }

    /// One pass, every mistake — a lab author is not fixing one per run.
    #[test]
    fn every_mistake_is_reported_in_one_pass() {
        let (_, issues) = lab("segment \"s\" { subnet = \"10.1\" mtu = 100 }\n\
             vm \"a\" { template = \"x86_64/t\" cpus = 0 }");
        for expected in [
            "malformed CIDR `10.1`",
            "`mtu` must be between 576 and 65535, got 100",
            "`cpus` must be at least 1, got 0",
        ] {
            assert!(
                issues.iter().any(|m| m == expected),
                "missing `{expected}` in {issues:?}"
            );
        }
    }

    /// A block that cannot be built still reports everything else wrong
    /// inside it: the mistake that sinks it does not hide its neighbours.
    #[test]
    fn a_block_that_cannot_be_built_still_reports_what_is_inside_it() {
        // No `template`, so the VM is dropped — but its NIC, its share and
        // its own bad `cpus` are all still reported.
        let (_, issues) =
            lab("vm \"a\" { cpus = 0 nic { ip = \"10.50\" } share { guest = \"/mnt/x\" } }");
        for expected in [
            "missing required field `template`",
            "`cpus` must be at least 1, got 0",
            "malformed IP address `10.50`",
            "missing required field `host`",
        ] {
            assert!(
                issues.iter().any(|m| m == expected),
                "missing `{expected}` in {issues:?}"
            );
        }
    }

    /// The same, for the label: a nameless block does not swallow the
    /// diagnostics for everything it contains.
    #[test]
    fn a_nameless_block_still_reports_what_is_inside_it() {
        let (lab_out, issues) = lab("segment { mtu = 100 }");
        assert!(lab_out.is_some(), "the lab itself is still built");
        assert!(
            issues
                .iter()
                .any(|m| m == "`segment` requires a name label"),
            "{issues:?}"
        );
        assert!(
            issues
                .iter()
                .any(|m| m == "`mtu` must be between 576 and 65535, got 100"),
            "{issues:?}"
        );
    }

    /// Each issue points at the text that caused it, not at the block that
    /// happens to contain it.
    #[test]
    fn an_issue_points_at_the_field_that_caused_it() {
        let src = "import <vmlab.wcl>\nlab \"l\" { segment \"s\" { mtu = 100 } }\n";
        let doc = super::super::open(src, "<test>", Some(Path::new("/tmp"))).unwrap();
        let mut issues = super::super::schema_issues(&doc);
        let block = doc.blocks().next().unwrap();
        extract_lab(&block, &mut issues);
        let span = issues[0].span.expect("positioned");
        assert_eq!(&src[span.offset()..span.offset() + span.len()], "mtu = 100");
    }
}
