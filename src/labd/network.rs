//! Per-lab network assembly (PRD §9): one switch per segment, subnet
//! allocation from the host pool, NIC listener sockets for QEMU stream
//! netdevs. Gateway services (DHCP/DNS/NAT) attach per segment.

use std::collections::{HashMap, HashSet};
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use ipnet::Ipv4Net;

use crate::config::model::{Lab, MacAddr, Nic, Segment};
use crate::net::dhcp::DhcpConfig;
use crate::net::dns::DnsZone;
use crate::net::fastpath::{self, FastpathTier, NicAttachment, SegmentXdp};
use crate::net::framing::FramingMode;
use crate::net::gateway::{Gateway, GatewayConfig, gateway_mac};
use crate::net::router::{Leg, Router};
use crate::net::switch::{PortClass, PortConfig, Switch};
use crate::proto::vocab::GlobalMember;

/// Name of the built-in per-lab NAT segment (`nic { nat = true }`, §9.7).
pub const NAT_SEGMENT: &str = "nat";

pub struct SegmentNet {
    pub name: String,
    pub switch: Arc<Switch>,
    pub subnet: Ipv4Net,
    /// Router address advertised to guests. In dedicated gateway mode this
    /// belongs to the selected VM/container NIC.
    pub gateway_ip: Ipv4Addr,
    /// Address retained by the daemon for DHCP/DNS/SMB. Normally identical
    /// to `gateway_ip`; moved to a free host address when a machine owns it.
    pub service_ip: Ipv4Addr,
    /// Declared config (None for the built-in NAT segment).
    pub config: Option<Segment>,
    /// NAT egress on (declared `nat = true`, or the built-in segment).
    pub nat: bool,
    pub dhcp: bool,
    /// Supervisor-owned shared segment (PRD §9.2): no local gateway; bridged
    /// to the supervisor's global switch via a trunk.
    pub global: bool,
    /// The name the supervisor knows a global segment by: its own name, or
    /// `<name>@<worktree>` in a worktree lab (§21.4, [`LabNetwork::isolate`]).
    pub global_name: String,
    /// Cross-host peer (`connect { host }`), forwarded to the supervisor.
    pub peer: Option<String>,
    /// This lab's NICs on a global segment, for the supervisor's DNS; filled
    /// by [`LabNetwork::wire_gateways`] once MACs are settled.
    pub global_members: Vec<GlobalMember>,
    /// Attach failures and warnings about declarations the supervisor could
    /// not honour. `up` repeats them because attach happens at daemon startup.
    pub global_warnings: Vec<String>,
    /// Attaches the global segment again whenever its trunk to the
    /// supervisor closes: a supervisor that dies and is replaced keeps its
    /// segments in memory only, so the adopted lab daemon must bring its own
    /// back (docs/reviews/lab-lifecycle.md F9).
    global_keeper: Option<tokio::task::JoinHandle<()>>,
    /// Gateway service (ARP/ICMP/DHCP/DNS + uplink seam), wired by
    /// [`LabNetwork::wire_gateways`].
    pub gateway: Option<crate::net::gateway::GatewayHandle>,
    /// NAT + L3 rule services (PRD §9.6–§9.9), wired alongside the gateway.
    pub services: Option<Arc<super::netservices::SegmentServices>>,
    listeners: HashMap<PathBuf, tokio::task::JoinHandle<()>>,
    /// The afxdp-tier datapath (host tap + XDP program), created lazily on
    /// the first tap NIC when that tier is active.
    xdp: Option<Arc<SegmentXdp>>,
}

/// Default MTU for NAT segments. The guest↔gateway link is an in-memory UNIX
/// socket and NAT terminates TCP, so a jumbo MTU here cuts per-frame overhead
/// with no fragmentation risk (see `net::nat`). Plain L2 and cross-host global
/// segments stay at the classic 1500 — jumbo there would need end-to-end
/// agreement across bridged/peer topologies, so it's opt-in via `mtu`.
pub const JUMBO_MTU: u16 = 9000;
pub const STANDARD_MTU: u16 = 1500;

impl SegmentNet {
    /// The MTU advertised to guests on this segment: an explicit `mtu` attribute
    /// wins; otherwise jumbo on NAT segments and 1500 everywhere else.
    pub fn effective_mtu(&self) -> u16 {
        self.config
            .as_ref()
            .and_then(|c| c.mtu)
            .unwrap_or(if self.nat { JUMBO_MTU } else { STANDARD_MTU })
    }

    /// Listen on a unix socket for one VM NIC; QEMU connects to it.
    async fn listen_nic(
        &mut self,
        sock: &Path,
        isolated: bool,
        framing: FramingMode,
    ) -> Result<()> {
        let handle = self
            .switch
            .listen_unix_with_config(
                sock,
                PortClass::Guest { isolated },
                PortConfig {
                    framing,
                    mtu: self.effective_mtu(),
                },
            )
            .await
            .with_context(|| format!("listening on {}", sock.display()))?;
        self.listeners.insert(sock.to_path_buf(), handle);
        Ok(())
    }

    async fn detach_nic(&mut self, sock: &Path) {
        if let Some(listener) = self.listeners.remove(sock) {
            listener.abort();
            let _ = std::fs::remove_file(sock);
            let _ = listener.await;
        }
    }

    /// Attach one NIC: a tap on the afxdp fast path when that tier is active
    /// (falling back per NIC on any failure), else the stream-socket listener
    /// QEMU connects to.
    ///
    /// `tap_ok` is the machine's ability to consume a pre-opened tap fd, not a
    /// preference — a container micro-VM's argv carries no descriptors, so it
    /// passes `false` and always gets a stream socket.
    pub async fn attach_nic(
        &mut self,
        sock: &Path,
        mac: MacAddr,
        isolated: bool,
        tap_ok: bool,
        framing: FramingMode,
    ) -> Result<NicAttachment> {
        self.detach_nic(sock).await;
        if tap_ok && fastpath::tier() == FastpathTier::AfXdp {
            match self.attach_tap(mac, isolated, framing) {
                Ok(att) => {
                    let _ = std::fs::remove_file(sock);
                    return Ok(att);
                }
                Err(error) => tracing::warn!(
                    segment = %self.name,
                    "tap fast path failed ({error:#}); nic falls back to a stream socket"
                ),
            }
        }
        self.listen_nic(sock, isolated, framing).await?;
        Ok(NicAttachment::Stream {
            sock: sock.to_path_buf(),
        })
    }

    fn attach_tap(
        &mut self,
        mac: MacAddr,
        isolated: bool,
        framing: FramingMode,
    ) -> Result<NicAttachment> {
        let xdp = match &self.xdp {
            Some(x) => x.clone(),
            None => {
                let x = SegmentXdp::new(&self.name, self.effective_mtu())?;
                self.xdp = Some(x.clone());
                x
            }
        };
        Ok(NicAttachment::Tap(xdp.add_nic_with_framing(
            &self.switch,
            mac,
            isolated,
            framing,
        )?))
    }
}

impl Drop for SegmentNet {
    fn drop(&mut self) {
        for listener in self.listeners.values() {
            listener.abort();
        }
        if let Some(keeper) = &self.global_keeper {
            keeper.abort();
        }
    }
}

pub struct LabNetwork {
    pub segments: HashMap<String, SegmentNet>,
    /// Daemon inter-segment routing (§9.6): every lab-local segment's
    /// gateway, and the pairs connected by `routes_to` or a script.
    pub router: Arc<Router>,
    /// Worktree isolation (§21.4): every segment's NAT engine refuses host
    /// addresses. Set by [`Self::isolate`] before the gateways are wired.
    pub isolated: bool,
    /// Which machine each NIC's hardware address belongs to, for the lease →
    /// DNS registration every gateway keeps current (§9.5). Shared with those
    /// tasks, so a machine a reload adds (PRD §7.1) is named by its lease too.
    lease_names: Arc<std::sync::RwLock<HashMap<MacAddr, String>>>,
    /// The supervisor socket the global segments were attached through, and
    /// so the one asked which address a NIC holds on one ([`global_lease`]).
    /// `None` until [`Self::attach_globals_via`] runs: the default socket.
    pub(crate) supervisor: Option<PathBuf>,
}

impl LabNetwork {
    /// Each assembled segment's effective MTU, by name — what a machine's
    /// NICs on it inherit.
    pub fn mtus(&self) -> HashMap<String, u16> {
        self.segments
            .iter()
            .map(|(name, seg)| (name.clone(), seg.effective_mtu()))
            .collect()
    }

    /// Build switches and allocate subnets for every declared segment, plus
    /// the built-in NAT segment when any NIC uses `nat = true`.
    pub fn build(lab: &Lab, pool: Ipv4Net) -> Result<LabNetwork> {
        let declared: Vec<Ipv4Net> = lab.segments.iter().filter_map(|s| s.subnet).collect();

        let mut auto = pool.subnets(24).into_iter().flatten().filter(|c| {
            c.prefix_len() == 24
                && !declared
                    .iter()
                    .any(|d| d.contains(&c.network()) || c.contains(&d.network()))
        });
        let mut alloc_auto = || -> Result<Ipv4Net> {
            auto.next()
                .ok_or_else(|| anyhow::anyhow!("auto-subnet pool {pool} has no available /24"))
        };

        let mut segments = HashMap::new();
        for seg in &lab.segments {
            let subnet = match seg.subnet {
                Some(s) => s,
                None => alloc_auto()?,
            };
            let gateway_ip = crate::config::validate::gateway_ip(subnet);
            let service_ip = segment_service_ip(lab, &seg.name, subnet, gateway_ip)?;
            segments.insert(
                seg.name.clone(),
                SegmentNet {
                    name: seg.name.clone(),
                    switch: Switch::new(format!("{}/{}", lab.name, seg.name)),
                    subnet,
                    gateway_ip,
                    service_ip,
                    config: Some(seg.clone()),
                    nat: seg.nat,
                    dhcp: seg.dhcp,
                    global: seg.global,
                    global_name: seg.name.clone(),
                    peer: seg.connect.as_ref().map(|c| c.host.clone()),
                    global_members: Vec::new(),
                    global_warnings: Vec::new(),
                    global_keeper: None,
                    gateway: None,
                    services: None,
                    listeners: HashMap::new(),
                    xdp: None,
                },
            );
        }

        let needs_nat_segment = machine_nics(lab).any(|(_, nics)| nics.iter().any(|n| n.nat));
        if needs_nat_segment {
            if segments.contains_key(NAT_SEGMENT) {
                bail!(
                    "a declared segment is named \"{NAT_SEGMENT}\" while `nic {{ nat = true }}` is \
                     also used — rename the segment (the name is reserved for the built-in NAT \
                     segment, PRD §9.7)"
                );
            }
            let subnet = alloc_auto()?;
            segments.insert(
                NAT_SEGMENT.to_string(),
                SegmentNet {
                    name: NAT_SEGMENT.to_string(),
                    switch: Switch::new(format!("{}/{}", lab.name, NAT_SEGMENT)),
                    subnet,
                    gateway_ip: crate::config::validate::gateway_ip(subnet),
                    service_ip: crate::config::validate::gateway_ip(subnet),
                    config: None,
                    nat: true,
                    dhcp: true,
                    global: false,
                    global_name: NAT_SEGMENT.to_string(),
                    peer: None,
                    global_members: Vec::new(),
                    global_warnings: Vec::new(),
                    global_keeper: None,
                    gateway: None,
                    services: None,
                    listeners: HashMap::new(),
                    xdp: None,
                },
            );
        }

        Ok(LabNetwork {
            segments,
            router: Router::new(),
            isolated: false,
            lease_names: Arc::default(),
            supervisor: None,
        })
    }

    /// Name `machine`'s NICs by `macs` in every segment's lease → DNS
    /// registration — a machine joining the lab after the gateways were
    /// wired (PRD §7.1).
    pub fn name_leases(&self, machine: &str, macs: &[MacAddr]) {
        if let Ok(mut names) = self.lease_names.write() {
            for mac in macs {
                names.insert(*mac, machine.to_string());
            }
        }
    }

    /// Put the network under worktree isolation (§21.4): NAT engines wired
    /// after this refuse host addresses, and each global segment takes the
    /// name `plan` joins it under.
    pub fn isolate(&mut self, plan: &super::isolation::IsolationPlan) {
        self.isolated = true;
        for seg in self.segments.values_mut().filter(|s| s.global) {
            seg.global_name = plan.global_name(&seg.name);
        }
    }

    pub fn segment_mut(&mut self, name: &str) -> Option<&mut SegmentNet> {
        self.segments.get_mut(name)
    }

    /// Attach a machine's NICs in order. Keep the network lock across the
    /// batch so rollback cannot detach a listener from another start.
    pub(super) async fn attach_nics(
        &mut self,
        nics: &[Nic],
        macs: &[MacAddr],
        socket: impl Fn(usize) -> PathBuf,
        tap_ok: bool,
        framing: FramingMode,
    ) -> Result<Vec<NicAttachment>> {
        let mut attachments = Vec::with_capacity(nics.len());
        for (i, (nic, &mac)) in nics.iter().zip(macs).enumerate() {
            let name = nic_segment_name(nic);
            let attachment = match self.segment_mut(name) {
                Some(segment) => {
                    segment
                        .attach_nic(&socket(i), mac, nic.isolated, tap_ok, framing)
                        .await
                }
                None => Err(anyhow::anyhow!("unknown segment \"{name}\"")),
            };
            match attachment {
                Ok(attachment) => attachments.push(attachment),
                Err(error) => {
                    for (nic, attachment) in nics.iter().zip(&attachments) {
                        if let NicAttachment::Stream { sock } = attachment {
                            self.segments
                                .get_mut(nic_segment_name(nic))
                                .expect("segment of an attached NIC")
                                .detach_nic(sock)
                                .await;
                        }
                    }
                    return Err(error);
                }
            }
        }
        Ok(attachments)
    }

    /// Bridge each global segment to the supervisor's global switch (PRD
    /// §9.2): ask the supervisor to attach (creating the shared segment on
    /// first use), then connect this segment's local switch to the returned
    /// trunk socket. The supervisor runs the shared DHCP/DNS. Each attached
    /// segment then keeps itself attached: when its trunk closes it is
    /// attached again, under the subnet it had (F9).
    pub async fn attach_globals(&mut self, lab: &str) {
        self.attach_globals_via(&crate::paths::supervisor_socket(), lab)
            .await;
    }

    pub(crate) async fn attach_globals_via(&mut self, supervisor: &Path, lab: &str) {
        self.supervisor = Some(supervisor.to_path_buf());
        for seg in self.segments.values_mut() {
            if !seg.global {
                continue;
            }
            let declared = seg.config.as_ref().and_then(|c| c.subnet);
            let mut join = GlobalJoin {
                supervisor: supervisor.to_path_buf(),
                name: seg.global_name.clone(),
                subnet: declared,
                peer: seg.peer.clone(),
                lab: lab.to_string(),
                members: seg.global_members.clone(),
                mtu: seg.effective_mtu(),
            };
            let trunk = match join_global(&join, &seg.switch).await {
                Ok(trunk) => trunk,
                Err(error) => {
                    let warning = format!(
                        "could not attach global segment {:?}: {error:#}",
                        seg.global_name
                    );
                    tracing::warn!("{warning}");
                    seg.global_warnings = vec![warning];
                    continue;
                }
            };
            seg.global_warnings = trunk.warnings;
            join.subnet = declared.or(trunk.subnet);
            tracing::info!(
                "bridged global segment \"{}\" to supervisor as \"{}\"",
                seg.name,
                seg.global_name
            );
            if let Some(old) = seg.global_keeper.take() {
                old.abort();
            }
            seg.global_keeper = Some(keep_global(join, seg.switch.clone(), trunk.closed));
        }
    }

    /// The supervisor socket this lab's global segments are served through.
    pub(crate) fn supervisor_socket(&self) -> PathBuf {
        self.supervisor
            .clone()
            .unwrap_or_else(crate::paths::supervisor_socket)
    }

    /// Everything the supervisor refused this lab's global segments.
    pub fn global_warnings(&self) -> Vec<String> {
        self.segments
            .values()
            .flat_map(|s| s.global_warnings.iter().cloned())
            .collect()
    }

    /// Detach this lab's global segments from the supervisor (on shutdown).
    pub async fn detach_globals(&self, lab: &str) {
        for keeper in self
            .segments
            .values()
            .filter_map(|s| s.global_keeper.as_ref())
        {
            keeper.abort();
        }
        let names: Vec<String> = self
            .segments
            .values()
            .filter(|s| s.global)
            .map(|s| s.global_name.clone())
            .collect();
        if names.is_empty() {
            return;
        }
        if let Ok(client) =
            crate::proto::client::SupClient::connect(&crate::paths::supervisor_socket()).await
        {
            for name in names {
                let _ = client
                    .send(crate::proto::SupRequest::GlobalDetach {
                        name,
                        lab: Some(lab.to_string()),
                    })
                    .await;
            }
        }
    }

    /// Phase 2: attach a gateway service to every segment (PRD §9.4–§9.6).
    /// Called after VM MACs are settled so static IPs become DHCP
    /// reservations keyed on the persisted MAC, and a lease→DNS sync task
    /// keeps `<vm>.<lab>.<suffix>` registrations current.
    pub fn wire_gateways(
        &mut self,
        lab: &Lab,
        macs_by_vm: &HashMap<String, Vec<MacAddr>>,
        host: &crate::config::host::HostConfig,
    ) {
        let upstream = host.upstream_resolver();
        let router = self.router.clone();
        // Every lab-local segment's subnet: no segment's NAT dials one on
        // the host's network (review networking-2 F31).
        let lab_subnets: Vec<Ipv4Net> = self
            .segments
            .values()
            .filter(|seg| !seg.global)
            .map(|seg| seg.subnet)
            .collect();
        if let Ok(mut names) = self.lease_names.write() {
            for (vm, macs) in macs_by_vm {
                for mac in macs {
                    names.insert(*mac, vm.clone());
                }
            }
        }

        for seg in self.segments.values_mut() {
            if seg.global {
                // Global segments are gatewayed by the supervisor; the lab
                // daemon only bridges its local switch over a trunk, and
                // tells the supervisor which of its NICs sit there so the
                // shared DNS can name them (§9.2).
                seg.global_members = global_members(lab, &seg.name, macs_by_vm);
                super::netservices::install_global_rules(
                    &seg.switch,
                    gateway_mac("__global", &seg.global_name),
                    lab.sinkholes
                        .iter()
                        .chain(seg.config.iter().flat_map(|c| c.sinkholes.iter())),
                    seg.config.as_ref().map_or(&[], |c| &c.block_rules),
                );
                continue;
            }
            let gw_mac = gateway_mac(&lab.name, &seg.name);
            let mtu = seg.effective_mtu();
            let router_ip = machine_nics(lab)
                .flat_map(|(_, nics)| nics)
                .find(|nic| nic.gateway && nic_segment_name(nic) == seg.name)
                .and_then(|nic| nic.ip)
                .unwrap_or(seg.gateway_ip);

            // -- DHCP -------------------------------------------------------
            let seg_dns = seg
                .config
                .as_ref()
                .map(|c| c.dns.clone())
                .unwrap_or_default();
            let dns_enabled = !seg_dns.declared || seg_dns.enabled;
            let dhcp = if seg.dhcp {
                let mut cfg = DhcpConfig::new(seg.subnet, seg.service_ip, gw_mac);
                // Dedicated gateway mode gives the router address to a
                // VM/container. The daemon keeps DHCP/DNS on `service_ip`.
                cfg.router = router_ip;
                // DNS option (§9.5): segment override > daemon gateway;
                // suppressed entirely with `dns { enabled = false }`.
                cfg.dns_server = if !dns_enabled {
                    None
                } else {
                    Some(seg_dns.server.unwrap_or(seg.service_ip))
                };
                cfg.domain = Some(format!("{}.{}", lab.name, host.dns_suffix));
                cfg.mtu = mtu;
                if let Some(c) = &seg.config {
                    cfg.routes = c.routes.iter().map(|r| (r.dest, r.via)).collect();
                }
                // Static IPs → reservations keyed on the persisted MAC (§9.4).
                // Containers attach like VMs, so they get the same treatment.
                for (mname, nics) in machine_nics(lab) {
                    for (i, nic) in nics.iter().enumerate() {
                        if nic_segment_name(nic) == seg.name
                            && let Some(ip) = nic.ip
                            && let Some(mac) = macs_by_vm.get(mname).and_then(|m| m.get(i))
                        {
                            cfg.reservations.insert(*mac, ip);
                        }
                    }
                }
                Some(cfg)
            } else {
                None
            };

            // -- DNS zone ---------------------------------------------------
            let dns = if dns_enabled {
                let mut zone = DnsZone::new(&host.dns_suffix);
                // Static-IP guests resolve immediately; dynamic leases are
                // synced by the task below.
                for (mname, nics) in machine_nics(lab) {
                    for nic in nics {
                        if nic_segment_name(nic) == seg.name
                            && let Some(ip) = nic.ip
                        {
                            zone.register(&format!("{mname}.{}", lab.name), ip);
                            zone.register(mname, ip);
                        }
                    }
                }
                for rec in lab
                    .records
                    .iter()
                    .chain(seg.config.iter().flat_map(|c| c.records.iter()))
                {
                    zone.set_static(&rec.name, rec.ip);
                }
                for sink in lab
                    .sinkholes
                    .iter()
                    .chain(seg.config.iter().flat_map(|c| c.sinkholes.iter()))
                {
                    zone.add_sinkhole(&sink.pattern, sink.mode);
                }
                Some(zone)
            } else {
                None
            };

            let handle = Gateway::spawn(
                &seg.switch,
                GatewayConfig {
                    segment_name: seg.name.clone(),
                    lab_name: lab.name.clone(),
                    gw_ip: seg.service_ip,
                    gw_mac,
                    dhcp,
                    dns,
                    upstream_dns: upstream,
                },
            );

            // Lease → DNS registration sync (§9.5 auto-registration).
            if dns_enabled {
                spawn_lease_dns_sync(&handle, &lab.name, self.lease_names.clone());
            }

            // NAT + L3 rule services on the same switch (§9.6–§9.9). Declared
            // routes' block/redirect/forward rules are pre-installed.
            let services = super::netservices::SegmentServices::install(
                &seg.switch,
                &handle,
                seg.nat,
                self.isolated,
                mtu,
                (&router, &seg.name),
                lab_subnets.clone(),
            );
            if let Some(cfg) = &seg.config {
                super::netservices::preinstall_rules(&services, cfg, lab);
            }

            // The segment as the router sees it; connected below, once
            // every segment is registered.
            router.register(Leg {
                name: seg.name.clone(),
                subnet: seg.subnet,
                gw_ip: seg.service_ip,
                mtu,
                port: handle.l3_port(),
                rules: services.rules.clone(),
                dhcp: handle.dhcp_server(),
                declared_routes: seg
                    .config
                    .iter()
                    .flat_map(|c| c.routes.iter().map(|r| (r.dest, r.via)))
                    .collect(),
            });

            seg.gateway = Some(handle);
            seg.services = Some(services);
        }

        // Declared pairs (§9.6). Validation has refused a global segment on
        // either side and an undeclared name, so every pair connects.
        for (a, b) in declared_route_pairs(lab) {
            if let Err(error) = router.connect(a, b) {
                tracing::warn!("routes_to: {error}");
            }
        }
    }

    /// Connect (`enable`) or disconnect `a` and `b` at runtime — a script's
    /// `seg.route_to()` / `seg.unroute_to()` (§9.6). Guests learn of the
    /// change with their next lease.
    pub fn set_route(&self, a: &str, b: &str, enable: bool) -> Result<(), String> {
        for name in [a, b] {
            match self.segments.get(name) {
                None => return Err(format!("no segment named \"{name}\" in this lab")),
                Some(seg) if seg.global => {
                    return Err(format!(
                        "segment \"{name}\" is global — daemon inter-segment routing is \
                         lab-local (PRD §9.6)"
                    ));
                }
                Some(_) => {}
            }
        }
        if enable {
            self.router.connect(a, b)
        } else {
            self.router.disconnect(a, b)
        }
    }
}

/// Every `routes_to` pair the lab declares, as (declaring segment, target).
/// Declaring a pair on both sides lists it twice; connecting is idempotent.
fn declared_route_pairs(lab: &Lab) -> impl Iterator<Item = (&str, &str)> {
    lab.segments.iter().flat_map(|seg| {
        seg.routes_to
            .iter()
            .map(move |target| (seg.name.as_str(), target.as_str()))
    })
}

/// How long a lab daemon waits before it attaches a global segment again
/// whose trunk closed, and between attempts while no supervisor answers.
#[cfg(not(test))]
const REATTACH_DELAY: std::time::Duration = std::time::Duration::from_secs(1);
#[cfg(test)]
const REATTACH_DELAY: std::time::Duration = std::time::Duration::from_millis(20);

/// One global segment as this lab asks the supervisor for it.
struct GlobalJoin {
    supervisor: PathBuf,
    name: String,
    subnet: Option<Ipv4Net>,
    peer: Option<String>,
    lab: String,
    members: Vec<GlobalMember>,
    mtu: u16,
}

/// A trunk to the supervisor's global switch, bridged onto a local switch.
struct GlobalTrunk {
    warnings: Vec<String>,
    /// The subnet the supervisor runs the segment on.
    subnet: Option<Ipv4Net>,
    /// Completes when the trunk closes.
    closed: tokio::sync::oneshot::Receiver<()>,
}

/// The address the NIC `mac` holds on the global segment the supervisor at
/// `supervisor` knows as `name`, when its guest says it carries `claimed`:
/// the supervisor's `global.lease`, which asks the segment's DHCP server
/// (docs/reviews/containers.md F1). `Ok(None)` is a claim to refuse. An error
/// is a supervisor that cannot say, which vouches for nothing either.
pub(crate) async fn global_lease(
    supervisor: &Path,
    name: &str,
    mac: MacAddr,
    claimed: Option<Ipv4Addr>,
) -> Result<Option<Ipv4Addr>> {
    let client = crate::proto::client::SupClient::connect(supervisor)
        .await
        .context("connecting to supervisor")?;
    let resp = client
        .send(crate::proto::SupRequest::GlobalLease {
            name: name.to_string(),
            mac,
            claimed,
        })
        .await
        .context("global.lease")?;
    match &resp["ip"] {
        serde_json::Value::Null => Ok(None),
        ip => ip
            .as_str()
            .and_then(|ip| ip.parse().ok())
            .map(Some)
            .context("malformed global.lease response"),
    }
}

/// Attach `join` at the supervisor and bridge `switch` to the trunk it
/// answers with.
async fn join_global(join: &GlobalJoin, switch: &Arc<Switch>) -> Result<GlobalTrunk> {
    let client = crate::proto::client::SupClient::connect(&join.supervisor)
        .await
        .context("connecting to supervisor for global segment")?;
    let resp = client
        .send(crate::proto::SupRequest::GlobalAttach {
            name: join.name.clone(),
            subnet: join.subnet,
            peer: join.peer.clone(),
            lab: Some(join.lab.clone()),
            members: join.members.clone(),
            mtu: Some(join.mtu),
        })
        .await
        .map_err(|e| anyhow::anyhow!("global.attach: {e}"))?;
    let trunk_sock = PathBuf::from(
        resp["socket"]
            .as_str()
            .context("malformed global.attach response")?,
    );
    let warnings: Vec<String> = resp["warnings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|w| w.as_str().map(str::to_string))
        .collect();
    for w in &warnings {
        tracing::warn!("{w}");
    }
    let subnet = resp["subnet"].as_str().and_then(|s| s.parse().ok());
    let stream = tokio::net::UnixStream::connect(&trunk_sock)
        .await
        .with_context(|| format!("connecting global trunk {}", trunk_sock.display()))?;
    let (port, closed) = switch
        .add_stream_port_watched(stream, crate::net::switch::PortClass::Trunk)
        .await;
    // The segment's gateway is the supervisor's, behind this trunk: no NIC
    // of this lab speaks as it (review F29, F30), while a MAC the trunk only
    // learns stays a guest's to take back (F22). The supervisor's answer
    // names the subnet the segment runs on.
    if let Some(subnet) = subnet.or(join.subnet) {
        use crate::supervisor::global::{global_gateway, hold_gateway_behind};
        hold_gateway_behind(switch, port, global_gateway(&join.name, subnet));
    }
    Ok(GlobalTrunk {
        warnings,
        subnet,
        closed,
    })
}

/// Attach `join` again each time its trunk closes, until aborted (F9).
fn keep_global(
    join: GlobalJoin,
    switch: Arc<Switch>,
    mut closed: tokio::sync::oneshot::Receiver<()>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            let _ = (&mut closed).await;
            tracing::warn!(
                "global segment \"{}\": the trunk to the supervisor closed; attaching again",
                join.name
            );
            closed = loop {
                tokio::time::sleep(REATTACH_DELAY).await;
                match join_global(&join, &switch).await {
                    Ok(trunk) => {
                        tracing::info!("global segment \"{}\" attached again", join.name);
                        break trunk.closed;
                    }
                    Err(e) => {
                        tracing::debug!("re-attaching global segment \"{}\": {e:#}", join.name)
                    }
                }
            };
        }
    })
}

/// The NICs `lab` puts on the global segment `segment`, by persisted MAC.
fn global_members(
    lab: &Lab,
    segment: &str,
    macs_by_vm: &HashMap<String, Vec<MacAddr>>,
) -> Vec<GlobalMember> {
    let mut members = Vec::new();
    for (mname, nics) in machine_nics(lab) {
        for (i, nic) in nics.iter().enumerate() {
            if nic_segment_name(nic) == segment
                && let Some(mac) = macs_by_vm.get(mname).and_then(|m| m.get(i))
            {
                members.push(GlobalMember {
                    machine: mname.to_string(),
                    mac: *mac,
                    ip: nic.ip,
                });
            }
        }
    }
    members
}

/// Keep `<vm>.<lab>.<suffix>` (and the short `<vm>` alias) registered for
/// every DHCP lease, matching leases back to VMs via their persisted MACs.
fn spawn_lease_dns_sync(
    gateway: &crate::net::gateway::GatewayHandle,
    lab_name: &str,
    mac_to_vm: Arc<std::sync::RwLock<HashMap<MacAddr, String>>>,
) {
    let Some(zone) = gateway.dns_zone() else {
        return;
    };
    let leases_handle = gateway.leases_probe();
    let lab = lab_name.to_string();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            let Some(leases) = leases_handle() else { break };
            let Ok(machines) = mac_to_vm.read() else {
                continue;
            };
            let Ok(mut zone) = zone.lock() else { continue };
            zone.set_lease_records(
                &lab,
                leases
                    .into_iter()
                    .filter_map(|(mac, ip)| machines.get(&mac).map(|vm| (vm.as_str(), ip))),
            );
        }
    });
}

/// Segment a NIC attaches to: its declared segment, or the built-in NAT
/// Pick the daemon's service address. A dedicated machine gateway owns the
/// traditional first host address, so DHCP/DNS/SMB move to the first otherwise
/// unused host. The DHCP allocator excludes this address automatically.
fn segment_service_ip(
    lab: &Lab,
    segment: &str,
    subnet: Ipv4Net,
    gateway_ip: Ipv4Addr,
) -> Result<Ipv4Addr> {
    let delegated = machine_nics(lab)
        .flat_map(|(_, nics)| nics)
        .any(|nic| nic.gateway && nic_segment_name(nic) == segment);
    if !delegated {
        return Ok(gateway_ip);
    }
    let used: HashSet<Ipv4Addr> = machine_nics(lab)
        .flat_map(|(_, nics)| nics)
        .filter(|nic| nic_segment_name(nic) == segment)
        .filter_map(|nic| nic.ip)
        .collect();
    subnet
        .hosts()
        .find(|ip| *ip != gateway_ip && !used.contains(ip))
        .ok_or_else(|| {
            anyhow::anyhow!(
                "segment \"{segment}\" has no free address for built-in DHCP/DNS services"
            )
        })
}

/// All machine NICs in the lab, `(name, nics)` per machine — VMs and
/// containers attach to segments identically, so network assembly treats
/// them uniformly.
fn machine_nics(lab: &Lab) -> impl Iterator<Item = (&str, &[crate::config::model::Nic])> {
    lab.machines().map(|m| (m.name(), m.nics()))
}

/// Segment a NIC attaches to: its declared segment, or the built-in NAT
/// segment for `nat = true`.
pub fn nic_segment_name(nic: &crate::config::model::Nic) -> &str {
    if nic.nat {
        NAT_SEGMENT
    } else {
        nic.segment.as_deref().expect("validated nic")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::load_lab_source;
    use std::path::Path;

    fn lab(src: &str) -> Lab {
        load_lab_source(src, "<t>", Path::new("/tmp")).unwrap().lab
    }

    fn build(lab: &Lab) -> Result<LabNetwork> {
        LabNetwork::build(lab, crate::config::host::HostConfig::default().subnet_pool)
    }

    #[tokio::test(start_paused = true)]
    async fn a_released_lease_leaves_dns() {
        use crate::net::dns::DnsAnswer;
        use crate::net::frame::{
            ETHERTYPE_IPV4, IPPROTO_UDP, MAC_BROADCAST, eth_build, ipv4_build, udp_build,
        };
        use std::time::Duration;

        let config = lab(r#"import <vmlab.wcl>
lab "l" {
  segment "lan" { subnet = "10.50.0.0/24" }
  vm "a" { template = "x86_64/t" nic { segment = "lan" } }
}"#);
        let mac = MacAddr([2, 0, 0, 0, 0, 1]);
        let ip = Ipv4Addr::new(10, 50, 0, 10);
        let mut net = build(&config).unwrap();
        net.wire_gateways(
            &config,
            &HashMap::from([("a".into(), vec![mac])]),
            &crate::config::host::HostConfig::default(),
        );
        let gateway = net.segments["lan"].gateway.as_ref().unwrap();
        let dhcp = gateway.dhcp_server().unwrap();
        let zone = gateway.dns_zone().unwrap();
        let suffix = crate::config::host::HostConfig::default().dns_suffix;
        let names = [format!("a.l.{suffix}"), format!("a.{suffix}")];

        let frame = |message_type| {
            let mut bootp = vec![0; 240];
            bootp[..3].copy_from_slice(&[1, 1, 6]); // BOOTREQUEST, Ethernet, MAC length
            bootp[12..16].copy_from_slice(&ip.octets()); // ciaddr
            bootp[28..34].copy_from_slice(&mac.0);
            bootp[236..240].copy_from_slice(&[99, 130, 83, 99]);
            bootp.extend_from_slice(&[53, 1, message_type, 255]);
            let udp = udp_build(ip, Ipv4Addr::BROADCAST, 68, 67, &bootp).unwrap();
            let packet = ipv4_build(ip, Ipv4Addr::BROADCAST, IPPROTO_UDP, 64, &udp, 1).unwrap();
            eth_build(MAC_BROADCAST, mac, ETHERTYPE_IPV4, &packet)
        };
        assert!(dhcp.lock().unwrap().handle(&frame(3)).is_some()); // REQUEST
        assert_eq!(gateway.dhcp_leases(), vec![(mac, ip)]);
        tokio::time::sleep(Duration::from_secs(4)).await;
        for name in &names {
            assert_eq!(zone.lock().unwrap().lookup(name), DnsAnswer::A(ip));
        }

        dhcp.lock().unwrap().handle(&frame(7)); // RELEASE
        assert!(gateway.dhcp_leases().is_empty());
        tokio::time::sleep(Duration::from_secs(4)).await;
        for name in &names {
            assert_ne!(
                zone.lock().unwrap().lookup(name),
                DnsAnswer::A(ip),
                "{name}"
            );
        }
    }

    #[tokio::test]
    async fn nic_framing_is_selected_before_the_client_connects() {
        use crate::net::framing::{self, Packet};
        use bytes::Bytes;
        use std::time::Duration;
        let mut network = build(&lab(r#"import <vmlab.wcl>
lab "framing" { segment "lan" { mtu = 1500 } }"#))
        .unwrap();
        let segment = network.segment_mut("lan").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("nic.sock");
        let mode = FramingMode::Vnet { queue_pairs: 3 };
        let attachment = segment
            .attach_nic(&socket, MacAddr([2, 0, 0, 0, 0, 1]), false, false, mode)
            .await
            .unwrap();
        assert!(matches!(attachment, NicAttachment::Stream { .. }));
        let mut service = segment.switch.add_channel_port(PortClass::Service);
        let mut peer = tokio::net::UnixStream::connect(&socket).await.unwrap();
        let packet = Packet::raw(Bytes::from_static(&[
            255, 255, 255, 255, 255, 255, 2, 0, 0, 0, 0, 1, 8, 6,
        ]));
        framing::write_packet(&mut peer, &packet, mode)
            .await
            .unwrap();
        let received = tokio::time::timeout(Duration::from_secs(2), service.rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(received, packet.frame);
        service.tx.send(packet.frame.clone()).await.unwrap();
        let reply = tokio::time::timeout(
            Duration::from_secs(2),
            framing::read_packet(&mut peer, mode),
        )
        .await
        .unwrap()
        .unwrap()
        .unwrap();
        assert_eq!(reply.frame, packet.frame);
        assert!(reply.queue < 3);
    }

    #[tokio::test]
    async fn a_second_attach_replaces_the_first_listener() {
        let mut network = build(&lab(r#"import <vmlab.wcl>
lab "restart" { segment "lan" {} }"#))
        .unwrap();
        let segment = network.segment_mut("lan").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("nic.sock");
        let mac = MacAddr([2, 0, 0, 0, 0, 1]);
        let switch_refs = Arc::strong_count(&segment.switch);
        for _ in 0..2 {
            segment
                .attach_nic(&socket, mac, false, false, FramingMode::Raw)
                .await
                .unwrap();
        }
        assert_eq!(segment.listeners.len(), 1);
        assert_eq!(Arc::strong_count(&segment.switch), switch_refs + 1);
        tokio::net::UnixStream::connect(&socket).await.unwrap();
    }

    #[tokio::test]
    async fn a_failed_attach_rolls_back_earlier_listeners() {
        let config = lab(r#"import <vmlab.wcl>
lab "rollback" {
  segment "lan" {}
  vm "a" {
    template = "x86_64/t"
    nic { segment = "lan" }
    nic { segment = "lan" }
  }
}"#);
        let mut network = build(&config).unwrap();
        let nics = config.machines().next().unwrap().nics();
        let dir = tempfile::tempdir().unwrap();
        let socket = |i| dir.path().join(format!("nic{i}.sock"));
        std::fs::create_dir(socket(1)).unwrap();
        let macs = [MacAddr([2, 0, 0, 0, 0, 1]), MacAddr([2, 0, 0, 0, 0, 2])];
        let result = network
            .attach_nics(nics, &macs, socket, false, FramingMode::Raw)
            .await;
        assert!(result.is_err());
        assert!(network.segments["lan"].listeners.is_empty());
        assert_eq!(Arc::strong_count(&network.segments["lan"].switch), 1);
        assert!(!socket(0).exists());
    }

    #[test]
    fn an_auto_subnet_comes_from_the_hosts_pool() {
        let host = crate::config::host::HostConfig::parse(
            "import <vmlab-host.wcl>\nhost { subnet_pool = \"10.99.0.0/16\" }",
            "<test>",
        )
        .unwrap();
        let config = lab(r#"import <vmlab.wcl>
lab "l" {
  segment "lan" {}
  vm "a" { template = "x86_64/t" nic { nat = true } }
}"#);
        let net = LabNetwork::build(&config, host.subnet_pool).unwrap();
        assert!(host.subnet_pool.contains(&net.segments["lan"].subnet));
        assert!(host.subnet_pool.contains(&net.segments[NAT_SEGMENT].subnet));
    }

    #[test]
    fn a_pool_smaller_than_a_24_cannot_allocate_an_auto_subnet() {
        let config = lab(r#"import <vmlab.wcl>
lab "l" { segment "lan" {} }"#);
        let pool = "10.99.0.0/25".parse().unwrap();
        assert!(LabNetwork::build(&config, pool).is_err());
    }

    #[test]
    fn declared_and_auto_subnets() {
        let l = lab(r#"import <vmlab.wcl>
lab "l" {
  segment "corp" { subnet = "10.50.0.0/24" }
  segment "dmz" { }
  vm "a" { template = "x86_64/t" nic { nat = true } }
}"#);
        let net = build(&l).unwrap();
        assert_eq!(net.segments["corp"].subnet.to_string(), "10.50.0.0/24");
        assert_eq!(net.segments["corp"].gateway_ip.to_string(), "10.50.0.1");
        assert_eq!(net.segments["corp"].service_ip.to_string(), "10.50.0.1");
        // dmz auto-allocated from the pool.
        let dmz = net.segments["dmz"].subnet;
        assert!(dmz.to_string().starts_with("10.213."));
        // Built-in NAT segment exists and got its own /24.
        let nat = &net.segments[NAT_SEGMENT];
        assert!(nat.nat);
        assert_ne!(nat.subnet, dmz);
    }

    #[test]
    fn delegated_gateway_moves_daemon_services_off_router_address() {
        let l = lab(r#"import <vmlab.wcl>
lab "l" {
  segment "lan" { subnet = "10.50.0.0/24" }
  vm "router" {
    template = "x86_64/t"
    nic { segment = "lan" ip = "10.50.0.1" gateway = true }
  }
  container "reserved" { image = "alpine" nic { segment = "lan" ip = "10.50.0.2" } }
}"#);
        let net = build(&l).unwrap();
        let lan = &net.segments["lan"];
        assert_eq!(lan.gateway_ip.to_string(), "10.50.0.1");
        assert_eq!(lan.service_ip.to_string(), "10.50.0.3");
    }

    #[test]
    fn declared_subnet_inside_pool_not_reallocated() {
        let l = lab(r#"import <vmlab.wcl>
lab "l" {
  segment "a" { subnet = "10.213.0.0/24" }
  segment "b" { }
  vm "x" { template = "x86_64/t" nic { segment = "a" } }
}"#);
        let net = build(&l).unwrap();
        assert_eq!(net.segments["a"].subnet.to_string(), "10.213.0.0/24");
        assert_ne!(net.segments["b"].subnet.to_string(), "10.213.0.0/24");
    }

    /// `routes_to` on one side connects the pair both ways (§9.6), and a
    /// script can connect and disconnect a pair — never a global segment.
    #[tokio::test]
    async fn routes_to_connects_the_pair_and_scripts_toggle_it() {
        let l = lab(r#"import <vmlab.wcl>
lab "l" {
  segment "a" { subnet = "10.60.0.0/24" routes_to = ["b"] }
  segment "b" { subnet = "10.60.1.0/24" }
  segment "c" { subnet = "10.60.2.0/24" }
  segment "g" { subnet = "10.60.9.0/24" global = true }
  vm "x" { template = "x86_64/t" nic { segment = "a" } }
}"#);
        let mut net = build(&l).unwrap();
        net.wire_gateways(
            &l,
            &HashMap::new(),
            &crate::config::host::HostConfig::default(),
        );

        assert!(net.router.connected("b", "a"));
        assert!(!net.router.connected("a", "c"));
        let a: Ipv4Net = "10.60.0.0/24".parse().unwrap();
        let b: Ipv4Net = "10.60.1.0/24".parse().unwrap();
        assert_eq!(
            net.router.dhcp_routes("a"),
            vec![(b, "10.60.0.1".parse().unwrap())]
        );
        assert_eq!(
            net.router.dhcp_routes("b"),
            vec![(a, "10.60.1.1".parse().unwrap())]
        );

        net.set_route("c", "b", true).unwrap();
        assert!(net.router.connected("b", "c"));
        net.set_route("b", "c", false).unwrap();
        assert!(!net.router.connected("c", "b"));

        let e = net.set_route("a", "g", true).unwrap_err();
        assert!(e.contains("\"g\" is global"), "{e}");
        let e = net.set_route("a", "nope", true).unwrap_err();
        assert!(e.contains("\"nope\""), "{e}");
    }

    /// A lab's `sinkhole` and `block` rules hold on a global segment (§9.9),
    /// which another daemon serves: the lab's own switch answers, and the
    /// refused query or packet never reaches the trunk.
    #[tokio::test]
    async fn sinkholes_and_blocks_hold_on_a_global_segment() {
        use crate::net::dns::{RCODE_NXDOMAIN, encode_qname};
        use crate::net::frame::{
            ETHERTYPE_IPV4, EthView, IPPROTO_TCP, IPPROTO_UDP, Ipv4View, TCP_RST, TCP_SYN,
            TcpFields, TcpView, UdpView, eth_build, ipv4_build, tcp_build, udp_build,
        };
        use crate::net::switch::{ChannelPort, PortClass};

        async fn next(port: &mut ChannelPort) -> bytes::Bytes {
            tokio::time::timeout(std::time::Duration::from_secs(5), port.rx.recv())
                .await
                .expect("a frame")
                .unwrap()
        }
        fn question(name: &str) -> Vec<u8> {
            let mut q = vec![0, 7, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0];
            q.extend_from_slice(&encode_qname(name));
            q.extend_from_slice(&[0, 1, 0, 1]);
            q
        }

        let l = lab(r#"import <vmlab.wcl>
lab "l" {
  sinkhole { pattern = "lab.example" }
  segment "wan" {
    global = true
    subnet = "10.60.9.0/24"
    sinkhole { pattern = "*.seg.example" }
    block { cidr = "198.51.100.0/24" }
  }
  vm "x" { template = "x86_64/t" nic { segment = "wan" } }
}"#);
        let mut net = build(&l).unwrap();
        net.wire_gateways(
            &l,
            &HashMap::new(),
            &crate::config::host::HostConfig::default(),
        );
        let switch = &net.segments["wan"].switch;
        let mut guest = switch.add_channel_port(PortClass::Guest { isolated: false });
        // Stands for the trunk to whoever serves the segment.
        let mut trunk = switch.add_channel_port(PortClass::Service);

        let guest_mac = MacAddr([2, 0, 0, 0, 0, 1]);
        let guest_ip = Ipv4Addr::new(10, 60, 9, 20);
        let gw_ip = Ipv4Addr::new(10, 60, 9, 1);
        let gw_mac = gateway_mac("__global", "wan");
        let udp_frame = |up: bool, payload: &[u8]| {
            let (src, dst, sport, dport) = if up {
                (guest_ip, gw_ip, 4000, 53)
            } else {
                (gw_ip, guest_ip, 53, 4000)
            };
            let udp = udp_build(src, dst, sport, dport, payload).unwrap();
            let ip = ipv4_build(src, dst, IPPROTO_UDP, 64, &udp, 1).unwrap();
            let (to, from) = if up {
                (gw_mac, guest_mac)
            } else {
                (guest_mac, gw_mac)
            };
            bytes::Bytes::from(eth_build(to, from, ETHERTYPE_IPV4, &ip))
        };
        let rcode = |frame: &[u8]| {
            let eth = EthView::parse(frame).unwrap();
            let ip = Ipv4View::parse(eth.payload()).unwrap();
            let udp = UdpView::parse(ip.payload()).unwrap();
            assert_eq!((ip.src(), udp.dst_port()), (gw_ip, 4000));
            udp.payload()[3] & 0x0F
        };

        // The lab's rule and the segment's own both refuse at once.
        for name in ["lab.example", "a.seg.example"] {
            guest
                .tx
                .send(udp_frame(true, &question(name)))
                .await
                .unwrap();
            assert_eq!(rcode(&next(&mut guest).await), RCODE_NXDOMAIN, "{name}");
        }

        // So does the block rule, with a reset.
        let blocked = Ipv4Addr::new(198, 51, 100, 7);
        let tcp = |dst| {
            let syn = tcp_build(
                guest_ip,
                dst,
                TcpFields {
                    src_port: 4001,
                    dst_port: 443,
                    seq: 1,
                    ack: 0,
                    flags: TCP_SYN,
                    window: 1000,
                    options: &[],
                },
                &[],
            )
            .unwrap();
            let ip = ipv4_build(guest_ip, dst, IPPROTO_TCP, 64, &syn, 2).unwrap();
            bytes::Bytes::from(eth_build(gw_mac, guest_mac, ETHERTYPE_IPV4, &ip))
        };
        guest.tx.send(tcp(blocked)).await.unwrap();
        let reset = next(&mut guest).await;
        let ip = Ipv4View::parse(EthView::parse(&reset).unwrap().payload()).unwrap();
        assert_eq!(ip.src(), blocked);
        assert_ne!(TcpView::parse(ip.payload()).unwrap().flags() & TCP_RST, 0);

        // What no rule holds crosses, and it is the first the trunk sees:
        // the bare name beside a `*.` pattern, and another address.
        for frame in [
            udp_frame(true, &question("seg.example")),
            tcp(Ipv4Addr::new(203, 0, 113, 7)),
        ] {
            guest.tx.send(frame.clone()).await.unwrap();
            assert_eq!(next(&mut trunk).await, frame);
        }

        // An alias that leads into a sinkhole is refused on the way back; an
        // answer that does not is untouched.
        let answer = |target: &str| {
            let mut a = question("free.example");
            (a[2], a[3], a[7]) = (0x81, 0x80, 1);
            let target = encode_qname(target);
            a.extend_from_slice(&[0xC0, 12, 0, 5, 0, 1, 0, 0, 0, 60, 0, target.len() as u8]);
            a.extend_from_slice(&target);
            udp_frame(false, &a)
        };
        trunk.tx.send(answer("b.seg.example")).await.unwrap();
        assert_eq!(rcode(&next(&mut guest).await), RCODE_NXDOMAIN);
        let free = answer("other.example");
        trunk.tx.send(free.clone()).await.unwrap();
        assert_eq!(next(&mut guest).await, free);
    }

    #[test]
    fn reserved_nat_name_conflict() {
        let l = lab(r#"import <vmlab.wcl>
lab "l" {
  segment "nat" { }
  vm "a" { template = "x86_64/t" nic { nat = true } }
}"#);
        assert!(build(&l).is_err());
    }
}
