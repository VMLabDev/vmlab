//! Entry points for the cargo-fuzz targets under `fuzz/` (`just fuzz`).
//!
//! The parsers of guest and registry input live in private modules, so each
//! target's body is here and the fuzz crate only forwards its bytes. Compiled
//! under `--cfg fuzzing` alone, which cargo-fuzz sets; no release build has
//! this module. The list of parsers and their targets is
//! `docs/reviews/fuzz-coverage.md`.

use std::net::Ipv4Addr;

use ipnet::Ipv4Net;

pub use crate::archive_fuzz::archive;
/// What a server sends to the file server of a client, with the oracle of
/// [`crate::client_files::fuzzing`].
pub use crate::client_files::fuzzing::one as client_files;
use crate::config::model::{BlockRule, HostPort, MacAddr, RedirectRule, SinkholeMode};
/// A worktree base's `base.json` and `digests.json`, and the checks K1 to
/// K7 of an import, with the oracle of [`crate::freeze::base::fuzzing`].
pub use crate::freeze::base::fuzzing::one as worktree_base;
use crate::net::dhcp::{DhcpConfig, DhcpServer};
use crate::net::dns::{DnsAction, DnsServer, DnsZone};
use crate::net::frame::{
    ArpView, EthView, IcmpView, Ipv4View, TcpView, UdpView, icmp_echo_reply_for,
    icmp_unreachable_for,
};
use crate::net::rules::{RuleSet, Verdict};
use crate::oci;

const GW: Ipv4Addr = Ipv4Addr::new(10, 213, 1, 1);
const GW_MAC: MacAddr = MacAddr([0x52, 0x56, 0, 0, 0, 1]);

/// One ethernet frame as a guest NIC sends it, through every sans-I/O
/// consumer of the userspace fabric: the header views with each accessor, the
/// ICMP reply builders, the L3 rules, the DHCP server and the DNS server. The
/// NAT engine is left out on purpose: it opens host sockets to the frame's
/// destination.
///
/// Every reply the servers build must parse again and carry valid checksums,
/// and every packet the rules rewrite must still be an IPv4 packet.
pub fn net_frame(data: &[u8]) {
    views(data);

    // A /29 pool, so a few frames exhaust it and the reuse paths run.
    let subnet = Ipv4Net::new(GW, 29).expect("a /29 is a valid prefix");
    let mut config = DhcpConfig::new(subnet, GW, GW_MAC);
    config.dns_server = Some(GW);
    config.domain = Some("vmlab.internal".into());
    config.routes = vec![(
        Ipv4Net::new(Ipv4Addr::new(10, 213, 2, 0), 24).expect("a /24 is a valid prefix"),
        GW,
    )];
    config
        .reservations
        .insert(MacAddr([0x02, 0, 0, 0, 0, 9]), Ipv4Addr::new(10, 213, 1, 5));
    let mut dhcp = DhcpServer::new(config);

    let mut zone = DnsZone::new("vmlab.internal");
    zone.register("web", Ipv4Addr::new(10, 213, 1, 5));
    zone.set_static("*.apps.vmlab.internal", Ipv4Addr::new(10, 213, 1, 6));
    zone.add_sinkhole("*.blocked.test", SinkholeMode::Nxdomain);
    zone.upstream = Some("192.0.2.1:53".parse().expect("a literal socket address"));
    let dns = DnsServer::new(zone);

    // One block and one redirect for each shape a rule takes: a whole
    // network, and one address with and without a port.
    let mut rules = RuleSet::new();
    rules.add_block(BlockRule {
        cidr: Ipv4Net::new(Ipv4Addr::new(10, 213, 9, 0), 24).expect("a /24 is a valid prefix"),
        proto: None,
        port: None,
        span: (0, 0),
    });
    rules.add_block(BlockRule {
        cidr: Ipv4Net::new(Ipv4Addr::new(0, 0, 0, 0), 1).expect("a /1 is a valid prefix"),
        proto: None,
        port: Some(25),
        span: (0, 0),
    });
    for (from, to) in [(None, None), (Some(80), Some(8080)), (Some(53), None)] {
        rules.add_redirect(RedirectRule {
            from: HostPort {
                ip: Ipv4Addr::new(10, 213, 1, 7),
                port: from,
            },
            to: HostPort {
                ip: Ipv4Addr::new(10, 213, 1, 5),
                port: to,
            },
            proto: None,
            span: (0, 0),
        });
    }

    // The input is a sequence of frames, each behind a 2-byte length, so the
    // DHCP lease table sees DISCOVER, REQUEST, DECLINE and RELEASE in a row.
    let mut rest = data;
    while let [a, b, tail @ ..] = rest {
        let len = usize::from(u16::from_be_bytes([*a, *b])).min(tail.len());
        let (frame, next) = tail.split_at(len);
        rest = next;
        views(frame);
        // `handle` is the tests' shorthand; the gateway calls `handle_seen`.
        if let Some(reply) = dhcp.handle_seen(frame, &|_| None) {
            assert_reply(&reply);
        }
        match dns.handle(frame, GW_MAC) {
            DnsAction::Reply(reply) => assert_reply(&reply),
            DnsAction::ForwardUpstream {
                raw_query, respond, ..
            } => {
                // What the gateway does with the upstream's answer; the
                // guest's own query stands in for it.
                if let Some(reply) = respond.build_frame(&raw_query) {
                    assert_reply(&reply);
                }
            }
            DnsAction::Ignore => {}
        }
        let _ = dhcp.leases();
        if let Some(eth) = EthView::parse(frame) {
            for verdict in [rules.eval(eth.payload()), rules.eval_return(eth.payload())] {
                match verdict {
                    Verdict::Rewrite(packet) => {
                        Ipv4View::parse(&packet).expect("a rewritten packet is IPv4");
                    }
                    Verdict::Drop {
                        reply: Some(packet),
                    } => {
                        let ip = Ipv4View::parse(&packet).expect("a block reply is IPv4");
                        assert!(ip.checksum_valid(), "block reply IPv4 checksum");
                    }
                    Verdict::Drop { reply: None } | Verdict::Pass => {}
                }
            }
        }
    }
}

/// Walk one frame through each header view and call every accessor.
fn views(frame: &[u8]) {
    let Some(eth) = EthView::parse(frame) else {
        return;
    };
    let _ = (eth.dst_mac(), eth.src_mac(), eth.ethertype());
    if let Some(arp) = ArpView::parse(eth.payload()) {
        let _ = (arp.op(), arp.sha(), arp.spa(), arp.tha(), arp.tpa());
    }
    let packet = eth.payload();
    let _ = icmp_echo_reply_for(packet);
    let _ = icmp_unreachable_for(packet, 1);
    let Some(ip) = Ipv4View::parse(packet) else {
        return;
    };
    let _ = (ip.version(), ip.ihl(), ip.total_len(), ip.id(), ip.flags());
    let _ = (ip.dont_fragment(), ip.more_fragments(), ip.frag_offset());
    let _ = (ip.ttl(), ip.proto(), ip.header_checksum(), ip.options());
    let _ = ip.checksum_valid();
    let (src, dst) = (ip.src(), ip.dst());
    if let Some(udp) = UdpView::parse(ip.payload()) {
        let _ = (udp.src_port(), udp.dst_port(), udp.len(), udp.is_empty());
        let _ = (udp.checksum(), udp.payload(), udp.checksum_valid(src, dst));
    }
    if let Some(tcp) = TcpView::parse(ip.payload()) {
        let _ = (tcp.src_port(), tcp.dst_port(), tcp.seq(), tcp.ack());
        let _ = (tcp.data_offset(), tcp.flags(), tcp.window(), tcp.checksum());
        let _ = (tcp.is_fin(), tcp.is_syn(), tcp.is_rst(), tcp.is_psh());
        let _ = (tcp.is_ack(), tcp.is_urg(), tcp.options(), tcp.payload());
        let _ = tcp.checksum_valid(src, dst);
    }
    if let Some(icmp) = IcmpView::parse(ip.payload()) {
        let _ = (icmp.icmp_type(), icmp.code(), icmp.checksum(), icmp.rest());
        let _ = (icmp.payload(), icmp.checksum_valid());
    }
}

/// A frame vmlab built itself: it must be a well-formed IPv4/UDP frame.
fn assert_reply(frame: &[u8]) {
    let eth = EthView::parse(frame).expect("a reply is an ethernet frame");
    let ip = Ipv4View::parse(eth.payload()).expect("a reply carries IPv4");
    assert!(ip.checksum_valid(), "reply IPv4 checksum");
    let udp = UdpView::parse(ip.payload()).expect("a reply carries UDP");
    assert!(udp.checksum_valid(ip.src(), ip.dst()), "reply UDP checksum");
}

/// One document a registry serves, through each parser of registry text: the
/// manifest or index with what a pull reads from it, the template config blob
/// with its conversion to store metadata, the container image config, a
/// `Www-Authenticate` challenge, and the two reference grammars.
pub fn oci_document(data: &[u8]) {
    use oci::manifest::{ManifestOrIndex, parse_manifest_or_index};

    match parse_manifest_or_index(data) {
        Ok(ManifestOrIndex::Manifest(manifest)) => {
            let _ = manifest.is_vmlab_template();
            let _ = manifest.whole_digest();
            let _ = manifest.layers_in_order();
            let _ = manifest.variants();
            let _ = manifest.variant_layout();
        }
        Ok(ManifestOrIndex::Index(index)) => {
            let _ = index.single();
            let _ = index.manifest_for_arch("x86_64");
            let _ = index.resolve(None);
            let _ = index.resolve(Some("aarch64"));
        }
        Err(_) => {}
    }

    if let Ok(config) = oci::config_blob::TemplateConfig::from_json(data) {
        let _ = config.vars();
        let again = config.to_json().expect("a parsed config serialises");
        oci::config_blob::TemplateConfig::from_json(&again).expect("and parses again");
        if let Ok(base) = config.clone().into_meta(None) {
            let _ = config.clone().into_variant(&base);
        }
        let _ = config.into_meta(None);
    }
    let _ = serde_json::from_slice::<oci::image::model::ImageConfig>(data);

    if let Ok(text) = std::str::from_utf8(data) {
        let _ = oci::auth::parse_bearer_challenge(text);
        if let Ok(reference) = oci::reference::Reference::parse(text) {
            let _ = reference.canonical();
        }
        let _ = oci::reference::with_version_tag(text, "1.2.3");
        let _ = oci::image::reference::parse_image_reference(text);
    }
}

/// A server's side of an RFB connection, as bytes: what the client reads
/// comes from the slice, and what it writes is accepted and dropped. A read
/// past the end is an `UnexpectedEof`, as a closed socket would give.
struct ServerBytes<'a>(&'a [u8]);

impl tokio::io::AsyncRead for ServerBytes<'_> {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        let n = self.0.len().min(buf.remaining());
        buf.put_slice(&self.0[..n]);
        self.0 = &self.0[n..];
        std::task::Poll::Ready(Ok(()))
    }
}

impl tokio::io::AsyncWrite for ServerBytes<'_> {
    fn poll_write(
        self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        std::task::Poll::Ready(Ok(buf.len()))
    }

    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Ready(Ok(()))
    }

    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Ready(Ok(()))
    }
}

/// The recorder settings both display targets use: a small output, so a
/// frame costs little, at the fps the input picks.
fn record_settings(
    fps: u32,
    compress_idle: Option<std::time::Duration>,
) -> crate::record::Settings {
    crate::record::Settings {
        format: crate::record::Format::Mp4,
        fps: fps.clamp(1, 120),
        size: crate::record::Size::new(64, 48),
        compress_idle,
        timeline: true,
        max_duration: None,
    }
}

/// What a VNC server sends (P50), through the RFB client vmlab records and
/// captures with (`crate::vnc`), and the decoded updates on into the
/// recorder core (P51), as `crate::record`'s executor feeds them. The first
/// byte picks the path: odd is a one-shot capture, even the stream a
/// recording reads. The rest is the server's bytes from its
/// `ProtocolVersion` on.
///
/// Every rectangle the client hands on must lie inside the screen it
/// admitted and carry exactly its pixels, and a capture is the screen's size.
pub fn rfb_client(data: &[u8]) {
    let Some((&mode, server)) = data.split_first() else {
        return;
    };
    thread_local! {
        static RUNTIME: tokio::runtime::Runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .expect("a current-thread runtime builds");
    }
    RUNTIME.with(|runtime| runtime.block_on(rfb_session(mode, server)));
}

/// The body of [`rfb_client`]: one connection to the server `server` plays.
async fn rfb_session(mode: u8, server: &[u8]) {
    use crate::vnc::{StreamEvent, VncClient};

    let Ok(mut client) = VncClient::handshake(ServerBytes(server)).await else {
        return;
    };
    let (mut w, mut h) = (client.width, client.height);
    assert!(w <= 16384 && h <= 16384, "a screen within the limit");
    if mode & 1 == 1 {
        if let Ok(image) = client.capture().await {
            assert_eq!(
                image.dimensions(),
                (u32::from(client.width), u32::from(client.height)),
                "a capture is the whole screen"
            );
        }
        return;
    }
    let mut core = crate::record::core::Core::new(record_settings(
        u32::from(mode >> 1) + 1,
        (mode & 2 == 2).then_some(std::time::Duration::from_millis(100)),
    ));
    core.connected(std::time::Duration::ZERO, w, h);
    if client.start_stream().await.is_err() {
        return;
    }
    let mut at = std::time::Duration::ZERO;
    while let Ok(events) = client.next_update().await {
        at += std::time::Duration::from_millis(40);
        for event in events {
            match event {
                StreamEvent::Rect {
                    x,
                    y,
                    w: rw,
                    h: rh,
                    bgrx,
                } => {
                    assert!(
                        u32::from(x) + u32::from(rw) <= u32::from(w)
                            && u32::from(y) + u32::from(rh) <= u32::from(h),
                        "a rectangle inside the screen"
                    );
                    assert_eq!(bgrx.len(), usize::from(rw) * usize::from(rh) * 4);
                    core.rect(at, x, y, rw, rh, &bgrx);
                }
                StreamEvent::DesktopSize { w: nw, h: nh } => {
                    (w, h) = (nw, nh);
                    core.desktop_size(at, nw, nh);
                }
                StreamEvent::Cursor {
                    hotspot,
                    w: cw,
                    h: ch,
                    rgba,
                } => {
                    assert!(cw <= 512 && ch <= 512, "a cursor within the limit");
                    assert_eq!(rgba.len(), usize::from(cw) * usize::from(ch) * 4);
                    let shape = crate::record::core::CursorShape {
                        hotspot,
                        width: cw,
                        height: ch,
                        rgba,
                    };
                    core.rfb_cursor(at, shape);
                }
                StreamEvent::Pointer { .. } => unreachable!("RFB never reports the pointer"),
            }
        }
        // The executor's pointer is where vmlab last sent it: put it on
        // the screen, so a cursor shape is drawn.
        core.input(
            at,
            crate::record::InputEvent::Move {
                x: i64::from(w / 2),
                y: i64::from(h / 2),
            },
        );
        let _ = core.tick(at);
    }
    let _ = core.finish(at + std::time::Duration::from_millis(40));
}

/// A guest X client's connection setup (P48), through the reader and the
/// cookie check of the shared-app X11 proxy (`crate::appshare::x11`), with
/// the Xauthority reader and `DISPLAY` over the same bytes.
pub fn x11_setup(data: &[u8]) {
    crate::appshare::x11::fuzzing::one(data);
}

/// The guest TCP state machine of the NAT engine (P39), driven through
/// `NatEngine::handle_frame` by a script of guest segments, host-side reads
/// and writes, active opens and time, with no host socket
/// (`crate::net::nat::fuzzing`).
pub fn nat_tcp(data: &[u8]) {
    crate::net::nat::fuzzing::one(data);
}

/// What the other side of a server mode connection sends (P89): the first
/// bytes, the frames and the channel state machine (`vmlab_link::fuzzing`).
pub fn link(data: &[u8]) {
    vmlab_link::fuzzing::one(data);
}

/// The recorder core (P51) driven by a script of the events its two sources
/// and vmlab's own inputs deliver, with the clock between them. Sizes stay
/// within what the RFB client and `crate::hvdisplay` admit: a screen of
/// 16384 a side and 256 MiB, a cursor of 512 a side. A cursor's pixels and
/// a rectangle's need not match their size: the native path does not check.
pub fn record_core(data: &[u8]) {
    use crate::record::InputEvent;
    use crate::record::core::{Core, CursorShape};
    use std::time::Duration;

    let mut r = Script(data);
    let fps = u32::from(r.byte() % 120) + 1;
    let compress_idle = match r.byte() % 3 {
        0 => None,
        1 => Some(Duration::ZERO),
        _ => Some(Duration::from_millis(u64::from(r.u16()))),
    };
    let mut core = Core::new(record_settings(fps, compress_idle));
    if r.byte() & 1 == 1 {
        core.wait_for_frame();
    }
    let mut at = Duration::ZERO;
    while !r.0.is_empty() {
        // Time runs forward by up to about two seconds between events, or a
        // little backward, which the core must tolerate.
        let step = r.u16();
        at = if step & 0x8000 == 0 {
            at + Duration::from_micros(u64::from(step) * 32)
        } else {
            at.saturating_sub(Duration::from_millis(u64::from(step & 0xff)))
        };
        // Each interval composes a frame: a long clock costs time, not
        // coverage.
        if at > Duration::from_secs(10) {
            break;
        }
        match r.byte() % 10 {
            0 => {
                if let Some((w, h)) = r.screen() {
                    core.connected(at, w, h);
                }
            }
            1 => core.disconnected(at),
            2 => {
                if let Some((w, h)) = r.screen() {
                    core.desktop_size(at, w, h);
                }
            }
            3 => {
                let (x, y, w, h) = (r.u16(), r.u16(), r.u16(), r.u16());
                let len = usize::from(r.u16());
                let pixels = r.take(len);
                core.rect(at, x, y, w, h, pixels);
            }
            op @ (4 | 5) => {
                let hotspot = (r.u16(), r.u16());
                let (width, height) = (r.u16() % 513, r.u16() % 513);
                let len = usize::from(width) * usize::from(height) * 4;
                // Mostly whole, sometimes short: the native path's `argb`.
                let len = if r.byte() == 0 { len / 2 } else { len };
                let rgba = r.take(len).to_vec();
                let shape = CursorShape {
                    hotspot,
                    width,
                    height,
                    rgba,
                };
                if op == 4 {
                    core.cursor(at, shape);
                } else {
                    core.rfb_cursor(at, shape);
                }
            }
            6 => {
                let (x, y) = (r.i32(), r.i32());
                core.pointer_state(at, x.into(), y.into(), r.byte() & 1 == 1);
            }
            7 => {
                let event = match r.byte() % 5 {
                    0 => InputEvent::Keys {
                        chord: "ctrl-alt-delete".into(),
                    },
                    1 => InputEvent::Text,
                    2 => InputEvent::Move {
                        x: r.i32().into(),
                        y: r.i32().into(),
                    },
                    3 => InputEvent::Click {
                        button: "left".into(),
                        x: (r.byte() & 1 == 1).then(|| r.i32().into()),
                        y: (r.byte() & 1 == 1).then(|| r.i32().into()),
                    },
                    _ => InputEvent::Drag {
                        x1: r.i32().into(),
                        y1: r.i32().into(),
                        x2: r.i32().into(),
                        y2: r.i32().into(),
                    },
                };
                core.input(at, event);
            }
            8 => {
                let frames = core.tick(at);
                let bytes = 64 * 48 * 3;
                assert!(frames.runs().iter().all(|run| run.frame.rgb.len() == bytes));
                assert!(frames.held() <= core.queue_limit());
            }
            _ => {
                let _ = (
                    core.timeline().len(),
                    core.cuts().len(),
                    core.draws_pointer(),
                );
                let _ = (core.video_duration(), core.dropped_frames());
            }
        }
    }
    let frames = core.finish(at);
    assert!(
        !core.video_duration().is_zero(),
        "a finished recording has a frame"
    );
    let _ = frames.len();
}

/// The bytes of a `record_core` script, read as the fields of its events;
/// past the end every field is zero.
struct Script<'a>(&'a [u8]);

impl<'a> Script<'a> {
    fn take(&mut self, n: usize) -> &'a [u8] {
        let (head, rest) = self.0.split_at(n.min(self.0.len()));
        self.0 = rest;
        head
    }

    fn byte(&mut self) -> u8 {
        self.take(1).first().copied().unwrap_or(0)
    }

    fn u16(&mut self) -> u16 {
        u16::from_be_bytes([self.byte(), self.byte()])
    }

    fn i32(&mut self) -> i32 {
        i32::from_be_bytes([self.byte(), self.byte(), self.byte(), self.byte()])
    }

    /// A screen size the sources admit, or `None` when the one read is not.
    fn screen(&mut self) -> Option<(u16, u16)> {
        let (w, h) = (self.u16(), self.u16());
        let fits = w <= 16384 && h <= 16384 && usize::from(w) * usize::from(h) * 4 <= 256 << 20;
        fits.then_some((w, h))
    }
}

/// The messages of a console on a server: [`crate::remote_console::fuzzing`].
pub fn remote_console(data: &[u8]) {
    crate::remote_console::fuzzing::one(data);
}
