//! DNS server state machine for segment gateways (PRD §9.5, §9.9).
//!
//! [`DnsZone`] is the mutable name database: auto-registered guest records,
//! static entries (with `*.`-wildcard support), and sinkhole rules. Every
//! mutating rule insertion returns a `u64` rule id so runtime mutation (PRD
//! §9.9) can remove individual entries again.
//!
//! [`DnsServer`] is sans-I/O: [`DnsServer::handle`] consumes a raw ethernet
//! frame and returns a [`DnsAction`] — either a complete reply frame, a
//! request to forward the query upstream (the gateway performs the socket
//! I/O via [`forward_upstream`] and rebuilds the reply frame from the
//! returned [`DnsRespondCtx`]), or ignore.

use crate::sync::LockRecover;
use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;
use tracing::debug;

use crate::config::model::{MacAddr, SinkholeMode};
use crate::net::frame::{
    ETHERTYPE_IPV4, EthView, IPPROTO_UDP, Ipv4View, UdpView, eth_build, ipv4_build, udp_build,
};

/// UDP port the server answers on.
pub const DNS_PORT: u16 = 53;

pub const QTYPE_A: u16 = 1;
pub const QTYPE_AAAA: u16 = 28;
pub const QTYPE_ANY: u16 = 255;
const QTYPE_CNAME: u16 = 5;
const QTYPE_DNAME: u16 = 39;
pub const QCLASS_IN: u16 = 1;

pub const RCODE_NOERROR: u8 = 0;
pub const RCODE_NXDOMAIN: u8 = 3;
pub const RCODE_NOTIMP: u8 = 4;

/// TTL on every answer we synthesise; short, because records mutate at
/// runtime.
pub const ANSWER_TTL: u32 = 60;

// ---------------------------------------------------------------------------
// Zone
// ---------------------------------------------------------------------------

/// Result of a zone lookup, in precedence order: sinkhole verdicts first,
/// then exact records, then wildcards. Only external misses can forward.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DnsAnswer {
    A(Ipv4Addr),
    Nxdomain,
    /// Sinkholed to 0.0.0.0.
    Zero,
    /// No local answer; an upstream is configured — forward the query.
    Forward,
}

/// Provenance of an exact record: auto-registered by the daemon (guest
/// name → lease/static-IP, PRD §9.5) or declared statically.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RecordKind {
    Dynamic,
    Static,
}

#[derive(Debug, Clone, Copy)]
struct RecordEntry {
    ip: Ipv4Addr,
    kind: RecordKind,
}

#[derive(Debug, Clone)]
struct WildcardRecord {
    id: u64,
    pattern: String,
    ip: Ipv4Addr,
}

#[derive(Debug, Clone)]
struct SinkholeEntry {
    id: u64,
    pattern: String,
    mode: SinkholeMode,
}

/// One segment's name database. All names are stored and matched lowercase
/// without a trailing dot.
#[derive(Debug, Clone)]
pub struct DnsZone {
    /// Lab DNS suffix (default `vmlab.internal`); [`DnsZone::register`]
    /// appends it to bare names.
    pub suffix: String,
    /// Upstream resolver for external misses. Without one, all misses get NXDOMAIN.
    pub upstream: Option<SocketAddr>,
    /// Exact FQDN → address (auto-registrations and exact static entries).
    records: HashMap<String, RecordEntry>,
    /// Lease-backed records overlaid on the lab segment's configured names.
    lease_records: HashMap<String, Ipv4Addr>,
    /// `*.suffix` static entries.
    wildcards: Vec<WildcardRecord>,
    sinkholes: Vec<SinkholeEntry>,
    /// Rule id → exact-record name, for removal of static exact entries.
    rule_names: HashMap<u64, String>,
    next_id: u64,
}

/// Lowercase, no trailing dot.
fn normalize(name: &str) -> String {
    name.trim_end_matches('.').to_ascii_lowercase()
}

/// Does `pattern` match `name`? A leading `*.` label matches one or more
/// extra labels; anything else is an exact match.
fn pattern_matches(pattern: &str, name: &str) -> bool {
    if let Some(rest) = pattern.strip_prefix("*.") {
        name.len() > rest.len() + 1
            && name.ends_with(rest)
            && name.as_bytes()[name.len() - rest.len() - 1] == b'.'
    } else {
        pattern == name
    }
}

/// Match specificity: more labels beat fewer; exact beats wildcard.
fn specificity(pattern: &str) -> (usize, bool) {
    (pattern.split('.').count(), !pattern.starts_with("*."))
}

impl DnsZone {
    pub fn new(suffix: impl Into<String>) -> Self {
        Self {
            suffix: normalize(&suffix.into()),
            upstream: None,
            records: HashMap::new(),
            lease_records: HashMap::new(),
            wildcards: Vec::new(),
            sinkholes: Vec::new(),
            rule_names: HashMap::new(),
            next_id: 0,
        }
    }

    fn alloc_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    /// Match the zone apex or a descendant on a DNS label boundary.
    fn is_local(&self, name: &str) -> bool {
        name.strip_suffix(&self.suffix)
            .is_some_and(|prefix| prefix.is_empty() || prefix.ends_with('.'))
    }

    /// Fully qualify a name against the zone suffix (no-op when it already
    /// carries it).
    fn fqdn(&self, name: &str) -> String {
        let n = normalize(name);
        if self.is_local(&n) {
            n
        } else {
            format!("{n}.{}", self.suffix)
        }
    }

    /// Auto-register a guest record (PRD §9.5). Bare names get the zone
    /// suffix appended; replaces any previous registration of the name.
    pub fn register(&mut self, name: &str, ip: Ipv4Addr) {
        let fqdn = self.fqdn(name);
        self.records.insert(
            fqdn,
            RecordEntry {
                ip,
                kind: RecordKind::Dynamic,
            },
        );
    }

    /// Remove an auto-registered record. Returns whether it existed.
    /// ([`Self::register`]'s inverse: a global segment's zone outlives the
    /// labs that register into it, and drops their names as they detach.)
    pub fn unregister(&mut self, name: &str) -> bool {
        let fqdn = self.fqdn(name);
        self.records.remove(&fqdn).is_some()
    }

    /// Replace the lab segment's lease-backed names with the current snapshot.
    pub fn set_lease_records<'a>(
        &mut self,
        lab: &str,
        machines: impl IntoIterator<Item = (&'a str, Ipv4Addr)>,
    ) {
        self.lease_records = machines
            .into_iter()
            .flat_map(|(vm, ip)| [(self.fqdn(&format!("{vm}.{lab}")), ip), (self.fqdn(vm), ip)])
            .collect();
    }

    /// Add a static entry — exact name or `*.`-wildcard pattern, taken
    /// verbatim (no suffix appending). Returns the rule id for later
    /// removal.
    pub fn set_static(&mut self, pattern: &str, ip: Ipv4Addr) -> u64 {
        let id = self.alloc_id();
        let p = normalize(pattern);
        if p.starts_with("*.") {
            self.wildcards.push(WildcardRecord { id, pattern: p, ip });
        } else {
            self.records.insert(
                p.clone(),
                RecordEntry {
                    ip,
                    kind: RecordKind::Static,
                },
            );
            self.rule_names.insert(id, p);
        }
        id
    }

    /// Add a sinkhole rule (PRD §9.9). Returns the rule id.
    pub fn add_sinkhole(&mut self, pattern: &str, mode: SinkholeMode) -> u64 {
        let id = self.alloc_id();
        self.sinkholes.push(SinkholeEntry {
            id,
            pattern: normalize(pattern),
            mode,
        });
        id
    }

    /// Remove a rule previously added by [`set_static`] or
    /// [`add_sinkhole`]. Returns whether anything was removed.
    ///
    /// [`set_static`]: DnsZone::set_static
    /// [`add_sinkhole`]: DnsZone::add_sinkhole
    pub fn remove_rule(&mut self, id: u64) -> bool {
        if let Some(name) = self.rule_names.remove(&id) {
            return self.records.remove(&name).is_some();
        }
        let before = self.wildcards.len() + self.sinkholes.len();
        self.wildcards.retain(|w| w.id != id);
        self.sinkholes.retain(|s| s.id != id);
        before != self.wildcards.len() + self.sinkholes.len()
    }

    /// Resolve a query name. Precedence: sinkhole (most-specific pattern
    /// wins, declaration order breaks ties) > exact record > wildcard.
    /// The zone is authoritative for its suffix, including missing names.
    pub fn lookup(&self, qname: &str) -> DnsAnswer {
        let name = normalize(qname);

        if let Some(mode) = self.sinkhole(&name) {
            return match mode {
                SinkholeMode::Nxdomain => DnsAnswer::Nxdomain,
                SinkholeMode::Zero => DnsAnswer::Zero,
            };
        }

        if let Some(&ip) = self.lease_records.get(&name) {
            return DnsAnswer::A(ip);
        }
        if let Some(entry) = self.records.get(&name) {
            return DnsAnswer::A(entry.ip);
        }

        let mut best: Option<(&WildcardRecord, (usize, bool))> = None;
        for w in &self.wildcards {
            if pattern_matches(&w.pattern, &name) {
                let k = specificity(&w.pattern);
                if best.is_none_or(|(_, bk)| k > bk) {
                    best = Some((w, k));
                }
            }
        }
        if let Some((w, _)) = best {
            return DnsAnswer::A(w.ip);
        }

        if self.upstream.is_some() && !self.is_local(&name) {
            DnsAnswer::Forward
        } else {
            DnsAnswer::Nxdomain
        }
    }

    /// The mode of the sinkhole that holds `name`: the most specific
    /// pattern that matches it, declaration order breaking ties.
    fn sinkhole(&self, name: &str) -> Option<SinkholeMode> {
        let name = normalize(name);
        let mut best: Option<(&SinkholeEntry, (usize, bool))> = None;
        for s in &self.sinkholes {
            if pattern_matches(&s.pattern, &name) {
                let k = specificity(&s.pattern);
                if best.is_none_or(|(_, bk)| k > bk) {
                    best = Some((s, k));
                }
            }
        }
        best.map(|(s, _)| s.mode)
    }

    /// Serializable copy of the zone's contents for display surfaces (the
    /// web console's live DNS table). Records sorted by name — the map's
    /// iteration order is unstable.
    pub fn snapshot(&self) -> DnsZoneSnapshot {
        let mut records: Vec<DnsRecordEntry> = self
            .records
            .iter()
            .filter(|(name, _)| !self.lease_records.contains_key(*name))
            .map(|(name, e)| DnsRecordEntry {
                name: name.clone(),
                ip: e.ip,
                kind: e.kind,
            })
            .chain(self.lease_records.iter().map(|(name, &ip)| DnsRecordEntry {
                name: name.clone(),
                ip,
                kind: RecordKind::Dynamic,
            }))
            .collect();
        records.sort_by(|a, b| a.name.cmp(&b.name));
        DnsZoneSnapshot {
            suffix: self.suffix.clone(),
            records,
            wildcards: self
                .wildcards
                .iter()
                .map(|w| DnsWildcardEntry {
                    id: w.id,
                    pattern: w.pattern.clone(),
                    ip: w.ip,
                })
                .collect(),
            sinkholes: self
                .sinkholes
                .iter()
                .map(|s| DnsSinkholeSnapshot {
                    id: s.id,
                    pattern: s.pattern.clone(),
                    mode: s.mode,
                })
                .collect(),
        }
    }
}

/// One exact record in a [`DnsZoneSnapshot`].
#[derive(Debug, Clone, Serialize)]
pub struct DnsRecordEntry {
    pub name: String,
    pub ip: Ipv4Addr,
    pub kind: RecordKind,
}

/// One `*.`-wildcard static entry in a [`DnsZoneSnapshot`].
#[derive(Debug, Clone, Serialize)]
pub struct DnsWildcardEntry {
    pub id: u64,
    pub pattern: String,
    pub ip: Ipv4Addr,
}

/// One sinkhole rule in a [`DnsZoneSnapshot`].
#[derive(Debug, Clone, Serialize)]
pub struct DnsSinkholeSnapshot {
    pub id: u64,
    pub pattern: String,
    pub mode: SinkholeMode,
}

/// Point-in-time, serializable view of a [`DnsZone`] (see
/// [`DnsZone::snapshot`]).
#[derive(Debug, Clone, Serialize)]
pub struct DnsZoneSnapshot {
    pub suffix: String,
    pub records: Vec<DnsRecordEntry>,
    pub wildcards: Vec<DnsWildcardEntry>,
    pub sinkholes: Vec<DnsSinkholeSnapshot>,
}

// ---------------------------------------------------------------------------
// Server
// ---------------------------------------------------------------------------

/// Everything needed to wrap a DNS payload back into an ethernet frame for
/// the client, captured from the query frame.
#[derive(Debug, Clone, Copy)]
pub struct DnsRespondCtx {
    pub client_mac: MacAddr,
    pub server_mac: MacAddr,
    pub client_ip: Ipv4Addr,
    pub server_ip: Ipv4Addr,
    pub client_port: u16,
}

impl DnsRespondCtx {
    /// Wrap a raw DNS message into the full server→client ethernet frame.
    /// `None` when the payload cannot fit an IPv4 packet.
    pub fn build_frame(&self, dns_payload: &[u8]) -> Option<Vec<u8>> {
        let udp = udp_build(
            self.server_ip,
            self.client_ip,
            DNS_PORT,
            self.client_port,
            dns_payload,
        )?;
        let ip = ipv4_build(self.server_ip, self.client_ip, IPPROTO_UDP, 64, &udp, 0)?;
        Some(eth_build(
            self.client_mac,
            self.server_mac,
            ETHERTYPE_IPV4,
            &ip,
        ))
    }
}

/// Verdict of [`DnsServer::handle`] for one frame.
#[derive(Debug)]
pub enum DnsAction {
    /// Send this complete ethernet frame back out the port.
    Reply(Vec<u8>),
    /// Forward `raw_query` to `upstream`; wrap whatever comes back with
    /// `respond.build_frame(...)`.
    ForwardUpstream {
        upstream: SocketAddr,
        /// The query's DNS transaction id (also embedded in `raw_query`;
        /// production forwards the raw bytes, tests assert on this).
        #[allow(dead_code)]
        query_id: u16,
        raw_query: Vec<u8>,
        respond: DnsRespondCtx,
    },
    /// Not a DNS query for us (or malformed): do nothing.
    Ignore,
}

/// The DNS protocol engine over a shared [`DnsZone`].
#[derive(Clone)]
pub struct DnsServer {
    zone: Arc<Mutex<DnsZone>>,
}

impl DnsServer {
    /// Own a fresh zone. A gateway wraps its shared zone instead.
    pub fn new(zone: DnsZone) -> Self {
        Self {
            zone: Arc::new(Mutex::new(zone)),
        }
    }

    /// Wrap an already-shared zone (the gateway hands the same `Arc` out for
    /// runtime mutation).
    pub fn shared(zone: Arc<Mutex<DnsZone>>) -> Self {
        Self { zone }
    }

    /// Process one ethernet frame addressed to UDP port 53. A reply leaves
    /// with `server_mac`, the server's own MAC, as its ethernet source. It
    /// is never the ethernet destination of the query: the client chooses
    /// that field, and a switch learns the source of a reply on the server's
    /// port (second networking review, F21).
    pub fn handle(&self, eth_frame: &[u8], server_mac: MacAddr) -> DnsAction {
        let Some(eth) = EthView::parse(eth_frame) else {
            return DnsAction::Ignore;
        };
        if eth.ethertype() != ETHERTYPE_IPV4 {
            return DnsAction::Ignore;
        }
        let Some(ip) = Ipv4View::parse(eth.payload()) else {
            return DnsAction::Ignore;
        };
        if ip.proto() != IPPROTO_UDP {
            return DnsAction::Ignore;
        }
        let Some(udp) = UdpView::parse(ip.payload()) else {
            return DnsAction::Ignore;
        };
        if udp.dst_port() != DNS_PORT {
            return DnsAction::Ignore;
        }
        let msg = udp.payload();
        if msg.len() < 12 || msg[2] & 0x80 != 0 {
            return DnsAction::Ignore; // truncated, or a response
        }
        let qdcount = u16::from_be_bytes([msg[4], msg[5]]);
        if qdcount != 1 {
            return DnsAction::Ignore;
        }
        let Some((qname, off)) = parse_qname(msg, 12) else {
            return DnsAction::Ignore;
        };
        let Some(rest) = msg.get(off..off + 4) else {
            return DnsAction::Ignore;
        };
        let qtype = u16::from_be_bytes([rest[0], rest[1]]);
        let qclass = u16::from_be_bytes([rest[2], rest[3]]);
        let question_end = off + 4;

        let respond = DnsRespondCtx {
            client_mac: eth.src_mac(),
            server_mac,
            client_ip: ip.src(),
            server_ip: ip.dst(),
            client_port: udp.src_port(),
        };
        let reply = |payload: Vec<u8>| match respond.build_frame(&payload) {
            Some(frame) => DnsAction::Reply(frame),
            None => DnsAction::Ignore,
        };
        let nxdomain = || reply(build_response(msg, question_end, RCODE_NXDOMAIN, None));

        let (answer, upstream) = {
            let zone = self.zone.lock_recover();
            (zone.lookup(&qname), zone.upstream)
        };

        let opcode = (msg[2] >> 3) & 0x0F;
        if opcode != 0 || qclass != QCLASS_IN {
            // Not served here. Only a name the zone has no verdict on goes
            // upstream: a sinkholed name, or one of the lab's own, stays in.
            return match (answer, upstream) {
                (DnsAnswer::Forward, Some(u)) => forward_action(u, msg, respond),
                _ => reply(build_response(msg, question_end, RCODE_NOTIMP, None)),
            };
        }

        debug!(name = %qname, qtype, ?answer, "DNS query");
        match qtype {
            QTYPE_A | QTYPE_ANY => match answer {
                DnsAnswer::A(a) => reply(build_response(msg, question_end, RCODE_NOERROR, Some(a))),
                DnsAnswer::Zero => reply(build_response(
                    msg,
                    question_end,
                    RCODE_NOERROR,
                    Some(Ipv4Addr::UNSPECIFIED),
                )),
                DnsAnswer::Nxdomain => nxdomain(),
                DnsAnswer::Forward => match upstream {
                    Some(u) => forward_action(u, msg, respond),
                    None => nxdomain(),
                },
            },
            // Known names have no AAAA records: empty NOERROR so clients
            // fall back to A. Unknown names take the same path as A.
            QTYPE_AAAA => match answer {
                DnsAnswer::A(_) | DnsAnswer::Zero => {
                    reply(build_response(msg, question_end, RCODE_NOERROR, None))
                }
                DnsAnswer::Nxdomain => nxdomain(),
                DnsAnswer::Forward => match upstream {
                    Some(u) => forward_action(u, msg, respond),
                    None => nxdomain(),
                },
            },
            // Every other type (HTTPS, SVCB, CNAME, TXT, ...). The zone's
            // verdict is on the name, not on a record type (§9.9): a name it
            // holds has an address and nothing else, so an empty NOERROR,
            // and a sinkholed one is refused. Only a name the zone has no
            // verdict on is forwarded.
            _ => match answer {
                DnsAnswer::A(_) | DnsAnswer::Zero => {
                    reply(build_response(msg, question_end, RCODE_NOERROR, None))
                }
                DnsAnswer::Nxdomain => nxdomain(),
                DnsAnswer::Forward => match upstream {
                    Some(u) => forward_action(u, msg, respond),
                    None => nxdomain(),
                },
            },
        }
    }
}

impl DnsServer {
    /// The answer to the query in `eth_frame` when a sinkhole holds its
    /// name, else `None`: for a segment another daemon serves, where only
    /// the sinkholes of this zone count.
    pub fn sinkhole_reply(&self, eth_frame: &[u8], server_mac: MacAddr) -> Option<Vec<u8>> {
        let eth = EthView::parse(eth_frame).filter(|e| e.ethertype() == ETHERTYPE_IPV4)?;
        let ip = Ipv4View::parse(eth.payload()).filter(|ip| ip.proto() == IPPROTO_UDP)?;
        let udp = UdpView::parse(ip.payload()).filter(|udp| udp.dst_port() == DNS_PORT)?;
        let (name, _) = parse_qname(udp.payload(), 12)?;
        self.zone.lock_recover().sinkhole(&name)?;
        match self.handle(eth_frame, server_mac) {
            DnsAction::Reply(frame) => Some(frame),
            DnsAction::ForwardUpstream { .. } | DnsAction::Ignore => None,
        }
    }

    /// What reaches the guest of `resp`, the upstream's answer to `query`
    /// (review networking-2 F33). The sinkhole holds for every name of the
    /// answer section, the owner of each record and the target of a CNAME
    /// or DNAME, not only for the question: an alias outside a sinkhole
    /// that leads into one is answered as the sinkholed name would be. An
    /// answer this cannot read is not relayed (`None`), since what it holds
    /// cannot be checked.
    pub fn screen_upstream(&self, query: &[u8], resp: &[u8]) -> Option<Vec<u8>> {
        let names = answer_names(resp)?;
        let hit = {
            let zone = self.zone.lock_recover();
            names.iter().find_map(|name| zone.sinkhole(name))
        };
        let Some(mode) = hit else {
            return Some(resp.to_vec());
        };
        debug!(?names, ?mode, "upstream DNS answer leads into a sinkhole");
        let (_, off) = parse_qname(query, 12)?;
        let qtype = u16::from_be_bytes([*query.get(off)?, *query.get(off + 1)?]);
        let question_end = off + 4;
        if query.len() < question_end {
            return None;
        }
        Some(match mode {
            SinkholeMode::Nxdomain => build_response(query, question_end, RCODE_NXDOMAIN, None),
            SinkholeMode::Zero => {
                let zero = matches!(qtype, QTYPE_A | QTYPE_ANY).then_some(Ipv4Addr::UNSPECIFIED);
                build_response(query, question_end, RCODE_NOERROR, zero)
            }
        })
    }
}

/// Every name of a DNS message's answer section: the owner of each record,
/// and the target of each CNAME and DNAME. `None` when the message does not
/// parse.
fn answer_names(msg: &[u8]) -> Option<Vec<String>> {
    if msg.len() < 12 {
        return None;
    }
    let qdcount = u16::from_be_bytes([msg[4], msg[5]]);
    let ancount = u16::from_be_bytes([msg[6], msg[7]]);
    let mut off = 12;
    for _ in 0..qdcount {
        let (_, end) = read_name(msg, off)?;
        off = end + 4;
    }
    let mut names = Vec::new();
    for _ in 0..ancount {
        let (owner, end) = read_name(msg, off)?;
        let fixed = msg.get(end..end + 10)?;
        let rtype = u16::from_be_bytes([fixed[0], fixed[1]]);
        let rdlen = usize::from(u16::from_be_bytes([fixed[8], fixed[9]]));
        let rdata = end + 10;
        msg.get(rdata..rdata + rdlen)?;
        names.push(owner);
        if matches!(rtype, QTYPE_CNAME | QTYPE_DNAME) {
            names.push(read_name(msg, rdata)?.0);
        }
        off = rdata + rdlen;
    }
    Some(names)
}

/// Read a possibly compressed name at `off`: the lowercased dotted name and
/// the offset just past it where it starts. A pointer loop, a reserved label
/// type or a name past 255 bytes is `None`.
fn read_name(msg: &[u8], mut off: usize) -> Option<(String, usize)> {
    let mut name = String::new();
    let mut end = None;
    let mut jumps = 0;
    loop {
        let len = *msg.get(off)?;
        match len & 0xC0 {
            0x00 if len == 0 => {
                off += 1;
                break;
            }
            0x00 => {
                let len = usize::from(len);
                let label = msg.get(off + 1..off + 1 + len)?;
                if !name.is_empty() {
                    name.push('.');
                }
                name.extend(label.iter().map(|b| char::from(b.to_ascii_lowercase())));
                if name.len() > 255 {
                    return None;
                }
                off += 1 + len;
            }
            0xC0 => {
                let target = (usize::from(len & 0x3F) << 8) | usize::from(*msg.get(off + 1)?);
                end.get_or_insert(off + 2);
                jumps += 1;
                if jumps > 64 {
                    return None;
                }
                off = target;
            }
            _ => return None,
        }
    }
    Some((name, end.unwrap_or(off)))
}

fn forward_action(upstream: SocketAddr, msg: &[u8], respond: DnsRespondCtx) -> DnsAction {
    DnsAction::ForwardUpstream {
        upstream,
        query_id: u16::from_be_bytes([msg[0], msg[1]]),
        raw_query: msg.to_vec(),
        respond,
    }
}

// ---------------------------------------------------------------------------
// Wire format
// ---------------------------------------------------------------------------

/// Parse an uncompressed question name starting at `off`; returns the
/// lowercased dotted name and the offset just past the terminating zero
/// label. Compression pointers are rejected (queries never need them).
fn parse_qname(msg: &[u8], mut off: usize) -> Option<(String, usize)> {
    let mut name = String::new();
    loop {
        let len = usize::from(*msg.get(off)?);
        if len == 0 {
            off += 1;
            break;
        }
        if len > 63 {
            return None; // compression pointer or malformed length
        }
        let label = msg.get(off + 1..off + 1 + len)?;
        if !name.is_empty() {
            name.push('.');
        }
        for &b in label {
            name.push(char::from(b.to_ascii_lowercase()));
        }
        if name.len() > 255 {
            return None;
        }
        off += 1 + len;
    }
    Some((name, off))
}

/// Encode a dotted name as DNS labels (query-building helper for the DNS
/// and gateway tests; production only parses queries).
#[cfg(test)]
pub fn encode_qname(name: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(name.len() + 2);
    for label in name.trim_end_matches('.').split('.') {
        debug_assert!(label.len() <= 63, "DNS label too long");
        out.push(label.len() as u8);
        out.extend_from_slice(label.as_bytes());
    }
    out.push(0);
    out
}

/// Build a response message echoing the query's id and question. `answer`
/// adds one A record (name compressed as a pointer to offset 12).
fn build_response(
    query: &[u8],
    question_end: usize,
    rcode: u8,
    answer: Option<Ipv4Addr>,
) -> Vec<u8> {
    let mut out = Vec::with_capacity(question_end + 16);
    out.extend_from_slice(&query[..2]); // id
    // QR=1, opcode copied, AA=1, TC=0, RD copied.
    out.push(0x80 | (query[2] & 0x78) | 0x04 | (query[2] & 0x01));
    // RA=1, Z=0, RCODE.
    out.push(0x80 | (rcode & 0x0F));
    out.extend_from_slice(&1u16.to_be_bytes()); // qdcount
    out.extend_from_slice(&u16::from(answer.is_some()).to_be_bytes()); // ancount
    out.extend_from_slice(&0u16.to_be_bytes()); // nscount
    out.extend_from_slice(&0u16.to_be_bytes()); // arcount
    out.extend_from_slice(&query[12..question_end]); // question echoed
    if let Some(ip) = answer {
        out.extend_from_slice(&[0xC0, 0x0C]); // pointer to the question name
        out.extend_from_slice(&QTYPE_A.to_be_bytes());
        out.extend_from_slice(&QCLASS_IN.to_be_bytes());
        out.extend_from_slice(&ANSWER_TTL.to_be_bytes());
        out.extend_from_slice(&4u16.to_be_bytes());
        out.extend_from_slice(&ip.octets());
    }
    out
}

// ---------------------------------------------------------------------------
// Upstream forwarding I/O
// ---------------------------------------------------------------------------

/// Forward a raw DNS query to an upstream resolver over UDP and return the
/// raw response, or `None` on timeout, I/O error, or a mismatched reply id.
pub async fn forward_upstream(
    upstream: SocketAddr,
    raw_query: &[u8],
    timeout: Duration,
) -> Option<Vec<u8>> {
    let bind: SocketAddr = if upstream.is_ipv4() {
        "0.0.0.0:0".parse().expect("static addr")
    } else {
        "[::]:0".parse().expect("static addr")
    };
    let sock = tokio::net::UdpSocket::bind(bind).await.ok()?;
    sock.connect(upstream).await.ok()?;
    sock.send(raw_query).await.ok()?;
    let mut buf = vec![0u8; 4096];
    let n = tokio::time::timeout(timeout, sock.recv(&mut buf))
        .await
        .ok()?
        .ok()?;
    buf.truncate(n);
    if buf.len() < 2 || raw_query.len() < 2 || buf[..2] != raw_query[..2] {
        debug!(%upstream, "upstream DNS reply id mismatch");
        return None;
    }
    Some(buf)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    const CLIENT_MAC: MacAddr = MacAddr([0x02, 0, 0, 0, 0, 9]);
    const SERVER_MAC: MacAddr = MacAddr([0x52, 0x56, 0, 0, 0, 1]);
    const CLIENT_IP: Ipv4Addr = Ipv4Addr::new(10, 213, 1, 50);
    const SERVER_IP: Ipv4Addr = Ipv4Addr::new(10, 213, 1, 1);
    const CLIENT_PORT: u16 = 40000;

    fn ip(n: u8) -> Ipv4Addr {
        Ipv4Addr::new(10, 213, 1, n)
    }

    fn upstream() -> SocketAddr {
        "192.0.2.1:53".parse().unwrap()
    }

    fn build_query(id: u16, name: &str, qtype: u16) -> Vec<u8> {
        let mut q = Vec::new();
        q.extend_from_slice(&id.to_be_bytes());
        q.extend_from_slice(&[0x01, 0x00]); // RD set
        q.extend_from_slice(&1u16.to_be_bytes()); // qd
        q.extend_from_slice(&0u16.to_be_bytes()); // an
        q.extend_from_slice(&0u16.to_be_bytes()); // ns
        q.extend_from_slice(&0u16.to_be_bytes()); // ar
        q.extend_from_slice(&encode_qname(name));
        q.extend_from_slice(&qtype.to_be_bytes());
        q.extend_from_slice(&QCLASS_IN.to_be_bytes());
        q
    }

    fn query_frame(id: u16, name: &str, qtype: u16) -> Vec<u8> {
        let q = build_query(id, name, qtype);
        let udp = udp_build(CLIENT_IP, SERVER_IP, CLIENT_PORT, DNS_PORT, &q).unwrap();
        let ipp = ipv4_build(CLIENT_IP, SERVER_IP, IPPROTO_UDP, 64, &udp, 3).unwrap();
        eth_build(SERVER_MAC, CLIENT_MAC, ETHERTYPE_IPV4, &ipp)
    }

    /// (id, rcode, ancount, answer = (rtype, ttl, addr)).
    fn parse_reply(frame: &[u8]) -> (u16, u8, u16, Option<(u16, u32, Ipv4Addr)>) {
        let eth = EthView::parse(frame).unwrap();
        assert_eq!(eth.ethertype(), ETHERTYPE_IPV4);
        assert_eq!(eth.dst_mac(), CLIENT_MAC);
        assert_eq!(eth.src_mac(), SERVER_MAC);
        let ipp = Ipv4View::parse(eth.payload()).unwrap();
        assert!(ipp.checksum_valid());
        assert_eq!(ipp.src(), SERVER_IP);
        assert_eq!(ipp.dst(), CLIENT_IP);
        let udp = UdpView::parse(ipp.payload()).unwrap();
        assert!(udp.checksum_valid(ipp.src(), ipp.dst()));
        assert_eq!(udp.src_port(), DNS_PORT);
        assert_eq!(udp.dst_port(), CLIENT_PORT);
        let m = udp.payload();
        let id = u16::from_be_bytes([m[0], m[1]]);
        assert_ne!(m[2] & 0x80, 0, "QR must be set on responses");
        assert_ne!(m[2] & 0x04, 0, "AA must be set on local responses");
        let rcode = m[3] & 0x0F;
        let ancount = u16::from_be_bytes([m[6], m[7]]);
        // Skip the echoed question.
        let mut off = 12;
        while m[off] != 0 {
            off += 1 + usize::from(m[off]);
        }
        off += 1 + 4;
        let answer = (ancount == 1).then(|| {
            assert_eq!(&m[off..off + 2], &[0xC0, 0x0C], "compression pointer");
            let rtype = u16::from_be_bytes([m[off + 2], m[off + 3]]);
            assert_eq!(u16::from_be_bytes([m[off + 4], m[off + 5]]), QCLASS_IN);
            let ttl = u32::from_be_bytes([m[off + 6], m[off + 7], m[off + 8], m[off + 9]]);
            assert_eq!(u16::from_be_bytes([m[off + 10], m[off + 11]]), 4);
            (
                rtype,
                ttl,
                Ipv4Addr::new(m[off + 12], m[off + 13], m[off + 14], m[off + 15]),
            )
        });
        (id, rcode, ancount, answer)
    }

    // -- zone -----------------------------------------------------------------

    #[test]
    fn cleared_lease_records_reveal_configured_records() {
        let mut zone = DnsZone::new("vmlab.internal");
        let qualified = "web.demo.vmlab.internal";
        let short = "web.vmlab.internal";
        zone.register("web.demo", ip(10));
        zone.set_static(short, ip(11));
        zone.set_lease_records("demo", [("web", ip(20))]);
        for name in [qualified, short] {
            assert_eq!(zone.lookup(name), DnsAnswer::A(ip(20)));
        }
        let active = zone.snapshot().records;
        assert_eq!(active.len(), 2);
        assert!(
            active
                .iter()
                .all(|r| r.ip == ip(20) && r.kind == RecordKind::Dynamic)
        );

        zone.set_lease_records("demo", []);
        assert_eq!(zone.lookup(qualified), DnsAnswer::A(ip(10)));
        assert_eq!(zone.lookup(short), DnsAnswer::A(ip(11)));
    }

    #[test]
    fn register_appends_suffix_and_unregister_removes() {
        let mut z = DnsZone::new("vmlab.internal");
        z.register("dc01.ad-lab", ip(10));
        assert_eq!(z.lookup("dc01.ad-lab.vmlab.internal"), DnsAnswer::A(ip(10)));
        // Already-qualified names are not double-suffixed.
        z.register("web.ad-lab.vmlab.internal", ip(11));
        assert_eq!(z.lookup("web.ad-lab.vmlab.internal"), DnsAnswer::A(ip(11)));
        assert!(z.unregister("dc01.ad-lab"));
        assert!(!z.unregister("dc01.ad-lab"));
        assert_eq!(z.lookup("dc01.ad-lab.vmlab.internal"), DnsAnswer::Nxdomain);
    }

    #[test]
    fn registrations_that_differ_only_in_case_share_one_record() {
        let mut z = DnsZone::new("vmlab.internal");
        z.register("Web", ip(10));
        assert_eq!(z.lookup("web.vmlab.internal"), DnsAnswer::A(ip(10)));
        z.register("web", ip(11));
        assert_eq!(z.lookup("web.vmlab.internal"), DnsAnswer::A(ip(11)));
        assert_eq!(z.lookup("Web.vmlab.internal"), DnsAnswer::A(ip(11)));
    }

    #[test]
    fn lookup_precedence_matrix() {
        let mut z = DnsZone::new("vmlab.internal");
        z.upstream = Some(upstream());

        // Nothing matches: forward (upstream set).
        assert_eq!(z.lookup("unknown.example.com"), DnsAnswer::Forward);

        // Wildcard.
        z.set_static("*.example.com", ip(1));
        assert_eq!(z.lookup("a.example.com"), DnsAnswer::A(ip(1)));
        // The wildcard does not match its own apex.
        assert_eq!(z.lookup("example.com"), DnsAnswer::Forward);
        // ...but matches deeper names.
        assert_eq!(z.lookup("x.y.example.com"), DnsAnswer::A(ip(1)));

        // Exact beats wildcard.
        let exact_id = z.set_static("a.example.com", ip(2));
        assert_eq!(z.lookup("a.example.com"), DnsAnswer::A(ip(2)));
        assert_eq!(z.lookup("b.example.com"), DnsAnswer::A(ip(1)));

        // Sinkhole beats exact.
        let sink_id = z.add_sinkhole("a.example.com", SinkholeMode::Nxdomain);
        assert_eq!(z.lookup("a.example.com"), DnsAnswer::Nxdomain);

        // Removing rules by id restores the lower-precedence answers.
        assert!(z.remove_rule(sink_id));
        assert_eq!(z.lookup("a.example.com"), DnsAnswer::A(ip(2)));
        assert!(z.remove_rule(exact_id));
        assert_eq!(z.lookup("a.example.com"), DnsAnswer::A(ip(1)));
        assert!(!z.remove_rule(9999));
    }

    #[test]
    fn no_upstream_means_nxdomain() {
        let z = DnsZone::new("vmlab.internal");
        assert_eq!(z.lookup("whatever.example.com"), DnsAnswer::Nxdomain);
    }

    #[test]
    fn sinkhole_most_specific_wins_then_declaration_order() {
        let mut z = DnsZone::new("vmlab.internal");
        z.add_sinkhole("*.example.com", SinkholeMode::Zero);
        z.add_sinkhole("*.telemetry.example.com", SinkholeMode::Nxdomain);
        assert_eq!(z.lookup("x.telemetry.example.com"), DnsAnswer::Nxdomain);
        assert_eq!(z.lookup("x.example.com"), DnsAnswer::Zero);
        // Exact sinkhole beats a same-label-count wildcard.
        z.add_sinkhole("x.example.com", SinkholeMode::Nxdomain);
        assert_eq!(z.lookup("x.example.com"), DnsAnswer::Nxdomain);

        // Equal specificity: first declared wins.
        let mut z2 = DnsZone::new("vmlab.internal");
        z2.add_sinkhole("*.tied.com", SinkholeMode::Zero);
        z2.add_sinkhole("*.tied.com", SinkholeMode::Nxdomain);
        assert_eq!(z2.lookup("a.tied.com"), DnsAnswer::Zero);
    }

    #[test]
    fn case_insensitive_everywhere() {
        let mut z = DnsZone::new("VMLab.Internal");
        z.register("DC01.Ad-Lab", ip(10));
        z.add_sinkhole("*.Telemetry.Example.COM", SinkholeMode::Zero);
        assert_eq!(z.lookup("dc01.ad-lab.vmlab.internal"), DnsAnswer::A(ip(10)));
        assert_eq!(
            z.lookup("DC01.AD-LAB.VMLAB.INTERNAL."),
            DnsAnswer::A(ip(10))
        );
        assert_eq!(z.lookup("ping.TELEMETRY.example.com"), DnsAnswer::Zero);
    }

    #[test]
    fn snapshot_tags_provenance() {
        let mut z = DnsZone::new("vmlab.internal");
        z.register("web.demo", ip(20));
        z.set_static("intranet.corp", ip(5));
        let wild_id = z.set_static("*.corp", ip(6));
        let sink_id = z.add_sinkhole("*.telemetry.example", SinkholeMode::Nxdomain);

        let snap = z.snapshot();
        assert_eq!(snap.suffix, "vmlab.internal");
        // Sorted by name; the registered name carries the suffix.
        assert_eq!(
            snap.records
                .iter()
                .map(|r| (r.name.as_str(), r.ip, r.kind))
                .collect::<Vec<_>>(),
            vec![
                ("intranet.corp", ip(5), RecordKind::Static),
                ("web.demo.vmlab.internal", ip(20), RecordKind::Dynamic),
            ]
        );
        assert_eq!(snap.wildcards.len(), 1);
        assert_eq!(snap.wildcards[0].id, wild_id);
        assert_eq!(snap.wildcards[0].pattern, "*.corp");
        assert_eq!(snap.sinkholes.len(), 1);
        assert_eq!(snap.sinkholes[0].id, sink_id);
        assert_eq!(snap.sinkholes[0].mode, SinkholeMode::Nxdomain);

        // Wire shape: kinds/modes lowercase, IPs dotted strings.
        let json = serde_json::to_value(&snap).unwrap();
        assert_eq!(json["records"][0]["kind"], "static");
        assert_eq!(json["records"][1]["kind"], "dynamic");
        assert_eq!(json["records"][1]["ip"], "10.213.1.20");
        assert_eq!(json["sinkholes"][0]["mode"], "nxdomain");
    }

    /// A static exact entry and an auto-registration share one map slot:
    /// last writer wins, and the kind follows it (pre-existing overwrite
    /// semantics, now visible).
    #[test]
    fn snapshot_static_overwrites_dynamic_kind() {
        let mut z = DnsZone::new("vmlab.internal");
        z.register("x", ip(1));
        z.set_static("x.vmlab.internal", ip(2));
        let snap = z.snapshot();
        assert_eq!(snap.records.len(), 1);
        assert_eq!(snap.records[0].ip, ip(2));
        assert_eq!(snap.records[0].kind, RecordKind::Static);

        z.register("x", ip(3));
        let snap = z.snapshot();
        assert_eq!(snap.records.len(), 1);
        assert_eq!(snap.records[0].ip, ip(3));
        assert_eq!(snap.records[0].kind, RecordKind::Dynamic);
    }

    // -- server / wire format ----------------------------------------------------

    #[test]
    fn hand_built_a_query_round_trip() {
        let server = DnsServer::new({
            let mut z = DnsZone::new("vmlab.internal");
            z.register("dc01.ad-lab", ip(10));
            z
        });
        // Hand-built query for "dc01.ad-lab.vmlab.internal" A IN, id 0x1234.
        let mut q = vec![0x12, 0x34, 0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0];
        q.push(4);
        q.extend_from_slice(b"dc01");
        q.push(6);
        q.extend_from_slice(b"ad-lab");
        q.push(5);
        q.extend_from_slice(b"vmlab");
        q.push(8);
        q.extend_from_slice(b"internal");
        q.push(0);
        q.extend_from_slice(&[0, 1, 0, 1]); // A IN
        let udp = udp_build(CLIENT_IP, SERVER_IP, CLIENT_PORT, DNS_PORT, &q).unwrap();
        let ipp = ipv4_build(CLIENT_IP, SERVER_IP, IPPROTO_UDP, 64, &udp, 3).unwrap();
        let frame = eth_build(SERVER_MAC, CLIENT_MAC, ETHERTYPE_IPV4, &ipp);

        let DnsAction::Reply(reply) = server.handle(&frame, SERVER_MAC) else {
            panic!("expected a reply");
        };
        let (id, rcode, ancount, answer) = parse_reply(&reply);
        assert_eq!(id, 0x1234);
        assert_eq!(rcode, RCODE_NOERROR);
        assert_eq!(ancount, 1);
        assert_eq!(answer, Some((QTYPE_A, ANSWER_TTL, ip(10))));
    }

    #[test]
    fn local_misses_stay_authoritative_with_an_upstream() {
        let mut zone = DnsZone::new("Lab.Example.");
        zone.upstream = Some(upstream());
        let server = DnsServer::new(zone);

        for name in ["lab.example", "missing.LAB.example", "vm.dev.lab.example"] {
            for qtype in [QTYPE_A, QTYPE_AAAA, QTYPE_ANY, QTYPE_CNAME] {
                let frame = query_frame(7, name, qtype);
                let DnsAction::Reply(reply) = server.handle(&frame, SERVER_MAC) else {
                    panic!("expected a local reply for {name} type {qtype}");
                };
                assert_eq!(parse_reply(&reply), (7, RCODE_NXDOMAIN, 0, None));
            }
        }
        assert!(matches!(
            server.handle(&query_frame(8, "otherlab.example", QTYPE_A), SERVER_MAC),
            DnsAction::ForwardUpstream { .. }
        ));
    }

    #[test]
    fn nxdomain_reply_has_flags_and_no_answers() {
        let server = DnsServer::new(DnsZone::new("vmlab.internal"));
        let DnsAction::Reply(reply) =
            server.handle(&query_frame(7, "nope.vmlab.internal", QTYPE_A), SERVER_MAC)
        else {
            panic!("expected a reply");
        };
        let (id, rcode, ancount, answer) = parse_reply(&reply);
        assert_eq!(id, 7);
        assert_eq!(rcode, RCODE_NXDOMAIN);
        assert_eq!(ancount, 0);
        assert!(answer.is_none());
    }

    #[test]
    fn zero_sinkhole_answers_0000_nxdomain_sinkhole_refuses() {
        let mut z = DnsZone::new("vmlab.internal");
        z.add_sinkhole("*.ads.example.com", SinkholeMode::Zero);
        z.add_sinkhole("*.telemetry.example.com", SinkholeMode::Nxdomain);
        let server = DnsServer::new(z);

        let DnsAction::Reply(reply) =
            server.handle(&query_frame(1, "x.ads.example.com", QTYPE_A), SERVER_MAC)
        else {
            panic!("expected a reply");
        };
        let (_, rcode, _, answer) = parse_reply(&reply);
        assert_eq!(rcode, RCODE_NOERROR);
        assert_eq!(answer, Some((QTYPE_A, ANSWER_TTL, Ipv4Addr::UNSPECIFIED)));

        let DnsAction::Reply(reply) = server.handle(
            &query_frame(2, "x.telemetry.example.com", QTYPE_A),
            SERVER_MAC,
        ) else {
            panic!("expected a reply");
        };
        let (_, rcode, ancount, _) = parse_reply(&reply);
        assert_eq!(rcode, RCODE_NXDOMAIN);
        assert_eq!(ancount, 0);
    }

    #[test]
    fn aaaa_for_known_name_is_empty_noerror() {
        let mut z = DnsZone::new("vmlab.internal");
        z.register("web", ip(20));
        let server = DnsServer::new(z);
        let DnsAction::Reply(reply) = server.handle(
            &query_frame(3, "web.vmlab.internal", QTYPE_AAAA),
            SERVER_MAC,
        ) else {
            panic!("expected a reply");
        };
        let (_, rcode, ancount, _) = parse_reply(&reply);
        assert_eq!(rcode, RCODE_NOERROR);
        assert_eq!(ancount, 0);
        // Unknown AAAA without upstream takes the A path: NXDOMAIN.
        let DnsAction::Reply(reply) = server.handle(
            &query_frame(4, "gone.vmlab.internal", QTYPE_AAAA),
            SERVER_MAC,
        ) else {
            panic!("expected a reply");
        };
        let (_, rcode, _, _) = parse_reply(&reply);
        assert_eq!(rcode, RCODE_NXDOMAIN);
    }

    #[test]
    fn any_query_answers_like_a() {
        let mut z = DnsZone::new("vmlab.internal");
        z.register("web", ip(20));
        let server = DnsServer::new(z);
        let DnsAction::Reply(reply) =
            server.handle(&query_frame(5, "web.vmlab.internal", QTYPE_ANY), SERVER_MAC)
        else {
            panic!("expected a reply");
        };
        let (_, rcode, _, answer) = parse_reply(&reply);
        assert_eq!(rcode, RCODE_NOERROR);
        assert_eq!(answer, Some((QTYPE_A, ANSWER_TTL, ip(20))));
    }

    #[test]
    fn other_qtypes_nxdomain_without_upstream_forward_with() {
        const QTYPE_MX: u16 = 15;
        // An unknown name without an upstream takes the A path: NXDOMAIN.
        let server = DnsServer::new(DnsZone::new("vmlab.internal"));
        let DnsAction::Reply(reply) =
            server.handle(&query_frame(6, "example.com", QTYPE_MX), SERVER_MAC)
        else {
            panic!("expected a reply");
        };
        let (_, rcode, ancount, _) = parse_reply(&reply);
        assert_eq!(rcode, RCODE_NXDOMAIN);
        assert_eq!(ancount, 0);

        let mut z = DnsZone::new("vmlab.internal");
        z.upstream = Some(upstream());
        let server = DnsServer::new(z);
        let frame = query_frame(0xBEEF, "example.com", QTYPE_MX);
        match server.handle(&frame, SERVER_MAC) {
            DnsAction::ForwardUpstream {
                upstream: u,
                query_id,
                raw_query,
                respond,
            } => {
                assert_eq!(u, upstream());
                assert_eq!(query_id, 0xBEEF);
                assert_eq!(raw_query, build_query(0xBEEF, "example.com", QTYPE_MX));
                assert_eq!(respond.client_mac, CLIENT_MAC);
                assert_eq!(respond.server_mac, SERVER_MAC);
                assert_eq!(respond.client_ip, CLIENT_IP);
                assert_eq!(respond.server_ip, SERVER_IP);
                assert_eq!(respond.client_port, CLIENT_PORT);
            }
            other => panic!("expected ForwardUpstream, got {other:?}"),
        }
        // Unknown A queries also forward when upstream is set.
        assert!(matches!(
            server.handle(&query_frame(8, "unknown.example.com", QTYPE_A), SERVER_MAC),
            DnsAction::ForwardUpstream { .. }
        ));
    }

    /// Review finding F17 (card #818): a sinkhole is a verdict on the name,
    /// so no query type for it may reach the upstream resolver.
    #[test]
    fn a_sinkhole_covers_every_query_type() {
        const QTYPE_CNAME: u16 = 5;
        const QTYPE_TXT: u16 = 16;
        const QTYPE_SRV: u16 = 33;
        const QTYPE_SVCB: u16 = 64;
        const QTYPE_HTTPS: u16 = 65;
        let mut z = DnsZone::new("vmlab.internal");
        z.upstream = Some(upstream());
        z.add_sinkhole("*.blocked.test", SinkholeMode::Nxdomain);
        z.add_sinkhole("*.zero.test", SinkholeMode::Zero);
        z.register("dc01", ip(20));
        let server = DnsServer::new(z);

        for qtype in [QTYPE_HTTPS, QTYPE_SVCB, QTYPE_CNAME, QTYPE_TXT, QTYPE_SRV] {
            // An NXDOMAIN sinkhole refuses the name whatever is asked of it.
            match server.handle(&query_frame(1, "a.blocked.test", qtype), SERVER_MAC) {
                DnsAction::Reply(reply) => {
                    let (id, rcode, ancount, _) = parse_reply(&reply);
                    assert_eq!(id, 1);
                    assert_eq!(rcode, RCODE_NXDOMAIN, "qtype {qtype}");
                    assert_eq!(ancount, 0, "qtype {qtype}");
                }
                other => panic!("qtype {qtype}: expected a reply, got {other:?}"),
            }
            // A 0.0.0.0 sinkhole and a name of the lab's own have an address
            // and nothing else: an empty NOERROR, answered here.
            for name in ["a.zero.test", "dc01.vmlab.internal"] {
                match server.handle(&query_frame(2, name, qtype), SERVER_MAC) {
                    DnsAction::Reply(reply) => {
                        let (_, rcode, ancount, _) = parse_reply(&reply);
                        assert_eq!(rcode, RCODE_NOERROR, "{name} qtype {qtype}");
                        assert_eq!(ancount, 0, "{name} qtype {qtype}");
                    }
                    other => panic!("{name} qtype {qtype}: expected a reply, got {other:?}"),
                }
            }
            // A name the zone has no verdict on still goes upstream.
            assert!(matches!(
                server.handle(&query_frame(3, "example.com", qtype), SERVER_MAC),
                DnsAction::ForwardUpstream { .. }
            ));
        }
    }

    /// The other half of F17: a class other than IN or an opcode other than
    /// QUERY, for a name the zone has a verdict on, stays off the upstream.
    #[test]
    fn a_sinkholed_name_is_not_forwarded_under_another_class_or_opcode() {
        const QCLASS_CH: u16 = 3;
        let mut z = DnsZone::new("vmlab.internal");
        z.upstream = Some(upstream());
        z.add_sinkhole("*.blocked.test", SinkholeMode::Nxdomain);
        let server = DnsServer::new(z);

        let frame_of = |q: &[u8]| {
            let udp = udp_build(CLIENT_IP, SERVER_IP, CLIENT_PORT, DNS_PORT, q).unwrap();
            let ipp = ipv4_build(CLIENT_IP, SERVER_IP, IPPROTO_UDP, 64, &udp, 3).unwrap();
            eth_build(SERVER_MAC, CLIENT_MAC, ETHERTYPE_IPV4, &ipp)
        };
        let chaos = |name: &str| {
            let mut q = build_query(4, name, QTYPE_A);
            let n = q.len();
            q[n - 2..].copy_from_slice(&QCLASS_CH.to_be_bytes());
            frame_of(&q)
        };
        let status = |name: &str| {
            let mut q = build_query(5, name, QTYPE_A);
            q[2] |= 2 << 3; // opcode STATUS
            frame_of(&q)
        };

        for frame in [chaos("a.blocked.test"), status("a.blocked.test")] {
            match server.handle(&frame, SERVER_MAC) {
                DnsAction::Reply(reply) => {
                    let (_, rcode, ancount, _) = parse_reply(&reply);
                    assert_eq!(rcode, RCODE_NOTIMP);
                    assert_eq!(ancount, 0);
                }
                other => panic!("expected a reply, got {other:?}"),
            }
        }
        // Names the zone has no verdict on forward as before.
        for frame in [chaos("example.com"), status("example.com")] {
            assert!(matches!(
                server.handle(&frame, SERVER_MAC),
                DnsAction::ForwardUpstream { .. }
            ));
        }
    }

    #[test]
    fn respond_ctx_builds_client_frame() {
        let ctx = DnsRespondCtx {
            client_mac: CLIENT_MAC,
            server_mac: SERVER_MAC,
            client_ip: CLIENT_IP,
            server_ip: SERVER_IP,
            client_port: CLIENT_PORT,
        };
        let payload = build_response(
            &build_query(9, "x.example.com", QTYPE_A),
            12 + 15 + 4,
            0,
            None,
        );
        let frame = ctx.build_frame(&payload).unwrap();
        let (id, rcode, ancount, _) = parse_reply(&frame);
        assert_eq!(id, 9);
        assert_eq!(rcode, RCODE_NOERROR);
        assert_eq!(ancount, 0);
    }

    #[test]
    fn ignores_non_dns_and_malformed() {
        let server = DnsServer::new(DnsZone::new("vmlab.internal"));
        // Wrong UDP port.
        let udp = udp_build(CLIENT_IP, SERVER_IP, 1000, 123, b"x").unwrap();
        let ipp = ipv4_build(CLIENT_IP, SERVER_IP, IPPROTO_UDP, 64, &udp, 1).unwrap();
        let f = eth_build(SERVER_MAC, CLIENT_MAC, ETHERTYPE_IPV4, &ipp);
        assert!(matches!(server.handle(&f, SERVER_MAC), DnsAction::Ignore));
        // A DNS *response* (QR set) is ignored.
        let mut q = build_query(1, "a.b", QTYPE_A);
        q[2] |= 0x80;
        let udp = udp_build(CLIENT_IP, SERVER_IP, CLIENT_PORT, DNS_PORT, &q).unwrap();
        let ipp = ipv4_build(CLIENT_IP, SERVER_IP, IPPROTO_UDP, 64, &udp, 1).unwrap();
        let f = eth_build(SERVER_MAC, CLIENT_MAC, ETHERTYPE_IPV4, &ipp);
        assert!(matches!(server.handle(&f, SERVER_MAC), DnsAction::Ignore));
        // Truncation sweep never panics.
        let f = query_frame(2, "sweep.example.com", QTYPE_A);
        for n in 0..f.len() {
            let _ = server.handle(&f[..n], SERVER_MAC);
        }
    }

    // -- upstream forwarding I/O -------------------------------------------------

    #[tokio::test]
    async fn forward_upstream_round_trips() {
        let fake = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let addr = fake.local_addr().unwrap();
        tokio::spawn(async move {
            let mut buf = [0u8; 512];
            let (n, peer) = fake.recv_from(&mut buf).await.unwrap();
            let mut resp = buf[..n].to_vec();
            resp[2] |= 0x80; // mark response
            fake.send_to(&resp, peer).await.unwrap();
        });
        let q = build_query(0xABCD, "example.com", QTYPE_A);
        let resp = forward_upstream(addr, &q, Duration::from_secs(2))
            .await
            .expect("response expected");
        assert_eq!(&resp[..2], &q[..2]);
        assert_ne!(resp[2] & 0x80, 0);
    }

    #[tokio::test]
    async fn forward_upstream_times_out() {
        // A bound socket that never answers.
        let mute = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let addr = mute.local_addr().unwrap();
        let q = build_query(1, "example.com", QTYPE_A);
        assert!(
            forward_upstream(addr, &q, Duration::from_millis(100))
                .await
                .is_none()
        );
    }

    /// Hostile qnames must never panic: label lengths running past the
    /// packet, compression pointers, a maximal-size name (whose echoed
    /// response would overflow the reply builders), and every single-byte
    /// corruption of a valid query.
    #[test]
    fn hostile_qnames_never_panic() {
        let server = DnsServer::new(DnsZone::new("vmlab.internal"));

        let raw_frame = |msg: &[u8]| {
            let udp = udp_build(CLIENT_IP, SERVER_IP, CLIENT_PORT, DNS_PORT, msg).unwrap();
            let ipp = ipv4_build(CLIENT_IP, SERVER_IP, IPPROTO_UDP, 64, &udp, 5).unwrap();
            eth_build(SERVER_MAC, CLIENT_MAC, ETHERTYPE_IPV4, &ipp)
        };
        let header = |qd: u16| {
            let mut m = Vec::new();
            m.extend_from_slice(&7u16.to_be_bytes());
            m.extend_from_slice(&[0x01, 0x00]);
            m.extend_from_slice(&qd.to_be_bytes());
            m.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
            m
        };

        // Label length claims 63 bytes but only 2 are present.
        let mut m = header(1);
        m.extend_from_slice(&[63, b'a', b'b']);
        assert!(matches!(
            server.handle(&raw_frame(&m), SERVER_MAC),
            DnsAction::Ignore
        ));

        // Compression pointer in the question (unsupported → ignored).
        let mut m = header(1);
        m.extend_from_slice(&[0xC0, 0x0C, 0, QTYPE_A as u8, 0, QCLASS_IN as u8]);
        assert!(matches!(
            server.handle(&raw_frame(&m), SERVER_MAC),
            DnsAction::Ignore
        ));

        // A maximal name: enough 63-byte labels to approach the UDP payload
        // limit. The echoed response would not fit an IPv4 packet; the server
        // must drop it (or answer with a frame that parses), never panic.
        let mut m = header(1);
        let big = 64_000 / 64;
        for _ in 0..big {
            m.push(63);
            m.extend_from_slice(&[b'x'; 63]);
        }
        m.push(0);
        m.extend_from_slice(&QTYPE_A.to_be_bytes());
        m.extend_from_slice(&QCLASS_IN.to_be_bytes());
        match server.handle(&raw_frame(&m), SERVER_MAC) {
            DnsAction::Reply(f) => {
                assert!(EthView::parse(&f).is_some());
            }
            DnsAction::ForwardUpstream { .. } | DnsAction::Ignore => {}
        }

        // Single-byte corruption sweep over a valid query.
        let good = query_frame(9, "corrupt.example.com", QTYPE_A);
        for i in 0..good.len() {
            let mut f = good.clone();
            f[i] ^= 0xFF;
            if let DnsAction::Reply(reply) = server.handle(&f, SERVER_MAC) {
                assert!(EthView::parse(&reply).is_some());
            }
        }
    }
}
