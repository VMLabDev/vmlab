//! An ASC, the block of a coprocessor of the Apple M1 (phase asahi K2 and
//! K3, card Z8): its CPU control, and its mailbox at +0x8000 (`mailbox.rs`)
//! with the coprocessor's side of RTKit behind it (`rtkit.rs`).
//!
//! Sources: W1, the Asahi page "ASC" (`CPU_CTRL` at +0x44 with
//! `CPU_START`, bit 4; `CPU_STATUS` at +0x48 with `CPU_STOPPED`, bit 1,
//! `IRQ_NOT_PENDING` and `FIQ_NOT_PENDING`, bits 2 and 3, and
//! `MBOXES_TO_AP_EMPTY`, bit 5; the mailbox at +0x8000); W4, Linux's
//! `nvme/host/apple.c`, which starts its coprocessor by `CPU_START` before
//! it boots RTKit. Read for facts, nothing copied.
//!
//! Card Z8 builds one: the test coprocessor, with no function. Its one
//! application endpoint, [`TEST_ENDPOINT`], answers each message with the
//! same message once the AP started it. It is no part of a real M1: the
//! machine places it at an address of its own, and only a test tree names
//! it to Linux.
//!
//! Card Z12 builds the second: the SMC (`smc.rs`, N15), whose function is
//! its keys on endpoint 0x20. Its CPU runs from the start of the machine,
//! as iBoot leaves it, and RTKit waits parked for the AP's wake
//! (`Rtkit::park`); its buffers are in its own SRAM. Linux never touches
//! its `CPU_CTRL`: the SMC's driver names no ASC registers.
//!
//! Card Z24 builds the third: the DCP, the display coprocessor (I4, I9),
//! at `dcp@231c00000` of the fork's `t8103.dtsi` with its mailbox at
//! +0x8000. Its RTKit announces the service endpoints and the application
//! endpoints [`DCP_ENDPOINTS`]: `0x20` (system), `0x28` (DP-AV service)
//! and `0x37` (IOMFB), which Linux's `apple-dcp` starts, and `0x23`, which
//! m1n1 starts. Card Z25 gives it IOMFB on `0x37` (`iomfb.rs`), card Z26
//! its mode set, swaps and frame, the swaps completed at the vertical
//! blanks of [`Asc::tick`], and card Z28 AFK on `0x20` and `0x28`
//! (`afk.rs`): the system service and the DP-AV service with the EDID of
//! the display of ours. Card Z27 gives it power and teardown: when RTKit
//! loses its context, as at the `HELLO` that a driver bound again gets,
//! IOMFB's and AFK's conversations end, and the display keeps its power,
//! its mode and its scene ([`Asc::follow_epoch`]). Card Z29 gives it
//! `disp0-service` on `0x23` (`afk/disp0.rs`, I12), with which m1n1 sets
//! the mode and puts its framebuffer on the display before Linux. Its CPU
//! is stopped until m1n1 or the driver sets `RUN`, as the test
//! coprocessor's; m1n1 puts the DCP to sleep and stops it again before it
//! starts Linux.
//!
//! Card #2802 (phase macos-m1, GPU YC3) builds the PMP, the power
//! manager's coprocessor (`pmp.rs`): its function is the conversation of
//! its firmware on endpoint 0x20, which it opens with `Startup` when the
//! AP starts the endpoint. Its CPU is stopped until the kernel's RTBuddy
//! starts it, as iBoot leaves a coprocessor whose firmware it loaded.
//!
//! The coprocessor reads A2I as soon as the AP writes it, and puts its
//! answers into I2A as room allows: so a message of the AP is answered in
//! the write that sends it. While its CPU is stopped A2I fills up.

use std::sync::Arc;
use std::sync::atomic::AtomicU64;

use crate::apple::afk::{Afk, AfkState, RingLayout, Service};
use crate::apple::agx::thread::{RenderThread, WAKE_WAIT};
use crate::apple::agx::{self, Firmware, FirmwareState};
use crate::apple::iomfb::{self, DmaRead, Iomfb, IomfbState};
use crate::apple::mailbox::{self, Mailbox, MailboxState, Message};
use crate::apple::pmp::{self, Pmp, PmpState};
use crate::apple::rtkit::{Buffers, Dma, PWR_ON, Phase, Rtkit, RtkitState};
use crate::apple::smc::{self, Smc, SmcState};
use crate::{BusDevice, DeviceError, Resettable, Snapshot};
use vmlab_hv_proto::machine::AppleDcpEndpoint;

/// The size of the block: the ASC's registers, then the mailbox at
/// +0x8000.
pub const SIZE: u64 = 0xc000;
/// The ASC's own registers (the coprocessor's `reg` of a Linux node).
pub const ASC_SIZE: u64 = 0x4000;
/// The mailbox (the mailbox's `reg`).
pub const MAILBOX: u64 = 0x8000;

pub const CPU_CTRL: u64 = 0x44;
pub const CPU_CTRL_START: u32 = 1 << 4;
pub const CPU_STATUS: u64 = 0x48;
/// The CPU runs (card #2838, Y9-2: m1n1's `hw/asc.py` names bit 0
/// `RUNNING` and bit 5 `IDLE`). The 13.5 kernel polls for both after it
/// stopped every AFK endpoint of a DCP, before it stops its CPU, and
/// panics when the coprocessor does not come to idle (a trace, mark TR
/// for what it tests).
pub const CPU_STATUS_RUNNING: u32 = 1 << 0;
pub const CPU_STATUS_STOPPED: u32 = 1 << 1;
pub const CPU_STATUS_IRQ_NOT_PENDING: u32 = 1 << 2;
pub const CPU_STATUS_FIQ_NOT_PENDING: u32 = 1 << 3;
pub const CPU_STATUS_MBOXES_TO_AP_EMPTY: u32 = 1 << 5;
/// Whether the coprocessor is idle: the first register of the mailbox
/// block (G1865, card #3408). The 27.3.1 kernel polls it where the 13.5
/// kernel polls [`CPU_STATUS`], and panics when it stays 0. At
/// [`IDLE_STATUS_IDLE`] it goes on and stops the CPU (mark TR). No public
/// text that we know names the register or its bits.
pub const IDLE_STATUS: u64 = MAILBOX;
pub const IDLE_STATUS_IDLE: u32 = 1 << 0;

/// The application endpoint of the test coprocessor.
pub const TEST_ENDPOINT: u8 = 0x20;

/// The application endpoints of the DCP that Linux starts on the J274
/// (card Z24, I4): the system endpoint, the DP-AV service and IOMFB.
pub const DCP_ENDPOINTS: [u8; 4] = [0x20, 0x23, 0x28, 0x37];

#[derive(serde::Serialize, serde::Deserialize)]
struct State {
    cpu_ctrl: u32,
    mailbox: MailboxState,
    rtkit: RtkitState,
    /// The SMC's keys, on the SMC (card Z12).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    smc: Option<SmcState>,
    /// The GPU's firmware, on the GPU (card GZ2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    agx: Option<FirmwareState>,
    /// IOMFB, on the DCP (card Z25). A section from before has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    iomfb: Option<IomfbState>,
    /// AFK's endpoints, on the DCP (card Z28). A section from before has
    /// none, and one from before card Z29 has two.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    afk: Vec<AfkState>,
    /// The endpoint of each entry of `afk` (phase macos-m1, card YC4),
    /// since the description says which endpoints a DCP has. A section
    /// from before has none: its entries are the first endpoints of the
    /// coprocessor, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    afk_endpoints: Vec<u8>,
    /// The PMP's conversation, on the PMP (card #2802).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pmp: Option<PmpState>,
    /// What the DCP's last stop of its CPU kept (card #2838).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    kept: Option<KeptConversation>,
    /// What the GPU's firmware keeps in the same place (card #3095).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    kept_agx: Option<FirmwareState>,
    /// RTKit's count of starts that took back what a stop kept, that the
    /// function followed (card #2838).
    #[serde(default)]
    resumed: u64,
}

/// What a DCP keeps when the AP stops its CPU after it put it to idle
/// (card #2838, Y9-2): IOMFB's conversation and each AFK endpoint, which
/// it takes back when the AP's next start keeps RTKit's endpoints
/// ([`Rtkit::stop_keeping`]).
#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct KeptConversation {
    iomfb: IomfbState,
    afk: Vec<AfkState>,
}

/// What the coprocessor does on its application endpoints.
enum Function {
    /// The test coprocessor: it echoes.
    Test,
    /// The SMC.
    Smc(Smc),
    /// The GPU's firmware (card GZ2).
    Agx(Box<Firmware>),
    /// The DCP: IOMFB on its endpoint (card Z25), and nothing on the
    /// others yet.
    Dcp(Box<Iomfb>),
    /// The PMP's firmware on endpoint 0x20 (card #2802).
    Pmp(Pmp),
}

/// An ASC with its coprocessor.
pub struct Asc {
    cpu_ctrl: u32,
    mailbox: Mailbox,
    rtkit: Rtkit,
    function: Function,
    /// The AFK endpoints of the DCP (card Z28), empty on the others.
    afk: Vec<Afk>,
    /// RTKit's epoch that the function's conversation belongs to (card
    /// Z27).
    epoch: u64,
    /// The DCP's conversation that the last stop of its CPU kept, and
    /// RTKit's count of resumes that the function followed (card #2838).
    kept: Option<KeptConversation>,
    resumed: u64,
    /// The same of the GPU's firmware, whose state is in RAM (card #3095).
    kept_agx: Option<FirmwareState>,
    /// Whether the coprocessor runs when the boot hands over, parked as
    /// the SMC is, at the start of the machine and after every reset
    /// (card #2804: a DCP under a macOS kernel collection).
    handover: bool,
    id: String,
}

impl Asc {
    /// The test coprocessor, writing guest memory through `dma`, with the
    /// key `id` for its snapshot section.
    pub fn test_coprocessor(id: impl Into<String>, dma: Dma) -> Self {
        let id = id.into();
        let rtkit = Rtkit::new(id.clone(), &[TEST_ENDPOINT], dma);
        Self::new(id, rtkit)
    }

    /// An ASC whose coprocessor speaks `rtkit`, with the key `id` for its
    /// snapshot section (card Z11: the NVMe coprocessor of the ANS2). A
    /// message to one of its started application endpoints is echoed.
    pub fn new(id: impl Into<String>, rtkit: Rtkit) -> Self {
        Self {
            cpu_ctrl: 0,
            mailbox: Mailbox::new().with_fill(),
            rtkit,
            function: Function::Test,
            afk: Vec::new(),
            epoch: 0,
            kept: None,
            kept_agx: None,
            resumed: 0,
            handover: false,
            id: id.into(),
        }
    }

    /// The SMC, writing its SRAM through `dma`, with the key `id` for its
    /// snapshot section. Its CPU runs, and RTKit waits for the AP's wake.
    pub fn smc(id: impl Into<String>, smc: Smc, dma: Dma) -> Self {
        let id = id.into();
        let rtkit = Rtkit::new(id.clone(), &[smc::ENDPOINT], dma)
            .with("the SMC", Buffers::Own(smc.service_buffers()));
        let mut asc = Self {
            cpu_ctrl: CPU_CTRL_START,
            mailbox: Mailbox::new().with_fill(),
            rtkit,
            function: Function::Smc(smc),
            afk: Vec::new(),
            epoch: 0,
            kept: None,
            kept_agx: None,
            resumed: 0,
            handover: false,
            id,
        };
        asc.rtkit.park();
        asc.epoch = asc.rtkit.epoch();
        asc
    }

    /// The PMP (card #2802): its firmware on endpoint 0x20 (`pmp.rs`),
    /// its RTKit's buffers through `dma`, its information page at the
    /// physical address `info_page` and the device information it writes
    /// into the shared memory of `Configure` (card #2871,
    /// [`pmp::device_information`]). Its CPU is stopped until the AP
    /// starts it.
    pub fn pmp(id: impl Into<String>, dma: Dma, info_page: u64, device_info: Vec<u8>) -> Self {
        let id = id.into();
        let rtkit = Rtkit::new(id.clone(), &[pmp::ENDPOINT], dma).labelled("the PMP");
        Self {
            function: Function::Pmp(Pmp::new(id.clone(), info_page, device_info)),
            ..Self::new(id, rtkit)
        }
    }

    /// The GPU's ASC (card GZ2): its firmware on the endpoints 0x20 and
    /// 0x21, RTKit's buffers in the kernel's half of the UAT. Its CPU is
    /// stopped until the driver starts it.
    pub fn agx(id: impl Into<String>, firmware: Firmware, dma: Dma) -> Self {
        let id = id.into();
        let rtkit = Rtkit::new(id.clone(), &[agx::EP_FIRMWARE, agx::EP_DOORBELL], dma)
            .labelled("the GPU firmware");
        Self {
            cpu_ctrl: 0,
            mailbox: Mailbox::new().with_fill(),
            rtkit,
            function: Function::Agx(Box::new(firmware)),
            afk: Vec::new(),
            epoch: 0,
            kept: None,
            kept_agx: None,
            resumed: 0,
            handover: false,
            id,
        }
    }

    /// The DCP (card Z24), writing guest memory through `dma` (its DART),
    /// reading guest memory through `read`, with the key `id` for its
    /// snapshot section. Its CPU is stopped. It serves IOMFB on its
    /// endpoint `0x37` (card Z25) and AFK on the other three of
    /// [`DCP_ENDPOINTS`] (cards Z28 and Z29), and has no other endpoint.
    pub fn dcp(id: impl Into<String>, dma: Dma, read: DmaRead) -> Self {
        Self::dcp_labelled(id.into(), dma, read, "the DCP", true, &[])
    }

    /// The DCP of [`Asc::dcp`] with the endpoints of `unserved` beside its
    /// four (phase macos-m1, card YC4): each is in the endpoint map and
    /// serves AFK, announces its service and refuses every command. The
    /// order of `unserved` and an endpoint named twice change nothing.
    pub fn dcp_with(
        id: impl Into<String>,
        dma: Dma,
        read: DmaRead,
        unserved: &[AppleDcpEndpoint],
    ) -> Self {
        Self::dcp_labelled(id.into(), dma, read, "the DCP", true, unserved)
    }

    /// The second DCP of the T8103, `dcpext` (phase macos-m1, card YC3 of
    /// MC16, YD7): the same coprocessor with no display connected, so its
    /// IOMFB boots with no mode and no hotplug, its `disp0-service`
    /// reports no display and its DP-AV service has no EDID
    /// ([`Iomfb::without_display`]).
    pub fn dcp_without_display(id: impl Into<String>, dma: Dma, read: DmaRead) -> Self {
        Self::dcp_labelled(id.into(), dma, read, "the second DCP", false, &[])
    }

    /// The DCP speaking the interface of `table`, with its `checksum` (card
    /// #3267). Before [`Self::leading_with`]. Another coprocessor is as it was.
    pub fn speaking(mut self, table: &'static iomfb::Table, checksum: u32) -> Self {
        if let Function::Dcp(iomfb) = &mut self.function {
            iomfb.set_interface(table, checksum);
        }
        self
    }

    /// The DCP making the callbacks of `lead` on IOMFB (phase macos-m1,
    /// card YC2 of MC16): the list of the machine description. Another
    /// coprocessor is as it was.
    pub fn leading_with(mut self, lead: crate::apple::iomfb::lead::Lead) -> Self {
        if let Function::Dcp(iomfb) = &mut self.function {
            iomfb.set_lead(lead);
        }
        self
    }

    fn dcp_labelled(
        id: String,
        dma: Dma,
        read: DmaRead,
        label: &str,
        display: bool,
        unserved: &[AppleDcpEndpoint],
    ) -> Self {
        let iomfb = Iomfb::new(format!("{id}: IOMFB"), read.clone(), dma.clone());
        let iomfb = if display {
            iomfb
        } else {
            iomfb.without_display()
        };
        let unserved: std::collections::BTreeSet<AppleDcpEndpoint> =
            unserved.iter().copied().collect();
        // Disp0 last of the three: a section of two endpoints restores the
        // first two. The endpoints of the description follow, by number.
        let afk: Vec<Afk> = [Service::System, Service::DpAv, Service::Disp0]
            .into_iter()
            .chain(unserved.into_iter().map(Service::Unserved))
            .map(|service| {
                Afk::new(
                    service,
                    format!("{id}: AFK {}", service.label()),
                    read.clone(),
                    dma.clone(),
                )
            })
            .collect();
        let mut endpoints = DCP_ENDPOINTS.to_vec();
        endpoints.extend(afk[3..].iter().map(Afk::endpoint));
        let rtkit = Rtkit::new(id.clone(), &endpoints, dma).labelled(label);
        Self {
            function: Function::Dcp(Box::new(iomfb)),
            afk,
            ..Self::new(id, rtkit)
        }
    }

    /// The conversation that a kernel under the monitors, one of macOS 27,
    /// takes, where `monitored`: the system log says its shape before it
    /// asks for its buffer ([`Rtkit::say_syslog_shape_first`], G1457), and
    /// the rings of AFK have the layout [`RingLayout::LINES`] (G1459, card
    /// #3258). Without it the ones that every other guest takes.
    pub fn under_monitors(mut self, monitored: bool) -> Self {
        self.rtkit.say_syslog_shape_first(monitored);
        for afk in self.afk.iter_mut().filter(|_| monitored) {
            afk.set_layout(RingLayout::LINES);
        }
        self
    }

    /// The coprocessor runs when the boot hands over (card #2804, YC7 of
    /// MC16): its CPU is started and RTKit parked in `QUIESCED`, as the
    /// SMC's, at the start of the machine and after every reset. Under a
    /// macOS kernel collection iBoot leaves the DCP's firmware loaded and
    /// running, and the nub says so (V3ac); RTBuddy of the 13.5 kernel
    /// then starts no CPU, sends the wake and waits for the answer (a
    /// trace: a panic after 20 s with no answer). For a DCP only.
    pub fn running_at_handover(mut self) -> Self {
        if matches!(self.function, Function::Dcp(_)) {
            self.handover = true;
            self.cpu_ctrl = CPU_CTRL_START;
            self.rtkit.park();
            self.epoch = self.rtkit.epoch();
        }
        self
    }

    /// The AFK endpoint of `service`, on the DCP.
    pub fn afk(&self, service: Service) -> Option<&Afk> {
        self.afk.iter().find(|afk| afk.service() == service)
    }

    /// IOMFB, on the DCP.
    pub fn iomfb(&self) -> Option<&Iomfb> {
        match &self.function {
            Function::Dcp(iomfb) => Some(iomfb),
            _ => None,
        }
    }

    /// The DCP whose display looks up the surfaces of a swap through
    /// `fetch` ([`Iomfb::set_fetch`]). Another coprocessor is as it was.
    pub fn fetching_with(mut self, fetch: DmaRead) -> Self {
        if let Function::Dcp(iomfb) = &mut self.function {
            iomfb.set_fetch(fetch);
        }
        self
    }

    /// The DCP whose display reads a picture that stays through `read`
    /// ([`Iomfb::set_surface_read`]). Another coprocessor is as it was.
    pub fn keeping_with(mut self, read: DmaRead) -> Self {
        if let Function::Dcp(iomfb) = &mut self.function {
            iomfb.set_surface_read(read);
        }
        self
    }

    /// The DCP counts the ended jobs of the GPU by `jobs`
    /// ([`Iomfb::set_job_count`]). Another coprocessor is as it was.
    pub fn set_job_count(&mut self, jobs: Arc<AtomicU64>) {
        if let Function::Dcp(iomfb) = &mut self.function {
            iomfb.set_job_count(jobs);
        }
    }

    /// The scene on the DCP's display (card Z26), on the DCP.
    pub fn scanout(&self) -> Option<iomfb::Scanout> {
        self.iomfb().map(Iomfb::scanout)
    }

    /// The machine's clock at `now` nanoseconds (card Z26): on the DCP,
    /// a swap owed completes at the mode's vertical blank, and what the
    /// coprocessor sends goes into I2A.
    pub fn tick(&mut self, now: u64) {
        if !self.running() {
            return;
        }
        if let Function::Dcp(iomfb) = &mut self.function {
            iomfb.tick(&mut self.rtkit, now);
            self.pump();
        }
    }

    /// The power domain of the coprocessor goes off or on (card GZ4: the
    /// GPU's `ps_gfx`). Off, the GPU's ASC loses its CPU, its queues and
    /// its firmware's state, so the driver that binds again starts it as
    /// at the first probe. What a stop of the CPU kept before stays: it is
    /// in RAM, and the driver takes it back after a system sleep (card
    /// #3095, stop G604). On changes nothing: the driver starts the CPU.
    /// Only the GPU's ASC is wired to its domain.
    pub fn power(&mut self, on: bool) {
        if !on {
            self.after_firmware(Firmware::drain);
        }
        let Function::Agx(firmware) = &mut self.function else {
            return;
        };
        if on {
            firmware.power_on();
            return;
        }
        firmware.power_off();
        // The mailbox is the AP's as well, and keeps its state.
        if self.running() {
            self.cpu_ctrl = 0;
            self.rtkit.stop();
        }
    }

    /// The GPU's firmware looks at what waits for it: on the GPU, the
    /// driver's `resume` after a halt, which comes with no message (card
    /// GZ4).
    pub fn poll_firmware(&mut self) {
        if matches!(self.function, Function::Agx(_)) {
            self.pump();
        }
    }

    /// The GPU's jobs run on a thread of their own from now on (card #3182),
    /// which has the firmware end each one.
    pub fn render_on_a_thread(asc: &Arc<parking_lot::Mutex<Asc>>) -> std::io::Result<()> {
        let gpu = Arc::downgrade(asc);
        let thread = RenderThread::start(move || {
            let Some(gpu) = gpu.upgrade() else {
                return true;
            };
            let free = gpu.try_lock_for(WAKE_WAIT);
            free.map(|mut gpu| gpu.poll_firmware()).is_some()
        })?;
        if let Some(firmware) = asc.lock().agx_function() {
            firmware.set_thread(thread);
        }
        Ok(())
    }

    /// The machine pauses, or runs again (card #3182): on the GPU, a pause
    /// waits for the job that runs, and no other starts until the machine
    /// runs.
    pub fn hold(&mut self, held: bool) {
        self.after_firmware(|firmware| firmware.hold(held));
        self.poll_firmware();
    }

    /// Have the GPU's firmware end jobs, and tell the driver when it is to be
    /// told.
    fn after_firmware(&mut self, end: impl FnOnce(&mut Firmware) -> bool) {
        if let Function::Agx(firmware) = &mut self.function
            && end(firmware)
        {
            self.rtkit
                .send_app(agx::EP_FIRMWARE, agx::MSG_RX_DOORBELL << agx::MSG_SHIFT);
        }
    }

    /// The machine's poll of the GPU (GD35): [`Self::poll_firmware`] when
    /// no call is inside the ASC, and nothing when one is, so that the
    /// machine's poll does not wait for a job (GF66). The call that holds
    /// the ASC polls the firmware itself before it returns (`pump`), so
    /// nothing is lost. `true` when the firmware was polled.
    pub fn poll_unless_busy(asc: &parking_lot::Mutex<Asc>) -> bool {
        let Some(mut asc) = asc.try_lock() else {
            return false;
        };
        asc.poll_firmware();
        true
    }

    /// The SMC's function, on the SMC.
    pub fn smc_function(&mut self) -> Option<&mut Smc> {
        match &mut self.function {
            Function::Smc(smc) => Some(smc),
            _ => None,
        }
    }

    /// The GPU's firmware, on the GPU.
    pub fn agx_function(&mut self) -> Option<&mut Firmware> {
        match &mut self.function {
            Function::Agx(firmware) => Some(firmware),
            _ => None,
        }
    }

    pub fn mailbox(&mut self) -> &mut Mailbox {
        &mut self.mailbox
    }

    pub fn rtkit(&self) -> &Rtkit {
        &self.rtkit
    }

    /// Whether the coprocessor's CPU runs (`CPU_START`).
    pub fn running(&self) -> bool {
        self.cpu_ctrl & CPU_CTRL_START != 0
    }

    /// RTKit lost its context since the function last looked (card Z27,
    /// R5): on the DCP, IOMFB's conversation ends with the display's state
    /// kept, and AFK's endpoints forget theirs. The AP starts both again.
    fn follow_epoch(&mut self) {
        let epoch = self.rtkit.epoch();
        if epoch == self.epoch {
            return;
        }
        self.epoch = epoch;
        if let Function::Dcp(iomfb) = &mut self.function {
            iomfb.forget_conversation();
            self.afk.iter_mut().for_each(Afk::reset);
        }
    }

    /// A start of the CPU that took back RTKit's endpoints takes back the
    /// conversation that the stop kept (card #2838, Y9-2).
    fn follow_resume(&mut self) {
        let resumed = self.rtkit.resumed();
        if resumed == self.resumed {
            return;
        }
        self.resumed = resumed;
        if let Function::Agx(firmware) = &mut self.function
            && let Some(kept) = self.kept_agx.take()
        {
            firmware.resume(kept);
        }
        let Some(kept) = self.kept.take() else {
            return;
        };
        if let Function::Dcp(iomfb) = &mut self.function {
            iomfb.resume_conversation(kept.iomfb);
            for (afk, state) in self.afk.iter_mut().zip(kept.afk) {
                afk.restore(state);
            }
            log::info!("{}: the DCP takes back its conversation", self.id);
        }
    }

    /// Whether the GPU's firmware ends its jobs before a sleep. Then it takes
    /// no message, and its answers wait ([`Firmware::sleeps`]).
    fn falls_asleep(&self) -> bool {
        matches!(&self.function, Function::Agx(firmware) if firmware.falls_asleep())
    }

    /// The coprocessor takes what A2I holds and answers into I2A as room
    /// allows.
    fn pump(&mut self) {
        self.follow_epoch();
        if !self.running() {
            return;
        }
        self.after_firmware(Firmware::poll);
        while !self.falls_asleep()
            && let Some(message) = self.mailbox.iop_receive()
        {
            log::trace!(
                "{}: from the AP on endpoint {:#x}: {:#x}",
                self.id,
                message.msg1 as u8,
                message.msg0
            );
            let on = self.rtkit.iop_power() == PWR_ON;
            let delivered = self.rtkit.receive(message.msg1 as u8, message.msg0);
            if on && self.rtkit.iop_power() != PWR_ON {
                self.after_firmware(Firmware::sleeps);
            } else if !on && self.rtkit.iop_power() == PWR_ON {
                self.after_firmware(Firmware::wakes);
            }
            self.follow_epoch();
            self.follow_resume();
            if let Some((ep, msg)) = delivered {
                if let Some(afk) = self.afk.iter_mut().find(|afk| afk.endpoint() == ep) {
                    let iomfb = match &mut self.function {
                        Function::Dcp(iomfb) => Some(&mut **iomfb),
                        _ => None,
                    };
                    afk.receive(&mut self.rtkit, msg, iomfb);
                    continue;
                }
                match &mut self.function {
                    // The test endpoint has no function: it echoes.
                    Function::Test => {
                        self.rtkit.send_app(ep, msg);
                    }
                    Function::Smc(smc) => smc.receive(&mut self.rtkit, msg),
                    Function::Agx(firmware) => firmware.receive(&mut self.rtkit, ep, msg),
                    Function::Dcp(iomfb) if ep == iomfb::ENDPOINT => {
                        iomfb.receive(&mut self.rtkit, msg);
                    }
                    Function::Dcp(_) => {
                        log::debug!("{}: endpoint {ep:#x}: {msg:#x}, no answer", self.id);
                    }
                    Function::Pmp(pmp) => pmp.receive(&mut self.rtkit, msg),
                }
            }
        }
        if let Function::Pmp(pmp) = &mut self.function {
            pmp.poll(&mut self.rtkit);
        }
        while !self.falls_asleep() && self.mailbox.i2a_room() {
            let Some((ep, msg0)) = self.rtkit.take() else {
                break;
            };
            log::trace!(
                "{}: to the AP on endpoint {ep:#x}: {:#x}",
                self.id,
                iomfb::loggable(ep, msg0)
            );
            self.mailbox.iop_send(Message {
                msg0,
                msg1: u32::from(ep),
            });
        }
    }

    pub fn read_register(&mut self, offset: u64) -> u64 {
        let value = match offset {
            CPU_CTRL => u64::from(self.cpu_ctrl),
            CPU_STATUS => {
                let mut status = CPU_STATUS_IRQ_NOT_PENDING | CPU_STATUS_FIQ_NOT_PENDING;
                if self.running() {
                    status |= CPU_STATUS_RUNNING;
                } else {
                    status |= CPU_STATUS_STOPPED;
                }
                if self.mailbox.i2a_empty() {
                    status |= CPU_STATUS_MBOXES_TO_AP_EMPTY;
                }
                u64::from(status)
            }
            IDLE_STATUS => {
                let idle = self.running() && self.mailbox.i2a_empty();
                u64::from(if idle { IDLE_STATUS_IDLE } else { 0 })
            }
            MAILBOX.. if offset < SIZE => self.mailbox.read(offset - MAILBOX),
            _ => 0,
        };
        if offset >= MAILBOX {
            self.pump();
        }
        value
    }

    pub fn write_register(&mut self, offset: u64, value: u64) {
        match offset {
            CPU_CTRL => {
                let was = self.running();
                self.cpu_ctrl = value as u32;
                match (was, self.running()) {
                    (false, true) => {
                        log::info!("{}: the CPU starts", self.id);
                        if let Function::Agx(firmware) = &mut self.function {
                            firmware.cpu_started();
                        }
                        self.rtkit.start();
                    }
                    (true, false) => {
                        log::info!("{}: the CPU stops", self.id);
                        self.after_firmware(Firmware::drain);
                        if let Function::Agx(firmware) = &mut self.function {
                            self.kept_agx =
                                (self.rtkit.phase() == Phase::Running).then(|| firmware.save());
                            firmware.cpu_stopped();
                        }
                        self.kept = match &self.function {
                            Function::Dcp(iomfb) if self.rtkit.phase() == Phase::Running => {
                                Some(KeptConversation {
                                    iomfb: iomfb.keep_conversation(),
                                    afk: self.afk.iter().map(Afk::save).collect(),
                                })
                            }
                            _ => None,
                        };
                        self.rtkit.stop_keeping();
                    }
                    _ => {}
                }
            }
            MAILBOX.. if offset < SIZE => self.mailbox.write(offset - MAILBOX, value),
            _ => {}
        }
        self.pump();
    }
}

impl BusDevice for Asc {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        let aligned = offset & !(data.len() as u64 - 1).max(3);
        let value = self.read_register(aligned).to_le_bytes();
        let within = (offset - aligned) as usize;
        for (byte, value) in data
            .iter_mut()
            .zip(value[within..].iter().chain(std::iter::repeat(&0)))
        {
            *byte = *value;
        }
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        let mut value = [0; 8];
        for (value, byte) in value.iter_mut().zip(data) {
            *value = *byte;
        }
        self.write_register(offset, u64::from_le_bytes(value));
    }
}

/// The test coprocessor, the DCP and the PMP stop, the DCP forgetting IOMFB and AFK. The SMC, and a DCP that runs
/// when the boot hands over, start again, parked, as at the start of the machine.
impl Resettable for Asc {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.mailbox.clear();
        self.afk.iter_mut().for_each(Afk::reset);
        self.kept = None;
        self.kept_agx = None;
        match &mut self.function {
            Function::Test => {
                self.cpu_ctrl = 0;
                self.rtkit.stop();
            }
            Function::Dcp(iomfb) if self.handover => {
                self.cpu_ctrl = CPU_CTRL_START;
                iomfb.reset();
                self.rtkit.park();
            }
            Function::Dcp(iomfb) => {
                self.cpu_ctrl = 0;
                iomfb.reset();
                self.rtkit.stop();
            }
            Function::Agx(firmware) => {
                self.cpu_ctrl = 0;
                firmware.reset();
                self.rtkit.stop();
            }
            Function::Smc(smc) => {
                self.cpu_ctrl = CPU_CTRL_START;
                smc.reset();
                self.rtkit.park();
            }
            Function::Pmp(pmp) => {
                self.cpu_ctrl = 0;
                pmp.restore(PmpState::default());
                self.rtkit.stop();
            }
        }
        Ok(())
    }
}

/// The CPU control, both queues and the conversation, with what the
/// coprocessor has not yet put into I2A, and the SMC's keys.
impl Snapshot for Asc {
    fn quiesce(&mut self) {
        self.after_firmware(Firmware::settle);
    }

    fn state_id(&self) -> String {
        self.id.clone()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        super::save_json(
            &self.id,
            &State {
                cpu_ctrl: self.cpu_ctrl,
                mailbox: self.mailbox.save(),
                rtkit: self.rtkit.save(),
                smc: match &self.function {
                    Function::Smc(smc) => Some(smc.save()),
                    _ => None,
                },
                agx: match &self.function {
                    Function::Agx(firmware) => Some(firmware.save()),
                    _ => None,
                },
                iomfb: match &self.function {
                    Function::Dcp(iomfb) => Some(iomfb.save()),
                    _ => None,
                },
                afk: self.afk.iter().map(Afk::save).collect(),
                afk_endpoints: self.afk.iter().map(Afk::endpoint).collect(),
                pmp: match &self.function {
                    Function::Pmp(pmp) => Some(pmp.save()),
                    _ => None,
                },
                kept: self.kept.clone(),
                kept_agx: self.kept_agx.clone(),
                resumed: self.resumed,
            },
        )
    }

    fn restore_state(&mut self, state: &[u8]) -> Result<(), DeviceError> {
        let state: State = super::load_json(&self.id, state)?;
        // A section of the DCP from before card Z28 has no AFK: its
        // endpoints start again at the AP's next INIT.
        // A section from before card Z29 has two endpoints: the third
        // starts at its reset state.
        if state.afk.len() > self.afk.len() {
            return Err(DeviceError::State(format!(
                "{}: the section has {} AFK endpoints, the coprocessor {}",
                self.id,
                state.afk.len(),
                self.afk.len()
            )));
        }
        // A section that names its endpoints (card YC4) restores each by
        // its number, and one the coprocessor lacks is another machine's.
        if !state.afk_endpoints.is_empty() {
            if state.afk_endpoints.len() != state.afk.len() {
                return Err(DeviceError::State(format!(
                    "{}: the section names {} AFK endpoints and holds {}",
                    self.id,
                    state.afk_endpoints.len(),
                    state.afk.len()
                )));
            }
            if let Some(ep) = state
                .afk_endpoints
                .iter()
                .find(|ep| !self.afk.iter().any(|afk| afk.endpoint() == **ep))
            {
                return Err(DeviceError::State(format!(
                    "{}: the section has the AFK endpoint {ep:#x}, the coprocessor has not",
                    self.id
                )));
            }
        }
        self.cpu_ctrl = state.cpu_ctrl;
        self.mailbox.restore(state.mailbox);
        self.rtkit.restore(state.rtkit);
        self.epoch = self.rtkit.epoch();
        self.kept = state.kept;
        self.kept_agx = state.kept_agx;
        self.resumed = state.resumed;
        if let Function::Pmp(pmp) = &mut self.function {
            if state.smc.is_some() || state.agx.is_some() || state.iomfb.is_some() {
                return Err(DeviceError::State(format!(
                    "{}: the section is of another coprocessor",
                    self.id
                )));
            }
            pmp.restore(state.pmp.unwrap_or_default());
        } else if state.pmp.is_some() {
            return Err(DeviceError::State(format!(
                "{}: the section is of another coprocessor",
                self.id
            )));
        }
        match (&mut self.function, state.smc, state.agx, state.iomfb) {
            (Function::Pmp(_), None, None, None) => {}
            (Function::Smc(smc), Some(state), None, None) => smc.restore(state),
            (Function::Agx(firmware), None, Some(state), None) => firmware.restore(state),
            // A section of the DCP from before card Z25 has no IOMFB: it
            // starts again at its shared memory.
            (Function::Dcp(iomfb), None, None, state) => {
                iomfb.restore(state.unwrap_or_default());
            }
            (Function::Test, None, None, None) => {}
            _ => {
                return Err(DeviceError::State(format!(
                    "{}: the section is of another coprocessor",
                    self.id
                )));
            }
        }
        if state.afk_endpoints.is_empty() {
            let mut saved = state.afk.into_iter();
            for afk in &mut self.afk {
                afk.restore(saved.next().unwrap_or_default());
            }
        } else {
            let mut saved: std::collections::BTreeMap<u8, AfkState> =
                state.afk_endpoints.into_iter().zip(state.afk).collect();
            for afk in &mut self.afk {
                afk.restore(saved.remove(&afk.endpoint()).unwrap_or_default());
            }
        }
        Ok(())
    }
}

/// The mailbox's interrupts, for the machine.
pub const IRQS: usize = 4;

/// The size of the mailbox block, for the machine's tree.
pub const MAILBOX_SIZE: u64 = mailbox::SIZE;

#[cfg(test)]
mod tests;
