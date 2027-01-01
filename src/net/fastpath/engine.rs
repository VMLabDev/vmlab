//! The kernel side of both fast-path tiers, as only `vmlab-fastpath` runs
//! it: loading the embedded BPF objects, creating tap devices, attaching
//! XDP, and writing the maps. Every call here needs CAP_BPF and
//! CAP_NET_ADMIN, which is why it lives behind the helper's request
//! protocol (`helper/`) instead of in the daemons (F21).

use std::os::fd::{AsFd as _, AsRawFd as _, BorrowedFd, OwnedFd};

use anyhow::{Context, Result, anyhow};
use aya::maps::{HashMap as BpfHashMap, MapData, PerCpuArray, SockHash, xdp::DevMap};
use aya::programs::{SkSkb, Xdp};

const XDP_OBJ: &[u8] = include_bytes!("bpf/xdp_switch.bpf.o");
const SOCKMAP_OBJ: &[u8] = include_bytes!("bpf/fastpath_sockmap.bpf.o");

/// Linux tun caps the MTU at 65535 minus the Ethernet header.
pub(super) const MAX_TAP_MTU: u32 = u16::MAX as u32 - 14;

/// The loaded xdp_switch object for one segment: program and typed maps.
pub(crate) struct XdpEngine {
    ebpf: aya::Ebpf,
    mac_table: BpfHashMap<MapData, [u8; 6], u32>,
    ports: DevMap<MapData>,
    port_conf: BpfHashMap<MapData, u32, [u32; 2]>,
    stats: PerCpuArray<MapData, u64>,
}

impl XdpEngine {
    pub(super) fn load() -> Result<XdpEngine> {
        let mut ebpf = aya::Ebpf::load(XDP_OBJ).context("loading xdp_switch.bpf.o")?;
        let mut take = |name: &str| -> Result<aya::maps::Map> {
            ebpf.take_map(name)
                .ok_or_else(|| anyhow!("map {name} missing from object"))
        };
        let mac_table = BpfHashMap::try_from(take("MAC_TABLE")?)?;
        let ports = DevMap::try_from(take("PORTS")?)?;
        let port_conf = BpfHashMap::try_from(take("PORT_CONF")?)?;
        let stats = PerCpuArray::try_from(take("STATS")?)?;
        {
            let prog: &mut Xdp = ebpf
                .program_mut("xdp_switch")
                .ok_or_else(|| anyhow!("program xdp_switch missing from object"))?
                .try_into()?;
            prog.load().context("loading xdp_switch")?;
        }
        Ok(XdpEngine {
            ebpf,
            mac_table,
            ports,
            port_conf,
            stats,
        })
    }

    /// Attach the program to a tap in generic (SKB) mode — native XDP on tun
    /// silently bypasses large frames.
    ///
    /// The attachment belongs to the tap, not to this engine: it is made
    /// through rtnetlink, so the device holds the program (and through it
    /// the maps) until the device itself is destroyed. A `bpf_link`, which
    /// is what aya makes, ends with its descriptor: an `unload`, or the end
    /// of this process, would leave the tap up and unfiltered in the hands
    /// of whoever still holds one of its queues, and every frame written
    /// there would enter the host's network stack.
    pub(super) fn attach(&mut self, ifname: &str) -> Result<()> {
        let ifindex = ifindex(ifname)?;
        let prog: &mut Xdp = self
            .ebpf
            .program_mut("xdp_switch")
            .expect("loaded above")
            .try_into()?;
        let fd = prog.fd().context("xdp_switch is not loaded")?;
        attach_until_the_device_goes(ifindex, fd.as_fd())
            .with_context(|| format!("attaching xdp_switch to {ifname} (skb mode)"))?;
        Ok(())
    }

    /// Register a tap: devmap slot and per-ifindex config.
    pub(super) fn set_port(&mut self, tag: u32, ifindex: u32, flags: u32) -> Result<()> {
        self.port_conf
            .insert(ifindex, [tag, flags], 0)
            .context("port_conf insert")?;
        self.ports
            .set(tag, ifindex, None, 0)
            .context("devmap set")?;
        Ok(())
    }

    pub(super) fn clear_tag(&mut self, tag: u32) -> Result<()> {
        // A zero ifindex clears a BPF_MAP_TYPE_DEVMAP array entry even
        // while the hypervisor still holds a queue open.
        self.ports.set(tag, 0, None, 0).context("devmap clear")
    }

    pub(super) fn remove_port(&mut self, ifindex: u32) {
        let _ = self.port_conf.remove(&ifindex);
    }

    pub(super) fn insert_mac(&mut self, mac: [u8; 6], tag: u32) -> Result<()> {
        Ok(self.mac_table.insert(mac, tag, 0)?)
    }

    pub(super) fn remove_mac(&mut self, mac: [u8; 6]) {
        let _ = self.mac_table.remove(&mac);
    }

    /// (forwarded, punted, dropped, injected), summed across CPUs.
    pub(super) fn stats(&self) -> [u64; 4] {
        let mut out = [0u64; 4];
        for (i, slot) in out.iter_mut().enumerate() {
            if let Ok(values) = self.stats.get(&(i as u32), 0) {
                *slot = values.iter().sum();
            }
        }
        out
    }
}

// rtnetlink, as `include/uapi/linux/{netlink,rtnetlink,if_link}.h` number it.
const NLMSG_ERROR: u16 = 2;
const NLM_F_REQUEST: u16 = 1;
const NLM_F_ACK: u16 = 4;
const RTM_SETLINK: u16 = 19;
const NLA_F_NESTED: u16 = 1 << 15;
const IFLA_XDP: u16 = 43;
const IFLA_XDP_FD: u16 = 1;
const IFLA_XDP_FLAGS: u16 = 3;
/// Fail rather than replace a program the device already carries.
const XDP_FLAGS_UPDATE_IF_NOEXIST: u32 = 1;
const XDP_FLAGS_SKB_MODE: u32 = 1 << 1;

/// The `RTM_SETLINK` message that sets a device's generic-mode XDP program:
/// `nlmsghdr`, `ifinfomsg`, then `IFLA_XDP { FD, FLAGS }`. Every length here
/// is a multiple of four, so no attribute needs padding.
fn xdp_setlink_request(ifindex: u32, prog_fd: i32) -> Vec<u8> {
    let attr = |kind: u16, value: [u8; 4]| {
        let mut attr = Vec::with_capacity(8);
        attr.extend_from_slice(&8u16.to_ne_bytes());
        attr.extend_from_slice(&kind.to_ne_bytes());
        attr.extend_from_slice(&value);
        attr
    };
    let nested = [
        attr(IFLA_XDP_FD, prog_fd.to_ne_bytes()),
        attr(
            IFLA_XDP_FLAGS,
            (XDP_FLAGS_UPDATE_IF_NOEXIST | XDP_FLAGS_SKB_MODE).to_ne_bytes(),
        ),
    ]
    .concat();

    let mut message = route_request(RTM_SETLINK, 0, ifindex, 52);
    message.extend_from_slice(&(4 + nested.len() as u16).to_ne_bytes());
    message.extend_from_slice(&(IFLA_XDP | NLA_F_NESTED).to_ne_bytes());
    message.extend_from_slice(&nested);
    message
}

/// nlmsghdr and the common prefix of ifinfomsg and tcmsg.
fn route_request(kind: u16, flags: u16, ifindex: u32, len: u32) -> Vec<u8> {
    let mut message = Vec::with_capacity(len as usize);
    message.extend_from_slice(&len.to_ne_bytes());
    message.extend_from_slice(&kind.to_ne_bytes());
    message.extend_from_slice(&(NLM_F_REQUEST | NLM_F_ACK | flags).to_ne_bytes());
    message.extend_from_slice(&1u32.to_ne_bytes());
    message.extend_from_slice(&[0; 8]); // port, family, padding, type
    message.extend_from_slice(&ifindex.to_ne_bytes());
    message.extend_from_slice(&[0; 8]); // flags/change or handle/parent
    message
}

/// Drop ordinary host transmissions, including raw DHCP and multicast.
/// Generic XDP redirects transmit directly to the driver, bypassing the
/// root qdisc. The qdisc lasts for the device's lifetime, like the XDP hook.
fn host_drop_request(ifindex: u32) -> Vec<u8> {
    const RTM_NEWQDISC: u16 = 36;
    const CREATE_REPLACE: u16 = 0x400 | 0x100;
    const TC_H_ROOT: u32 = u32::MAX;
    const TCA_KIND: u16 = 1;
    let mut message = route_request(RTM_NEWQDISC, CREATE_REPLACE, ifindex, 52);
    message[28..32].copy_from_slice(&TC_H_ROOT.to_ne_bytes());
    message.extend_from_slice(&[0; 4]); // tcm_info
    message.extend_from_slice(&14u16.to_ne_bytes());
    message.extend_from_slice(&TCA_KIND.to_ne_bytes());
    message.extend_from_slice(b"blackhole\0\0\0");
    message
}

/// Suppress link-local address generation even with a read-only /proc/sys.
fn no_link_local_request(ifindex: u32) -> Vec<u8> {
    const IFLA_AF_SPEC: u16 = 26;
    const IFLA_INET6_ADDR_GEN_MODE: u16 = 8;
    const IN6_ADDR_GEN_MODE_NONE: u8 = 1;
    let mut message = route_request(RTM_SETLINK, 0, ifindex, 48);
    for (len, kind) in [
        (16u16, NLA_F_NESTED | IFLA_AF_SPEC),
        (12, NLA_F_NESTED | nix::libc::AF_INET6 as u16),
        (5, IFLA_INET6_ADDR_GEN_MODE),
    ] {
        message.extend_from_slice(&len.to_ne_bytes());
        message.extend_from_slice(&kind.to_ne_bytes());
    }
    message.extend_from_slice(&[IN6_ADDR_GEN_MODE_NONE, 0, 0, 0]);
    message
}

pub(super) fn activate_tap(ifindex: u32) -> Result<()> {
    route_ack(&host_drop_request(ifindex)).context("installing TAP blackhole qdisc")?;
    if std::path::Path::new("/proc/sys/net/ipv6").try_exists()? {
        route_ack(&no_link_local_request(ifindex))
            .context("disabling TAP IPv6 autoconfiguration")?;
    }
    let mut up = route_request(RTM_SETLINK, 0, ifindex, 32);
    let flag = nix::libc::IFF_UP.to_ne_bytes();
    up[24..28].copy_from_slice(&flag);
    up[28..32].copy_from_slice(&flag);
    route_ack(&up).context("raising filtered TAP")
}

/// The kernel's answer to a request sent with `NLM_F_ACK`: an `NLMSG_ERROR`
/// message whose first field after the header is zero or a negated errno.
fn netlink_ack(reply: &[u8]) -> std::io::Result<()> {
    use std::io::{Error, ErrorKind};
    let (Some(kind), Some(code)) = (
        reply.get(4..6).and_then(|b| b.try_into().ok()),
        reply.get(16..20).and_then(|b| b.try_into().ok()),
    ) else {
        return Err(Error::new(ErrorKind::InvalidData, "short netlink reply"));
    };
    if u16::from_ne_bytes(kind) != NLMSG_ERROR {
        return Err(Error::new(
            ErrorKind::InvalidData,
            "netlink did not acknowledge",
        ));
    }
    match i32::from_ne_bytes(code) {
        0 => Ok(()),
        code => Err(Error::from_raw_os_error(code.saturating_neg())),
    }
}

/// Set `prog` as the device's XDP program over rtnetlink. From here on the
/// device owns the attachment: closing `prog`, or this process ending,
/// leaves it in place, and only the device's own destruction removes it.
fn attach_until_the_device_goes(ifindex: u32, prog: BorrowedFd<'_>) -> std::io::Result<()> {
    route_ack(&xdp_setlink_request(ifindex, prog.as_raw_fd()))
}

fn route_ack(request: &[u8]) -> std::io::Result<()> {
    let mut reply = [0u8; 4096];
    let len = route_exchange(request, &mut reply)?;
    netlink_ack(&reply[..len])
}

/// Send one rtnetlink request and read one answer.
fn route_exchange(request: &[u8], reply: &mut [u8]) -> std::io::Result<usize> {
    use rustix::net::{AddressFamily, SocketFlags, SocketType, socket_with};
    let sock = socket_with(
        AddressFamily::NETLINK,
        SocketType::RAW,
        SocketFlags::CLOEXEC,
        None,
    )?;
    rustix::io::write(&sock, request)?;
    Ok(rustix::io::read(&sock, reply)?)
}

/// `SOCK_STATE` map value: the BPF side's `SockState` (repr(C): `u64`
/// port_id, then the 12-byte framing state, padded to 24). Only the leading
/// port id is read, when scanning entries to delete on port removal.
const SOCK_STATE_LEN: usize = 24;

pub(super) fn socket_cookie(fd: BorrowedFd<'_>) -> Result<u64> {
    rustix::net::sockopt::socket_cookie(fd).context("SO_COOKIE")
}

/// One loaded fastpath_sockmap object: programs attached, typed map handles
/// taken.
pub(crate) struct SockmapEngine {
    /// Owns the loaded programs (and thus their attachments).
    _ebpf: aya::Ebpf,
    port_hash: SockHash<MapData, u64>,
    tx_hash: SockHash<MapData, u64>,
    mac_map: BpfHashMap<MapData, [u8; 6], u64>,
    sock_state: BpfHashMap<MapData, u64, [u8; SOCK_STATE_LEN]>,
    tx_target: BpfHashMap<MapData, u64, u64>,
    fp_stats: PerCpuArray<MapData, [u64; 2]>,
    fp_debug: PerCpuArray<MapData, u64>,
}

impl SockmapEngine {
    /// Load the embedded object and attach both verdict programs; any
    /// failure (perms, verifier, old kernel) surfaces here.
    pub(super) fn load() -> Result<SockmapEngine> {
        let mut ebpf = aya::Ebpf::load(SOCKMAP_OBJ).context("loading fastpath_sockmap.bpf.o")?;
        let mut take = |name: &str| -> Result<aya::maps::Map> {
            ebpf.take_map(name)
                .ok_or_else(|| anyhow!("map {name} missing from object"))
        };
        let port_hash = SockHash::try_from(take("PORT_HASH")?)?;
        let tx_hash = SockHash::try_from(take("TX_HASH")?)?;
        let mac_map = BpfHashMap::try_from(take("MAC_MAP")?)?;
        let sock_state = BpfHashMap::try_from(take("SOCK_STATE")?)?;
        let tx_target = BpfHashMap::try_from(take("TX_TARGET")?)?;
        let fp_stats = PerCpuArray::try_from(take("FP_STATS")?)?;
        let fp_debug = PerCpuArray::try_from(take("FP_DEBUG")?)?;

        let attach = |ebpf: &mut aya::Ebpf, name: &str, fd| -> Result<()> {
            let prog: &mut SkSkb = ebpf
                .program_mut(name)
                .ok_or_else(|| anyhow!("program {name} missing from object"))?
                .try_into()?;
            prog.load().with_context(|| format!("loading {name}"))?;
            prog.attach(fd)
                .with_context(|| format!("attaching {name}"))?;
            Ok(())
        };
        attach(&mut ebpf, "verdict_guest", port_hash.fd())?;
        attach(&mut ebpf, "verdict_tx", tx_hash.fd())?;

        Ok(SockmapEngine {
            _ebpf: ebpf,
            port_hash,
            tx_hash,
            mac_map,
            sock_state,
            tx_target,
            fp_stats,
            fp_debug,
        })
    }

    /// Register a QEMU-facing stream socket as offloaded port `id`.
    pub(super) fn register_stream(&mut self, id: u64, sock: BorrowedFd<'_>) -> Result<()> {
        self.port_hash
            .insert(id, sock.as_raw_fd(), 0)
            .context("port_hash insert")?;
        Ok(())
    }

    /// Register a TX loopback: `map_sock` (the kernel end) joins the
    /// sockmap; `cookie_sock` (the end the daemon writes) is the sender the
    /// kernel attributes those dgrams to, hence the TX_TARGET key.
    pub(super) fn register_tx(
        &mut self,
        id: u64,
        map_sock: BorrowedFd<'_>,
        cookie_sock: BorrowedFd<'_>,
    ) -> Result<u64> {
        let cookie = socket_cookie(cookie_sock)?;
        self.tx_target
            .insert(cookie, id, 0)
            .context("tx_target insert")?;
        if let Err(e) = self.tx_hash.insert(id, map_sock.as_raw_fd(), 0) {
            let _ = self.tx_target.remove(&cookie);
            return Err(anyhow::Error::new(e).context("tx_hash insert"));
        }
        Ok(cookie)
    }

    pub(super) fn insert_mac(&mut self, mac: [u8; 6], id: u64) -> Result<()> {
        Ok(self.mac_map.insert(mac, id, 0)?)
    }

    pub(super) fn remove_mac(&mut self, mac: [u8; 6]) {
        let _ = self.mac_map.remove(&mac);
    }

    /// Best-effort cleanup of everything a port registered. SOCK_STATE
    /// entries are keyed by cookies only the kernel saw, so they are found
    /// by scanning for the port id in the value.
    pub(super) fn unregister(&mut self, id: u64, tx_cookie: u64, macs: &[[u8; 6]]) {
        let _ = self.port_hash.remove(&id);
        let _ = self.tx_hash.remove(&id);
        let _ = self.tx_target.remove(&tx_cookie);
        for mac in macs {
            let _ = self.mac_map.remove(mac);
        }
        let stale: Vec<u64> = self
            .sock_state
            .iter()
            .filter_map(|entry| entry.ok())
            .filter(|(_, v)| v[..8] == id.to_ne_bytes())
            .map(|(k, _)| k)
            .collect();
        for cookie in stale {
            let _ = self.sock_state.remove(&cookie);
        }
    }

    /// Kernel-forwarded (frames, bytes), summed across CPUs.
    pub(super) fn stats(&self) -> (u64, u64) {
        match self.fp_stats.get(&0, 0) {
            Ok(values) => values.iter().fold((0, 0), |(f, b), v| (f + v[0], b + v[1])),
            Err(_) => (0, 0),
        }
    }

    /// The verdict programs' branch counters (FP_DEBUG in the BPF source).
    pub(super) fn debug_counters(&self) -> String {
        let read = |i: u32| -> u64 {
            self.fp_debug
                .get(&i, 0)
                .map(|v| v.iter().sum())
                .unwrap_or(0)
        };
        format!(
            "invoked={} no_state={} passthrough={} aligned={} classify_pass={} \
             redirect={} redirect_drop={} tx_invoked={}",
            read(0),
            read(1),
            read(2),
            read(3),
            read(4),
            read(5),
            read(6),
            read(7),
        )
    }
}

/// Create a `vmfp%d` tap: one raw queue, or `queue_pairs` vnet queues.
///
/// It belongs to the account that started this helper. In a machine-wide
/// install the helper serves each member of the group `vmlab`, and one member
/// must not open a tap of another one. The link is down until
/// [`activate_tap`], and a tap that fails a check here goes with its queues.
pub(super) fn create_tap(queue_pairs: Option<u16>) -> Result<(String, u32, Vec<OwnedFd>)> {
    let owner = nix::unistd::getuid().as_raw();
    let opened = match queue_pairs {
        None => vmlab_tap::create("vmfp%d", MAX_TAP_MTU, owner).map(|tap| (tap.name, vec![tap.fd])),
        Some(pairs) => vmlab_tap::create_vnet("vmfp%d", MAX_TAP_MTU, pairs, owner)
            .map(|tap| (tap.name, tap.queues)),
    };
    let (name, queues) = opened.map_err(|error| {
        anyhow!(
            "creating a tap: {error} — {}",
            diagnose_tap_failure(error.raw_os_error(), &TapEnv::probe())
        )
    })?;
    let ifindex = ifindex(&name)?;
    // A tap of one raw queue has no second one to give away.
    if let Some(pairs) = queue_pairs {
        let state = tap_state(ifindex).with_context(|| format!("asking what {name} is"))?;
        only_ours(&name, state, owner, u32::from(pairs))?;
        // From here on nobody else can set anything, but somebody can have
        // done it before: a packet filter would drop frames of the segment.
        let queue = queues.first().context("a tap without a queue")?;
        vmlab_tap::reset_settings(queue)
            .with_context(|| format!("putting back the settings of {name}"))?;
    }
    Ok((name, ifindex, queues))
}

/// Refuse a tap that another account has a hold on. It can take a queue in
/// the moment before the tap has its owner. While it holds the queue it reads
/// and sends frames of the segment, and the kernel lets it set the owner,
/// which opens the tap to it later, a group, which closes it to the owner, and
/// the flag that keeps the tap for ever. The facts are of one moment: without
/// a strange queue nobody can change the others any more.
fn only_ours(name: &str, state: TapState, owner: u32, queues: u32) -> Result<()> {
    let want = TapState {
        owner: Some(owner),
        group: None,
        persistent: false,
        attached: queues,
        detached: 0,
    };
    if state != want {
        return Err(anyhow!(
            "{name} is not as this helper made it: another program opened it ({state:?}, not \
             {want:?})"
        ));
    }
    Ok(())
}

/// What the kernel says about a multi-queue tap. A detached queue counts too,
/// because its holder can attach it again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TapState {
    owner: Option<u32>,
    group: Option<u32>,
    persistent: bool,
    attached: u32,
    detached: u32,
}

fn tap_state(ifindex: u32) -> Result<TapState> {
    const RTM_GETLINK: u16 = 18;
    let mut request = route_request(RTM_GETLINK, 0, ifindex, 32);
    // The link itself is the answer, without an acknowledgement after it.
    request[6..8].copy_from_slice(&NLM_F_REQUEST.to_ne_bytes());
    // An answer that is cut off fails below, because its length is checked.
    let mut reply = vec![0u8; 64 * 1024];
    let len = route_exchange(&request, &mut reply)?;
    let reply = &reply[..len];
    if field(reply, 4).map(u16::from_ne_bytes) == Some(NLMSG_ERROR) {
        netlink_ack(reply)?;
    }
    state_of_link(reply).ok_or_else(|| anyhow!("the kernel does not describe the tap"))
}

/// The state of a tap in an `RTM_NEWLINK` message: `nlmsghdr`, `ifinfomsg`,
/// then the attributes, with the tun driver's own ones two levels down.
fn state_of_link(message: &[u8]) -> Option<TapState> {
    const RTM_NEWLINK: u16 = 16;
    const IFLA_LINKINFO: u16 = 18;
    const IFLA_INFO_DATA: u16 = 2;
    const IFLA_TUN_OWNER: u16 = 1;
    const IFLA_TUN_GROUP: u16 = 2;
    const IFLA_TUN_PERSIST: u16 = 6;
    const IFLA_TUN_NUM_QUEUES: u16 = 8;
    const IFLA_TUN_NUM_DISABLED_QUEUES: u16 = 9;
    let len = field(message, 0).map(u32::from_ne_bytes)?;
    if field(message, 4).map(u16::from_ne_bytes)? != RTM_NEWLINK {
        return None;
    }
    let attributes = message.get(32..usize::try_from(len).ok()?)?;
    let tun = attribute(attribute(attributes, IFLA_LINKINFO)?, IFLA_INFO_DATA)?;
    let number = |kind| field(attribute(tun, kind)?, 0).map(u32::from_ne_bytes);
    Some(TapState {
        // The kernel leaves these two out for a tap that has none.
        owner: number(IFLA_TUN_OWNER),
        group: number(IFLA_TUN_GROUP),
        persistent: *attribute(tun, IFLA_TUN_PERSIST)?.first()? != 0,
        attached: number(IFLA_TUN_NUM_QUEUES)?,
        detached: number(IFLA_TUN_NUM_DISABLED_QUEUES)?,
    })
}

/// `N` bytes of `bytes` from `at` on.
fn field<const N: usize>(bytes: &[u8], at: usize) -> Option<[u8; N]> {
    bytes.get(at..at + N)?.try_into().ok()
}

/// The value of the first netlink attribute of `kind`.
fn attribute(mut attributes: &[u8], kind: u16) -> Option<&[u8]> {
    loop {
        let len = usize::from(field(attributes, 0).map(u16::from_ne_bytes)?);
        let found = field(attributes, 2).map(u16::from_ne_bytes)? & !NLA_F_NESTED;
        let value = attributes.get(4..len)?;
        if found == kind {
            return Some(value);
        }
        attributes = attributes.get(len.next_multiple_of(4)..)?;
    }
}

fn ifindex(name: &str) -> Result<u32> {
    nix::net::if_::if_nametoindex(name).with_context(|| format!("ifindex of {name}"))
}

/// What the host looks like to the tap layer. Split out so the diagnosis
/// below is a pure function of it (and therefore testable off a real host).
struct TapEnv {
    /// `/dev/net/tun` is present.
    node: bool,
    /// Running kernel release, and whether its module tree is installed.
    /// `None` when the release could not be read.
    kernel: Option<(String, bool)>,
}

impl TapEnv {
    fn probe() -> TapEnv {
        let kernel = std::fs::read_to_string("/proc/sys/kernel/osrelease")
            .ok()
            .map(|release| {
                let release = release.trim().to_string();
                let modules = std::path::Path::new("/lib/modules").join(&release).is_dir();
                (release, modules)
            });
        TapEnv {
            node: std::path::Path::new("/dev/net/tun").exists(),
            kernel,
        }
    }
}

/// Say what a tap-creation errno actually means for this host.
///
/// The raw errno is actively misleading here. `ENODEV` renders as "No such
/// device" while the device node is sitting right there in `/dev/net/tun`:
/// it means the `tun` driver is not registered, not that the node is
/// missing. Worse, the usual remedy (`modprobe tun`) also fails when the
/// running kernel's module tree has been removed by an in-place kernel
/// upgrade — nothing short of a reboot fixes that, and nothing in the errno
/// hints at it.
fn diagnose_tap_failure(errno: Option<i32>, env: &TapEnv) -> String {
    match errno {
        Some(nix::libc::ENODEV) if env.node => match &env.kernel {
            Some((release, false)) => format!(
                "the tun driver is not loaded and cannot be: the running kernel ({release}) has \
                 no module tree under /lib/modules, so it was upgraded in place. Reboot into the \
                 installed kernel, then the fast path selects itself"
            ),
            _ => "the tun driver is not loaded. Run `modprobe tun` on the host (not inside the \
                  container) and restart vmlab"
                .into(),
        },
        Some(nix::libc::ENODEV) | Some(nix::libc::ENOENT) => {
            "/dev/net/tun is missing. In a container, pass `--device /dev/net/tun`; on a host, \
             load the tun driver with `modprobe tun`"
                .into()
        }
        Some(nix::libc::EPERM) | Some(nix::libc::EACCES) => {
            "creating a tap needs CAP_NET_ADMIN on the vmlab-fastpath helper. Grant it with \
             `install.sh --fastpath`; in a container, add `--cap-add NET_ADMIN` (the fast path \
             also needs `--cap-add BPF`)"
                .into()
        }
        _ => "the fast path stays off; the userspace fabric carries the lab unchanged".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(node: bool, kernel: Option<(&str, bool)>) -> TapEnv {
        TapEnv {
            node,
            kernel: kernel.map(|(r, m)| (r.to_string(), m)),
        }
    }

    /// Node present, driver unregistered, running kernel's modules deleted
    /// by an in-place upgrade. `modprobe` cannot help, so the diagnosis must
    /// say "reboot" and name the release.
    #[test]
    fn enodev_with_no_module_tree_blames_the_missing_reboot() {
        let msg = diagnose_tap_failure(
            Some(nix::libc::ENODEV),
            &env(true, Some(("7.1.1-2-cachyos", false))),
        );
        assert!(msg.contains("7.1.1-2-cachyos"), "{msg}");
        assert!(msg.contains("Reboot"), "{msg}");
        assert!(!msg.contains("modprobe"), "modprobe cannot fix this: {msg}");
    }

    #[test]
    fn enodev_with_a_module_tree_points_at_modprobe() {
        let msg =
            diagnose_tap_failure(Some(nix::libc::ENODEV), &env(true, Some(("7.1.5-1", true))));
        assert!(msg.contains("modprobe tun"), "{msg}");
        assert!(!msg.contains("Reboot"), "{msg}");
    }

    /// No node at all is the container-without-`--device` case, which reports
    /// the same ENODEV on some runtimes — the node check is what separates them.
    #[test]
    fn missing_node_points_at_the_device_flag() {
        for errno in [nix::libc::ENODEV, nix::libc::ENOENT] {
            let msg = diagnose_tap_failure(Some(errno), &env(false, Some(("7.1.5-1", true))));
            assert!(msg.contains("--device /dev/net/tun"), "{errno}: {msg}");
        }
    }

    #[test]
    fn permission_failures_name_the_capability_and_the_helper() {
        for errno in [nix::libc::EPERM, nix::libc::EACCES] {
            let msg = diagnose_tap_failure(Some(errno), &env(true, Some(("7.1.5-1", true))));
            assert!(msg.contains("NET_ADMIN"), "{errno}: {msg}");
            assert!(msg.contains("vmlab-fastpath"), "{errno}: {msg}");
        }
    }

    /// An unclassified failure must still reassure rather than alarm: the lab
    /// works, it is just not accelerated.
    #[test]
    fn unknown_errno_falls_back_to_the_reassuring_line() {
        let msg = diagnose_tap_failure(Some(nix::libc::EIO), &env(true, None));
        assert!(msg.contains("userspace fabric"), "{msg}");
    }

    /// The attach request, byte for byte: a wrong length or a missing
    /// nesting flag is refused by the kernel only on a privileged host.
    #[test]
    fn the_setlink_request_carries_the_program_and_the_skb_mode() {
        let message = xdp_setlink_request(0x0102_0304, 7);
        let mut want = Vec::new();
        want.extend_from_slice(&52u32.to_ne_bytes());
        want.extend_from_slice(&19u16.to_ne_bytes()); // RTM_SETLINK
        want.extend_from_slice(&5u16.to_ne_bytes()); // REQUEST | ACK
        want.extend_from_slice(&1u32.to_ne_bytes());
        want.extend_from_slice(&0u32.to_ne_bytes());
        want.extend_from_slice(&[0; 4]);
        want.extend_from_slice(&0x0102_0304u32.to_ne_bytes());
        want.extend_from_slice(&[0; 8]);
        want.extend_from_slice(&20u16.to_ne_bytes());
        want.extend_from_slice(&(43u16 | 0x8000).to_ne_bytes()); // IFLA_XDP, nested
        want.extend_from_slice(&8u16.to_ne_bytes());
        want.extend_from_slice(&1u16.to_ne_bytes()); // IFLA_XDP_FD
        want.extend_from_slice(&7i32.to_ne_bytes());
        want.extend_from_slice(&8u16.to_ne_bytes());
        want.extend_from_slice(&3u16.to_ne_bytes()); // IFLA_XDP_FLAGS
        want.extend_from_slice(&3u32.to_ne_bytes()); // UPDATE_IF_NOEXIST | SKB_MODE
        assert_eq!(message, want);
    }

    #[test]
    fn host_policy_targets_only_the_new_tap_while_down() {
        let drop = host_drop_request(123);
        assert_eq!(drop.len(), 52);
        assert_eq!(&drop[4..6], &36u16.to_ne_bytes());
        assert_eq!(&drop[20..24], &123u32.to_ne_bytes());
        assert_eq!(&drop[28..32], &[0xff; 4]);
        assert_eq!(&drop[40..50], b"blackhole\0");
        let addr = no_link_local_request(123);
        assert_eq!(addr.len(), 48);
        assert_eq!(&addr[20..24], &123u32.to_ne_bytes());
        assert_eq!(&addr[24..32], &[0; 8]);
        assert_eq!(&addr[34..36], &0x801au16.to_ne_bytes());
        assert_eq!(&addr[38..40], &0x800au16.to_ne_bytes());
        assert_eq!(&addr[42..44], &8u16.to_ne_bytes());
        assert_eq!(addr[44], 1);
    }

    /// An `RTM_NEWLINK` answer with the attributes the kernel sends around
    /// the state of a tap, one of them with a length that needs padding.
    fn link_answer(tun: &[(u16, &[u8])]) -> Vec<u8> {
        fn attr(kind: u16, value: &[u8]) -> Vec<u8> {
            let mut attr = (4 + value.len() as u16).to_ne_bytes().to_vec();
            attr.extend_from_slice(&kind.to_ne_bytes());
            attr.extend_from_slice(value);
            attr.resize(attr.len().next_multiple_of(4), 0);
            attr
        }
        let tun: Vec<u8> = tun.iter().flat_map(|(k, v)| attr(*k, v)).collect();
        let info = [attr(1, b"tun\0\0"), attr(2 | NLA_F_NESTED, &tun)].concat();
        let attributes = [attr(3, b"vmfp17\0"), attr(18 | NLA_F_NESTED, &info)].concat();
        let mut message = route_request(16, 0, 7, 32 + attributes.len() as u32);
        message.extend_from_slice(&attributes);
        message
    }

    #[test]
    fn the_state_of_a_tap_comes_from_the_tun_attributes_of_the_link() {
        let (owner, queues) = (1000u32.to_ne_bytes(), 3u32.to_ne_bytes());
        let detached = 1u32.to_ne_bytes();
        let counts: [(u16, &[u8]); 3] = [(7, &[1]), (8, &queues), (9, &detached)];
        let with = |more: &[(u16, &[u8])]| link_answer(&[more, &counts].concat());
        let answer = with(&[(1, &owner), (6, &[0])]);
        let want = TapState {
            owner: Some(1000),
            group: None,
            persistent: false,
            attached: 3,
            detached: 1,
        };
        assert_eq!(state_of_link(&answer), Some(want));
        let persistent = TapState {
            persistent: true,
            ..want
        };
        let kept = with(&[(1, &owner), (6, &[1])]);
        assert_eq!(state_of_link(&kept), Some(persistent));
        let group = with(&[(1, &owner), (2, &[7, 0, 0, 0]), (6, &[0])]);
        let grouped = TapState {
            group: Some(7),
            ..want
        };
        assert_eq!(state_of_link(&group), Some(grouped));
        let nobody = TapState {
            owner: None,
            ..want
        };
        assert_eq!(state_of_link(&with(&[(6, &[0])])), Some(nobody));
        // No word about the flag is no answer.
        assert_eq!(state_of_link(&with(&[(1, &owner)])), None);
        // Cut off at any byte, it is no answer.
        for end in 0..answer.len() {
            assert_eq!(state_of_link(&answer[..end]), None, "{end}");
        }
        // A tap with one queue names no counts.
        let raw = link_answer(&[(1, &owner), (6, &[0]), (7, &[0])]);
        assert_eq!(state_of_link(&raw), None);
        let mut other = answer;
        other[4..6].copy_from_slice(&3u16.to_ne_bytes());
        assert_eq!(state_of_link(&other), None);
    }

    #[test]
    fn a_tap_that_somebody_else_has_a_hold_on_is_refused() {
        let ours = TapState {
            owner: Some(1000),
            group: None,
            persistent: false,
            attached: 2,
            detached: 0,
        };
        assert!(only_ours("vmfp0", ours, 1000, 2).is_ok());
        let queues = |attached, detached| TapState {
            attached,
            detached,
            ..ours
        };
        let owner = |owner| TapState { owner, ..ours };
        let persistent = TapState {
            persistent: true,
            ..ours
        };
        let grouped = TapState {
            group: Some(1000),
            ..ours
        };
        for strange in [
            queues(3, 0),
            queues(2, 1),
            queues(1, 1),
            queues(1, 0),
            owner(Some(1001)),
            owner(Some(0)),
            owner(None),
            persistent,
            grouped,
        ] {
            let error = only_ours("vmfp0", strange, 1000, 2).unwrap_err();
            assert!(error.to_string().contains("vmfp0"), "{error}");
        }
    }

    #[test]
    fn a_netlink_reply_is_an_ack_or_the_kernels_errno() {
        let reply = |kind: u16, code: i32| {
            let mut reply = Vec::new();
            reply.extend_from_slice(&36u32.to_ne_bytes());
            reply.extend_from_slice(&kind.to_ne_bytes());
            reply.extend_from_slice(&[0; 10]);
            reply.extend_from_slice(&code.to_ne_bytes());
            reply.extend_from_slice(&[0; 16]);
            reply
        };
        assert!(netlink_ack(&reply(NLMSG_ERROR, 0)).is_ok());
        let refused = netlink_ack(&reply(NLMSG_ERROR, -nix::libc::EPERM)).unwrap_err();
        assert_eq!(refused.raw_os_error(), Some(nix::libc::EPERM));
        let busy = netlink_ack(&reply(NLMSG_ERROR, -nix::libc::EBUSY)).unwrap_err();
        assert_eq!(busy.raw_os_error(), Some(nix::libc::EBUSY));
        // Not an answer to the request: never taken for success.
        assert!(netlink_ack(&reply(3, 0)).is_err());
        assert!(netlink_ack(&reply(NLMSG_ERROR, 0)[..19]).is_err());
        assert!(netlink_ack(&[]).is_err());
    }
}
