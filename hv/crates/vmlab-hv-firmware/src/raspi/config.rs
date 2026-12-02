//! `config.txt` (phase raspi, RF3): the conditional filters, `include`, and
//! the keys that the firmware stage honours. Every other key is named once
//! in the log and ignored.
//!
//! Sources read: RS3, the public Raspberry Pi documentation of `config.txt`
//! (its sections "Conditional filters", "Common options", "Boot options",
//! "Memory options" and "Video options"), *from memory* where the text says
//! so in a comment.

use std::collections::BTreeMap;

use super::overlay::{self, Directive};
use super::{Board, Log};

/// The keys that the firmware stage honours (RF3). `initramfs` is honoured
/// too, written as `initramfs <file> [followkernel|<address>]`.
pub const HONOURED: &[&str] = &[
    "kernel",
    "arm_64bit",
    "os_prefix",
    "overlay_prefix",
    "device_tree",
    "auto_initramfs",
    "cmdline",
    "enable_uart",
    "gpu_mem",
    "gpu_mem_256",
    "gpu_mem_512",
    "gpu_mem_1024",
    "total_mem",
    "framebuffer_width",
    "framebuffer_height",
    "framebuffer_depth",
    "disable_commandline_tags",
    "otg_mode",
];

/// The keys of overlays and parameters (RF7), with their older names
/// `device_tree_overlay` and `device_tree_param` (*from memory*). They are
/// kept in order: the stage applies them after it reads the tree.
const OVERLAYS: &[&str] = &["dtoverlay", "device_tree_overlay"];
const PARAMS: &[&str] = &["dtparam", "device_tree_param"];

/// The keys that would load overlays for hardware that the firmware
/// probes. The machine has no camera and no display to find, and the
/// overlays they would load are never applied (RF7).
const AUTO_DETECT: &[&str] = &["camera_auto_detect", "display_auto_detect"];

/// How deep `include` nests.
const MAX_INCLUDE: usize = 8;
/// How many `include` lines are read in all. The depth alone does not bound
/// the work: a file that includes itself a thousand times is read a
/// thousand to the eighth times within eight levels.
pub const MAX_INCLUDES: usize = 64;
/// How many `dtoverlay` and `dtparam` lines are kept. Each one walks the
/// tree, and an overlay copies it; a megabyte of such lines would hold the
/// reset for minutes.
pub const MAX_DIRECTIVES: usize = 1024;

/// Where an initial RAM disk goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Placement {
    /// Right after the kernel (`followkernel`, and `auto_initramfs`).
    FollowKernel,
    Address(u64),
}

/// The settings of a `config.txt` for one board, after its filters.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Config {
    /// The value of each honoured key, the last line winning.
    pub values: BTreeMap<String, String>,
    /// `initramfs`: the file and where it goes.
    pub initramfs: Option<(String, Placement)>,
    /// `dtoverlay` and `dtparam` lines, in order (RF7).
    pub overlays: Vec<Directive>,
}

impl Config {
    pub fn get(&self, key: &str) -> Option<&str> {
        self.values.get(key).map(String::as_str)
    }

    /// A number in decimal or with `0x`.
    pub fn number(&self, key: &str) -> Option<u64> {
        parse_number(self.get(key)?)
    }

    pub fn flag(&self, key: &str) -> Option<bool> {
        self.number(key).map(|n| n != 0)
    }
}

pub fn parse_number(text: &str) -> Option<u64> {
    let text = text.trim();
    match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(hex) => u64::from_str_radix(hex, 16).ok(),
        None => text.parse().ok(),
    }
}

/// Whether a section filter holds on `board`. `None` for a filter that the
/// stage does not know.
fn filter_holds(filter: &str, board: &Board) -> Option<FilterKind> {
    let filter = filter.trim();
    let lower = filter.to_ascii_lowercase();
    if lower == "all" {
        return Some(FilterKind::All);
    }
    if lower == "none" {
        return Some(FilterKind::None);
    }
    if lower == "tryboot" {
        // The machine never boots the tryboot set.
        return Some(FilterKind::Tryboot(false));
    }
    if let Some(value) = lower.strip_prefix("board-type=") {
        return Some(FilterKind::Model(
            parse_number(value) == Some(u64::from(board.model.board_type())),
        ));
    }
    if super::MODEL_FILTERS.contains(&lower.as_str()) {
        return Some(FilterKind::Model(
            board.model.filters().contains(&lower.as_str()),
        ));
    }
    None
}

enum FilterKind {
    All,
    None,
    Model(bool),
    Tryboot(bool),
}

/// The state of the filters: a model filter replaces the last model
/// filter, a filter of another kind is ANDed with it, `[all]` clears every
/// filter and `[none]` holds nothing until the next `[all]`.
#[derive(Default)]
struct Filters {
    model: Option<bool>,
    tryboot: Option<bool>,
    unknown: Option<bool>,
    none: bool,
}

impl Filters {
    fn active(&self) -> bool {
        !self.none
            && self.model.unwrap_or(true)
            && self.tryboot.unwrap_or(true)
            && self.unknown.unwrap_or(true)
    }
}

/// Parse `config.txt` for `board`. `read` gives the text of an included
/// file, or `None` when it is absent.
pub fn parse(
    text: &str,
    board: &Board,
    read: &mut dyn FnMut(&str) -> Option<String>,
    log: &mut Log,
) -> Config {
    let mut config = Config::default();
    let mut filters = Filters::default();
    let mut state = State::default();
    lines(
        text,
        board,
        read,
        log,
        &mut config,
        &mut filters,
        &mut state,
        0,
    );
    config
}

/// What the lines of every file count together.
#[derive(Default)]
struct State {
    /// The keys named once as ignored.
    ignored: std::collections::BTreeSet<String>,
    /// The `include` lines read so far.
    includes: usize,
    /// Whether the limit of directives has been logged.
    directives_logged: bool,
}

impl State {
    /// Keep one more directive, unless the limit is reached.
    fn directive(&mut self, config: &mut Config, directive: Directive, log: &mut Log) {
        if config.overlays.len() < MAX_DIRECTIVES {
            config.overlays.push(directive);
        } else if !std::mem::replace(&mut self.directives_logged, true) {
            log.ignored(format!(
                "config.txt: more than {MAX_DIRECTIVES} dtoverlay and dtparam lines: the rest \
                 are not applied"
            ));
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn lines(
    text: &str,
    board: &Board,
    read: &mut dyn FnMut(&str) -> Option<String>,
    log: &mut Log,
    config: &mut Config,
    filters: &mut Filters,
    state: &mut State,
    depth: usize,
) {
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or_default().trim();
        if line.is_empty() {
            continue;
        }
        if let Some(section) = line.strip_prefix('[') {
            let section = section.trim_end_matches(']');
            match filter_holds(section, board) {
                Some(FilterKind::All) => *filters = Filters::default(),
                Some(FilterKind::None) => filters.none = true,
                Some(FilterKind::Model(holds)) => filters.model = Some(holds),
                Some(FilterKind::Tryboot(holds)) => filters.tryboot = Some(holds),
                None => {
                    log.ignored(format!(
                        "config.txt: the filter [{section}] is unknown here: its lines are not \
                         applied"
                    ));
                    filters.unknown = Some(false);
                }
            }
            continue;
        }
        if !filters.active() {
            continue;
        }
        if let Some(name) = line
            .strip_prefix("include")
            .filter(|r| r.starts_with([' ', '\t']))
        {
            let name = name.trim();
            if depth >= MAX_INCLUDE {
                log.ignored(format!(
                    "config.txt: include {name} nests deeper than {MAX_INCLUDE}"
                ));
                continue;
            }
            if state.includes >= MAX_INCLUDES {
                log.ignored(format!(
                    "config.txt: include {name} is past the {MAX_INCLUDES} includes that are read"
                ));
                continue;
            }
            state.includes += 1;
            match read(name) {
                Some(included) => {
                    log.honoured(format!("config.txt: include {name}"));
                    lines(
                        &included,
                        board,
                        read,
                        log,
                        config,
                        filters,
                        state,
                        depth + 1,
                    );
                }
                None => log.ignored(format!("config.txt: include {name}: no such file")),
            }
            continue;
        }
        if let Some(rest) = line
            .strip_prefix("initramfs")
            .filter(|r| r.starts_with([' ', '\t']))
        {
            let mut words = rest.split_whitespace();
            let Some(file) = words.next() else { continue };
            let placement = match words.next() {
                None | Some("followkernel") => Placement::FollowKernel,
                Some(address) => match parse_number(address) {
                    Some(address) => Placement::Address(address),
                    None => {
                        log.ignored(format!(
                            "config.txt: initramfs {file} {address}: no address"
                        ));
                        continue;
                    }
                },
            };
            config.initramfs = Some((file.to_string(), placement));
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            log.ignored(format!("config.txt: the line {line:?} is no setting"));
            continue;
        };
        let (key, value) = (key.trim(), value.trim());
        if HONOURED.contains(&key) {
            config.values.insert(key.to_string(), value.to_string());
        } else if OVERLAYS.contains(&key) {
            state.directive(config, overlay::parse_overlay(value), log);
        } else if PARAMS.contains(&key) {
            state.directive(config, Directive::Params(overlay::parse_params(value)), log);
        } else if AUTO_DETECT.contains(&key) {
            if state.ignored.insert(key.to_string()) {
                log.ignored(format!(
                    "config.txt: the key {key} is ignored: the machine has no camera or display \
                     to detect, and the overlays it would load are never applied"
                ));
            }
        } else if state.ignored.insert(key.to_string()) {
            log.ignored(format!("config.txt: the key {key} is ignored"));
        }
    }
}
