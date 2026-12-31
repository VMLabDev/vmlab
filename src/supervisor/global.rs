//! Supervisor-owned global segments (PRD §9.2): shared L2 switches that
//! span labs (and hosts). Created on first attach, destroyed on last detach.
//! The supervisor runs the shared segment's DHCP/DNS so registrations span
//! labs coherently. Lab daemons attach via segment trunks (unix sockets);
//! the *same* frame-forwarding trunk protocol over TCP bridges two
//! supervisors for cross-host segments — one mechanism, two transports.
//!
//! Cross-host trunks are tracked per (segment, remote IP) in a [`TrunkTable`]:
//! at most one trunk per remote host. That single-slot rule is what prevents
//! a broadcast storm when both sides declare `connect {}` to each other (two
//! parallel Service ports would re-flood every broadcast back and forth
//! forever — the switch floods broadcasts to all other ports, Service→Service
//! included). The dialer stands down while an inbound trunk from the same IP
//! is active, the listener refuses a second trunk from an IP it already has,
//! and jittered retries break the simultaneous-dial tie. The dialing side
//! serves the subnet and the accepting side bridges to those services.
//! Known limitation:
//! a NAT'd or multi-homed peer can defeat the IP match, so one-sided
//! `connect` remains the documented safe form for exotic topologies.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use ipnet::Ipv4Net;
use serde_json::json;
use tokio::sync::Mutex;
use tokio_util::sync::{CancellationToken, DropGuard};

use crate::config::model::MacAddr;
use crate::net::dhcp::DhcpConfig;
use crate::net::dns::DnsZone;
use crate::net::framing::{read_frame, write_frame};
use crate::net::gateway::{Gateway, GatewayConfig, GatewayHandle, gateway_mac};
use crate::net::switch::{ChannelPort, PortClass, PortId, Switch};
use crate::proto::Event;
use crate::proto::vocab::GlobalMember;

/// Global segments use a distinct pool from per-lab segments to avoid
/// collisions when both appear on one host.
const GLOBAL_POOL: &str = "10.214.0.0/16";

/// Default trunk TCP port, appended when a `connect { host }` has no `:port`.
const DEFAULT_TRUNK_PORT: u16 = 13947;

/// Retry / stand-down cadence for the dialer loop.
#[cfg(not(test))]
const REDIAL_DELAY: Duration = Duration::from_secs(5);
#[cfg(test)]
const REDIAL_DELAY: Duration = Duration::from_millis(150);

/// Jitter ceiling for the dialer retry (breaks simultaneous-dial ties).
#[cfg(not(test))]
const JITTER_MS: u32 = 2000;
#[cfg(test)]
const JITTER_MS: u32 = 100;

/// How many connections the trunk listener holds that have not finished the
/// handshake. A connection costs a descriptor and a task for up to
/// `trunk_auth::TIMEOUT` before its peer has proved anything, and the
/// listener is open to every host that reaches the port
/// (docs/reviews/networking.md F11). A real peer dials once per segment and
/// finishes in milliseconds, and it dials again after `REDIAL_DELAY` when it
/// is refused.
const PREAUTH_MAX: usize = 32;
/// The share of [`PREAUTH_MAX`] one remote address may hold, so that one
/// address cannot shut the others out.
const PREAUTH_MAX_PER_ADDR: usize = 8;

/// Each accepted upstream holds a switch, listener and socket until disconnect.
const MAX_INBOUND_SEGMENTS: usize = 32;

/// The connections the trunk listener holds before authentication, counted
/// per remote address.
#[derive(Default)]
struct PreAuth {
    held: std::sync::Mutex<HashMap<IpAddr, usize>>,
}

impl PreAuth {
    /// A slot for a new connection from `ip`, or `None` when the address or
    /// the listener holds its limit: the caller drops the connection.
    fn admit(self: &Arc<Self>, ip: IpAddr) -> Option<PreAuthSlot> {
        let mut held = self.held.lock().unwrap_or_else(|e| e.into_inner());
        let mine = held.get(&ip).copied().unwrap_or(0);
        if mine >= PREAUTH_MAX_PER_ADDR || held.values().sum::<usize>() >= PREAUTH_MAX {
            return None;
        }
        held.insert(ip, mine + 1);
        Some(PreAuthSlot {
            table: self.clone(),
            ip,
        })
    }
}

/// One held connection. Dropping it gives the slot back.
struct PreAuthSlot {
    table: Arc<PreAuth>,
    ip: IpAddr,
}

impl Drop for PreAuthSlot {
    fn drop(&mut self) {
        let mut held = self.table.held.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = held.get_mut(&self.ip) {
            *n -= 1;
            if *n == 0 {
                held.remove(&self.ip);
            }
        }
    }
}

/// One cross-host trunk slot.
enum TrunkState {
    /// Our dialer is mid-handshake to this IP.
    Dialing,
    /// A live bridge exists (dialed by us or accepted from them).
    Active {
        direction: &'static str, // "dial" | "accept"
        addr: SocketAddr,
        since: chrono::DateTime<chrono::Utc>,
        /// Abort handle for an inbound bridge. Outbound bridges run in the
        /// dialer task and are dropped when that task is aborted.
        task: Option<tokio::task::AbortHandle>,
    },
}

/// Per-segment trunk bookkeeping, shared by the dialer loop, the listener's
/// accept path, `list()`, and segment teardown. Emits `segment.peer.up` /
/// `segment.peer.down` transition events on the supervisor's aggregate
/// stream (host-scoped: `lab` is empty; the UI keys on the segment name).
struct TrunkTable {
    segment: String,
    events: tokio::sync::broadcast::Sender<Event>,
    links: std::sync::Mutex<TrunkLinks>,
}

#[derive(Default)]
struct TrunkLinks {
    slots: HashMap<IpAddr, TrunkState>,
    /// Keep the service owner across a disconnect so reciprocal dialers
    /// cannot swap roles and lose the owner's leases on reconnect.
    upstream: Option<IpAddr>,
}

impl TrunkTable {
    fn new(segment: &str, events: tokio::sync::broadcast::Sender<Event>) -> Arc<Self> {
        Arc::new(Self {
            segment: segment.to_string(),
            events,
            links: std::sync::Mutex::default(),
        })
    }

    /// Reserve a dial slot for `ip`. `false` = a trunk to/from that host
    /// already exists (or is being dialed) — the caller stands down.
    fn try_reserve_dial(&self, ip: IpAddr) -> bool {
        let mut links = self.links.lock().expect("trunk links");
        if links.upstream.is_some() || links.slots.contains_key(&ip) {
            return false;
        }
        links.slots.insert(ip, TrunkState::Dialing);
        true
    }

    /// Accept one upstream owner. A segment already serving an outbound
    /// bridge must keep its services for that bridge.
    fn claim_upstream(&self, ip: IpAddr) -> bool {
        let mut links = self.links.lock().expect("trunk links");
        if !links.slots.is_empty() || links.upstream.is_some_and(|owner| owner != ip) {
            return false;
        }
        links.upstream = Some(ip);
        true
    }

    fn activate_accept(&self, addr: SocketAddr, task: tokio::task::AbortHandle) {
        self.links.lock().expect("trunk links").slots.insert(
            addr.ip(),
            TrunkState::Active {
                direction: "accept",
                addr,
                since: chrono::Utc::now(),
                task: Some(task),
            },
        );
        self.emit_up(addr, "accept");
    }

    /// Flip a reserved dial slot to active (handshake succeeded).
    fn activate_dial(&self, addr: SocketAddr) {
        self.links.lock().expect("trunk links").slots.insert(
            addr.ip(),
            TrunkState::Active {
                direction: "dial",
                addr,
                since: chrono::Utc::now(),
                task: None,
            },
        );
        self.emit_up(addr, "dial");
    }

    /// Drop the slot for `ip`; emits `segment.peer.down` if it was active.
    fn clear(&self, ip: IpAddr) {
        let removed = self.links.lock().expect("trunk links").slots.remove(&ip);
        if let Some(TrunkState::Active {
            direction, addr, ..
        }) = removed
        {
            let _ = self.events.send(Event::new(
                "segment.peer.down",
                "",
                json!({"segment": self.segment, "peer": addr.to_string(), "direction": direction}),
            ));
            tracing::info!(
                "cross-host trunk {addr} for \"{}\" down ({direction})",
                self.segment
            );
        }
    }

    fn emit_up(&self, addr: SocketAddr, direction: &'static str) {
        let _ = self.events.send(Event::new(
            "segment.peer.up",
            "",
            json!({"segment": self.segment, "peer": addr.to_string(), "direction": direction}),
        ));
        tracing::info!(
            "cross-host trunk {addr} for \"{}\" up ({direction})",
            self.segment
        );
    }

    fn connected(&self) -> bool {
        self.links
            .lock()
            .expect("trunk links")
            .slots
            .values()
            .any(|s| matches!(s, TrunkState::Active { .. }))
    }

    fn peers_json(&self) -> Vec<serde_json::Value> {
        self.links
            .lock()
            .expect("trunk links")
            .slots
            .values()
            .filter_map(|s| match s {
                TrunkState::Active {
                    direction,
                    addr,
                    since,
                    ..
                } => Some(json!({
                    "addr": addr.to_string(),
                    "direction": direction,
                    "since": since.to_rfc3339(),
                })),
                TrunkState::Dialing => None,
            })
            .collect()
    }

    /// Abort every inbound bridge and emit down for every active trunk
    /// (segment teardown).
    fn teardown(&self) {
        let slots: Vec<(IpAddr, TrunkState)> = {
            let mut links = self.links.lock().expect("trunk links");
            links.slots.drain().collect()
        };
        for (_, state) in slots {
            if let TrunkState::Active {
                direction,
                addr,
                task,
                ..
            } = state
            {
                if let Some(task) = task {
                    task.abort();
                }
                let _ = self.events.send(Event::new(
                    "segment.peer.down",
                    "",
                    json!({"segment": self.segment, "peer": addr.to_string(), "direction": direction}),
                ));
            }
        }
    }
}

/// A lab joining a global segment (PRD §9.2): its name, the NICs it puts
/// there, and the MTU those NICs were started with.
pub struct Joining {
    pub lab: String,
    pub members: Vec<GlobalMember>,
    /// The attaching lab's MTU for the segment — its declared `mtu`, else
    /// 1500. `None` from a caller with no opinion.
    pub mtu: Option<u16>,
}

/// Who is on a global segment, lab by lab, which names the segment's DNS
/// zone currently holds on their behalf, and what its DHCP serves them
/// (PRD §9.2, §9.4, §9.5).
#[derive(Default)]
struct Directory {
    /// Each lab's members, a refused static address already stripped.
    members: HashMap<String, Vec<GlobalMember>>,
    /// Bare names (before the zone suffix) this directory registered.
    registered: std::collections::BTreeSet<String>,
    /// The MTU the segment serves (DHCP option 26) and the lab that set it:
    /// the first lab to attach with one. It stays for the segment's life —
    /// guests already running took it.
    mtu: Option<(u16, String)>,
}

impl Directory {
    /// Admit `joining` onto the segment `name` (subnet `subnet`, gateway
    /// `gateway`), replacing whatever that lab had there before. A declared
    /// static address becomes a DHCP reservation unless it cannot be one —
    /// not a host address of the subnet, the gateway's, another lab's
    /// reservation, or held by another machine's lease — in which case that
    /// NIC gets a dynamic lease and the refusal is returned as a warning. So
    /// is an MTU that differs from the one the segment already serves: the
    /// first lab to attach sets it. Nothing here refuses the attach itself;
    /// the lab still joins the segment.
    fn admit(
        &mut self,
        name: &str,
        subnet: Ipv4Net,
        gateway: Ipv4Addr,
        joining: Joining,
        leases: &[(MacAddr, Ipv4Addr)],
    ) -> Vec<String> {
        let Joining {
            lab,
            mut members,
            mtu,
        } = joining;
        self.members.remove(&lab);
        let mut warnings = Vec::new();
        let others: Vec<(String, &GlobalMember)> = self
            .members
            .iter()
            .flat_map(|(l, ms)| ms.iter().map(move |m| (format!("{}.{l}", m.machine), m)))
            .collect();
        for m in &mut members {
            let Some(ip) = m.ip else { continue };
            let usable = subnet.contains(&ip)
                && ip != subnet.network()
                && ip != subnet.broadcast()
                && ip != gateway;
            let reserved = others
                .iter()
                .find(|(_, o)| o.ip == Some(ip) && o.mac != m.mac);
            let leased = leases.iter().find(|(mac, l)| *l == ip && *mac != m.mac);
            let why = if !usable {
                Some(format!(
                    "it is not a host address on the segment's subnet {subnet} other than the gateway {gateway}"
                ))
            } else if let Some((who, _)) = reserved {
                Some(format!("{who} already has it"))
            } else if let Some((mac, _)) = leased {
                let who = others
                    .iter()
                    .find(|(_, o)| o.mac == *mac)
                    .map_or_else(|| format!("the machine with MAC {mac}"), |(w, _)| w.clone());
                Some(format!("{who} holds it on a lease"))
            } else {
                None
            };
            if let Some(why) = why {
                warnings.push(format!(
                    "global segment \"{name}\": {}.{lab} declares ip {ip}, but {why}; it gets a \
                     dynamic lease instead",
                    m.machine
                ));
                m.ip = None;
            }
        }
        if let Some(mtu) = mtu {
            match &self.mtu {
                None => self.mtu = Some((mtu, lab.clone())),
                Some((served, by)) if *served != mtu => warnings.push(format!(
                    "global segment \"{name}\" serves mtu {served}, set by lab \"{by}\" which \
                     attached first, but this lab's NICs use {mtu}; declare the same `mtu` in \
                     every lab that shares the segment"
                )),
                Some(_) => {}
            }
        }
        self.members.insert(lab, members);
        warnings
    }

    /// Every admitted static address, by MAC: the segment's DHCP
    /// reservations (§9.4).
    fn reservations(&self) -> HashMap<MacAddr, Ipv4Addr> {
        self.members
            .values()
            .flatten()
            .filter_map(|m| Some((m.mac, m.ip?)))
            .collect()
    }

    /// The MTU the segment's DHCP serves: the first attaching lab's, else
    /// the classic 1500.
    fn mtu(&self) -> u16 {
        self.mtu
            .as_ref()
            .map_or(crate::labd::network::STANDARD_MTU, |(m, _)| *m)
    }

    /// Every name the attached labs' machines answer to, from their leases
    /// (or a declared static address before one exists): `<vm>.<lab>`
    /// always, and the short `<vm>` alias only where no other lab on the
    /// segment has a machine of that name (§9.5).
    fn names(&self, leases: &HashMap<MacAddr, Ipv4Addr>) -> HashMap<String, Ipv4Addr> {
        let mut labs_by_machine: HashMap<&str, std::collections::BTreeSet<&str>> = HashMap::new();
        for (lab, members) in &self.members {
            for m in members {
                labs_by_machine.entry(&m.machine).or_default().insert(lab);
            }
        }
        let mut names = HashMap::new();
        for (lab, members) in &self.members {
            for m in members {
                let Some(ip) = leases.get(&m.mac).copied().or(m.ip) else {
                    continue;
                };
                names.insert(format!("{}.{lab}", m.machine), ip);
                if labs_by_machine[m.machine.as_str()].len() == 1 {
                    names.insert(m.machine.clone(), ip);
                }
            }
        }
        names
    }

    /// Bring `zone` in line with [`names`](Self::names): register what is
    /// new or moved, unregister what left.
    fn sync(&mut self, zone: &std::sync::Mutex<DnsZone>, leases: &[(MacAddr, Ipv4Addr)]) {
        let names = self.names(&leases.iter().copied().collect());
        let Ok(mut zone) = zone.lock() else { return };
        for gone in self.registered.iter().filter(|n| !names.contains_key(*n)) {
            zone.unregister(gone);
        }
        for (name, ip) in &names {
            zone.register(name, *ip);
        }
        self.registered = names.into_keys().collect();
    }
}

struct GlobalSeg {
    switch: Arc<Switch>,
    services: Option<GlobalServices>,
    subnet: Ipv4Net,
    /// Who holds the segment (docs/reviews/lab-lifecycle.md F8). A lab is
    /// one reference however often it attaches, and only a lab that holds
    /// one can give it back.
    holders: Holders,
    sock: PathBuf,
    listener: tokio::task::JoinHandle<()>,
    /// Outbound dialer loop (present once some attach declared `connect`).
    dialer: Option<tokio::task::JoinHandle<()>>,
    /// Cross-host trunk slots (dialer + inbound accepts + list()).
    trunks: Arc<TrunkTable>,
    /// The attached labs' members while an upstream peer serves the segment
    /// and `services` is `None`, kept for the services this host starts
    /// again when that peer leaves (review networking-2 F25).
    parked: Directory,
}

struct GlobalServices {
    gateway: GatewayHandle,
    forwards: Arc<crate::labd::netservices::SegmentServices>,
    forward_owners: HashMap<u64, (String, DropGuard)>,
    directory: Arc<std::sync::Mutex<Directory>>,
    /// Keeps the zone following the leases.
    dns_sync: tokio::task::JoinHandle<()>,
}

impl Drop for GlobalServices {
    fn drop(&mut self) {
        self.dns_sync.abort();
    }
}

/// The references a global segment counts: each attached lab by name, and
/// the anonymous ones (inbound cross-host trunks, a caller naming no lab).
#[derive(Default)]
struct Holders {
    labs: std::collections::BTreeSet<String>,
    anonymous: usize,
}

impl Holders {
    fn take(&mut self, lab: Option<&str>) {
        match lab {
            Some(lab) => {
                self.labs.insert(lab.to_string());
            }
            None => self.anonymous += 1,
        }
    }

    /// Give back `lab`'s reference, or one anonymous one. Returns false
    /// when `lab` holds none, and nothing changes.
    fn give_back(&mut self, lab: Option<&str>) -> bool {
        match lab {
            Some(lab) => self.labs.remove(lab),
            None if self.anonymous > 0 => {
                self.anonymous -= 1;
                true
            }
            None => false,
        }
    }

    fn count(&self) -> usize {
        self.labs.len() + self.anonymous
    }
}

impl GlobalServices {
    /// Put a lab's machines into the segment's DNS and their static
    /// addresses and MTU into its DHCP. Returns what [`Directory::admit`]
    /// refused, for the lab to say.
    fn join(&self, name: &str, subnet: Ipv4Net, joining: Joining) -> Vec<String> {
        let gw = self.gateway.gw_ip();
        self.update_directory(|dir, leases| dir.admit(name, subnet, gw, joining, leases))
    }

    /// Take a lab's machines back out of the segment's DNS and DHCP.
    fn leave(&self, lab: Option<&str>) {
        let Some(lab) = lab else { return };
        self.update_directory(|dir, _| {
            dir.members.remove(lab);
        });
    }

    /// Keep DHCP grants out from the lease check through publication of
    /// the new reservations. Release DHCP before taking the DNS zone lock.
    fn update_directory<T>(
        &self,
        update: impl FnOnce(&mut Directory, &[(MacAddr, Ipv4Addr)]) -> T,
    ) -> T {
        use crate::sync::LockRecover;
        let mut dir = self.directory.lock().expect("global directory");
        let server = self.gateway.dhcp_server().expect("global DHCP");
        let mut dhcp = server.lock_recover();
        let leases = dhcp.leases();
        let result = update(&mut dir, &leases);
        dhcp.reconfigure(|c| {
            c.reservations = dir.reservations();
            c.mtu = dir.mtu();
        });
        drop(dhcp);
        if let Some(zone) = self.gateway.dns_zone() {
            dir.sync(&zone, &leases);
        }
        result
    }
}

impl GlobalSeg {
    fn join(&mut self, name: &str, lab: Option<Joining>) -> Vec<String> {
        self.holders.take(lab.as_ref().map(|j| j.lab.as_str()));
        match (lab, &self.services) {
            (Some(joining), Some(services)) => services.join(name, self.subnet, joining),
            (Some(joining), None) => {
                // Kept for when this host serves again; what it refuses is
                // said then by nobody, so it is not said now either.
                let gw = global_gateway(name, self.subnet).1;
                self.parked.admit(name, self.subnet, gw, joining, &[]);
                vec![format!(
                    "global segment {name:?}: the trunk peer serves DHCP and DNS; local reservations and names are unavailable"
                )]
            }
            (None, _) => Vec::new(),
        }
    }

    /// Take an upstream peer's services away from this host: the segment's
    /// own gateway goes, its dialer stops, and the attached labs' members
    /// are kept for [`Self::serve_again`].
    fn yield_services(&mut self) -> bool {
        let Some(services) = self.services.take() else {
            return false;
        };
        self.switch.remove_port(services.gateway.port_id());
        if let Some(dialer) = self.dialer.take() {
            dialer.abort();
        }
        let mut dir = services.directory.lock().expect("global directory");
        self.parked = std::mem::take(&mut *dir);
        self.parked.registered.clear();
        true
    }

    /// Serve the segment from this host again once its upstream peer has
    /// left (review networking-2 F25): a gateway, DHCP and DNS on the
    /// subnet the peer served, with the gateway's address and MAC the
    /// guests already know, and the attached labs' members back in them.
    fn serve_again(&mut self, services: GlobalServices) {
        services.update_directory(|dir, _| {
            *dir = std::mem::take(&mut self.parked);
        });
        self.services = Some(services);
    }

    fn start_dialer(&mut self, peer: Option<(String, String)>) {
        if let Some((peer, psk)) = peer
            && self.services.is_some()
            && self.dialer.is_none()
        {
            self.dialer = Some(spawn_tcp_peer_dialer(
                self.switch.clone(),
                self.subnet,
                peer,
                psk,
                self.trunks.clone(),
            ));
        }
    }
}

/// Keep the segment's DNS following its DHCP leases, as a lab segment's
/// lease sync does (PRD §9.5 auto-registration).
fn spawn_dns_sync(
    gateway: &GatewayHandle,
    directory: Arc<std::sync::Mutex<Directory>>,
) -> tokio::task::JoinHandle<()> {
    let zone = gateway.dns_zone().expect("global segments serve DNS");
    let leases = gateway.leases_probe();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(2)).await;
            let Some(leases) = leases() else { break };
            directory
                .lock()
                .expect("global directory")
                .sync(&zone, &leases);
        }
    })
}

pub struct GlobalSegments {
    segs: Mutex<HashMap<String, GlobalSeg>>,
    dns_suffix: String,
    /// Where the segments' DNS forwards names no attached lab answers to.
    upstream_dns: Option<SocketAddr>,
    psk: Option<String>,
    events: tokio::sync::broadcast::Sender<Event>,
    /// Where segment trunk unix sockets live (tests inject a tempdir so two
    /// in-process instances don't collide).
    sock_dir: PathBuf,
}

impl GlobalSegments {
    pub fn new(
        host: &crate::config::host::HostConfig,
        events: tokio::sync::broadcast::Sender<Event>,
    ) -> Arc<Self> {
        Self::new_at(
            crate::paths::runtime_dir().join("global"),
            host.dns_suffix.clone(),
            host.upstream_resolver(),
            host.psk.as_ref().map(|psk| psk.expose().to_string()),
            events,
        )
    }

    pub(crate) fn new_at(
        sock_dir: PathBuf,
        dns_suffix: String,
        upstream_dns: Option<SocketAddr>,
        psk: Option<String>,
        events: tokio::sync::broadcast::Sender<Event>,
    ) -> Arc<Self> {
        Arc::new(Self {
            segs: Mutex::new(HashMap::new()),
            dns_suffix,
            upstream_dns,
            psk,
            events,
            sock_dir,
        })
    }

    /// Attach to (creating if needed) the global segment `name`. Returns the
    /// unix socket the caller's lab daemon connects its trunk to, the
    /// warnings that lab should show (see [`Directory::admit`]) and the
    /// segment's subnet, which the lab names again when it re-attaches (F9).
    ///
    /// `lab` is the attaching lab and the NICs it puts on the segment; their
    /// names join the segment's DNS, and their static addresses its DHCP
    /// reservations on the serving supervisor, until that lab detaches.
    pub async fn attach(
        self: &Arc<Self>,
        name: &str,
        subnet: Option<Ipv4Net>,
        peer: Option<String>,
        lab: Option<Joining>,
    ) -> Result<(PathBuf, Vec<String>, Ipv4Net)> {
        check_segment_name(name)?;
        if peer.is_some() && worktree_segment_base(name).is_some() {
            bail!("worktree global segment {name:?} cannot connect to a peer");
        }
        let peer = peer
            .map(|peer| self.require_psk().map(|psk| (peer, psk)))
            .transpose()?;
        let mut segs = self.segs.lock().await;
        if let Some(seg) = segs.get_mut(name) {
            let warnings = seg.join(name, lab);
            seg.start_dialer(peer);
            return Ok((seg.sock.clone(), warnings, seg.subnet));
        }

        // Live segments reserve their subnets, including subnets named by
        // adopted labs re-attaching after a supervisor restart (F9).
        let subnet = match subnet {
            Some(subnet) => {
                if let Some((other, seg)) = segs
                    .iter()
                    .find(|(other, seg)| global_subnets_conflict(name, subnet, other, seg.subnet))
                {
                    bail!(
                        "global segment \"{name}\" subnet {subnet} overlaps \"{other}\" ({})",
                        seg.subnet
                    );
                }
                subnet
            }
            None => free_global_subnets(&segs, name)
                .next()
                .ok_or_else(|| anyhow::anyhow!("global subnet pool exhausted"))?,
        };
        let mut seg = self.create_segment(name, subnet).await?;

        seg.services = Some(self.start_services(name, subnet, &seg.switch));
        let warnings = seg.join(name, lab);
        seg.start_dialer(peer);
        let sock = seg.sock.clone();
        segs.insert(name.to_string(), seg);
        tracing::info!("global segment \"{name}\" created on {subnet}");
        Ok((sock, warnings, subnet))
    }

    /// The DHCP server of the segment `name`, where this host serves it.
    #[cfg(test)]
    pub(crate) async fn dhcp_server(
        &self,
        name: &str,
    ) -> Option<Arc<std::sync::Mutex<crate::net::dhcp::DhcpServer>>> {
        let segs = self.segs.lock().await;
        segs.get(name)?.services.as_ref()?.gateway.dhcp_server()
    }

    async fn create_segment(&self, name: &str, subnet: Ipv4Net) -> Result<GlobalSeg> {
        std::fs::create_dir_all(&self.sock_dir)?;
        let sock = self.sock_dir.join(format!("{name}.sock"));
        let switch = Switch::new(format!("global/{name}"));
        let listener = switch
            .listen_unix(&sock, PortClass::Trunk)
            .await
            .with_context(|| format!("listening on {}", sock.display()))?;
        Ok(GlobalSeg {
            switch,
            services: None,
            subnet,
            holders: Holders::default(),
            sock,
            listener,
            dialer: None,
            trunks: TrunkTable::new(name, self.events.clone()),
            parked: Directory::default(),
        })
    }

    fn start_services(&self, name: &str, subnet: Ipv4Net, switch: &Arc<Switch>) -> GlobalServices {
        let (gw_mac, gw_ip) = global_gateway(name, subnet);

        let mut dhcp = DhcpConfig::new(subnet, gw_ip, gw_mac);
        dhcp.dns_server = Some(gw_ip);
        dhcp.domain = Some(format!("{}.{}", domain_label(name), self.dns_suffix));
        let zone = DnsZone::new(&self.dns_suffix);

        let gateway = Gateway::spawn(
            switch,
            GatewayConfig {
                segment_name: name.to_string(),
                lab_name: "__global".to_string(),
                gw_ip,
                gw_mac,
                dhcp: Some(dhcp),
                dns: Some(zone),
                upstream_dns: self.upstream_dns,
            },
        );
        let directory: Arc<std::sync::Mutex<Directory>> = Arc::default();
        let dns_sync = spawn_dns_sync(&gateway, directory.clone());

        GlobalServices {
            forwards: crate::labd::netservices::SegmentServices::global_forwards(&gateway),
            forward_owners: HashMap::new(),
            gateway,
            directory,
            dns_sync,
        }
    }

    fn require_psk(&self) -> Result<String> {
        self.psk
            .clone()
            .ok_or_else(|| anyhow::anyhow!("cross-host segment needs a `psk` in host config"))
    }

    /// Detach; destroys the segment when the last reference goes. `lab`'s
    /// names leave the segment's DNS with it. A lab that holds no reference
    /// changes nothing: it cannot take the segment from the labs on it.
    pub async fn detach(self: &Arc<Self>, name: &str, lab: Option<&str>) {
        let mut segs = self.segs.lock().await;
        Self::detach_locked(&mut segs, name, lab).await;
    }

    async fn detach_locked(segs: &mut HashMap<String, GlobalSeg>, name: &str, lab: Option<&str>) {
        if let Some(seg) = segs.get_mut(name) {
            if !seg.holders.give_back(lab) {
                tracing::debug!(
                    "global segment \"{name}\": {} holds no reference to give back",
                    lab.unwrap_or("an anonymous caller")
                );
                return;
            }
            match (&mut seg.services, lab) {
                (Some(services), _) => {
                    services.leave(lab);
                    let ids: Vec<_> = services
                        .forward_owners
                        .iter()
                        .filter_map(|(&id, (owner, _))| (Some(owner.as_str()) == lab).then_some(id))
                        .collect();
                    for id in ids {
                        services.forward_owners.remove(&id);
                        services.forwards.remove_forward(id).await;
                    }
                }
                (None, Some(lab)) => {
                    seg.parked.members.remove(lab);
                }
                (None, None) => {}
            }
            if seg.holders.count() == 0
                && let Some(seg) = segs.remove(name)
            {
                seg.listener.abort();
                if let Some(d) = seg.dialer {
                    d.abort();
                }
                seg.trunks.teardown();
                let _ = std::fs::remove_file(&seg.sock);
                tracing::info!("global segment \"{name}\" destroyed");
            }
        }
    }

    /// Segment inventory for `global.list`: name, subnet, refcount, the
    /// labs attached, and the
    /// live cross-host trunk state (drives the web UI's peer LED).
    pub async fn list(&self) -> Vec<serde_json::Value> {
        self.segs
            .lock()
            .await
            .iter()
            .map(|(n, s)| {
                json!({
                    "name": n,
                    "subnet": s.subnet.to_string(),
                    "refcount": s.holders.count(),
                    "labs": s.holders.labs.iter().collect::<Vec<_>>(),
                    "mtu": s.services.as_ref().map_or(crate::labd::network::STANDARD_MTU, |services| {
                        services.directory.lock().expect("global directory").mtu()
                    }),
                    "peer_connected": s.trunks.connected(),
                    "peers": s.trunks.peers_json(),
                })
            })
            .collect()
    }

    /// `global.lease`: the address the NIC `mac` holds on the segment `name`
    /// when its guest says it carries `claimed`, as the segment's DHCP server
    /// vouches for it ([`DhcpServer::vouched`](crate::net::dhcp::DhcpServer::vouched),
    /// docs/reviews/containers.md F1). `Ok(None)` is a claim to refuse. An
    /// error where this host does not serve the segment: no such segment, or
    /// a peer host's supervisor serves it and holds the leases.
    pub async fn lease(
        &self,
        name: &str,
        mac: MacAddr,
        claimed: Option<Ipv4Addr>,
    ) -> Result<Option<Ipv4Addr>, crate::proto::CommandError> {
        use crate::sync::LockRecover;
        let segs = self.segs.lock().await;
        let seg = segs.get(name).ok_or_else(|| {
            crate::proto::CommandError::not_found(format!(
                "no global segment \"{name}\" on this host"
            ))
        })?;
        let services = seg.services.as_ref().ok_or_else(|| {
            crate::proto::CommandError::unsupported(format!(
                "global segment \"{name}\" is served by a peer host, which holds its leases"
            ))
        })?;
        let dhcp = services.gateway.dhcp_server().ok_or_else(|| {
            crate::proto::CommandError::unsupported(format!(
                "global segment \"{name}\" serves no DHCP"
            ))
        })?;
        let dhcp = dhcp.lock_recover();
        let held = match claimed {
            Some(ip) => dhcp.vouched(mac, ip),
            None => dhcp.granted_lease(mac),
        };
        Ok(held)
    }

    pub async fn add_forward(
        &self,
        name: &str,
        lab: &str,
        mac: MacAddr,
        listen: crate::labd::netservices::Listen,
        guest: std::net::SocketAddrV4,
        proto: crate::config::model::Proto,
    ) -> Result<(u64, u16, CancellationToken)> {
        use crate::sync::LockRecover;
        let mut segs = self.segs.lock().await;
        let seg = segs.get_mut(name).context("no such global segment")?;
        let services = seg
            .services
            .as_mut()
            .context("global segment is served by a peer")?;
        let dhcp = services
            .gateway
            .dhcp_server()
            .context("global segment serves no DHCP")?;
        let member = services
            .directory
            .lock_recover()
            .members
            .get(lab)
            .is_some_and(|members| members.iter().any(|member| member.mac == mac));
        if !member || dhcp.lock_recover().vouched(mac, *guest.ip()) != Some(*guest.ip()) {
            bail!("forward target {guest} is not held by {lab}'s NIC {mac}");
        }
        services.forwards.learn_mac(*guest.ip(), mac);
        let (id, port) = services
            .forwards
            .add_forward(listen, *guest.ip(), guest.port(), proto)
            .map_err(anyhow::Error::msg)?;
        let removed = CancellationToken::new();
        services
            .forward_owners
            .insert(id, (lab.to_string(), removed.clone().drop_guard()));
        Ok((id, port, removed))
    }

    /// Whether the locally served segment records the forward's owner and listener.
    #[cfg(test)]
    pub(crate) async fn forward_presence(&self, name: &str, id: u64) -> Option<(bool, bool)> {
        let segs = self.segs.lock().await;
        let services = segs.get(name)?.services.as_ref()?;
        Some((
            services.forward_owners.contains_key(&id),
            services.forwards.has_forward(id),
        ))
    }

    pub async fn remove_forward(&self, name: &str, lab: &str, id: u64) -> bool {
        let mut segs = self.segs.lock().await;
        let Some(services) = segs.get_mut(name).and_then(|seg| seg.services.as_mut()) else {
            return false;
        };
        if services
            .forward_owners
            .get(&id)
            .is_none_or(|(owner, _)| owner != lab)
        {
            return false;
        }
        services.forward_owners.remove(&id);
        services.forwards.remove_forward(id).await
    }

    /// Bridge an authenticated peer onto a switch that uses the peer's subnet
    /// and gateway. Commit the role before acknowledging the connection.
    async fn accept_peer(
        self: &Arc<Self>,
        name: &str,
        subnet: Ipv4Net,
        mut stream: tokio::net::TcpStream,
    ) -> Result<()> {
        use tokio::io::AsyncWriteExt;

        let remote = stream.peer_addr().context("peer_addr")?;
        let mut segs = self.segs.lock().await;
        let subnet = subnet.trunc();
        // Only segments with a live upstream lack local services. The bridge
        // waiter removes them or restores services under this same lock.
        if segs.values().filter(|seg| seg.services.is_none()).count() >= MAX_INBOUND_SEGMENTS {
            tracing::warn!("refusing trunk from {remote} for {name:?}: inbound segment limit");
            drop(segs);
            stream.write_all(b"NO\n").await?;
            return Ok(());
        }
        // Apply the lab subnet rules and keep peers from claiming the last
        // automatic /24, even across several otherwise valid requests.
        if !(1..=30).contains(&subnet.prefix_len()) || exhausts_pool(&segs, name, subnet) {
            tracing::warn!(
                "refusing trunk from {remote} for {name:?}: invalid or pool-exhausting subnet {subnet}"
            );
            drop(segs);
            stream.write_all(b"NO\n").await?;
            return Ok(());
        }
        if let Some((other, seg)) = segs.iter().find(|(other, seg)| {
            other.as_str() != name && global_subnets_conflict(name, subnet, other, seg.subnet)
        }) {
            tracing::warn!(
                "refusing trunk from {remote} for global segment {name:?}: subnet {subnet} overlaps segment {other:?} ({})",
                seg.subnet
            );
            drop(segs);
            stream.write_all(b"NO\n").await?;
            return Ok(());
        }
        let seg = match segs.entry(name.to_string()) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(self.create_segment(name, subnet).await?)
            }
        };
        if !seg.trunks.claim_upstream(remote.ip()) {
            drop(segs);
            stream.write_all(b"NO\n").await?;
            return Ok(());
        }
        if seg.yield_services() && !seg.holders.labs.is_empty() {
            tracing::warn!(
                "global segment {name:?}: {remote} now serves DHCP and DNS on {subnet}; local reservations and names are unavailable"
            );
        }
        seg.subnet = subnet;
        seg.holders.take(None);
        let trunks = seg.trunks.clone();
        tune_trunk_socket(&stream);
        // The dialling host serves the segment, so its gateway is behind
        // this trunk and nowhere else on this switch.
        let bridge = tokio::spawn(bridge_tcp_to_switch(
            seg.switch.clone(),
            stream,
            true,
            Some(global_gateway(name, subnet)),
        ));
        trunks.activate_accept(remote, bridge.abort_handle());
        // Waiter: on bridge death release the segment reference, serve the
        // segment from this host again if labs here still hold it (review
        // networking-2 F25), then clear the slot (emitting peer.down). The
        // owner stays recorded, so the same peer can take the segment over
        // again when it comes back.
        let me = self.clone();
        let name = name.to_string();
        tokio::spawn(async move {
            let _ = bridge.await;
            let mut segs = me.segs.lock().await;
            if segs
                .get(&name)
                .is_some_and(|seg| Arc::ptr_eq(&seg.trunks, &trunks))
            {
                Self::detach_locked(&mut segs, &name, None).await;
                if let Some(seg) = segs.get_mut(&name)
                    && seg.services.is_none()
                    && Arc::ptr_eq(&seg.trunks, &trunks)
                {
                    let services = me.start_services(&name, seg.subnet, &seg.switch);
                    seg.serve_again(services);
                    tracing::info!(
                        "global segment {name:?}: {remote} left, this host serves DHCP and DNS on {} again",
                        seg.subnet
                    );
                }
                trunks.clear(remote.ip());
            }
        });
        Ok(())
    }
}

struct TrunkPort {
    switch: Arc<Switch>,
    id: PortId,
}

impl Drop for TrunkPort {
    fn drop(&mut self) {
        self.switch.remove_port(self.id);
    }
}

/// The MAC and the address of the gateway of the global segment `name` on
/// `subnet`, on whichever host serves it.
pub(crate) fn global_gateway(name: &str, subnet: Ipv4Net) -> (MacAddr, Ipv4Addr) {
    (
        gateway_mac("__global", name),
        Ipv4Addr::from(u32::from(subnet.network()) + 1),
    )
}

/// Hold a global segment's gateway on `port`, the trunk it is reached
/// through: its MAC, its address in ARP and the DHCP server role are that
/// port's on `switch`, and no other port can use them (review F29, F30).
pub(crate) fn hold_gateway_behind(switch: &Switch, port: PortId, gateway: (MacAddr, Ipv4Addr)) {
    switch.bind_mac(port, gateway.0);
    switch.bind_ip(port, gateway.1);
    switch.bind_dhcp_server(port);
}

/// Bridge a TCP stream onto a switch. Both directions and the port belong to
/// the returned future, so dropping it closes the trunk and removes the port.
/// `gateway` is the segment's gateway where it is behind this trunk.
fn bridge_tcp_to_switch(
    switch: Arc<Switch>,
    mut stream: tokio::net::TcpStream,
    acknowledge: bool,
    gateway: Option<(MacAddr, Ipv4Addr)>,
) -> impl Future<Output = ()> {
    use tokio::io::AsyncWriteExt;

    let ChannelPort { id, tx, mut rx } = switch.add_channel_port(PortClass::Trunk);
    if let Some(gateway) = gateway {
        hold_gateway_behind(&switch, id, gateway);
    }
    let port = TrunkPort { switch, id };

    async move {
        let _port = port;
        if acknowledge && stream.write_all(b"OK\n").await.is_err() {
            return;
        }
        let (mut read_half, mut write_half) = stream.split();
        tokio::select! {
            () = async {
                while let Some(frame) = rx.recv().await {
                    if write_frame(&mut write_half, &frame).await.is_err() {
                        break;
                    }
                }
            } => {}
            () = async {
                while let Ok(Some(frame)) = read_frame(&mut read_half).await {
                    if tx.try_send(frame).is_err() {
                        tracing::debug!("global trunk ingress queue full");
                    }
                }
            } => {}
        }
    }
}

/// Keepalive-tune a trunk socket so a silently dead peer surfaces as a read
/// error in ~25s (10s idle + 3×5s probes) instead of hanging forever — the
/// framed-L2 protocol itself has no heartbeat.
fn tune_trunk_socket(stream: &tokio::net::TcpStream) {
    use socket2::{SockRef, TcpKeepalive};
    let ka = TcpKeepalive::new()
        .with_time(Duration::from_secs(10))
        .with_interval(Duration::from_secs(5))
        .with_retries(3);
    let sock = SockRef::from(stream);
    if let Err(e) = sock.set_tcp_keepalive(&ka) {
        tracing::debug!("trunk keepalive: {e}");
    }
    let _ = stream.set_nodelay(true);
}

/// `host[:port]` → a dialable address string (default trunk port appended).
fn peer_addr_string(peer: &str) -> String {
    if peer.contains(':') {
        peer.to_string()
    } else {
        format!("{peer}:{DEFAULT_TRUNK_PORT}")
    }
}

/// Sub-second jitter so two supervisors dialing each other don't retry in
/// lockstep forever (the tie-breaker for the simultaneous-dial race).
fn dial_jitter() -> Duration {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    Duration::from_millis(u64::from(nanos % JITTER_MS))
}

/// Dial a remote supervisor's trunk TCP port, authenticate with the PSK, and
/// bridge the segment. The loop owns the whole trunk lifecycle: it redials
/// after failures AND after an established bridge dies (one bridge per
/// iteration — never duplicate ports), and stands down while an inbound
/// trunk from the same host is active (see the module docs' storm guard).
fn spawn_tcp_peer_dialer(
    switch: Arc<Switch>,
    subnet: Ipv4Net,
    peer: String,
    psk: String,
    trunks: Arc<TrunkTable>,
) -> tokio::task::JoinHandle<()> {
    let target = peer_addr_string(&peer);
    tokio::spawn(async move {
        loop {
            // Re-resolve each round (DNS may change); the resolved IP is the
            // dedupe key, so it must match what the connection will use.
            let addr = match tokio::net::lookup_host(&target).await {
                Ok(mut addrs) => match addrs.next() {
                    Some(a) => a,
                    None => {
                        tracing::warn!("cross-host trunk: {target} resolves to nothing");
                        tokio::time::sleep(REDIAL_DELAY).await;
                        continue;
                    }
                },
                Err(e) => {
                    tracing::warn!("cross-host trunk: resolving {target}: {e}");
                    tokio::time::sleep(REDIAL_DELAY).await;
                    continue;
                }
            };
            if !trunks.try_reserve_dial(addr.ip()) {
                // An inbound trunk from that host is already active (or a
                // dial is in flight) — one trunk is enough.
                tokio::time::sleep(REDIAL_DELAY).await;
                continue;
            }
            match dial_peer(addr, &trunks.segment, subnet, &psk).await {
                Ok(stream) => {
                    tune_trunk_socket(&stream);
                    let bridge = bridge_tcp_to_switch(switch.clone(), stream, false, None);
                    trunks.activate_dial(addr);
                    // Wait for the bridge to die, then loop around to redial.
                    bridge.await;
                    trunks.clear(addr.ip());
                }
                Err(e) => {
                    trunks.clear(addr.ip()); // was Dialing → no down event
                    tracing::warn!(
                        "cross-host trunk to {target} for \"{}\" failed: {e:#}; retrying",
                        trunks.segment
                    );
                }
            }
            tokio::time::sleep(REDIAL_DELAY + dial_jitter()).await;
        }
    })
}

/// Candidates available to a new segment or a replacement of the same name.
fn free_global_subnets<'a>(
    segs: &'a HashMap<String, GlobalSeg>,
    name: &'a str,
) -> impl Iterator<Item = Ipv4Net> + 'a {
    let pool: Ipv4Net = GLOBAL_POOL.parse().expect("valid global pool");
    pool.subnets(24)
        .expect("pool splits")
        .filter(move |&candidate| {
            segs.iter()
                .all(|(other, seg)| other == name || !subnets_overlap(candidate, seg.subnet))
        })
}

fn exhausts_pool(segs: &HashMap<String, GlobalSeg>, name: &str, subnet: Ipv4Net) -> bool {
    let previous = segs.get(name);
    let mut had_space = false;
    for candidate in free_global_subnets(segs, name) {
        if !subnets_overlap(candidate, subnet) {
            return false;
        }
        had_space |= previous.is_none_or(|seg| !subnets_overlap(candidate, seg.subnet));
    }
    had_space
}

fn subnets_overlap(a: Ipv4Net, b: Ipv4Net) -> bool {
    a.contains(&b.network()) || b.contains(&a.network())
}

fn worktree_segment_base(name: &str) -> Option<&str> {
    let (base, worktree) = name.split_once('@')?;
    (!base.is_empty() && !worktree.is_empty()).then_some(base)
}

/// Worktree copies of the same global segment have separate switches and
/// may use the same declared subnet (§21.4).
fn global_subnets_conflict(
    name: &str,
    subnet: Ipv4Net,
    other: &str,
    other_subnet: Ipv4Net,
) -> bool {
    let base = worktree_segment_base(name).unwrap_or(name);
    let other_base = worktree_segment_base(other).unwrap_or(other);
    subnets_overlap(subnet, other_subnet)
        && (base != other_base || subnet.trunc() != other_subnet.trunc())
}

/// Refuse a global segment name that is not one file name. The name becomes
/// `<sock_dir>/<name>.sock`, which is unlinked and bound, and a trunk peer
/// sends its own: a separator, `..` or an absolute path would aim that at
/// another file. A lab's name is a DNS label, or `<label>@<worktree>` with a
/// directory's name after the `@` (PRD §21.4), so nothing a lab sends is
/// refused here.
fn check_segment_name(name: &str) -> Result<()> {
    let ok = !name.is_empty()
        && name.len() <= 128
        && name != "."
        && name != ".."
        && !name.chars().any(|c| c == '/' || c.is_control());
    if !ok {
        bail!("invalid global segment name {name:?}");
    }
    Ok(())
}

/// A global segment's name as a DNS domain label. A worktree lab's global
/// segment is named `<segment>@<worktree>` (PRD §21.4), and a worktree is
/// named by its directory: `@`, and anything else a segment name never
/// holds, becomes `-`. A plain segment name passes through unchanged.
fn domain_label(name: &str) -> String {
    name.chars()
        .map(|c| match c {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '-' | '_' | '.' => c,
            _ => '-',
        })
        .collect()
}

async fn dial_peer(
    addr: SocketAddr,
    segment: &str,
    subnet: Ipv4Net,
    psk: &str,
) -> Result<tokio::net::TcpStream> {
    use tokio::io::AsyncReadExt;
    let mut stream = tokio::net::TcpStream::connect(addr)
        .await
        .with_context(|| format!("connecting to peer {addr}"))?;
    tokio::time::timeout(super::trunk_auth::TIMEOUT, async {
        super::trunk_auth::client(&mut stream, segment, subnet, psk).await?;
        let mut buf = [0u8; 3];
        stream.read_exact(&mut buf).await?;
        if &buf != b"OK\n" {
            bail!("peer {addr} rejected the trunk");
        }
        Ok::<_, anyhow::Error>(())
    })
    .await
    .context("trunk handshake timed out")??;
    Ok(stream)
}

/// Bind the inbound cross-host trunk listener and serve it in a background
/// task. Binding happens before the task spawns so callers (and tests, which
/// bind `127.0.0.1:0`) see bind errors — and the real listen address.
pub async fn bind_peer_listener(
    globals: Arc<GlobalSegments>,
    bind: std::net::SocketAddr,
    psk: String,
) -> Result<(std::net::SocketAddr, tokio::task::JoinHandle<()>)> {
    let listener = tokio::net::TcpListener::bind(bind)
        .await
        .with_context(|| format!("cross-host trunk listener bind {bind}"))?;
    let addr = listener.local_addr()?;
    tracing::info!("cross-host trunk listener on {addr}");
    let handle = tokio::spawn(async move {
        let preauth = Arc::new(PreAuth::default());
        let mut errors = crate::net::accept::AcceptErrors::default();
        loop {
            let (mut stream, remote) = match listener.accept().await {
                Ok(accepted) => accepted,
                Err(e) => {
                    errors.failed("cross-host trunk listener", &e).await;
                    continue;
                }
            };
            errors.accepted();
            // Past the limit the connection is closed here, before it gets a
            // task or a greeting.
            let Some(slot) = preauth.admit(remote.ip()) else {
                tracing::debug!(
                    "trunk listener: too many unauthenticated connections, {remote} dropped"
                );
                continue;
            };
            let globals = globals.clone();
            let psk = psk.clone();
            tokio::spawn(async move {
                use tokio::io::AsyncWriteExt;
                let Ok(Ok((segment, subnet))) = tokio::time::timeout(
                    super::trunk_auth::TIMEOUT,
                    super::trunk_auth::server(&mut stream, &psk),
                )
                .await
                else {
                    return;
                };
                // The peer chose this name, and it names a socket file.
                if let Err(e) = check_segment_name(&segment).and_then(|()| {
                    anyhow::ensure!(
                        worktree_segment_base(&segment).is_none(),
                        "worktree global segment {segment:?} cannot accept a peer"
                    );
                    Ok(())
                }) {
                    tracing::warn!("refusing a peer trunk: {e:#}");
                    let _ = stream.write_all(b"NO\n").await;
                    return;
                }
                if let Err(e) = globals.accept_peer(&segment, subnet, stream).await {
                    tracing::warn!("accepting peer trunk for {segment}: {e:#}");
                }
                // Bound authenticated tasks waiting for the segment lock too.
                drop(slot);
            });
        }
    });
    Ok((addr, handle))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::frame::{ETHERTYPE_IPV4, MAC_BROADCAST, eth_build};
    use crate::net::framing::{read_frame, write_frame};
    use bytes::Bytes;
    use tokio::time::{Duration, sleep, timeout};

    fn globals_without_psk(sock_dir: PathBuf) -> Arc<GlobalSegments> {
        let (events, _) = tokio::sync::broadcast::channel(64);
        GlobalSegments::new_at(sock_dir, "test.internal".into(), None, None, events)
    }

    /// `global.lease` (docs/reviews/containers.md F1): the segment DHCP
    /// server's lease for a NIC, whatever its guest claims; with no lease the
    /// claim, unless it is another NIC's; and no answer at all for a segment
    /// this host does not serve.
    #[tokio::test]
    async fn a_global_claim_never_outranks_the_supervisors_lease() {
        use crate::sync::LockRecover;
        let dir = tempfile::tempdir().unwrap();
        let globals = globals_without_psk(dir.path().join("global"));
        let (_, _, subnet) = globals.attach("corp", None, None, None).await.unwrap();
        let host = |n: u32| Ipv4Addr::from(u32::from(subnet.network()) + n);
        let (victim, rogue, stranger) = (
            MacAddr([0x52, 0x54, 0, 0, 0, 1]),
            MacAddr([0x52, 0x54, 0, 0, 0, 2]),
            MacAddr([0x52, 0x54, 0, 0, 0, 3]),
        );
        {
            let dhcp = globals.dhcp_server("corp").await.expect("served here");
            let mut dhcp = dhcp.lock_recover();
            dhcp.grant(victim, host(10));
            dhcp.grant(rogue, host(11));
        }

        let vouched = |mac, claimed| globals.lease("corp", mac, Some(claimed));
        assert_eq!(vouched(victim, host(10)).await.unwrap(), Some(host(10)));
        // A NIC with a lease holds it, whatever its guest claims.
        assert_eq!(vouched(rogue, host(10)).await.unwrap(), Some(host(11)));
        // A NIC with none: a free address is believed, another NIC's lease
        // and the gateway's address are not.
        assert_eq!(vouched(stranger, host(200)).await.unwrap(), Some(host(200)));
        assert_eq!(vouched(stranger, host(10)).await.unwrap(), None);
        assert_eq!(vouched(stranger, host(1)).await.unwrap(), None);
        // A segment this host does not hold vouches for nothing.
        assert!(
            globals
                .lease("elsewhere", victim, Some(host(10)))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn a_destroyed_segment_gives_its_subnet_back() {
        let dir = tempfile::tempdir().unwrap();
        let globals = globals_without_psk(dir.path().join("global"));
        for creation in 1..=257 {
            globals
                .attach("s", None, None, None)
                .await
                .unwrap_or_else(|err| panic!("creation {creation}: {err:#}"));
            globals.detach("s", None).await;
        }
    }

    #[tokio::test]
    async fn a_refused_attach_leaves_nothing_on_existing_segment() {
        let dir = tempfile::tempdir().unwrap();
        let globals = globals_without_psk(dir.path().join("global"));
        globals.attach("wan", None, None, None).await.unwrap();
        let lab = joining("refused", None, vec![member("vm", 1, None)]);
        assert!(
            globals
                .attach("wan", None, Some("127.0.0.1:1".into()), Some(lab))
                .await
                .is_err()
        );
        globals.detach("wan", None).await;
        assert!(
            globals.list().await.is_empty(),
            "refused attach added a reference"
        );
    }

    #[tokio::test]
    async fn a_refused_attach_leaves_nothing_on_new_segment() {
        let dir = tempfile::tempdir().unwrap();
        let sock_dir = dir.path().join("global");
        let globals = globals_without_psk(sock_dir.clone());
        assert!(
            globals
                .attach("wan", None, Some("127.0.0.1:1".into()), None)
                .await
                .is_err()
        );
        assert!(
            !sock_dir.join("wan.sock").exists(),
            "refused attach left a socket"
        );
        assert!(globals.list().await.is_empty());
        let (_, _, subnet) = globals.attach("wan", None, None, None).await.unwrap();
        assert_eq!(subnet.to_string(), "10.214.0.0/24");
        globals.detach("wan", None).await;
    }

    #[tokio::test]
    async fn a_refused_attach_leaves_nothing_when_socket_setup_fails() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("wan.sock");
        std::fs::create_dir(&socket).unwrap();
        let globals = globals_without_psk(dir.path().to_path_buf());
        assert!(globals.attach("wan", None, None, None).await.is_err());
        assert!(globals.list().await.is_empty());

        std::fs::remove_dir(socket).unwrap();
        let (_, _, subnet) = globals.attach("wan", None, None, None).await.unwrap();
        assert_eq!(subnet.to_string(), "10.214.0.0/24");
        globals.detach("wan", None).await;
    }

    /// F8 (docs/reviews/lab-lifecycle.md): a lab that never attached gives
    /// back nothing, so the segment stays for the lab that is on it.
    #[tokio::test]
    async fn a_lab_that_never_attached_cannot_destroy_a_segment() {
        let dir = tempfile::tempdir().unwrap();
        let globals = globals_without_psk(dir.path().join("global"));
        let b = joining("b", None, vec![member("vm", 1, None)]);
        globals.attach("corp", None, None, Some(b)).await.unwrap();
        globals.detach("corp", Some("a")).await;
        let list = globals.list().await;
        assert_eq!(list.len(), 1, "lab a destroyed lab b's segment");
        assert_eq!(list[0]["name"], "corp");
        assert_eq!(list[0]["refcount"], 1);
        assert_eq!(list[0]["labs"], json!(["b"]));
    }

    /// F8: a lab that attaches again (a restarted lab daemon, an adopted lab
    /// re-attaching) still holds one reference, and its one detach frees it.
    #[tokio::test]
    async fn a_second_attach_by_one_lab_is_one_reference() {
        let dir = tempfile::tempdir().unwrap();
        let globals = globals_without_psk(dir.path().join("global"));
        for _ in 0..2 {
            let a = joining("a", None, vec![member("vm", 1, None)]);
            globals.attach("corp", None, None, Some(a)).await.unwrap();
        }
        globals.detach("corp", Some("a")).await;
        assert!(globals.list().await.is_empty(), "the segment leaked");
    }

    /// F9: a lab re-attaching with the subnet it was given keeps it, and the
    /// next automatic allocation does not hand that subnet out again.
    #[tokio::test]
    async fn a_reattached_pool_subnet_is_not_allocated_again() {
        let dir = tempfile::tempdir().unwrap();
        let globals = globals_without_psk(dir.path().join("global"));
        let held: Ipv4Net = "10.214.0.0/24".parse().unwrap();
        let a = joining("a", None, Vec::new());
        globals
            .attach("corp", Some(held), None, Some(a))
            .await
            .unwrap();
        let b = joining("b", None, Vec::new());
        globals.attach("lan", None, None, Some(b)).await.unwrap();
        let list = globals.list().await;
        let subnet = |name: &str| {
            list.iter()
                .find(|s| s["name"] == name)
                .map(|s| s["subnet"].clone())
                .unwrap()
        };
        assert_eq!(subnet("corp"), "10.214.0.0/24");
        assert_eq!(subnet("lan"), "10.214.1.0/24");
    }

    #[tokio::test]
    async fn automatic_subnets_skip_only_the_ranges_held_by_live_segments() {
        let dir = tempfile::tempdir().unwrap();
        let globals = globals_without_psk(dir.path().join("global"));
        let declared = "10.214.0.128/25".parse().unwrap();
        let high = "10.214.255.0/24".parse().unwrap();
        globals
            .attach("declared", Some(declared), None, None)
            .await
            .unwrap();
        globals
            .attach("high", Some(high), None, None)
            .await
            .unwrap();
        let (_, _, automatic) = globals.attach("auto", None, None, None).await.unwrap();
        assert_eq!(automatic.to_string(), "10.214.1.0/24");
        globals.detach("declared", None).await;
        let (_, _, reused) = globals.attach("reused", None, None, None).await.unwrap();
        assert_eq!(reused.to_string(), "10.214.0.0/24");
        globals.detach("reused", None).await;
        globals.detach("auto", None).await;
        globals.detach("high", None).await;
    }

    #[tokio::test]
    async fn worktree_globals_share_the_declared_subnet_on_separate_switches() {
        let dir = tempfile::tempdir().unwrap();
        let globals = globals_without_psk(dir.path().join("global"));
        let declared = "10.214.0.0/24".parse().unwrap();
        let mut sockets = std::collections::HashSet::new();
        // A worktree may reconnect before the main lab after a restart.
        for name in ["shared@first", "shared", "shared@second"] {
            let (socket, warnings, subnet) = globals
                .attach(name, Some(declared), None, None)
                .await
                .unwrap();
            assert_eq!(subnet, declared);
            assert!(warnings.is_empty());
            assert!(sockets.insert(socket));
        }
        for (name, subnet) in [
            ("unrelated@first", declared),
            ("shared@third", "10.214.0.0/25".parse().unwrap()),
        ] {
            let error = globals
                .attach(name, Some(subnet), None, None)
                .await
                .unwrap_err();
            assert!(error.to_string().contains("overlaps"));
        }
        let (_, _, automatic) = globals.attach("auto", None, None, None).await.unwrap();
        assert_eq!(automatic.to_string(), "10.214.1.0/24");
    }

    #[tokio::test]
    async fn a_declared_subnet_cannot_overlap_an_automatic_subnet() {
        let dir = tempfile::tempdir().unwrap();
        let globals = globals_without_psk(dir.path().join("global"));
        let declared = "10.214.0.0/23".parse().unwrap();
        globals.attach("auto", None, None, None).await.unwrap();
        let err = globals
            .attach("declared", Some(declared), None, None)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("overlaps \"auto\""));
        globals.detach("auto", None).await;
        globals
            .attach("declared", Some(declared), None, None)
            .await
            .unwrap();
        globals.detach("declared", None).await;
    }

    struct Instance {
        globals: Arc<GlobalSegments>,
        addr: SocketAddr,
        events: tokio::sync::broadcast::Receiver<Event>,
        _dir: tempfile::TempDir,
    }

    /// A supervisor-shaped half: GlobalSegments + a live trunk listener on
    /// 127.0.0.1:0, sockets in a private tempdir.
    /// A test PSK named `name`, padded to the floor (`TrunkPsk::MIN_CHARS`);
    /// distinct names stay distinct keys.
    fn key(name: &str) -> String {
        format!("{name:0>32}")
    }

    async fn instance(psk: &str) -> Instance {
        let psk = &key(psk);
        let dir = tempfile::tempdir().unwrap();
        let (tx, events) = tokio::sync::broadcast::channel(64);
        let globals = GlobalSegments::new_at(
            dir.path().join("global"),
            "test.internal".into(),
            None,
            Some(psk.into()),
            tx,
        );
        let (addr, _task) =
            bind_peer_listener(globals.clone(), "127.0.0.1:0".parse().unwrap(), psk.into())
                .await
                .unwrap();
        Instance {
            globals,
            addr,
            events,
            _dir: dir,
        }
    }

    /// A lab-daemon-shaped trunk client on the segment's unix socket.
    async fn trunk_client(sock: &std::path::Path) -> tokio::net::UnixStream {
        tokio::net::UnixStream::connect(sock).await.unwrap()
    }

    fn bcast(tag: &[u8]) -> Bytes {
        Bytes::from(eth_build(
            MAC_BROADCAST,
            crate::config::model::MacAddr([0x02, 0, 0, 0, 0, 0x42]),
            ETHERTYPE_IPV4,
            tag,
        ))
    }

    async fn wait_event(rx: &mut tokio::sync::broadcast::Receiver<Event>, name: &str) -> Event {
        timeout(Duration::from_secs(10), async {
            loop {
                let ev = rx.recv().await.expect("event channel open");
                if ev.event == name {
                    return ev;
                }
            }
        })
        .await
        .unwrap_or_else(|_| panic!("timed out waiting for {name}"))
    }

    async fn wait_connected(g: &Arc<GlobalSegments>, name: &str, want: bool) {
        for _ in 0..200 {
            let list = g.list().await;
            let got = list
                .iter()
                .find(|e| e["name"] == name)
                .map(|e| e["peer_connected"].as_bool().unwrap_or(false))
                .unwrap_or(false);
            if got == want {
                return;
            }
            sleep(Duration::from_millis(25)).await;
        }
        panic!("segment {name} never reached peer_connected={want}");
    }

    /// A segment name from a trunk peer names a socket file under `sock_dir`:
    /// one that leaves the directory is refused before anything is unlinked
    /// (docs/reviews/networking.md F1).
    #[tokio::test]
    async fn a_peer_cannot_name_a_segment_outside_the_socket_directory() {
        use tokio::io::AsyncReadExt;
        let i = instance("k").await;
        let victim = i._dir.path().join("victim.sock");
        let absolute = i._dir.path().join("absolute.sock");
        std::fs::write(&victim, b"victim").unwrap();
        std::fs::write(&absolute, b"victim").unwrap();
        let absolute_name = absolute.with_extension("");
        for name in ["../victim", absolute_name.to_str().unwrap(), "..", "a/b"] {
            // The handshake carries at most 128 bytes: a long TMPDIR drops
            // the absolute case, and the others still prove the fault.
            if name.len() > 128 {
                continue;
            }
            let mut s = tokio::net::TcpStream::connect(i.addr).await.unwrap();
            crate::supervisor::trunk_auth::client(&mut s, name, Ipv4Net::default(), &key("k"))
                .await
                .unwrap();
            let mut answer = [0u8; 3];
            timeout(Duration::from_secs(10), s.read_exact(&mut answer))
                .await
                .unwrap()
                .unwrap();
            assert_ne!(&answer, b"OK\n", "the peer's name {name:?} was accepted");
            assert!(
                i.globals.attach(name, None, None, None).await.is_err(),
                "attach took {name:?}"
            );
        }
        // An accepted trunk is attached after the answer: give a wrong one
        // the time to reach the file.
        sleep(Duration::from_millis(200)).await;
        for file in [&victim, &absolute] {
            assert!(
                std::fs::symlink_metadata(file)
                    .unwrap()
                    .file_type()
                    .is_file(),
                "{} was replaced",
                file.display()
            );
        }
        assert!(i.globals.list().await.is_empty());
    }

    #[test]
    fn a_segment_name_is_one_file_name() {
        for ok in ["wan", "wan@feat-x", "wan@my tree", "a.b_c", "wan@..x"] {
            assert!(check_segment_name(ok).is_ok(), "{ok:?}");
        }
        let long = "a".repeat(129);
        for bad in [
            "",
            ".",
            "..",
            "../vmlabd",
            "/run/x",
            "a/b",
            "a\0b",
            "a\nb",
            &long,
        ] {
            assert!(check_segment_name(bad).is_err(), "{bad:?}");
        }
    }

    #[tokio::test]
    async fn a_bridged_segment_has_one_subnet() {
        use crate::net::frame::{EthView, Ipv4View, UdpView};

        let mut a = instance("secret").await;
        let mut b = instance("secret").await;
        b.globals.attach("other", None, None, None).await.unwrap();
        b.globals.detach("other", None).await;
        let (a_sock, _, subnet) = a
            .globals
            .attach("wan", None, Some(b.addr.to_string()), None)
            .await
            .unwrap();
        assert_eq!(a.events.recv().await.unwrap().event, "segment.peer.up");
        assert_eq!(b.events.recv().await.unwrap().event, "segment.peer.up");
        assert_eq!(
            a.globals.list().await[0]["subnet"],
            b.globals.list().await[0]["subnet"]
        );

        let b_switch = b.globals.segs.lock().await["wan"].switch.clone();
        // With no lab socket connected on B, its only port must be the
        // trunk. There is no second gateway that could produce a late OFFER.
        assert_eq!(b_switch.stats().ports, 1);
        assert_eq!(a.globals.segs.lock().await["wan"].switch.stats().ports, 2);
        let mut client = trunk_client(&a_sock).await;
        let discover = crate::net::gateway::tests::discover_frame(MacAddr([2, 0, 0, 0, 0, 42]));
        write_frame(&mut client, &discover).await.unwrap();
        let offer = read_frame(&mut client).await.unwrap().unwrap();
        let eth = EthView::parse(&offer).unwrap();
        let ip = Ipv4View::parse(eth.payload()).unwrap();
        let udp = UdpView::parse(ip.payload()).unwrap();
        assert_eq!((udp.src_port(), udp.dst_port()), (67, 68));
        let bootp = udp.payload();
        assert_eq!(bootp[0], 2);
        assert_eq!(&bootp[240..243], &[53, 1, 2]);
        assert!(subnet.contains(&Ipv4Addr::new(bootp[16], bootp[17], bootp[18], bootp[19])));
    }

    /// Review networking-2 F25: the host that accepted a trunk gave its
    /// own gateway, DHCP and DNS up to the dialing host. When that host
    /// leaves while a lab here still holds the segment, this host serves
    /// the segment again, before it says the peer is down.
    #[tokio::test]
    async fn a_segment_serves_again_after_its_upstream_peer_leaves() {
        use crate::net::frame::{EthView, Ipv4View, UdpView};

        let mut a = instance("secret").await;
        let mut b = instance("secret").await;
        let joining = Joining {
            lab: "lab1".into(),
            members: vec![GlobalMember {
                machine: "web".into(),
                mac: MacAddr([2, 0, 0, 0, 0, 7]),
                ip: None,
            }],
            mtu: None,
        };
        let (b_sock, _, _) = b
            .globals
            .attach("wan", None, None, Some(joining))
            .await
            .unwrap();
        a.globals
            .attach("wan", None, Some(b.addr.to_string()), None)
            .await
            .unwrap();
        assert_eq!(a.events.recv().await.unwrap().event, "segment.peer.up");
        assert_eq!(b.events.recv().await.unwrap().event, "segment.peer.up");
        assert!(b.globals.segs.lock().await["wan"].services.is_none());

        a.globals.detach("wan", None).await;
        let down = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let event = b.events.recv().await.unwrap();
                if event.event == "segment.peer.down" {
                    break;
                }
            }
        })
        .await;
        assert!(down.is_ok(), "B never saw the peer leave");
        let subnet = {
            let segs = b.globals.segs.lock().await;
            let seg = &segs["wan"];
            assert!(
                seg.services.is_some(),
                "B serves no DHCP and DNS after its upstream peer left"
            );
            let services = seg.services.as_ref().unwrap();
            let dir = services.directory.lock().unwrap();
            assert!(
                dir.members.contains_key("lab1"),
                "the attached lab is back in the segment's directory"
            );
            seg.subnet
        };

        let mut client = trunk_client(&b_sock).await;
        let discover = crate::net::gateway::tests::discover_frame(MacAddr([2, 0, 0, 0, 0, 43]));
        write_frame(&mut client, &discover).await.unwrap();
        let offer = tokio::time::timeout(Duration::from_secs(5), read_frame(&mut client))
            .await
            .expect("no OFFER from B")
            .unwrap()
            .unwrap();
        let eth = EthView::parse(&offer).unwrap();
        let ip = Ipv4View::parse(eth.payload()).unwrap();
        let udp = UdpView::parse(ip.payload()).unwrap();
        assert_eq!((udp.src_port(), udp.dst_port()), (67, 68));
        let bootp = udp.payload();
        assert_eq!(bootp[0], 2);
        assert_eq!(&bootp[240..243], &[53, 1, 2], "an OFFER");
        assert!(subnet.contains(&Ipv4Addr::new(bootp[16], bootp[17], bootp[18], bootp[19])));
    }

    /// Review F29, F30: on the host that does not serve the segment the
    /// gateway is behind the trunk to the host that does. A lab's trunk
    /// there cannot send from the gateway's MAC, answer ARP for its
    /// address, or answer DHCP.
    #[tokio::test]
    async fn the_gateway_is_held_behind_the_trunk_to_the_serving_host() {
        use crate::net::frame::{MAC_BROADCAST, arp_reply_build, eth_build};

        let mut a = instance("secret").await;
        let mut b = instance("secret").await;
        let (_, _, subnet) = a
            .globals
            .attach("wan", None, Some(b.addr.to_string()), None)
            .await
            .unwrap();
        assert_eq!(a.events.recv().await.unwrap().event, "segment.peer.up");
        assert_eq!(b.events.recv().await.unwrap().event, "segment.peer.up");

        let b_switch = b.globals.segs.lock().await["wan"].switch.clone();
        let lab1 = b_switch.add_channel_port(PortClass::Service);
        let mut lab2 = b_switch.add_channel_port(PortClass::Service);
        let (gw_mac, gw_ip) = global_gateway("wan", subnet);
        let attacker = MacAddr([2, 0, 0, 0, 0, 0x66]);

        let from_gw_mac = eth_build(MAC_BROADCAST, gw_mac, 0x88b5, b"spoof");
        let arp = arp_reply_build(attacker, gw_ip, MAC_BROADCAST, gw_ip);
        for frame in [from_gw_mac, arp] {
            lab1.tx.send(bytes::Bytes::from(frame)).await.unwrap();
        }
        let marker = bytes::Bytes::from(eth_build(MAC_BROADCAST, attacker, 0x88b5, b"marker"));
        lab1.tx.send(marker.clone()).await.unwrap();
        assert_eq!(lab2.rx.recv().await.unwrap(), marker);
    }

    #[tokio::test]
    async fn inbound_segment_limit_is_released_on_disconnect() {
        let b = instance("k").await;
        let mut trunks = Vec::new();
        for n in 0..MAX_INBOUND_SEGMENTS {
            let subnet = format!("10.20.{n}.0/24").parse().unwrap();
            let name = format!("wan{n}");
            trunks.push(dial_peer(b.addr, &name, subnet, &key("k")).await.unwrap());
        }
        let extra = "10.21.0.0/24".parse().unwrap();
        let err = dial_peer(b.addr, "extra", extra, &key("k"))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("rejected"));
        assert_eq!(b.globals.list().await.len(), MAX_INBOUND_SEGMENTS);
        assert!(!b.globals.sock_dir.join("extra.sock").exists());
        b.globals.attach("local", None, None, None).await.unwrap();

        drop(trunks.remove(0));
        wait_connected(&b.globals, "wan0", false).await;
        assert!(!b.globals.sock_dir.join("wan0.sock").exists());
        let _replacement = dial_peer(b.addr, "extra", extra, &key("k")).await.unwrap();
    }

    #[tokio::test]
    async fn peer_subnets_must_be_valid_and_leave_room_for_local_allocation() {
        let b = instance("k").await;
        for cidr in ["0.0.0.0/0", "10.0.0.0/31", "10.0.0.1/32", GLOBAL_POOL] {
            let err = dial_peer(b.addr, "wan", cidr.parse().unwrap(), &key("k"))
                .await
                .unwrap_err();
            assert!(err.to_string().contains("rejected"), "{cidr}: {err}");
            assert!(b.globals.list().await.is_empty());
            assert!(!b.globals.sock_dir.join("wan.sock").exists());
        }
        let first = "10.214.0.0/17".parse().unwrap();
        let _trunk = dial_peer(b.addr, "first", first, &key("k")).await.unwrap();
        let rest = "10.214.128.0/17".parse().unwrap();
        let err = dial_peer(b.addr, "rest", rest, &key("k"))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("rejected"));
        let (_, _, local) = b.globals.attach("lan", None, None, None).await.unwrap();
        assert_eq!(local, "10.214.128.0/24".parse::<Ipv4Net>().unwrap());
    }

    #[tokio::test]
    async fn an_accepted_trunk_reserves_its_subnet_from_local_allocation() {
        for (peer, expected) in [
            ("10.214.0.0/24", "10.214.1.0/24"),
            ("10.214.0.0/23", "10.214.2.0/24"),
        ] {
            let b = instance("secret").await;
            let _trunk = dial_peer(b.addr, "wan", peer.parse().unwrap(), &key("secret"))
                .await
                .unwrap();

            let (_, _, local) = b.globals.attach("lan", None, None, None).await.unwrap();
            assert_eq!(local, expected.parse::<Ipv4Net>().unwrap());
        }
    }

    #[tokio::test]
    async fn an_inbound_trunk_is_refused_if_another_segment_uses_its_subnet() {
        use tokio::io::AsyncReadExt;

        let b = instance("secret").await;
        let (_, _, subnet) = b.globals.attach("lan", None, None, None).await.unwrap();
        let before = b.globals.list().await;
        let mut trunk = tokio::net::TcpStream::connect(b.addr).await.unwrap();
        super::super::trunk_auth::client(&mut trunk, "wan", subnet, &key("secret"))
            .await
            .unwrap();
        let mut reply = [0; 3];
        trunk.read_exact(&mut reply).await.unwrap();
        assert_eq!(&reply, b"NO\n");
        assert_eq!(b.globals.list().await, before);
        assert!(!b.globals.sock_dir.join("wan.sock").exists());
    }

    #[tokio::test]
    async fn two_instances_bridge_and_reconnect() {
        let mut a = instance("s3kr1t").await;
        let mut b = instance("s3kr1t").await;

        // A dials B; B's listener creates its side of the segment on accept.
        let a_sock = a
            .globals
            .attach(
                "wan",
                None,
                Some(format!("127.0.0.1:{}", b.addr.port())),
                None,
            )
            .await
            .unwrap();
        let up_a = wait_event(&mut a.events, "segment.peer.up").await;
        assert_eq!(up_a.data["segment"], "wan");
        assert_eq!(up_a.data["direction"], "dial");
        let up_b = wait_event(&mut b.events, "segment.peer.up").await;
        assert_eq!(up_b.data["direction"], "accept");
        wait_connected(&a.globals, "wan", true).await;
        wait_connected(&b.globals, "wan", true).await;
        let listed = a.globals.list().await;
        assert_eq!(listed[0]["peers"][0]["direction"], "dial");

        // L2 passthrough: a broadcast injected on A's trunk socket arrives at
        // a client on B's (and only once).
        let b_sock = {
            let segs = b.globals.segs.lock().await;
            segs.get("wan")
                .expect("accept created the segment")
                .sock
                .clone()
        };
        let mut a_client = trunk_client(&a_sock.0).await;
        let mut b_client = trunk_client(&b_sock).await;
        let f = bcast(b"hello-b");
        write_frame(&mut a_client, &f).await.unwrap();
        let got = timeout(Duration::from_secs(5), read_frame(&mut b_client))
            .await
            .expect("frame crossed the trunk")
            .unwrap()
            .expect("stream open");
        assert_eq!(got, f);
        // …and back the other way.
        let f2 = bcast(b"hello-a");
        write_frame(&mut b_client, &f2).await.unwrap();
        let got2 = timeout(Duration::from_secs(5), read_frame(&mut a_client))
            .await
            .expect("frame crossed back")
            .unwrap()
            .expect("stream open");
        assert_eq!(got2, f2);

        // Kill B's side entirely: A must emit down and then redial into the
        // fresh accept, coming back up without duplicate ports.
        b.globals.detach("wan", None).await;
        wait_event(&mut a.events, "segment.peer.down").await;
        wait_event(&mut a.events, "segment.peer.up").await;
        wait_connected(&a.globals, "wan", true).await;
        wait_connected(&b.globals, "wan", true).await;
    }

    #[tokio::test]
    async fn a_trunk_forms_again_after_the_dialer_detaches() {
        let mut a = instance("secret").await;
        let mut b = instance("secret").await;
        let target = b.addr.to_string();
        b.globals.attach("wan", None, None, None).await.unwrap();
        a.globals
            .attach("wan", None, Some(target.clone()), None)
            .await
            .unwrap();
        assert_eq!(a.events.recv().await.unwrap().event, "segment.peer.up");
        assert_eq!(b.events.recv().await.unwrap().event, "segment.peer.up");

        let (old_switch, dialer, gateway_sender) = {
            let segs = a.globals.segs.lock().await;
            let seg = &segs["wan"];
            (
                seg.switch.clone(),
                seg.dialer.as_ref().unwrap().abort_handle(),
                seg.services.as_ref().unwrap().gateway.sender(),
            )
        };
        assert_eq!(old_switch.stats().ports, 2);
        a.globals.detach("wan", None).await;
        while !dialer.is_finished() {
            tokio::task::yield_now().await;
        }
        // Keep the gateway port registered so the count isolates the TCP port.
        assert_eq!(
            old_switch.stats().ports,
            1,
            "dialed trunk port survived detach"
        );
        drop(gateway_sender);
        assert_eq!(a.events.recv().await.unwrap().event, "segment.peer.down");
        assert_eq!(b.events.recv().await.unwrap().event, "segment.peer.down");

        let (a_sock, _, _) = a
            .globals
            .attach("wan", None, Some(target), None)
            .await
            .unwrap();
        assert_eq!(a.events.recv().await.unwrap().event, "segment.peer.up");
        assert_eq!(b.events.recv().await.unwrap().event, "segment.peer.up");

        // Register B's test port before sending so the frame cannot pass it by.
        let b_switch = b.globals.segs.lock().await["wan"].switch.clone();
        let mut b_port = b_switch.add_channel_port(PortClass::Service);
        let mut a_client = trunk_client(&a_sock).await;
        let frame = bcast(b"after reattach");
        write_frame(&mut a_client, &frame).await.unwrap();
        assert_eq!(b_port.rx.recv().await.unwrap(), frame);
    }

    #[tokio::test]
    async fn mutual_dial_converges_to_one_trunk() {
        let mut a = instance("s3kr1t").await;
        let mut b = instance("s3kr1t").await;

        // Both sides declare connect at each other — exactly what the web
        // UI's remote-vmlab node writes on both canvases.
        let a_sock = a
            .globals
            .attach(
                "wan",
                None,
                Some(format!("127.0.0.1:{}", b.addr.port())),
                None,
            )
            .await
            .unwrap();
        let _ = b
            .globals
            .attach(
                "wan",
                None,
                Some(format!("127.0.0.1:{}", a.addr.port())),
                None,
            )
            .await
            .unwrap();
        wait_event(&mut a.events, "segment.peer.up").await;
        wait_event(&mut b.events, "segment.peer.up").await;
        // Let the losing dialer take a few more swings at the storm guard.
        sleep(Duration::from_millis(600)).await;

        // Exactly one active trunk per side.
        for g in [&a.globals, &b.globals] {
            let list = g.list().await;
            let peers = list[0]["peers"].as_array().unwrap();
            assert_eq!(peers.len(), 1, "single-slot rule violated: {list:?}");
        }

        // The storm test: a broadcast from A arrives at B exactly once (two
        // parallel trunks would loop it forever).
        let b_sock = {
            let segs = b.globals.segs.lock().await;
            segs.get("wan").unwrap().sock.clone()
        };
        let mut a_client = trunk_client(&a_sock.0).await;
        let mut b_client = trunk_client(&b_sock).await;
        let f = bcast(b"once");
        write_frame(&mut a_client, &f).await.unwrap();
        let got = timeout(Duration::from_secs(5), read_frame(&mut b_client))
            .await
            .expect("broadcast crossed")
            .unwrap()
            .expect("stream open");
        assert_eq!(got, f);
        let extra = timeout(Duration::from_millis(400), read_frame(&mut b_client)).await;
        assert!(
            extra.is_err(),
            "broadcast duplicated across parallel trunks"
        );
    }

    #[tokio::test]
    async fn bad_psk_rejected() {
        let mut a = instance("right").await;
        let b = instance("wrong").await;
        let _ = a
            .globals
            .attach(
                "wan",
                None,
                Some(format!("127.0.0.1:{}", b.addr.port())),
                None,
            )
            .await
            .unwrap();
        // The dial must never come up; give it a few retry rounds.
        let up = timeout(Duration::from_millis(800), async {
            wait_event(&mut a.events, "segment.peer.up").await
        })
        .await;
        assert!(up.is_err(), "trunk came up despite a PSK mismatch");
        let list = b.globals.list().await;
        assert!(list.is_empty(), "rejected peer still created the segment");
    }

    #[tokio::test]
    async fn silent_trunk_peer_is_disconnected_after_handshake_timeout() {
        use tokio::io::AsyncReadExt;
        let host = instance("secret").await;
        let mut stream = tokio::net::TcpStream::connect(host.addr).await.unwrap();
        let mut greeting = [0; 44];
        stream.read_exact(&mut greeting).await.unwrap();
        assert_eq!(&greeting[..12], super::super::trunk_auth::MAGIC);
        let mut byte = [0];
        assert_eq!(
            timeout(Duration::from_secs(7), stream.read(&mut byte))
                .await
                .unwrap()
                .unwrap(),
            0
        );
        assert!(host.globals.list().await.is_empty());
    }

    // ---- the shared segment's DNS (PRD §9.2, §9.5) ---------------------------

    fn member(machine: &str, last: u8, ip: Option<[u8; 4]>) -> GlobalMember {
        GlobalMember {
            machine: machine.into(),
            mac: MacAddr([0x02, 0, 0, 0, 0, last]),
            ip: ip.map(Ipv4Addr::from),
        }
    }

    async fn lookup(g: &Arc<GlobalSegments>, seg: &str, name: &str) -> crate::net::dns::DnsAnswer {
        let segs = g.segs.lock().await;
        let zone = segs[seg]
            .services
            .as_ref()
            .unwrap()
            .gateway
            .dns_zone()
            .expect("zone");
        zone.lock().expect("zone lock").lookup(name)
    }

    /// Every lab on a global segment is named there — `<vm>.<lab>` always,
    /// the short `<vm>` only while no other lab has a machine of that name —
    /// and a lab's names leave with it.
    #[tokio::test]
    async fn a_global_segment_names_every_attached_labs_machines() {
        use crate::net::dns::DnsAnswer;
        let dir = tempfile::tempdir().unwrap();
        let (tx, _events) = tokio::sync::broadcast::channel(8);
        let g = GlobalSegments::new_at(dir.path().into(), "test.internal".into(), None, None, tx);
        let subnet = Some("10.82.9.0/24".parse().unwrap());
        g.attach(
            "wan",
            subnet,
            None,
            Some(Joining {
                lab: "lab-a".into(),
                mtu: None,
                members: vec![
                    member("ga", 1, Some([10, 82, 9, 10])),
                    member("web", 2, Some([10, 82, 9, 11])),
                ],
            }),
        )
        .await
        .unwrap();
        g.attach(
            "wan",
            subnet,
            None,
            Some(Joining {
                lab: "lab-b".into(),
                mtu: None,
                members: vec![
                    member("gb", 3, Some([10, 82, 9, 20])),
                    member("web", 4, Some([10, 82, 9, 21])),
                ],
            }),
        )
        .await
        .unwrap();

        let a = |ip: [u8; 4]| DnsAnswer::A(Ipv4Addr::from(ip));
        assert_eq!(
            lookup(&g, "wan", "gb.lab-b.test.internal").await,
            a([10, 82, 9, 20])
        );
        assert_eq!(
            lookup(&g, "wan", "gb.test.internal").await,
            a([10, 82, 9, 20])
        );
        assert_eq!(
            lookup(&g, "wan", "ga.test.internal").await,
            a([10, 82, 9, 10])
        );
        assert_eq!(
            lookup(&g, "wan", "web.lab-a.test.internal").await,
            a([10, 82, 9, 11])
        );
        assert_eq!(
            lookup(&g, "wan", "web.lab-b.test.internal").await,
            a([10, 82, 9, 21])
        );
        assert_eq!(
            lookup(&g, "wan", "web.test.internal").await,
            DnsAnswer::Nxdomain,
            "two labs have a \"web\": the short name is ambiguous"
        );

        g.detach("wan", Some("lab-b")).await;
        assert_eq!(
            lookup(&g, "wan", "gb.lab-b.test.internal").await,
            DnsAnswer::Nxdomain
        );
        assert_eq!(
            lookup(&g, "wan", "gb.test.internal").await,
            DnsAnswer::Nxdomain
        );
        assert_eq!(
            lookup(&g, "wan", "web.test.internal").await,
            a([10, 82, 9, 11]),
            "unambiguous again once lab-b left"
        );
    }

    /// A lease wins over a declared address, and a machine with neither is
    /// not named at all.
    /// A worktree lab's segment name still makes a domain (§21.4).
    #[test]
    fn a_worktree_segment_name_makes_a_domain_label() {
        assert_eq!(domain_label("corp"), "corp");
        assert_eq!(domain_label("corp@feat-x"), "corp-feat-x");
        assert_eq!(domain_label("corp@my tree"), "corp-my-tree");
    }

    #[test]
    fn a_lease_names_a_machine() {
        let mut dir = Directory::default();
        dir.members.insert(
            "lab".into(),
            vec![
                member("dyn", 1, None),
                member("idle", 2, None),
                member("st", 3, Some([10, 0, 0, 3])),
            ],
        );
        let leases = HashMap::from([
            (MacAddr([0x02, 0, 0, 0, 0, 1]), Ipv4Addr::new(10, 0, 0, 50)),
            (MacAddr([0x02, 0, 0, 0, 0, 3]), Ipv4Addr::new(10, 0, 0, 51)),
        ]);
        let names = dir.names(&leases);
        assert_eq!(names["dyn.lab"], Ipv4Addr::new(10, 0, 0, 50));
        assert_eq!(names["dyn"], Ipv4Addr::new(10, 0, 0, 50));
        assert_eq!(names["st.lab"], Ipv4Addr::new(10, 0, 0, 51));
        assert!(!names.contains_key("idle.lab"));
    }

    fn joining(lab: &str, mtu: Option<u16>, members: Vec<GlobalMember>) -> Joining {
        Joining {
            lab: lab.into(),
            members,
            mtu,
        }
    }

    /// A grant between admission and publication would give two NICs the
    /// same address. Try to take the grant lock at that exact point (N10).
    #[tokio::test]
    async fn reservation_admission_excludes_concurrent_grants() {
        let dir = tempfile::tempdir().unwrap();
        let globals = globals_without_psk(dir.path().into());
        let subnet = "10.82.9.0/24".parse().unwrap();
        let switch = Switch::new("wan".into());
        let services = globals.start_services("wan", subnet, &switch);
        let server = services.gateway.dhcp_server().unwrap();
        let gw = services.gateway.gw_ip();
        let held = Ipv4Addr::new(10, 82, 9, 50);
        let free = Ipv4Addr::new(10, 82, 9, 51);
        let owner = member("owner", 1, None).mac;
        server.lock().unwrap().grant(owner, held);
        let taken = member("taken", 2, Some(held.octets()));
        let accepted = member("accepted", 3, Some(free.octets()));
        let mac = accepted.mac;
        let lab = joining("lab", None, vec![taken, accepted]);
        services.update_directory(|dir, leases| {
            let warnings = dir.admit("wan", subnet, gw, lab, leases);
            assert_eq!(warnings.len(), 1);
            assert!(warnings[0].contains("holds it on a lease"));
            assert!(matches!(
                server.try_lock(),
                Err(std::sync::TryLockError::WouldBlock)
            ));
        });
        let dhcp = server.lock().unwrap();
        assert_eq!(dhcp.granted_lease(owner), Some(held));
        assert_eq!(dhcp.config().reservations, HashMap::from([(mac, free)]));
    }

    /// Every attached lab's static addresses are the segment's DHCP
    /// reservations while it stays, and the first lab's MTU is what the
    /// segment serves (PRD §9.2, §9.4).
    #[tokio::test]
    async fn a_global_segment_serves_static_addresses_and_the_first_labs_mtu() {
        let dir = tempfile::tempdir().unwrap();
        let (tx, _events) = tokio::sync::broadcast::channel(8);
        let g = GlobalSegments::new_at(dir.path().into(), "test.internal".into(), None, None, tx);
        let subnet = Some("10.82.9.0/24".parse().unwrap());
        let (_, warnings, _) = g
            .attach(
                "wan",
                subnet,
                None,
                Some(joining(
                    "lab-a",
                    Some(1400),
                    vec![
                        member("ga", 1, Some([10, 82, 9, 50])),
                        member("dyn", 2, None),
                    ],
                )),
            )
            .await
            .unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        let (_, warnings, _) = g
            .attach(
                "wan",
                subnet,
                None,
                Some(joining(
                    "lab-b",
                    Some(1400),
                    vec![member("gb", 3, Some([10, 82, 9, 60]))],
                )),
            )
            .await
            .unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");

        let config = |g: Arc<GlobalSegments>| async move {
            let segs = g.segs.lock().await;
            segs["wan"]
                .services
                .as_ref()
                .unwrap()
                .gateway
                .dhcp_config()
                .expect("global segments serve DHCP")
        };
        let c = config(g.clone()).await;
        assert_eq!(c.mtu, 1400);
        assert_eq!(
            c.reservations,
            HashMap::from([
                (MacAddr([0x02, 0, 0, 0, 0, 1]), Ipv4Addr::new(10, 82, 9, 50)),
                (MacAddr([0x02, 0, 0, 0, 0, 3]), Ipv4Addr::new(10, 82, 9, 60)),
            ])
        );
        assert_eq!(g.list().await[0]["mtu"], 1400);

        g.detach("wan", Some("lab-b")).await;
        let c = config(g.clone()).await;
        assert_eq!(
            c.reservations,
            HashMap::from([(MacAddr([0x02, 0, 0, 0, 0, 1]), Ipv4Addr::new(10, 82, 9, 50))]),
            "lab-b's reservation leaves with it"
        );
        assert_eq!(c.mtu, 1400, "the MTU stays for the segment's life");
    }

    /// A static address that cannot be reserved is refused by name, and that
    /// NIC falls back to a lease; the lab still joins. A lab re-attaching is
    /// not in conflict with itself.
    #[test]
    fn a_conflicting_static_address_is_refused_with_a_warning() {
        let subnet: Ipv4Net = "10.82.9.0/24".parse().unwrap();
        let gw = Ipv4Addr::new(10, 82, 9, 1);
        let mut dir = Directory::default();
        let a = || joining("lab-a", None, vec![member("ga", 1, Some([10, 82, 9, 50]))]);
        assert!(dir.admit("wan", subnet, gw, a(), &[]).is_empty());
        assert!(
            dir.admit("wan", subnet, gw, a(), &[]).is_empty(),
            "re-attach"
        );

        let leases = [
            (MacAddr([0x02, 0, 0, 0, 0, 1]), Ipv4Addr::new(10, 82, 9, 50)),
            (MacAddr([0x02, 0, 0, 0, 0, 9]), Ipv4Addr::new(10, 82, 9, 70)),
        ];
        let warnings = dir.admit(
            "wan",
            subnet,
            gw,
            joining(
                "lab-b",
                None,
                vec![
                    member("taken", 2, Some([10, 82, 9, 50])),
                    member("gw", 3, Some([10, 82, 9, 1])),
                    member("outside", 4, Some([10, 99, 0, 5])),
                    member("leased", 5, Some([10, 82, 9, 70])),
                    member("fine", 6, Some([10, 82, 9, 80])),
                ],
            ),
            &leases,
        );
        assert_eq!(warnings.len(), 4, "{warnings:#?}");
        assert!(
            warnings[0].contains("taken.lab-b declares ip 10.82.9.50, but ga.lab-a already has it"),
            "{}",
            warnings[0]
        );
        assert!(
            warnings[1].contains("gw.lab-b") && warnings[1].contains("not a host address"),
            "{}",
            warnings[1]
        );
        assert!(
            warnings[2].contains("outside.lab-b") && warnings[2].contains("10.82.9.0/24"),
            "{}",
            warnings[2]
        );
        assert!(
            warnings[3].contains("leased.lab-b")
                && warnings[3].contains("02:00:00:00:00:09 holds it on a lease"),
            "{}",
            warnings[3]
        );
        assert!(warnings.iter().all(|w| w.contains("dynamic lease instead")));
        assert_eq!(
            dir.reservations(),
            HashMap::from([
                (MacAddr([0x02, 0, 0, 0, 0, 1]), Ipv4Addr::new(10, 82, 9, 50)),
                (MacAddr([0x02, 0, 0, 0, 0, 6]), Ipv4Addr::new(10, 82, 9, 80)),
            ])
        );
    }

    /// The first lab to attach with an MTU sets the segment's; a later lab
    /// that differs is told, and changes nothing.
    #[test]
    fn a_differing_mtu_is_warned_about_and_the_first_wins() {
        let subnet: Ipv4Net = "10.82.9.0/24".parse().unwrap();
        let gw = Ipv4Addr::new(10, 82, 9, 1);
        let mut dir = Directory::default();
        assert_eq!(dir.mtu(), 1500);
        assert!(
            dir.admit("wan", subnet, gw, joining("trunk", None, vec![]), &[])
                .is_empty()
        );
        assert!(
            dir.admit("wan", subnet, gw, joining("lab-a", Some(9000), vec![]), &[])
                .is_empty()
        );
        assert!(
            dir.admit("wan", subnet, gw, joining("lab-b", Some(9000), vec![]), &[])
                .is_empty()
        );
        let warnings = dir.admit("wan", subnet, gw, joining("lab-c", Some(1500), vec![]), &[]);
        assert_eq!(warnings.len(), 1);
        assert!(
            warnings[0].contains("serves mtu 9000, set by lab \"lab-a\"")
                && warnings[0].contains("this lab's NICs use 1500"),
            "{}",
            warnings[0]
        );
        assert_eq!(dir.mtu(), 9000);
    }

    /// Names no attached lab answers to go upstream, as on a lab segment.
    #[tokio::test]
    async fn a_global_segment_forwards_what_it_cannot_answer() {
        let dir = tempfile::tempdir().unwrap();
        let (tx, _events) = tokio::sync::broadcast::channel(8);
        let g = GlobalSegments::new_at(
            dir.path().into(),
            "test.internal".into(),
            Some("192.0.2.53:53".parse().unwrap()),
            None,
            tx,
        );
        g.attach("wan", None, None, None).await.unwrap();
        assert_eq!(
            lookup(&g, "wan", "example.com").await,
            crate::net::dns::DnsAnswer::Forward
        );
    }

    // ---- the listener before authentication (docs/reviews/networking.md F11) ----

    /// A TCP connection to the trunk listener from a chosen loopback address,
    /// so one test can be several peers.
    async fn connect_from(from: [u8; 4], to: SocketAddr) -> tokio::net::TcpStream {
        let socket = tokio::net::TcpSocket::new_v4().unwrap();
        socket.bind((Ipv4Addr::from(from), 0).into()).unwrap();
        socket.connect(to).await.unwrap()
    }

    /// Whether the listener started a handshake on this connection: it sends
    /// its greeting first. A connection it refused is closed without one.
    async fn greeted(stream: &mut tokio::net::TcpStream, wait: Duration) -> bool {
        use tokio::io::AsyncReadExt;
        let mut magic = [0u8; 12];
        matches!(
            timeout(wait, stream.read_exact(&mut magic)).await,
            Ok(Ok(_)) if &magic == crate::supervisor::trunk_auth::MAGIC
        )
    }

    /// One address that opens connections and says nothing holds its own
    /// share of the listener and no more: the next one from it is closed at
    /// once, and another address is still served.
    #[tokio::test]
    async fn a_silent_address_holds_only_its_share_of_the_listener() {
        let i = instance("k").await;
        let mut held = Vec::new();
        for n in 0..PREAUTH_MAX_PER_ADDR {
            let mut s = connect_from([127, 0, 0, 1], i.addr).await;
            assert!(
                greeted(&mut s, Duration::from_secs(2)).await,
                "connection {n} is inside the share"
            );
            held.push(s);
        }
        let mut over = connect_from([127, 0, 0, 1], i.addr).await;
        assert!(
            !greeted(&mut over, Duration::from_secs(2)).await,
            "a connection past the address's share is held"
        );
        let mut other = connect_from([127, 0, 0, 2], i.addr).await;
        assert!(
            greeted(&mut other, Duration::from_secs(2)).await,
            "one silent address shut another address out"
        );
        // A slot comes back when its connection ends.
        held.pop();
        let mut again = false;
        for _ in 0..80 {
            let mut s = connect_from([127, 0, 0, 1], i.addr).await;
            if greeted(&mut s, Duration::from_millis(200)).await {
                again = true;
                break;
            }
            sleep(Duration::from_millis(25)).await;
        }
        assert!(again, "a closed connection never gave its slot back");
    }

    /// Many addresses together hold a limited number of connections that
    /// have proved nothing.
    #[tokio::test]
    async fn silent_connections_are_limited_in_total() {
        let i = instance("k").await;
        let mut held = Vec::new();
        for n in 0..PREAUTH_MAX {
            let from = [127, 0, 1, 1 + (n / PREAUTH_MAX_PER_ADDR) as u8];
            let mut s = connect_from(from, i.addr).await;
            assert!(
                greeted(&mut s, Duration::from_secs(2)).await,
                "connection {n} is inside the limit"
            );
            held.push(s);
        }
        let mut over = connect_from([127, 0, 2, 1], i.addr).await;
        assert!(
            !greeted(&mut over, Duration::from_secs(2)).await,
            "a connection past the total limit is held"
        );
    }

    /// A handshake that finished no longer counts: more trunks than the
    /// per-address share authenticate one after another from one address.
    #[tokio::test]
    async fn an_authenticated_connection_gives_its_slot_back() {
        use tokio::io::AsyncReadExt;
        let i = instance("k").await;
        let mut kept = Vec::new();
        for n in 0..PREAUTH_MAX_PER_ADDR + 2 {
            let mut s = connect_from([127, 0, 0, 1], i.addr).await;
            // A name the listener refuses after authentication, so that no
            // segment is made: the answer is `NO`, and it is an answer.
            crate::supervisor::trunk_auth::client(&mut s, "a/b", Ipv4Net::default(), &key("k"))
                .await
                .unwrap_or_else(|e| panic!("handshake {n}: {e:#}"));
            let mut answer = [0u8; 3];
            s.read_exact(&mut answer).await.unwrap();
            assert_eq!(&answer, b"NO\n");
            kept.push(s);
        }
    }

    const LISTENER_CHILD: &str = "VMLAB_TEST_TRUNK_LISTENER_CHILD";

    /// The other half of the two descriptor-limit tests: a process whose
    /// descriptor limit the parent set, serving the trunk listener. It prints
    /// the address and stays.
    #[tokio::test]
    async fn trunk_listener_child() {
        let Ok(mode) = std::env::var(LISTENER_CHILD) else {
            return;
        };
        let i = instance("k").await;
        // "full": leave three free descriptors, so the listener itself meets
        // the limit however few connections it holds.
        let mut filler = Vec::new();
        if mode == "full" {
            while let Ok(f) = std::fs::File::open("/dev/null") {
                filler.push(f);
            }
            filler.truncate(filler.len().saturating_sub(3));
        }
        // libtest has written `test <name> ... ` on this line already.
        println!("\nTRUNK-LISTENER {}", i.addr);
        sleep(Duration::from_secs(60)).await;
    }

    /// Start [`trunk_listener_child`] with a descriptor limit of 64, open 80
    /// connections to it that send nothing, and give back the child, its
    /// address, the connections, and its CPU use over one second as a percent
    /// of one core.
    async fn besiege_listener_child(
        mode: &str,
    ) -> (
        tokio::process::Child,
        SocketAddr,
        Vec<tokio::net::TcpStream>,
        f64,
    ) {
        use tokio::io::AsyncBufReadExt;
        let mut child = tokio::process::Command::new("sh")
            .args(["-c", r#"ulimit -n 64 && exec "$0" "$@""#])
            .arg(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "supervisor::global::tests::trunk_listener_child",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(LISTENER_CHILD, mode)
            .stdout(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut lines = tokio::io::BufReader::new(child.stdout.take().unwrap()).lines();
        let addr: SocketAddr = timeout(Duration::from_secs(30), async {
            loop {
                let line = lines
                    .next_line()
                    .await
                    .unwrap()
                    .expect("the child ended before it listened");
                if let Some(addr) = line.strip_prefix("TRUNK-LISTENER ") {
                    return addr.parse().unwrap();
                }
            }
        })
        .await
        .expect("the child never listened");
        let mut silent = Vec::new();
        for _ in 0..80 {
            silent.push(connect_from([127, 0, 0, 1], addr).await);
        }
        sleep(Duration::from_millis(300)).await;
        let cpu = crate::labd::host_cpu::sample(child.id().unwrap())
            .await
            .expect("the child is there to measure");
        (child, addr, silent, cpu)
    }

    /// 80 silent connections against a process that may hold 64 descriptors:
    /// the listener stays under the limit, idle, and serves another address
    /// while the 80 are still open.
    #[tokio::test]
    async fn silent_connections_do_not_take_the_process_to_its_descriptor_limit() {
        let (_child, addr, _silent, cpu) = besiege_listener_child("limit").await;
        assert!(
            cpu < 10.0,
            "the listener used {cpu:.0}% of a core for one second"
        );
        let mut other = connect_from([127, 0, 0, 2], addr).await;
        assert!(
            greeted(&mut other, Duration::from_secs(3)).await,
            "silent connections shut another address out"
        );
    }

    /// A process that is at its descriptor limit for another reason: `accept`
    /// fails at once and the listener waits instead of spinning, and it
    /// serves again when descriptors come back.
    #[tokio::test]
    async fn a_listener_at_the_descriptor_limit_waits() {
        let (_child, addr, silent, cpu) = besiege_listener_child("full").await;
        assert!(
            cpu < 10.0,
            "the listener used {cpu:.0}% of a core for one second"
        );
        drop(silent);
        let mut later = connect_from([127, 0, 0, 2], addr).await;
        assert!(
            greeted(&mut later, Duration::from_secs(20)).await,
            "the listener never served again"
        );
    }
}
