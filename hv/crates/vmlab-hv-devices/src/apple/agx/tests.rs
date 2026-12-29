//! The GPU's firmware as a script (P3 of phase asahi, card GZ2): the
//! registers of `sgx` as `regs.rs` decodes them, the UAT walk, the handoff
//! lock from both sides, and the probe of the driver through the ASC's
//! registers alone, in the order of `driver.rs` and `gpu.rs`: `RUN`, the
//! handoff, RTKit's boot as `rtkit.c` holds it, the two endpoints, the init
//! message and the doorbell of `Initialize`. Then RTKit's shutdown and
//! restart (R5), a stop of the CPU, refusals and a snapshot.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use vm_memory::{Bytes, GuestAddress};

use super::initdata::{self, device_control, runtime, state};
use super::uat::{self, Fault, Handoff, KernelVm, MAGIC, handoff};
use super::*;
use crate::apple::asc::{self, Asc};
use crate::apple::mailbox;
use crate::apple::rtkit::*;
use crate::{IrqLine, Resettable, Snapshot};

mod jobs_27;
mod sleep;
mod thread;

const RAM: u64 = 0x8_0000_0000;
const RAM_BYTES: usize = 64 << 20;
const REGIONS: Regions = Regions {
    handoff: RAM + 0x10_0000,
    pagetables: RAM + 0x10_4000,
    ttbs: RAM + 0x10_8000,
};
/// The kernel's tables below the top one, as the driver allocates them.
const L1: u64 = RAM + 0x11_0000;
const L0: u64 = RAM + 0x11_4000;
/// The kernel VAs of the test, mapped page by page onto `BACKING`.
const KVA: u64 = 0xffff_ffa0_0000_0000;
const BACKING: u64 = RAM + 0x20_0000;
const PAGES: u64 = 64;

// Where the test's driver puts its structures, as kernel VAs.
const INIT: u64 = KVA;
const RUNTIME: u64 = KVA + 0x4000;
const GLOBALS: u64 = KVA + 0x8000;
const FW_STATUS: u64 = KVA + 0xc000;
const STATES: u64 = KVA + 0x1_0000;
const RINGS: u64 = KVA + 0x2_0000;
const CRASHLOG_VA: u64 = KVA + 0xc_0000;
const SYSLOG_VA: u64 = KVA + 0xc_4000;
const IOREPORT_VA: u64 = KVA + 0xc_8000;

fn memory() -> GuestMemory {
    GuestMemory::from_ranges(&[(GuestAddress(RAM), RAM_BYTES)]).unwrap()
}

/// The driver's `Uat::new`: context 0 with the upper half at
/// `uat-pagetables`, and the kernel's pages mapped below it.
fn map_kernel(memory: &GuestMemory) {
    let entry = |at: u64, value: u64| memory.write_obj(value, GuestAddress(at)).unwrap();
    entry(REGIONS.ttbs + 8, REGIONS.pagetables | 1);
    // KVA: the top index 2, then 0 and 0.
    entry(REGIONS.pagetables + 2 * 8, L1 | 3);
    entry(L1, L0 | 3);
    for page in 0..PAGES {
        entry(L0 + page * 8, (BACKING + page * uat::PAGE) | 3 | (1 << 10));
    }
}

fn phys(kva: u64) -> u64 {
    BACKING + (kva - KVA)
}

fn kwrite(memory: &GuestMemory, kva: u64, bytes: &[u8]) {
    memory.write_slice(bytes, GuestAddress(phys(kva))).unwrap();
}

fn kread32(memory: &GuestMemory, kva: u64) -> u32 {
    memory.read_obj(GuestAddress(phys(kva))).unwrap()
}

/// The rings of the init data, in the order the test places them.
const RING_FIELDS: usize = runtime::PIPE_SETS * runtime::PIPES_PER_SET + 6;

fn ring_state(n: usize) -> u64 {
    STATES + n as u64 * 0x40
}

fn ring_messages(n: usize) -> u64 {
    RINGS + n as u64 * 0x8000
}

/// The driver's `make_initdata` and the channels of `GpuManager::new`,
/// with the version words of G13 at 13.5.
fn write_init_data(memory: &GuestMemory, ver: [u16; 4]) {
    let mut init = vec![0u8; 0xc0];
    for (n, word) in ver.iter().enumerate() {
        init[2 * n..2 * n + 2].copy_from_slice(&word.to_le_bytes());
    }
    init[0x18..0x20].copy_from_slice(&RUNTIME.to_le_bytes());
    init[0x20..0x28].copy_from_slice(&GLOBALS.to_le_bytes());
    init[0x28..0x30].copy_from_slice(&FW_STATUS.to_le_bytes());
    init[0x30..0x32].copy_from_slice(&0x4000u16.to_le_bytes());
    init[0x32] = 14;
    init[0x33] = 3;
    kwrite(memory, INIT, &init);
    let ring = |n: usize| {
        let mut bytes = ring_state(n).to_le_bytes().to_vec();
        bytes.extend_from_slice(&ring_messages(n).to_le_bytes());
        bytes
    };
    let mut rp = vec![0u8; 0x300];
    for n in 0..RING_FIELDS - 1 {
        let at = n * initdata::RING as usize;
        rp[at..at + 16].copy_from_slice(&ring(n));
    }
    let gpu_addr = runtime::BUFFER_MGR_CTL_GPU_ADDR as usize;
    rp[gpu_addr..gpu_addr + 8].copy_from_slice(&0x1234_0000u64.to_le_bytes());
    rp[gpu_addr + 8..gpu_addr + 16].copy_from_slice(&(KVA + 0xd_0000).to_le_bytes());
    kwrite(memory, RUNTIME, &rp);
    kwrite(memory, FW_STATUS, &ring(RING_FIELDS - 1));
}

const MADE_UP_WORDS: [u16; 4] = [1, 2, 3, 4];

/// The init data of 27.3.1 in `memory` ([`fuzzing_27::write_init_data`]).
fn write_init_data_27(memory: &GuestMemory) {
    let memory = memory.clone();
    fuzzing_27::write_init_data(&Scene { memory }, MADE_UP_WORDS);
}

/// `TxChannel::put` of the driver of 27.3.1 on its device control channel.
fn put_device_control_27(memory: &GuestMemory, words: [u32; 3]) -> u32 {
    let st = ring_state(DEVICE_CONTROL);
    let wptr = kread32(memory, st + state::WRITE_PTR);
    let at = ring_messages(DEVICE_CONTROL) + u64::from(wptr) * 0x40;
    for (n, word) in words.into_iter().enumerate() {
        kwrite(memory, at + 4 * n as u64, &word.to_le_bytes());
    }
    kwrite(memory, st + state::WRITE_PTR, &(wptr + 1).to_le_bytes());
    wptr + 1
}

/// The index of the device control channel among the test's rings.
const DEVICE_CONTROL: usize = runtime::PIPE_SETS * runtime::PIPES_PER_SET;

/// `TxChannel::put` of the driver: a message of `kind` at the write
/// pointer, then the write pointer moves on.
fn put_device_control(memory: &GuestMemory, kind: u32) -> u32 {
    let st = ring_state(DEVICE_CONTROL);
    let wptr = kread32(memory, st + state::WRITE_PTR);
    let mut msg = vec![0u8; device_control::SIZE as usize];
    msg[..4].copy_from_slice(&kind.to_le_bytes());
    kwrite(
        memory,
        ring_messages(DEVICE_CONTROL) + u64::from(wptr) * device_control::SIZE,
        &msg,
    );
    let next = (wptr + 1) % device_control::COUNT;
    kwrite(memory, st + state::WRITE_PTR, &next.to_le_bytes());
    next
}

#[derive(Default)]
struct Line(Mutex<bool>);

impl IrqLine for Line {
    fn set_level(&self, high: bool) {
        *self.0.lock().unwrap() = high;
    }
}

fn gpu(memory: &GuestMemory) -> Asc {
    gpu_of(
        memory,
        Firmware::new("apple/agx-test", memory.clone(), REGIONS),
    )
}

fn gpu_of(memory: &GuestMemory, firmware: Firmware) -> Asc {
    let mut asc = Asc::agx(
        "apple/asc-agx-test",
        firmware,
        Firmware::dma(memory.clone(), REGIONS),
    );
    let lines: [Arc<Line>; 4] = Default::default();
    asc.mailbox()
        .set_irqs(lines.map(|line| line as Arc<dyn IrqLine>));
    asc
}

const M: u64 = asc::MAILBOX;

fn send(asc: &mut Asc, ep: u8, msg: u64) {
    asc.write(M + mailbox::A2I_SEND0, &msg.to_le_bytes());
    asc.write(M + mailbox::A2I_SEND1, &u64::from(ep).to_le_bytes());
}

fn read64(asc: &mut Asc, offset: u64) -> u64 {
    let mut bytes = [0; 8];
    asc.read(offset, &mut bytes);
    u64::from_le_bytes(bytes)
}

fn read32(asc: &mut Asc, offset: u64) -> u32 {
    let mut bytes = [0; 4];
    asc.read(offset, &mut bytes);
    u32::from_le_bytes(bytes)
}

fn poll(asc: &mut Asc) -> Vec<(u8, u64)> {
    let mut got = Vec::new();
    while read32(asc, M + mailbox::I2A_CONTROL) & mailbox::CONTROL_EMPTY == 0 {
        let msg0 = read64(asc, M + mailbox::I2A_RECV0);
        let msg1 = read64(asc, M + mailbox::I2A_RECV1);
        got.push((msg1 as u8, msg0));
    }
    got
}

/// `regs::Resources::start_cpu`: `RUN` in `CPU_CONTROL`.
fn start_cpu(asc: &mut Asc) {
    let ctrl = read32(asc, asc::CPU_CTRL) | asc::CPU_CTRL_START;
    asc.write(asc::CPU_CTRL, &ctrl.to_le_bytes());
}

/// RTKit's boot from the AP's side, as `rtkit.c` answers each message,
/// from the `HELLO` that waits in I2A to the AP's `ON`: the endpoints the
/// coprocessor offered, and the index of the system log's entry.
fn boot_rtkit(asc: &mut Asc) -> (Vec<u8>, u64) {
    let mut endpoints = Vec::new();
    let mut syslog = None;
    let mut done = false;
    for _ in 0..64 {
        let messages = poll(asc);
        assert!(!messages.is_empty() || done, "the boot stalls");
        if messages.is_empty() {
            break;
        }
        for (ep, msg) in messages {
            match (ep, kind(msg)) {
                (EP_MGMT, MGMT_HELLO) => {
                    send(asc, EP_MGMT, with_kind(MGMT_HELLO_REPLY, 12 | (12 << 16)))
                }
                (EP_MGMT, MGMT_EPMAP) => {
                    let group = (msg >> 32) & 7;
                    for bit in 0..32 {
                        if msg & (1 << bit) != 0 {
                            endpoints.push((group * 32 + bit) as u8);
                        }
                    }
                    if msg & EPMAP_LAST != 0 {
                        send(
                            asc,
                            EP_MGMT,
                            with_kind(MGMT_EPMAP, (group << 32) | EPMAP_LAST),
                        );
                        // apple_rtkit_management_rx_epmap: the system
                        // endpoints.
                        for ep in [EP_CRASHLOG, EP_SYSLOG, EP_IOREPORT] {
                            send(
                                asc,
                                EP_MGMT,
                                with_kind(MGMT_STARTEP, (u64::from(ep) << 32) | STARTEP_FLAG),
                            );
                        }
                    } else {
                        send(
                            asc,
                            EP_MGMT,
                            with_kind(MGMT_EPMAP, (group << 32) | EPMAP_MORE),
                        );
                    }
                }
                (EP_CRASHLOG, CRASHLOG_CRASH) => send(
                    asc,
                    EP_CRASHLOG,
                    with_kind(BUFFER_REQUEST, (BUFFER_PAGES << 44) | CRASHLOG_VA),
                ),
                (EP_SYSLOG, BUFFER_REQUEST) => send(
                    asc,
                    EP_SYSLOG,
                    with_kind(BUFFER_REQUEST, (BUFFER_PAGES << 44) | SYSLOG_VA),
                ),
                (EP_IOREPORT, BUFFER_REQUEST) => send(
                    asc,
                    EP_IOREPORT,
                    with_kind(BUFFER_REQUEST, (BUFFER_PAGES << 44) | IOREPORT_VA),
                ),
                (EP_SYSLOG, SYSLOG_INIT) => {}
                (EP_MGMT, MGMT_SET_IOP_PWR_STATE_ACK) => {
                    assert_eq!(power(msg), PWR_ON);
                    send(
                        asc,
                        EP_MGMT,
                        with_kind(MGMT_SET_AP_PWR_STATE, u64::from(PWR_ON)),
                    );
                }
                (EP_SYSLOG, SYSLOG_LOG) => {
                    syslog = Some(msg & 0xff);
                    send(asc, EP_SYSLOG, msg);
                }
                (EP_MGMT, MGMT_SET_AP_PWR_STATE) => {
                    assert_eq!(power(msg), PWR_ON);
                    done = true;
                }
                other => panic!("the AP does not expect {other:x?}"),
            }
        }
    }
    assert!(done, "RTKit's boot did not finish");
    (endpoints, syslog.expect("a system log entry"))
}

/// The probe of the driver: `RUN`, `Uat::new` (the handoff's magic and
/// the context table), the init data and `Initialize` in the device
/// control ring, RTKit's boot, the two endpoints, the init message and the
/// doorbell. The firmware's syslog index.
fn probe(asc: &mut Asc, memory: &GuestMemory) -> u64 {
    start_cpu(asc);
    let handoff = Handoff::new(memory, REGIONS.handoff);
    // Handoff::init of the AP: its magic, then the firmware's under the
    // lock.
    memory
        .write_obj(MAGIC, GuestAddress(REGIONS.handoff + handoff::MAGIC_AP))
        .unwrap();
    assert_eq!(handoff.read_u64(handoff::MAGIC_FW), MAGIC);
    map_kernel(memory);
    write_init_data(memory, initdata::VER_INFO);
    let wptr = put_device_control(memory, device_control::INITIALIZE);
    let (endpoints, syslog) = boot_rtkit(asc);
    assert_eq!(
        endpoints,
        vec![
            EP_CRASHLOG,
            EP_SYSLOG,
            EP_IOREPORT,
            EP_FIRMWARE,
            EP_DOORBELL
        ]
    );
    for ep in [EP_FIRMWARE, EP_DOORBELL] {
        send(
            asc,
            EP_MGMT,
            with_kind(MGMT_STARTEP, (u64::from(ep) << 32) | STARTEP_FLAG),
        );
    }
    send(
        asc,
        EP_FIRMWARE,
        (MSG_INIT << MSG_SHIFT) | (INIT & ((1 << INIT_DATA_BITS) - 1)),
    );
    send(
        asc,
        EP_DOORBELL,
        (MSG_TX_DOORBELL << MSG_SHIFT) | DOORBELL_DEVCTRL,
    );
    // kick_firmware.
    send(
        asc,
        EP_DOORBELL,
        (MSG_TX_DOORBELL << MSG_SHIFT) | DOORBELL_KICKFW,
    );
    // The firmware took Initialize: the read pointer is the write pointer.
    let st = ring_state(DEVICE_CONTROL);
    assert_eq!(kread32(memory, st + state::READ_PTR), wptr);
    assert_eq!(poll(asc), vec![], "the firmware answers nothing yet");
    syslog
}

#[test]
fn kernel_vas_of_44_bits_are_extended_into_the_upper_half() {
    assert_eq!(kernel_va(KVA & ((1 << 44) - 1)), KVA);
    assert_eq!(kernel_va(SYSLOG_VA), SYSLOG_VA);
    assert_eq!(kernel_va(0x1234_0000), 0x1234_0000);
}

#[test]
fn the_sgx_registers_decode_as_a_g13g_b1_with_one_cluster_of_eight_cores() {
    let mut sgx = Sgx::new();
    let read = |sgx: &mut Sgx, offset| {
        let mut bytes = [0; 4];
        sgx.read(offset, &mut bytes);
        u32::from_le_bytes(bytes)
    };
    let version = read(&mut sgx, regs::ID_VERSION);
    // regs.rs: generation 4 is G13, variant 2 is G, revision 0x11 is B1.
    assert_eq!((version >> 24) & 0xff, 4);
    assert_eq!((version >> 16) & 0xff, 2);
    assert_eq!((version >> 8) & 0xff, 0x11);
    let counts = read(&mut sgx, regs::ID_COUNTS_1);
    let clusters = (read(&mut sgx, regs::ID_CLUSTERS) >> 12) & 0xff;
    let cores = counts & 0xff;
    // hw/t8103.rs: one cluster, at most 8 cores, 8 fragment units, 4 GPs.
    assert_eq!((clusters, cores, (counts >> 8) & 0xff), (1, 8, 8));
    assert_eq!((read(&mut sgx, regs::ID_COUNTS_2) >> 16) & 0xff, 4);
    // The masks hold exactly the cores of the cluster: nothing is left
    // over after the driver shifts them out.
    let masks = [
        read(&mut sgx, regs::CORE_MASK_0),
        read(&mut sgx, regs::CORE_MASK_1),
    ];
    assert_eq!(masks[0] & ((1 << cores) - 1), 0xff);
    assert_eq!(masks[0] >> cores, 0);
    assert_eq!(masks[1], 0);
    // No fault, read as 64 bits.
    let mut fault = [0xffu8; 8];
    sgx.read(regs::FAULT_INFO, &mut fault);
    assert_eq!(u64::from_le_bytes(fault), 0);
    // Anything else reads 0.
    assert_eq!(read(&mut sgx, 0x1234), 0);
}

#[test]
fn the_uat_walk_finds_kernel_pages_and_says_why_others_are_not() {
    let memory = memory();
    let vm = KernelVm::new(memory.clone(), REGIONS.ttbs);
    assert_eq!(vm.translate(KVA), Err(Fault::NoTable));
    map_kernel(&memory);
    assert_eq!(vm.translate(KVA + 0x4123), Ok(BACKING + 0x4123));
    assert_eq!(
        vm.translate(KVA + PAGES * uat::PAGE),
        Err(Fault::NotMapped(0))
    );
    assert_eq!(vm.translate(KVA + (1 << 25)), Err(Fault::NotMapped(1)));
    assert_eq!(
        vm.translate(0xffff_ff80_0000_0000),
        Err(Fault::NotMapped(2))
    );
    assert_eq!(vm.translate(0x10_0000), Err(Fault::NotKernel));
    // An entry that names a page outside RAM is a fault when it is read,
    // never a host access.
    memory
        .write_obj(0x1_0000_0000u64 | 3, GuestAddress(L0 + PAGES * 8))
        .unwrap();
    let va = KVA + PAGES * uat::PAGE;
    assert_eq!(vm.translate(va), Ok(0x1_0000_0000));
    assert_eq!(vm.read_u32(va), Err(Fault::NotRam(0x1_0000_0000)));
    // A read across two pages takes each from its own.
    memory
        .write_obj(0xaabb_ccddu32, GuestAddress(BACKING + uat::PAGE - 2))
        .unwrap();
    memory
        .write_obj(0x1122u16, GuestAddress(BACKING + uat::PAGE))
        .unwrap();
    assert_eq!(vm.read_u32(KVA + uat::PAGE - 2), Ok(0x1122_ccdd));
}

#[test]
fn the_firmware_takes_the_handoff_lock_only_when_the_ap_gives_it() {
    let memory = memory();
    let handoff = Handoff::new(&memory, REGIONS.handoff);
    let at = |offset| GuestAddress(REGIONS.handoff + offset);
    // Free: the firmware takes it and gives the turn to the AP after.
    assert!(handoff.try_lock());
    assert_eq!(memory.read_obj::<u8>(at(handoff::LOCK_FW)).unwrap(), 1);
    handoff.unlock();
    assert_eq!(memory.read_obj::<u8>(at(handoff::LOCK_FW)).unwrap(), 0);
    assert_eq!(memory.read_obj::<u32>(at(handoff::TURN)).unwrap(), 0);
    // The AP holds it with the turn its own: the firmware steps back and
    // writes nothing.
    memory.write_obj(1u8, at(handoff::LOCK_AP)).unwrap();
    assert!(!handoff.write_magic(MAGIC));
    assert_eq!(memory.read_obj::<u8>(at(handoff::LOCK_FW)).unwrap(), 0);
    assert_eq!(handoff.read_u64(handoff::MAGIC_FW), 0);
    // The AP holds it and gave the turn to the firmware (its unlock sets
    // 1): the firmware still waits for its lock to drop.
    memory.write_obj(1u32, at(handoff::TURN)).unwrap();
    assert!(!handoff.try_lock());
    assert_eq!(memory.read_obj::<u8>(at(handoff::LOCK_FW)).unwrap(), 0);
    // The AP unlocks: the magic goes in.
    memory.write_obj(0u8, at(handoff::LOCK_AP)).unwrap();
    assert!(handoff.write_magic(MAGIC));
    assert_eq!(handoff.read_u64(handoff::MAGIC_FW), MAGIC);
}

/// The two sides of the lock at once, the AP's as `Handoff::lock` and
/// `unlock` of `mmu.rs` are written: each increments a word of the handoff
/// that the other also increments, without an atomic, under the lock.
/// Every increment survives.
#[test]
fn the_handoff_lock_excludes_the_ap_and_the_firmware_from_each_other() {
    const ROUNDS: u64 = 20_000;
    let memory = memory();
    let word = GuestAddress(REGIONS.handoff + handoff::UNK3);
    let ap = {
        let memory = memory.clone();
        std::thread::spawn(move || {
            let at = |offset| GuestAddress(REGIONS.handoff + offset);
            let load8 = |offset| memory.load::<u8>(at(offset), Ordering::SeqCst).unwrap();
            let load32 = |offset| memory.load::<u32>(at(offset), Ordering::SeqCst).unwrap();
            let store8 =
                |offset, value: u8| memory.store(value, at(offset), Ordering::SeqCst).unwrap();
            for _ in 0..ROUNDS {
                // Handoff::lock.
                store8(handoff::LOCK_AP, 1);
                std::sync::atomic::fence(Ordering::SeqCst);
                while load8(handoff::LOCK_FW) != 0 {
                    if load32(handoff::TURN) != 0 {
                        store8(handoff::LOCK_AP, 0);
                        while load32(handoff::TURN) != 0 {
                            std::hint::spin_loop();
                        }
                        store8(handoff::LOCK_AP, 1);
                        std::sync::atomic::fence(Ordering::SeqCst);
                    }
                }
                std::sync::atomic::fence(Ordering::Acquire);
                let value: u64 = memory.read_obj(word).unwrap();
                memory.write_obj(value + 1, word).unwrap();
                // Handoff::unlock.
                memory
                    .store(1u32, at(handoff::TURN), Ordering::SeqCst)
                    .unwrap();
                store8(handoff::LOCK_AP, 0);
            }
        })
    };
    let handoff = Handoff::new(&memory, REGIONS.handoff);
    let mut done = 0;
    while done < ROUNDS {
        if !handoff.try_lock() {
            continue;
        }
        let value: u64 = memory.read_obj(word).unwrap();
        memory.write_obj(value + 1, word).unwrap();
        handoff.unlock();
        done += 1;
    }
    ap.join().unwrap();
    assert_eq!(memory.read_obj::<u64>(word).unwrap(), 2 * ROUNDS);
}

/// A renderer that counts the calls that prepare it.
struct Prepared(Arc<std::sync::atomic::AtomicUsize>);

impl queue::Renderer for Prepared {
    fn run(&mut self, _: &queue::Job, _: &mut UserVm) -> Result<(), queue::RenderError> {
        Ok(())
    }

    fn prepare(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

/// Card #2980: the renderer hears of the driver's `Initialize`, before any
/// job, and of nothing before it.
#[test]
fn initialize_prepares_the_renderer_before_the_first_job() {
    let memory = memory();
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let firmware = Firmware::new("apple/agx-test", memory.clone(), REGIONS)
        .with_renderer(Box::new(Prepared(calls.clone())));
    let mut asc = gpu_of(&memory, firmware);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    probe(&mut asc, &memory);
    let firmware = asc.agx_function().unwrap();
    assert!(firmware.state().initialized);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[test]
fn the_driver_probes_the_firmware_to_initialize_through_the_registers_alone() {
    let memory = memory();
    let mut asc = gpu(&memory);
    // Before RUN the firmware is not in the handoff.
    let handoff = Handoff::new(&memory, REGIONS.handoff);
    assert_eq!(handoff.read_u64(handoff::MAGIC_FW), 0);
    let syslog = probe(&mut asc, &memory);
    // The system log's entry is in the buffer the driver mapped in the
    // kernel's half.
    let entry = phys(SYSLOG_VA) + syslog * (0x20 + SYSLOG_MSG_SIZE);
    let mut text = [0u8; 28];
    memory
        .read_slice(&mut text, GuestAddress(entry + 0x20))
        .unwrap();
    assert_eq!(&text, b"the GPU firmware is on (1)\0\0");
    let firmware = asc.agx_function().unwrap();
    assert!(firmware.state().initialized);
    let init = firmware.state().init.clone().unwrap();
    assert_eq!(init.address, INIT);
    assert_eq!(init.runtime_pointers, RUNTIME);
    assert_eq!(init.globals, GLOBALS);
    assert_eq!(init.fw_status, FW_STATUS);
    assert_eq!(init.pipes.len(), 4);
    for (set, rings) in init.pipes.iter().enumerate() {
        for (pipe, ring) in rings.iter().enumerate() {
            let n = set * 3 + pipe;
            assert_eq!(
                (ring.state, ring.ring, ring.count),
                (ring_state(n), ring_messages(n), 0x100)
            );
        }
    }
    let n = DEVICE_CONTROL;
    assert_eq!(init.device_control.state, ring_state(n));
    assert_eq!(init.event.ring, ring_messages(n + 1));
    assert_eq!(init.fw_log.ring, ring_messages(n + 2));
    assert_eq!(init.ktrace.count, 0x200);
    assert_eq!(init.stats.ring, ring_messages(n + 4));
    assert_eq!(init.fwctl.state, ring_state(n + 5));
    assert_eq!(init.buffer_mgr_ctl_gpu, 0x1234_0000);
    assert_eq!(init.buffer_mgr_ctl_fw, KVA + 0xd_0000);
    // A later message on the channel (DestroyContext as a cache flush) is
    // taken too, so the driver's wait_for returns.
    let wptr = put_device_control(&memory, device_control::DESTROY_CONTEXT);
    send(
        &mut asc,
        EP_DOORBELL,
        (MSG_TX_DOORBELL << MSG_SHIFT) | DOORBELL_DEVCTRL,
    );
    assert_eq!(
        kread32(&memory, ring_state(DEVICE_CONTROL) + state::READ_PTR),
        wptr
    );
}

/// G87 (card #2958): the driver's request to sleep, a word of the globals,
/// is there until the firmware sleeps, which is at the IOP's power state
/// and not at the AP's. The offset is ours, measured on the model.
#[test]
fn the_firmware_answers_the_request_to_sleep_when_it_sleeps() {
    for state in [PWR_IDLE, PWR_SLEEP] {
        let memory = memory();
        let mut asc = gpu(&memory);
        probe(&mut asc, &memory);
        let request = GLOBALS + initdata::globals::SLEEP_REQUEST;
        let beside = [0x11u32, 1, 0x22].map(u32::to_le_bytes).concat();
        kwrite(&memory, request - 4, &beside);
        let power = |kind, state| (EP_MGMT, with_kind(kind, u64::from(state)));
        let (ep, msg) = power(MGMT_SET_AP_PWR_STATE, PWR_IDLE);
        send(&mut asc, ep, msg);
        assert_eq!(poll(&mut asc), [power(MGMT_SET_AP_PWR_STATE, PWR_IDLE)]);
        assert_eq!(kread32(&memory, request), 1, "the firmware is still on");
        let (ep, msg) = power(MGMT_SET_IOP_PWR_STATE, state);
        send(&mut asc, ep, msg);
        assert_eq!(poll(&mut asc), [power(MGMT_SET_IOP_PWR_STATE_ACK, state)]);
        assert_eq!(kread32(&memory, request), 0);
        assert_eq!(kread32(&memory, request - 4), 0x11);
        assert_eq!(kread32(&memory, request + 4), 0x22);
    }
}

/// R5: RTKit's shutdown (the AP quiesced, the IOP asleep) and a wake start
/// the conversation again, and a new init message is read again. A stop
/// of the CPU forgets everything, and the next `RUN` writes the magic
/// number again.
#[test]
fn rtkit_shutdown_and_restart_and_a_stop_of_the_cpu_bring_the_firmware_back() {
    let memory = memory();
    let mut asc = gpu(&memory);
    probe(&mut asc, &memory);
    // apple_rtkit_shutdown.
    send(
        &mut asc,
        EP_MGMT,
        with_kind(MGMT_SET_AP_PWR_STATE, u64::from(PWR_QUIESCED)),
    );
    assert_eq!(
        poll(&mut asc),
        vec![(
            EP_MGMT,
            with_kind(MGMT_SET_AP_PWR_STATE, u64::from(PWR_QUIESCED))
        )]
    );
    send(
        &mut asc,
        EP_MGMT,
        with_kind(MGMT_SET_IOP_PWR_STATE, u64::from(PWR_SLEEP)),
    );
    assert_eq!(
        poll(&mut asc),
        vec![(
            EP_MGMT,
            with_kind(MGMT_SET_IOP_PWR_STATE_ACK, u64::from(PWR_SLEEP))
        )]
    );
    // apple_rtkit_wake: the coprocessor starts again with HELLO.
    send(
        &mut asc,
        EP_MGMT,
        with_kind(MGMT_SET_IOP_PWR_STATE, u64::from(PWR_INIT)),
    );
    let (endpoints, _) = boot_rtkit(&mut asc);
    assert!(endpoints.contains(&EP_FIRMWARE) && endpoints.contains(&EP_DOORBELL));
    for ep in [EP_FIRMWARE, EP_DOORBELL] {
        send(
            &mut asc,
            EP_MGMT,
            with_kind(MGMT_STARTEP, (u64::from(ep) << 32) | STARTEP_FLAG),
        );
    }
    send(
        &mut asc,
        EP_FIRMWARE,
        (MSG_INIT << MSG_SHIFT) | (INIT & ((1 << INIT_DATA_BITS) - 1)),
    );
    // The order of T2's client: the ring is empty at the init message.
    assert!(!asc.agx_function().unwrap().state().initialized);
    let wptr = put_device_control(&memory, device_control::INITIALIZE);
    send(
        &mut asc,
        EP_DOORBELL,
        (MSG_TX_DOORBELL << MSG_SHIFT) | DOORBELL_DEVCTRL,
    );
    assert!(asc.agx_function().unwrap().state().initialized);
    assert_eq!(
        kread32(&memory, ring_state(DEVICE_CONTROL) + state::READ_PTR),
        wptr
    );
    // A stop of the CPU: the firmware forgets, and its next RUN says it is
    // there again.
    asc.write(asc::CPU_CTRL, &0u32.to_le_bytes());
    assert_eq!(
        asc.agx_function().unwrap().state(),
        &FirmwareState::default()
    );
    memory
        .write_obj(0u64, GuestAddress(REGIONS.handoff + handoff::MAGIC_FW))
        .unwrap();
    start_cpu(&mut asc);
    let handoff = Handoff::new(&memory, REGIONS.handoff);
    assert_eq!(handoff.read_u64(handoff::MAGIC_FW), MAGIC);
    assert_eq!(
        poll(&mut asc),
        vec![(EP_MGMT, with_kind(MGMT_HELLO, 11 | (12 << 16)))]
    );
}

/// A `RUN` while the AP holds the handoff lock: the magic number waits,
/// and goes in at the firmware's next look once the AP lets go.
#[test]
fn the_magic_number_waits_for_the_lock_the_ap_holds() {
    let memory = memory();
    let mut asc = gpu(&memory);
    memory
        .write_obj(1u8, GuestAddress(REGIONS.handoff + handoff::LOCK_AP))
        .unwrap();
    start_cpu(&mut asc);
    let handoff = Handoff::new(&memory, REGIONS.handoff);
    assert_eq!(handoff.read_u64(handoff::MAGIC_FW), 0);
    assert!(asc.agx_function().unwrap().state().magic_pending);
    memory
        .write_obj(0u8, GuestAddress(REGIONS.handoff + handoff::LOCK_AP))
        .unwrap();
    // The AP's next look at the mailbox.
    let _ = poll(&mut asc);
    assert_eq!(handoff.read_u64(handoff::MAGIC_FW), MAGIC);
    assert!(!asc.agx_function().unwrap().state().magic_pending);
}

/// GD8: init data of another firmware version is refused, and a doorbell
/// before any init data moves nothing.
#[test]
fn init_data_of_another_version_is_refused_and_an_early_doorbell_does_nothing() {
    let memory = memory();
    let mut asc = gpu(&memory);
    start_cpu(&mut asc);
    map_kernel(&memory);
    // G13 at 12.3 has no version words: the runtime pointers come first.
    write_init_data(&memory, [0, 0, 0, 0]);
    let wptr = put_device_control(&memory, device_control::INITIALIZE);
    boot_rtkit(&mut asc);
    for ep in [EP_FIRMWARE, EP_DOORBELL] {
        send(
            &mut asc,
            EP_MGMT,
            with_kind(MGMT_STARTEP, (u64::from(ep) << 32) | STARTEP_FLAG),
        );
    }
    send(
        &mut asc,
        EP_DOORBELL,
        (MSG_TX_DOORBELL << MSG_SHIFT) | DOORBELL_DEVCTRL,
    );
    send(
        &mut asc,
        EP_FIRMWARE,
        (MSG_INIT << MSG_SHIFT) | (INIT & ((1 << INIT_DATA_BITS) - 1)),
    );
    send(
        &mut asc,
        EP_DOORBELL,
        (MSG_TX_DOORBELL << MSG_SHIFT) | DOORBELL_DEVCTRL,
    );
    let firmware = asc.agx_function().unwrap();
    assert_eq!(firmware.state().init, None);
    assert!(!firmware.state().initialized);
    assert_ne!(wptr, 0);
    assert_eq!(
        kread32(&memory, ring_state(DEVICE_CONTROL) + state::READ_PTR),
        0
    );
    // The reader says why.
    let vm = KernelVm::new(memory.clone(), REGIONS.ttbs);
    let refusal = initdata::read(&vm, INIT, initdata::Version::V13_5)
        .unwrap_err()
        .to_string();
    assert!(refusal.contains("not G13 at 13.5"), "{refusal}");
    // A pointer that does not map is named.
    write_init_data(&memory, initdata::VER_INFO);
    kwrite(&memory, RUNTIME, &(KVA + PAGES * uat::PAGE).to_le_bytes());
    let refusal = initdata::read(&vm, INIT, initdata::Version::V13_5)
        .unwrap_err()
        .to_string();
    assert!(refusal.starts_with("a pipe channel"), "{refusal}");
}

#[test]
fn a_snapshot_keeps_the_init_data_and_a_reset_stops_the_firmware() {
    let memory = memory();
    let mut asc = gpu(&memory);
    probe(&mut asc, &memory);
    let state = asc.save_state().unwrap();
    let mut other = gpu(&memory);
    other.restore_state(&state).unwrap();
    assert!(other.running());
    assert_eq!(
        other.agx_function().unwrap().state(),
        asc.agx_function().unwrap().state()
    );
    // The section of another coprocessor is refused.
    let mut test = Asc::test_coprocessor("apple/asc-agx-test", Arc::new(|_, _: &[u8]| true));
    assert!(test.restore_state(&state).is_err());
    asc.reset().unwrap();
    assert!(!asc.running());
    assert_eq!(
        asc.agx_function().unwrap().state(),
        &FirmwareState::default()
    );
}

/// The GPU of a boot of `release`, or of one that names none, with the init
/// data of 27.3.1 written and RTKit up.
fn gpu_of_release(memory: &GuestMemory, release: Option<&str>) -> Asc {
    let mut firmware = Firmware::new("apple/agx-test", memory.clone(), REGIONS);
    if let Some(release) = release {
        firmware = firmware.with_release(release);
    }
    let mut asc = gpu_of(memory, firmware);
    start_cpu(&mut asc);
    map_kernel(memory);
    write_init_data_27(memory);
    boot_rtkit(&mut asc);
    for ep in [EP_FIRMWARE, EP_DOORBELL] {
        send(
            &mut asc,
            EP_MGMT,
            with_kind(MGMT_STARTEP, (u64::from(ep) << 32) | STARTEP_FLAG),
        );
    }
    asc
}

/// Card #3261 (P3, a made-up init data with made-up version words): the model
/// takes no words but its own with the interface of 13.5, which a boot has
/// that names no release, and refuses a release that it has no table of by
/// its name.
#[test]
fn other_version_words_and_an_unknown_release_are_refused() {
    let init = (MSG_INIT << MSG_SHIFT) | (INIT & ((1 << INIT_DATA_BITS) - 1));
    for release in [None, Some("13.5"), Some("99.0")] {
        let memory = memory();
        let mut asc = gpu_of_release(&memory, release);
        send(&mut asc, EP_FIRMWARE, init);
        let firmware = asc.agx_function().unwrap();
        assert_eq!(firmware.state().init, None, "{release:?}");
        let refusal = firmware.read_init(INIT).unwrap_err();
        let why = match release {
            Some("99.0") => "no GPU firmware interface of macOS 99.0",
            _ => "not G13 at 13.5",
        };
        assert!(refusal.contains(why), "{refusal}");
    }
}

/// Card #3261, G1560 (P3, a made-up init data): the release of the boot set
/// chooses the interface. The init data of 27.3.1 gives its channels, its
/// `Initialize` has another number, and the number of 13.5 initializes
/// nothing there.
#[test]
fn the_release_chooses_the_interface_of_27_3_1() {
    let memory = memory();
    let mut asc = gpu_of_release(&memory, Some("27.3.1"));
    let table = initdata::Version::V27_3.table();
    assert_ne!(table.initialize, device_control::INITIALIZE);
    put_device_control_27(&memory, [device_control::INITIALIZE, 0, 0]);
    send(
        &mut asc,
        EP_FIRMWARE,
        (MSG_INIT << MSG_SHIFT) | (INIT & ((1 << INIT_DATA_BITS) - 1)),
    );
    let state = asc.agx_function().unwrap().state().clone();
    assert!(!state.initialized);
    let init = state.init.unwrap();
    assert_eq!(init.version, initdata::Version::V27_3);
    // The model does not know the version words, and one line says that it
    // does not compare them.
    let logged = |asc: &mut Asc, words: &str| {
        let lines = &asc.agx_function().unwrap().logged;
        lines.iter().filter(|line| line.contains(words)).count()
    };
    assert_eq!(logged(&mut asc, "are not compared"), 1);
    assert_eq!((init.fw_status, init.fwctl.state), (fuzzing::FW_STATUS, 0));
    assert_eq!(init.pipes[3][2].state, ring_state(11));
    assert_eq!(init.pipes[3][2].ring, ring_messages(11));
    assert_eq!(init.device_control.ring, ring_messages(DEVICE_CONTROL));
    assert_eq!(init.event.ring, ring_messages(DEVICE_CONTROL + 1));
    assert_eq!(init.stats.state, ring_state(DEVICE_CONTROL + 4));

    // G1562: the doorbell of a channel has another type, the messages lie
    // 0x40 apart, and the firmware takes the one that 60 s without work
    // bring, for the driver waits for that.
    let read = ring_state(DEVICE_CONTROL) + state::READ_PTR;
    assert_eq!(kread32(&memory, read), 1);
    put_device_control_27(&memory, [table.initialize, 0, 0]);
    let wptr = put_device_control_27(&memory, [0x1a, 0, 1]);
    let doorbell = |kind: u64| (kind << MSG_SHIFT) | DOORBELL_DEVCTRL;
    send(&mut asc, EP_DOORBELL, doorbell(MSG_TX_DOORBELL));
    assert_eq!(kread32(&memory, read), 1);
    send(&mut asc, EP_DOORBELL, doorbell(0x84));
    assert!(asc.agx_function().unwrap().state().initialized);
    assert_eq!(kread32(&memory, read), wptr);

    // State words that lie apart are not what the model reads.
    let at = RUNTIME + table.pipes + 8;
    kwrite(&memory, at, &(ring_state(0) + 0x18).to_le_bytes());
    let vm = KernelVm::new(memory.clone(), REGIONS.ttbs);
    let refusal = initdata::read(&vm, INIT, initdata::Version::V27_3)
        .unwrap_err()
        .to_string();
    assert!(
        refusal.starts_with("a pipe channel is a channel whose"),
        "{refusal}"
    );
}

/// Card YC4, stop G5 (P3, a made-up ring): Apple's driver of 13.5 puts
/// `Initialize` into the ring before the init message and rings no
/// doorbell. The firmware takes it with the init message.
#[test]
fn initialize_in_the_ring_before_the_init_message_is_taken_without_a_doorbell() {
    let memory = memory();
    let mut asc = gpu(&memory);
    start_cpu(&mut asc);
    map_kernel(&memory);
    write_init_data(&memory, initdata::VER_INFO);
    boot_rtkit(&mut asc);
    for ep in [EP_FIRMWARE, EP_DOORBELL] {
        send(
            &mut asc,
            EP_MGMT,
            with_kind(MGMT_STARTEP, (u64::from(ep) << 32) | STARTEP_FLAG),
        );
    }
    let wptr = put_device_control(&memory, device_control::INITIALIZE);
    assert!(!asc.agx_function().unwrap().state().initialized);
    send(
        &mut asc,
        EP_FIRMWARE,
        (MSG_INIT << MSG_SHIFT) | (INIT & ((1 << INIT_DATA_BITS) - 1)),
    );
    assert!(asc.agx_function().unwrap().state().initialized);
    assert_eq!(
        kread32(&memory, ring_state(DEVICE_CONTROL) + state::READ_PTR),
        wptr
    );
}

/// Card YC4 (P3, a made-up ring): the message that Apple's driver of 13.5
/// sends after `Initialize` is consumed, changes nothing, and is named as
/// taken, not as a message that the driver does not send.
#[test]
fn the_message_after_initialize_is_taken_with_no_effect() {
    let memory = memory();
    let mut asc = gpu(&memory);
    probe(&mut asc, &memory);
    let before = asc.agx_function().unwrap().state().clone();
    let wptr = put_device_control(&memory, device_control::AFTER_INITIALIZE);
    send(
        &mut asc,
        EP_DOORBELL,
        (MSG_TX_DOORBELL << MSG_SHIFT) | DOORBELL_DEVCTRL,
    );
    assert_eq!(
        kread32(&memory, ring_state(DEVICE_CONTROL) + state::READ_PTR),
        wptr
    );
    let firmware = asc.agx_function().unwrap();
    assert_eq!(firmware.state(), &before);
    assert!(
        firmware
            .logged
            .iter()
            .any(|line| line.starts_with("device control 0x1f is taken"))
    );
    assert!(
        !firmware
            .logged
            .iter()
            .any(|line| line.contains("does not send"))
    );
}

/// The table of offsets against the sizes the driver asserts and the
/// fields whose names give their offset.
#[test]
fn the_offsets_of_g13_at_13_5_match_the_sizes_the_driver_asserts() {
    assert_eq!(device_control::SIZE, 0x30);
    assert_eq!(initdata::event::SIZE, 0x38);
    assert_eq!(device_control::TYPES, 27);
    assert_eq!(runtime::DEVICE_CONTROL, 0xc0);
    assert_eq!(runtime::UNK_160, 0x160);
    assert_eq!(runtime::HWDATA_A, 0x188);
    assert_eq!(runtime::FWLOG_BUF, 0x1b0);
    assert_eq!(runtime::UNK_1D0, 0x1d0);
    assert_eq!(runtime::BUFFER_MGR_CTL_GPU_ADDR, 0x214);
    assert_eq!(initdata::init::HOST_MAPPED_FW_ALLOCATIONS, 0xa8);
    assert_eq!(initdata::fw_status::HALTED, 0x20);
    assert_eq!(state::SIZE, 0x30);
    assert_eq!(
        handoff::FLUSH + handoff::FLUSH_SLOTS * handoff::FLUSH_SIZE,
        0x638
    );
    assert_eq!(handoff::SIZE, 0x648);
}

// Card GZ3: the job path, as a script in the order of the driver.

use super::fuzzing::{self, Scene};
use super::queue::{Fragment, Job, RenderError, Renderer, pipe};
use crate::apple::agx::uat::UserVm;

/// A renderer that draws nothing and keeps what it was given.
#[derive(Clone, Default)]
struct Seen(Arc<Mutex<Vec<Job>>>);

impl Renderer for Seen {
    fn run(&mut self, job: &Job, users: &mut UserVm) -> Result<(), RenderError> {
        self.0.lock().unwrap().push(job.clone());
        super::queue::check_mapped(job, users)?;
        // As a write-back does, the attachments' pages are looked up
        // through the cache; one that does not map is no fault (card
        // #2867).
        for (va, _) in &job.attachments {
            let _ = users.translate(job.vm_slot, *va);
        }
        Ok(())
    }
}

/// The GPU with a clock that counts 1000 ns at each look, and a renderer
/// that keeps its jobs; probed to `Initialize`, with the render job of
/// [`Scene`] written and not kicked.
fn gpu_with_job() -> (Asc, Scene, Seen) {
    let seen = Seen::default();
    let ticks = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let clock: Clock = Arc::new(move || ticks.fetch_add(1000, Ordering::SeqCst) + 1000);
    let (asc, scene) = gpu_with(Box::new(seen.clone()), clock);
    (asc, scene, seen)
}

/// The GPU with `renderer` and `clock`, probed to `Initialize`, with the
/// render job of [`Scene`] written and not kicked.
fn gpu_with(renderer: Box<dyn Renderer>, clock: Clock) -> (Asc, Scene) {
    let scene = Scene::empty();
    // The scene's layout is the probe's.
    assert_eq!(
        (
            fuzzing::KVA,
            fuzzing::BACKING,
            fuzzing::TTBS,
            fuzzing::HANDOFF
        ),
        (KVA, BACKING, REGIONS.ttbs, REGIONS.handoff)
    );
    assert_eq!(
        (fuzzing::ring_state(3), fuzzing::ring_messages(3)),
        (ring_state(3), ring_messages(3))
    );
    let firmware = Firmware::new("apple/agx-test", scene.memory.clone(), REGIONS)
        .with_renderer(renderer)
        .with_clock(clock);
    let mut asc = Asc::agx(
        "apple/asc-agx-test",
        firmware,
        Firmware::dma(scene.memory.clone(), REGIONS),
    );
    let lines: [Arc<Line>; 4] = Default::default();
    asc.mailbox()
        .set_irqs(lines.map(|line| line as Arc<dyn IrqLine>));
    probe(&mut asc, &scene.memory);
    scene.map_user();
    scene.write_render_job();
    (asc, scene)
}

fn doorbell(asc: &mut Asc, which: u64) {
    send(asc, EP_DOORBELL, (MSG_TX_DOORBELL << MSG_SHIFT) | which);
}

const RX_DOORBELL: (u8, u64) = (EP_FIRMWARE, MSG_RX_DOORBELL << MSG_SHIFT);

fn stamp(scene: &Scene, base: u64, slot: u32) -> u32 {
    scene.kread32(base + 4 * u64::from(slot))
}

/// The event message at index `n` of the event channel: its tag and the
/// four words of fired slots.
fn event(scene: &Scene, n: u64) -> (u32, [u32; 4]) {
    let at = fuzzing::ring_messages(fuzzing::EVENT) + n * initdata::event::SIZE;
    let words = [0, 1, 2, 3].map(|w| scene.kread32(at + 4 + 4 * w));
    (scene.kread32(at), words)
}

/// GZ26b2b: the layers of a render are its vertex job's tiling parameter
/// `TA_RENDER_TARGET_MAX`, which the kernel writes `0xe000 | (layers - 1)`
/// for a layered render and `0x8000` for one layer; the fragment job of
/// the render has them from its vertex job.
#[test]
fn the_layers_of_a_render_are_the_vertex_jobs_tiling_parameter() {
    use super::queue::{layers_of, layout};
    assert_eq!(layers_of(0x8000), 1);
    assert_eq!(layers_of(0), 1);
    assert_eq!(layers_of(0xe000), 1);
    assert_eq!(layers_of(0xe002), 3);
    assert_eq!(layers_of(0xe7ff), 2048);
    let (mut asc, scene, seen) = gpu_with_job();
    scene.kwrite32(
        fuzzing::RUN_VERTEX + layout::vertex::JOB_PARAMS1 + layout::vertex::TA_RENDER_TARGET_MAX,
        0xe000 | 5,
    );
    let frag = scene.kick(pipe::FRAGMENT, fuzzing::FRAG_INFO, 2, fuzzing::FRAG_SLOT);
    doorbell(&mut asc, frag);
    let vtx = scene.kick(pipe::VERTEX, fuzzing::VTX_INFO, 2, fuzzing::VTX_SLOT);
    doorbell(&mut asc, vtx);
    assert_eq!(poll(&mut asc), vec![RX_DOORBELL]);
    let jobs = seen.0.lock().unwrap().clone();
    let layers: Vec<(u32, u32)> = jobs.iter().map(|j| (j.pipe, j.layers)).collect();
    assert_eq!(layers, [(pipe::VERTEX, 6), (pipe::FRAGMENT, 6)]);
}

/// P3: one render job of `submit_render`, kicked as `queue/mod.rs` kicks
/// it, the fragment queue first. The fragment queue's barrier waits for
/// the vertex job's firmware stamp, so nothing completes until the vertex
/// queue's doorbell; then both jobs run in order, write their stamps and
/// timestamps and the done pointers, and one `Flag` names both slots with
/// the receive doorbell.
#[test]
fn a_render_job_runs_in_the_order_the_driver_kicks_it_and_completes_both_stamps() {
    use super::queue::queue_info::*;
    let (mut asc, scene, seen) = gpu_with_job();
    let frag = scene.kick(pipe::FRAGMENT, fuzzing::FRAG_INFO, 2, fuzzing::FRAG_SLOT);
    assert_eq!(frag, 1 | 2 << 2);
    doorbell(&mut asc, frag);
    // The pipe message is taken: the read pointer is the write pointer.
    let pipe_state = fuzzing::ring_state(fuzzing::pipe_ring(pipe::FRAGMENT, fuzzing::PRIORITY));
    assert_eq!(scene.kread32(pipe_state), 1);
    // The barrier waits: no stamp, no done pointer, no event.
    assert_eq!(poll(&mut asc), vec![]);
    assert_eq!(scene.kread32(fuzzing::FRAG_RING_STATE + GPU_RPTR), 0);
    assert_eq!(
        stamp(&scene, fuzzing::STAMPS, fuzzing::FRAG_SLOT),
        fuzzing::FRAG_SLOT << 24
    );
    assert!(seen.0.lock().unwrap().is_empty());
    assert_eq!(
        asc.agx_function().unwrap().state().queues.queues.len(),
        1,
        "the fragment queue waits"
    );
    // A kick of the firmware moves nothing either.
    doorbell(&mut asc, DOORBELL_KICKFW);
    assert_eq!(poll(&mut asc), vec![]);

    let vtx = scene.kick(pipe::VERTEX, fuzzing::VTX_INFO, 2, fuzzing::VTX_SLOT);
    doorbell(&mut asc, vtx);
    assert_eq!(poll(&mut asc), vec![RX_DOORBELL]);
    // The jobs in order: the vertex job, then the fragment job its barrier
    // let through, each with its context's addresses.
    let jobs = seen.0.lock().unwrap().clone();
    assert_eq!(
        jobs,
        vec![
            Job {
                pipe: pipe::VERTEX,
                command: fuzzing::RUN_VERTEX,
                vm_slot: fuzzing::VM_SLOT,
                stream: fuzzing::VDM_STREAM,
                usc_base: 0,
                attachments: vec![],
                fragment: None,
                sampler_heap: 0,
                sampler_count: 0,
                layers: 1,
            },
            Job {
                pipe: pipe::FRAGMENT,
                command: fuzzing::RUN_FRAGMENT,
                vm_slot: fuzzing::VM_SLOT,
                stream: fuzzing::VDM_STREAM,
                usc_base: 0,
                attachments: vec![(fuzzing::ATTACHMENT, fuzzing::ATTACHMENT_SIZE)],
                fragment: Some(Fragment {
                    samples: 1,
                    ..Fragment::default()
                }),
                sampler_heap: 0,
                sampler_count: 0,
                layers: 1,
            },
        ]
    );
    // The firmware's stamps (Finalize*) and the driver's (RetireStamp).
    for (slot, value) in [
        (fuzzing::VTX_SLOT, fuzzing::VTX_VALUE),
        (fuzzing::FRAG_SLOT, fuzzing::FRAG_VALUE),
    ] {
        assert_eq!(stamp(&scene, fuzzing::FW_STAMPS, slot), value);
        assert_eq!(stamp(&scene, fuzzing::STAMPS, slot), value);
    }
    // Every command is done, barrier and InitBuffer included.
    for ring_state in [fuzzing::VTX_RING_STATE, fuzzing::FRAG_RING_STATE] {
        assert_eq!(scene.kread32(ring_state + GPU_DONEPTR), 2);
        assert_eq!(scene.kread32(ring_state + GPU_RPTR), 2);
    }
    // One Flag with both slots, and the write pointer past it.
    let event_state = fuzzing::ring_state(fuzzing::EVENT);
    assert_eq!(scene.kread32(event_state + 0x20), 1);
    assert_eq!(
        event(&scene, 0),
        (
            1,
            [1 << fuzzing::VTX_SLOT | 1 << fuzzing::FRAG_SLOT, 0, 0, 0]
        )
    );
    // The timestamps of the fragment job, host time: the kernel's start
    // and end, the user's, and the command time, in the order written.
    let start = scene.kread64(fuzzing::TIMESTAMPS + 0x10);
    let end = scene.kread64(fuzzing::TIMESTAMPS + 0x18);
    assert!(start > 0 && end > start, "{start} {end}");
    assert_eq!(scene.kread64(fuzzing::USER_TIMESTAMPS), start);
    assert_eq!(scene.kread64(fuzzing::USER_TIMESTAMPS + 8), end);
    assert_eq!(scene.kread64(fuzzing::RUN_FRAGMENT + 0x918), start);
    // The firmware bound the job's context for the lower half, and uses
    // none once the jobs are over (card GZ4).
    let handoff = Handoff::new(&scene.memory, REGIONS.handoff);
    assert_eq!(handoff.current_slot(), 0);
    assert_eq!(
        asc.agx_function()
            .unwrap()
            .users()
            .bound()
            .map(|(slot, _)| slot),
        Some(fuzzing::VM_SLOT)
    );
    assert!(asc.agx_function().unwrap().state().queues.queues.is_empty());
    assert_eq!(asc.agx_function().unwrap().state().queues.fired, [0; 4]);
    assert_eq!(asc.agx_function().unwrap().state().queues.jobs, [1, 1, 0]);
}

/// GP-a step 5: a flush request of the bound context drops the cached
/// translations of its range and says so in the slot; the kernel's slot
/// 64 is answered too; a `DestroyContext` drops them all.
#[test]
fn flush_requests_drop_the_translations_of_their_range_and_are_answered() {
    let (mut asc, scene, _) = gpu_with_job();
    doorbell(
        &mut asc,
        scene.kick(pipe::FRAGMENT, fuzzing::FRAG_INFO, 2, fuzzing::FRAG_SLOT),
    );
    doorbell(
        &mut asc,
        scene.kick(pipe::VERTEX, fuzzing::VTX_INFO, 2, fuzzing::VTX_SLOT),
    );
    let cached = |asc: &mut Asc| asc.agx_function().unwrap().users().cached();
    // The start of each job drops the cache (GZ27c): the last job's page,
    // the attachment's, is left.
    assert_eq!(cached(&mut asc), 1);
    // A flush of another range of the context leaves it, and is answered.
    scene.request_flush(fuzzing::VM_SLOT, fuzzing::VDM_STREAM, 1);
    send(&mut asc, EP_DOORBELL, MSG_FWCTL << MSG_SHIFT);
    assert_eq!(
        scene.flush_state(fuzzing::VM_SLOT),
        uat::handoff::FLUSH_DONE
    );
    assert_eq!(cached(&mut asc), 1);
    // A flush of another context leaves the cache, and is answered.
    scene.request_flush(7, fuzzing::ATTACHMENT, 1);
    scene.request_flush(64, KVA, 4);
    send(&mut asc, EP_DOORBELL, MSG_FWCTL << MSG_SHIFT);
    assert_eq!(scene.flush_state(7), uat::handoff::FLUSH_DONE);
    assert_eq!(scene.flush_state(64), uat::handoff::FLUSH_DONE);
    assert_eq!(cached(&mut asc), 1);
    // A flush of its range drops it.
    scene.request_flush(fuzzing::VM_SLOT, fuzzing::ATTACHMENT, 1);
    send(&mut asc, EP_DOORBELL, MSG_FWCTL << MSG_SHIFT);
    assert_eq!(
        scene.flush_state(fuzzing::VM_SLOT),
        uat::handoff::FLUSH_DONE
    );
    assert_eq!(cached(&mut asc), 0);
    let fwctl = fuzzing::ring_state(fuzzing::FWCTL);
    assert_eq!(scene.kread32(fwctl), scene.kread32(fwctl + 0x10));
    // DestroyContext, also the driver's cache flush.
    let wptr = put_device_control(&scene.memory, device_control::DESTROY_CONTEXT);
    doorbell(&mut asc, DOORBELL_DEVCTRL);
    assert_eq!(
        kread32(&scene.memory, ring_state(DEVICE_CONTROL) + state::READ_PTR),
        wptr
    );
    assert_eq!(cached(&mut asc), 0);
}

/// Within a job the translations follow the tables only through a flush:
/// a remapped page reads the old one until the driver flushes it, then the
/// new one.
#[test]
fn a_user_translation_changes_only_after_its_flush() {
    let scene = Scene::new();
    let mut users = UserVm::new(scene.memory.clone(), REGIONS.ttbs);
    let va = fuzzing::ATTACHMENT + 0x10;
    let before = users.translate(fuzzing::VM_SLOT, va).unwrap();
    assert_eq!(before, fuzzing::user_phys(va));
    let entry = super::fuzzing::USER_L0 + 8;
    scene
        .memory
        .write_obj((RAM + 0x80_0000) | 3, GuestAddress(entry))
        .unwrap();
    assert_eq!(users.translate(fuzzing::VM_SLOT, va), Ok(before));
    users.flush(fuzzing::VM_SLOT, fuzzing::ATTACHMENT, uat::PAGE);
    assert_eq!(users.translate(fuzzing::VM_SLOT, va), Ok(RAM + 0x80_0010));
    // Bounds: the upper half, slot 0 and a slot with no table.
    assert_eq!(
        users.translate(fuzzing::VM_SLOT, 1 << 39),
        Err(Fault::NotUser)
    );
    assert_eq!(users.translate(0, va), Err(Fault::NotUser));
    assert_eq!(users.translate(2, va), Err(Fault::NoTable));
    assert_eq!(users.translate(64, va), Err(Fault::NotUser));
}

/// GZ27c: the start of a job drops every translation, so a page that
/// the kernel remapped between two jobs (a sparse bind, which the kernel
/// invalidates by `tlbi` and not by a flush request) is read through its
/// new mapping by the next job.
#[test]
fn a_user_translation_changes_at_the_next_job() {
    let scene = Scene::new();
    let mut users = UserVm::new(scene.memory.clone(), REGIONS.ttbs);
    let va = fuzzing::ATTACHMENT + 0x10;
    users.begin_job(fuzzing::VM_SLOT).unwrap();
    let before = users.translate(fuzzing::VM_SLOT, va).unwrap();
    assert_eq!(before, fuzzing::user_phys(va));
    let entry = super::fuzzing::USER_L0 + 8;
    scene
        .memory
        .write_obj((RAM + 0x80_0000) | 3, GuestAddress(entry))
        .unwrap();
    assert_eq!(users.translate(fuzzing::VM_SLOT, va), Ok(before));
    users.begin_job(fuzzing::VM_SLOT).unwrap();
    assert_eq!(users.cached(), 0);
    assert_eq!(users.translate(fuzzing::VM_SLOT, va), Ok(RAM + 0x80_0010));
    assert_eq!(users.bound().map(|(slot, _)| slot), Some(fuzzing::VM_SLOT));
    assert_eq!(users.begin_job(0), Err(Fault::NotUser));
}

/// GZ27b: the write-back of an attachment page by page. A span whose last
/// pages no table maps (a sparse image whose unbound pages the driver left
/// unmapped) writes its mapped pages and drops the rest, where a plain
/// write fails; a fault other than a missing page still ends it.
#[test]
fn a_write_back_drops_the_pages_that_are_not_mapped() {
    let scene = Scene::new();
    let mut users = UserVm::new(scene.memory.clone(), REGIONS.ttbs);
    let page = uat::PAGE as usize;
    let va = UNMAPPED - 2 * uat::PAGE + 0x100;
    let span: Vec<u8> = (0..4 * page).map(|i| (i % 251) as u8 | 1).collect();
    assert!(users.write(fuzzing::VM_SLOT, va, &span).is_err());
    let dropped = users.write_bound(fuzzing::VM_SLOT, va, &span).unwrap();
    // The two mapped pages took 2 pages less 0x100 bytes of the span.
    let mapped = 2 * page - 0x100;
    assert_eq!(dropped, (span.len() - mapped) as u64);
    let mut back = vec![0u8; mapped];
    users.read(fuzzing::VM_SLOT, va, &mut back).unwrap();
    assert_eq!(back, span[..mapped]);
    // Not a user address: refused, not dropped.
    assert_eq!(
        users.write_bound(fuzzing::VM_SLOT, 1 << 39, &span),
        Err(Fault::NotUser)
    );
    assert_eq!(users.write_bound(2, va, &span), Err(Fault::NoTable));
}

// Card GZ4: the error conversation, as a script in the order of the
// driver's `channel.rs` and `gpu.rs`.

use super::initdata::{device_control_fields, fw_status, globals};
use super::queue::{JOB_DEADLINE_NS, event_msg, queue_info};

/// An address of the user context that no table maps.
const UNMAPPED: u64 = fuzzing::UVA + fuzzing::USER_PAGES * uat::PAGE;

/// The driver's device control message `kind` with `fields` at their
/// offsets.
fn put_device_control_with(memory: &GuestMemory, kind: u32, fields: &[(u64, &[u8])]) -> u32 {
    let wptr = put_device_control(memory, kind);
    let previous = (wptr + device_control::COUNT - 1) % device_control::COUNT;
    let at = ring_messages(DEVICE_CONTROL) + u64::from(previous) * device_control::SIZE;
    for (offset, bytes) in fields {
        kwrite(memory, at + offset, bytes);
    }
    wptr
}

/// The pending stamp entry `n` of the globals: its info and value.
fn pending(scene: &Scene, n: u64) -> (u32, u32) {
    let at = fuzzing::GLOBALS + globals::PENDING_STAMPS + n * globals::PENDING_STAMP_SIZE;
    (scene.kread32(at), scene.kread32(at + 4))
}

/// The fault information through `sgx`, as `regs.rs` reads it: 64 bits
/// at 0x17030.
fn fault_register(asc: &mut Asc) -> u64 {
    let mut sgx = Sgx::with_fault(asc.agx_function().unwrap().fault_register());
    let mut bytes = [0u8; 8];
    sgx.read(regs::FAULT_INFO, &mut bytes);
    u64::from_le_bytes(bytes)
}

/// `recover` of `gpu.rs`, after `mark_pending_events`: the driver clears
/// the pending stamps it read, then `halted` and sets `resume`. It rings
/// nothing.
fn driver_recovers(scene: &Scene) {
    for n in 0..4 {
        let at = fuzzing::GLOBALS + globals::PENDING_STAMPS + n * globals::PENDING_STAMP_SIZE;
        scene.kwrite64(at, 0);
    }
    scene.kwrite32(fuzzing::FW_STATUS + fw_status::HALTED, 0);
    scene.kwrite32(fuzzing::FW_STATUS + fw_status::RESUME, 1);
}

/// The firmware's next look, at any access of the mailbox (the machine's
/// poll), and what it sent.
fn look(asc: &mut Asc) -> Vec<(u8, u64)> {
    asc.poll_firmware();
    poll(asc)
}

/// P3: the vertex job's control stream is outside its context. The
/// firmware says where in the fault information register, puts the job's
/// stamp among the pending stamps, halts and sends `Fault`; the fragment
/// job, whose barrier waits for the vertex job, does not run. The driver
/// fails the pending stamp and sets `resume`: at its next look the
/// firmware clears the register, retires the vertex job (its stamps get
/// their values, its slot fires, so the driver completes it with the
/// error), and the fragment job runs.
#[test]
fn a_job_with_an_unmapped_address_faults_halts_and_retires_after_resume() {
    use queue_info::*;
    let (mut asc, scene, _) = gpu_with_job();
    scene.kwrite64(fuzzing::RUN_VERTEX + 0x40 + 0x90, UNMAPPED);
    doorbell(
        &mut asc,
        scene.kick(pipe::FRAGMENT, fuzzing::FRAG_INFO, 2, fuzzing::FRAG_SLOT),
    );
    doorbell(
        &mut asc,
        scene.kick(pipe::VERTEX, fuzzing::VTX_INFO, 2, fuzzing::VTX_SLOT),
    );
    assert_eq!(poll(&mut asc), vec![RX_DOORBELL]);
    // The event: Fault, alone.
    assert_eq!(event(&scene, 0).0, event_msg::FAULT);
    assert_eq!(scene.kread32(fuzzing::ring_state(fuzzing::EVENT) + 0x20), 1);
    // The register as `get_fault_info` decodes it.
    let info = fault_register(&mut asc);
    assert_eq!(info & 1, 1, "a fault is held");
    assert_eq!((info >> 1) & 7, 0, "the reason: not mapped");
    assert_ne!(info & 1 << 4, 0, "a read");
    assert_eq!(((info >> 17) & 0x3f) as u32, fuzzing::VM_SLOT);
    assert_eq!((info >> 30) << 6, UNMAPPED);
    // The pending stamp of the job, and the halt.
    assert_eq!(
        pending(&scene, 0),
        (1 | fuzzing::VTX_SLOT << 4, fuzzing::VTX_VALUE)
    );
    assert_eq!(scene.kread64(fuzzing::FW_STATUS + fw_status::HALT_COUNT), 1);
    assert_eq!(scene.kread32(fuzzing::FW_STATUS + fw_status::HALTED), 1);
    // Nothing completed: no stamp, and the fragment job did not run.
    assert_eq!(
        stamp(&scene, fuzzing::STAMPS, fuzzing::VTX_SLOT),
        fuzzing::VTX_SLOT << 24
    );
    assert_eq!(stamp(&scene, fuzzing::FW_STAMPS, fuzzing::VTX_SLOT), 0);
    assert_eq!(scene.kread32(fuzzing::FRAG_RING_STATE + GPU_DONEPTR), 0);
    // The faulted command is taken.
    assert_eq!(scene.kread32(fuzzing::VTX_RING_STATE + GPU_DONEPTR), 2);
    // Halted, a doorbell runs nothing, and looks before the driver's
    // resume change nothing.
    doorbell(&mut asc, DOORBELL_KICKFW);
    assert_eq!(look(&mut asc), vec![]);
    assert_eq!(scene.kread32(fuzzing::FRAG_RING_STATE + GPU_DONEPTR), 0);

    driver_recovers(&scene);
    assert_eq!(look(&mut asc), vec![RX_DOORBELL]);
    assert_eq!(fault_register(&mut asc), 0);
    assert_eq!(scene.kread32(fuzzing::FW_STATUS + fw_status::RESUME), 0);
    for (slot, value) in [
        (fuzzing::VTX_SLOT, fuzzing::VTX_VALUE),
        (fuzzing::FRAG_SLOT, fuzzing::FRAG_VALUE),
    ] {
        assert_eq!(stamp(&scene, fuzzing::STAMPS, slot), value);
        assert_eq!(stamp(&scene, fuzzing::FW_STAMPS, slot), value);
    }
    assert_eq!(scene.kread32(fuzzing::FRAG_RING_STATE + GPU_DONEPTR), 2);
    assert_eq!(
        event(&scene, 1),
        (
            event_msg::FLAG,
            [1 << fuzzing::VTX_SLOT | 1 << fuzzing::FRAG_SLOT, 0, 0, 0]
        )
    );
    let queues = &asc.agx_function().unwrap().state().queues;
    assert_eq!(queues.halt, None);
    assert!(queues.queues.is_empty());
    // The faulted job is not counted among the completed ones.
    assert_eq!(queues.jobs, [0, 1, 0]);
}

/// Card #2860 (GPU YC4c): Apple's driver of 13.5 gave a timestamp
/// operation user timestamp pointers of 0, and the model refused the job
/// (run h2 on helios). A pointer of 0 is no place to write: the job runs,
/// the kernel's timestamps are written and the user's buffer is not. The
/// fragment job's two timestamp operations are made up from the scene's
/// (P3), with the pointer at +0x24 cleared.
#[test]
fn a_timestamp_operation_with_no_user_timestamp_pointers_writes_the_kernels_alone() {
    use queue_info::*;
    let (mut asc, scene, seen) = gpu_with_job();
    let first = fuzzing::FRAG_MICROSEQ + 0x1ac;
    let second = first + 0x3c + 4;
    for timestamp in [first, second] {
        scene.kwrite64(timestamp + 0x24, 0);
    }
    doorbell(
        &mut asc,
        scene.kick(pipe::FRAGMENT, fuzzing::FRAG_INFO, 2, fuzzing::FRAG_SLOT),
    );
    doorbell(
        &mut asc,
        scene.kick(pipe::VERTEX, fuzzing::VTX_INFO, 2, fuzzing::VTX_SLOT),
    );
    assert_eq!(poll(&mut asc), vec![RX_DOORBELL]);
    assert_eq!(seen.0.lock().unwrap().len(), 2);
    assert_eq!(event(&scene, 0).0, event_msg::FLAG);
    assert_eq!(scene.kread32(fuzzing::FRAG_RING_STATE + GPU_DONEPTR), 2);
    let start = scene.kread64(fuzzing::TIMESTAMPS + 0x10);
    let end = scene.kread64(fuzzing::TIMESTAMPS + 0x18);
    assert!(start > 0 && end >= start, "{start} {end}");
    assert_eq!(scene.kread64(fuzzing::USER_TIMESTAMPS), 0);
    assert_eq!(scene.kread64(fuzzing::USER_TIMESTAMPS + 8), 0);
}

/// Card #2860 (GPU YC4c): Apple's driver of 13.5 sends message 0x85 on
/// endpoint 0x21 (m1n1's `HaltMsg`) 5 s after its last work, and again
/// every 5 s while it is idle; without the halt flags it starts a recovery
/// (run g7), with them it waits, clears neither flag and kicks its next
/// job (run h7, mark TR). The firmware halts as for a fault, with no event
/// and no job: each request counts in `halt_count` and `halted` is set.
/// A look runs nothing; the driver's `resume` (Asahi's `recover`, which
/// names a request among the causes of a halt) or its next kick of a pipe
/// lets the jobs run and clears `halted`. The messages are made up (P3).
#[test]
fn a_halt_the_driver_asks_for_lasts_until_its_resume_or_its_next_kick() {
    use queue_info::*;
    let halt = MSG_HALT << MSG_SHIFT;
    let halted = |scene: &Scene| {
        (
            scene.kread64(fuzzing::FW_STATUS + fw_status::HALT_COUNT),
            scene.kread32(fuzzing::FW_STATUS + fw_status::HALTED),
        )
    };

    // Woken by the next kick.
    let (mut asc, scene, seen) = gpu_with_job();
    send(&mut asc, EP_DOORBELL, halt);
    assert_eq!(poll(&mut asc), vec![]);
    assert_eq!(halted(&scene), (1, 1));
    send(&mut asc, EP_DOORBELL, halt);
    assert_eq!(halted(&scene), (2, 1));
    assert_eq!(look(&mut asc), vec![]);
    assert!(asc.agx_function().unwrap().state().queues.requested_halt);
    doorbell(
        &mut asc,
        scene.kick(pipe::FRAGMENT, fuzzing::FRAG_INFO, 2, fuzzing::FRAG_SLOT),
    );
    assert_eq!(halted(&scene), (2, 0));
    doorbell(
        &mut asc,
        scene.kick(pipe::VERTEX, fuzzing::VTX_INFO, 2, fuzzing::VTX_SLOT),
    );
    assert_eq!(poll(&mut asc), vec![RX_DOORBELL]);
    assert_eq!(seen.0.lock().unwrap().len(), 2);
    assert_eq!(
        event(&scene, 0),
        (
            event_msg::FLAG,
            [1 << fuzzing::VTX_SLOT | 1 << fuzzing::FRAG_SLOT, 0, 0, 0]
        )
    );
    assert!(!asc.agx_function().unwrap().state().queues.requested_halt);

    // Ended by the driver's resume, with no kick.
    let (mut asc, scene, _) = gpu_with_job();
    send(&mut asc, EP_DOORBELL, halt);
    assert_eq!(halted(&scene), (1, 1));
    assert_eq!(look(&mut asc), vec![]);
    driver_recovers(&scene);
    assert_eq!(look(&mut asc), vec![]);
    assert_eq!(scene.kread32(fuzzing::FW_STATUS + fw_status::RESUME), 0);
    assert_eq!(halted(&scene), (1, 0));
    let queues = &asc.agx_function().unwrap().state().queues;
    assert!(!queues.requested_halt && queues.halt.is_none());
    assert_eq!(scene.kread32(fuzzing::VTX_RING_STATE + GPU_DONEPTR), 0);
}

/// Card #3220: the pipes of the last priority have the doorbells 0xc to 0xe.
/// One of them wakes a firmware that the driver halted, as each other kick,
/// and its job runs.
#[test]
fn a_doorbell_of_the_last_priority_wakes_the_firmware_and_runs_its_job() {
    let (mut asc, scene, seen) = gpu_with_job();
    send(&mut asc, EP_DOORBELL, MSG_HALT << MSG_SHIFT);
    let halted = || scene.kread32(fuzzing::FW_STATUS + fw_status::HALTED);
    assert_eq!(halted(), 1);
    scene.kick_at(3, pipe::VERTEX, fuzzing::VTX_INFO, 2, fuzzing::VTX_SLOT);
    doorbell(&mut asc, 3 << 2 | u64::from(pipe::VERTEX));
    assert_eq!(halted(), 0);
    assert_eq!(poll(&mut asc), vec![RX_DOORBELL]);
    assert_eq!(seen.0.lock().unwrap().len(), 1);
}

/// P3 (card #2867, GPU YC5): Apple's driver of 13.5 rings the vertex
/// doorbell of a render and then writes the pipe message of its fragment
/// queue with no doorbell (measured: the doorbells 0x10 and 0x0, and one
/// message waiting in the fragment channel of priority 0 five seconds
/// later). The firmware takes that message at its next look: the
/// fragment job runs, and its slot fires in a `Flag` of its own.
#[test]
fn a_pipe_message_with_no_doorbell_is_taken_at_the_firmwares_next_look() {
    let (mut asc, scene, seen) = gpu_with_job();
    doorbell(
        &mut asc,
        scene.kick(pipe::VERTEX, fuzzing::VTX_INFO, 2, fuzzing::VTX_SLOT),
    );
    assert_eq!(poll(&mut asc), vec![RX_DOORBELL]);
    assert_eq!(seen.0.lock().unwrap().len(), 1);
    assert_eq!(look(&mut asc), vec![]);
    // The message and no doorbell.
    let _ = scene.kick(pipe::FRAGMENT, fuzzing::FRAG_INFO, 2, fuzzing::FRAG_SLOT);
    assert_eq!(look(&mut asc), vec![RX_DOORBELL]);
    assert_eq!(seen.0.lock().unwrap().len(), 2);
    assert_eq!(
        event(&scene, 0),
        (event_msg::FLAG, [1 << fuzzing::VTX_SLOT, 0, 0, 0])
    );
    assert_eq!(
        event(&scene, 1),
        (event_msg::FLAG, [1 << fuzzing::FRAG_SLOT, 0, 0, 0])
    );
    // Taken once: the next look finds nothing.
    assert_eq!(look(&mut asc), vec![]);
    assert_eq!(seen.0.lock().unwrap().len(), 2);
}

/// P3 (card #2867, GPU YC5, stop G12): a fragment job whose attachment
/// maps in no context runs, as Apple's driver of 13.5 gives one. The
/// firmware does not read an attachment: no fault, no halt, both jobs
/// retire in one `Flag`. A stream that does not map still faults
/// (`a_job_with_an_unmapped_address_faults_halts_and_retires_after_resume`).
#[test]
fn a_fragment_job_whose_attachment_does_not_map_runs_with_no_fault() {
    use super::queue::op;
    let (mut asc, scene, seen) = gpu_with_job();
    scene.kwrite64(
        fuzzing::FRAG_MICROSEQ + op::start_fragment::ATTACHMENTS,
        UNMAPPED,
    );
    doorbell(
        &mut asc,
        scene.kick(pipe::FRAGMENT, fuzzing::FRAG_INFO, 2, fuzzing::FRAG_SLOT),
    );
    doorbell(
        &mut asc,
        scene.kick(pipe::VERTEX, fuzzing::VTX_INFO, 2, fuzzing::VTX_SLOT),
    );
    assert_eq!(poll(&mut asc), vec![RX_DOORBELL]);
    assert_eq!(
        event(&scene, 0),
        (
            event_msg::FLAG,
            [1 << fuzzing::VTX_SLOT | 1 << fuzzing::FRAG_SLOT, 0, 0, 0]
        )
    );
    let jobs = seen.0.lock().unwrap();
    assert_eq!(jobs.len(), 2);
    assert_eq!(jobs[1].attachments[0].0, UNMAPPED);
    drop(jobs);
    assert_eq!(fault_register(&mut asc), 0);
    let queues = &asc.agx_function().unwrap().state().queues;
    assert!(queues.halt.is_none());
}

/// A renderer that takes the given nanoseconds of the clock it shares and
/// returns `Ok`.
struct Slow(Arc<std::sync::atomic::AtomicU64>, u64);

impl Renderer for Slow {
    fn run(&mut self, _: &Job, _: &mut UserVm) -> Result<(), RenderError> {
        self.0.fetch_add(self.1, Ordering::SeqCst);
        Ok(())
    }
}

/// GD32 of GS1: a job whose renderer returns `Ok` is answered `Ok`,
/// however long it took on the host: its stamp, its slot fired, no
/// `Timeout`, no halt. Three seconds is past the 2 s of `JOB_TIMEOUT_NS`,
/// which answered such a job `Timeout` after it had run; the deadline is
/// checked between submissions, by the renderer, and not after the job,
/// so a job past it is `Ok` too. The clock is the test's, not the wall's.
#[test]
fn a_job_that_returns_ok_after_three_seconds_retires_with_no_timeout() {
    for took in [3_000_000_000, JOB_DEADLINE_NS + 1] {
        let now = Arc::new(std::sync::atomic::AtomicU64::new(1));
        let clock: Clock = {
            let now = now.clone();
            Arc::new(move || now.load(Ordering::SeqCst))
        };
        let (mut asc, scene) = gpu_with(Box::new(Slow(now, took)), clock);
        doorbell(
            &mut asc,
            scene.kick(pipe::VERTEX, fuzzing::VTX_INFO, 2, fuzzing::VTX_SLOT),
        );
        assert_eq!(poll(&mut asc), vec![RX_DOORBELL], "{took}");
        assert_eq!(
            stamp(&scene, fuzzing::STAMPS, fuzzing::VTX_SLOT),
            fuzzing::VTX_VALUE,
            "{took}"
        );
        assert_eq!(
            event(&scene, 0),
            (event_msg::FLAG, [1 << fuzzing::VTX_SLOT, 0, 0, 0]),
            "{took}"
        );
        assert_eq!(fault_register(&mut asc), 0);
        assert_eq!(scene.kread32(fuzzing::FW_STATUS + fw_status::HALTED), 0);
        let queues = &asc.agx_function().unwrap().state().queues;
        assert_eq!(queues.halt, None, "{took}");
        assert_eq!(queues.jobs, [1, 0, 0], "{took}");
    }
}

/// A renderer that stops its job at the deadline (GD32).
struct Late;

impl Renderer for Late {
    fn run(&mut self, _: &Job, _: &mut UserVm) -> Result<(), RenderError> {
        Err(RenderError::Late(
            "a job past its deadline of host time (the test's)".into(),
        ))
    }
}

/// GD32: a job that the renderer stopped at its deadline gets `Timeout`
/// with its count and slot, the halt and the pending stamp, no fault
/// information; it retires after `resume`.
#[test]
fn a_job_that_the_renderer_stops_late_gives_timeout_and_retires_after_resume() {
    let clock: Clock = Arc::new(|| 1);
    let (mut asc, scene) = gpu_with(Box::new(Late), clock);
    doorbell(
        &mut asc,
        scene.kick(pipe::VERTEX, fuzzing::VTX_INFO, 2, fuzzing::VTX_SLOT),
    );
    assert_eq!(poll(&mut asc), vec![RX_DOORBELL]);
    let at = fuzzing::ring_messages(fuzzing::EVENT);
    assert_eq!(scene.kread32(at), event_msg::TIMEOUT);
    assert_eq!(scene.kread32(at + event_msg::TIMEOUT_COUNTER), 1);
    assert_eq!(
        scene.kread32(at + event_msg::TIMEOUT_SLOT),
        fuzzing::VTX_SLOT
    );
    assert_eq!(fault_register(&mut asc), 0);
    assert_eq!(scene.kread32(fuzzing::FW_STATUS + fw_status::HALTED), 1);
    assert_eq!(
        pending(&scene, 0),
        (1 | fuzzing::VTX_SLOT << 4, fuzzing::VTX_VALUE)
    );
    assert_eq!(
        stamp(&scene, fuzzing::STAMPS, fuzzing::VTX_SLOT),
        fuzzing::VTX_SLOT << 24
    );
    driver_recovers(&scene);
    assert_eq!(look(&mut asc), vec![RX_DOORBELL]);
    assert_eq!(
        stamp(&scene, fuzzing::STAMPS, fuzzing::VTX_SLOT),
        fuzzing::VTX_VALUE
    );
    assert_eq!(
        event(&scene, 1),
        (event_msg::FLAG, [1 << fuzzing::VTX_SLOT, 0, 0, 0])
    );
}

/// A renderer whose host device is lost under the job, as amdgpu does to
/// work that runs past its 2 s `lockup_timeout` (B4 of GZ8-REPORT.md).
struct Lost;

impl Renderer for Lost {
    fn run(&mut self, _: &Job, _: &mut UserVm) -> Result<(), RenderError> {
        Err(RenderError::Lost(super::vulkan::vkerr_text(
            "vkQueueSubmit",
            ash::vk::Result::ERROR_DEVICE_LOST,
        )))
    }
}

/// B4 of GZ8-REPORT.md: a job under which the host lost its device ran too
/// long for the host, so it ends as a job that runs too long does:
/// `Timeout` with its count and slot, the halt and the pending stamp, no
/// fault information and no channel error; it retires after `resume`, and
/// the next job of the queue runs.
#[test]
fn a_job_whose_host_device_is_lost_gives_timeout_and_retires_after_resume() {
    let clock: Clock = Arc::new(|| 1);
    let (mut asc, scene) = gpu_with(Box::new(Lost), clock);
    doorbell(
        &mut asc,
        scene.kick(pipe::VERTEX, fuzzing::VTX_INFO, 2, fuzzing::VTX_SLOT),
    );
    assert_eq!(poll(&mut asc), vec![RX_DOORBELL]);
    let at = fuzzing::ring_messages(fuzzing::EVENT);
    assert_eq!(scene.kread32(at), event_msg::TIMEOUT);
    assert_eq!(scene.kread32(at + event_msg::TIMEOUT_COUNTER), 1);
    assert_eq!(
        scene.kread32(at + event_msg::TIMEOUT_SLOT),
        fuzzing::VTX_SLOT
    );
    assert_eq!(fault_register(&mut asc), 0);
    assert_eq!(scene.kread32(fuzzing::FW_STATUS + fw_status::HALTED), 1);
    assert_eq!(
        pending(&scene, 0),
        (1 | fuzzing::VTX_SLOT << 4, fuzzing::VTX_VALUE)
    );
    driver_recovers(&scene);
    assert_eq!(look(&mut asc), vec![RX_DOORBELL]);
    assert_eq!(
        stamp(&scene, fuzzing::STAMPS, fuzzing::VTX_SLOT),
        fuzzing::VTX_VALUE
    );
    assert_eq!(
        event(&scene, 1),
        (event_msg::FLAG, [1 << fuzzing::VTX_SLOT, 0, 0, 0])
    );
}

/// B4: the renderer tells a lost device from a refusal by the text its
/// Vulkan errors carry, so it drops that device and opens another.
#[test]
fn a_vulkan_call_that_returns_device_lost_is_told_from_a_refusal() {
    use super::vulkan::{device_lost, vkerr_text};
    use ash::vk::Result as R;
    assert!(device_lost(&vkerr_text(
        "vkQueueSubmit",
        R::ERROR_DEVICE_LOST
    )));
    assert!(device_lost(&vkerr_text(
        "vkWaitForFences",
        R::ERROR_DEVICE_LOST
    )));
    for other in [
        R::ERROR_OUT_OF_DEVICE_MEMORY,
        R::ERROR_OUT_OF_HOST_MEMORY,
        R::ERROR_INITIALIZATION_FAILED,
        R::TIMEOUT,
    ] {
        assert!(
            !device_lost(&vkerr_text("vkQueueSubmit", other)),
            "{other:?}"
        );
    }
    assert!(!device_lost(
        "draw 0: smpf: an implicit level outside a fragment program"
    ));
}

/// A renderer that refuses every fragment job and runs every other.
struct RefusesFragments;

impl Renderer for RefusesFragments {
    fn run(&mut self, job: &Job, _: &mut UserVm) -> Result<(), RenderError> {
        if job.pipe == pipe::FRAGMENT {
            return Err(RenderError::Refused("a reason of the test".into()));
        }
        Ok(())
    }
}

/// GZ11c L6: each aborted job is said in one line with its pipe, slot,
/// value and reason, not only the first job of each reason.
#[test]
fn each_aborted_job_is_said_with_its_reason() {
    use super::queue::QueueState;
    let scene = Scene::new();
    let vm = KernelVm::new(scene.memory.clone(), fuzzing::TTBS);
    let init = initdata::read(&vm, fuzzing::INIT, initdata::Version::V13_5).unwrap();
    let mut parts = fuzzing::EngineParts::new(&scene.memory, Box::new(RefusesFragments));
    let mut engine = parts.engine(&vm, &init);
    let mut state = QueueState::default();
    let frag = scene.kick(pipe::FRAGMENT, fuzzing::FRAG_INFO, 2, fuzzing::FRAG_SLOT);
    engine.pipe_doorbell(&init.pipes, &mut state, frag);
    engine.run(&mut state);
    let vtx = scene.kick(pipe::VERTEX, fuzzing::VTX_INFO, 2, fuzzing::VTX_SLOT);
    engine.pipe_doorbell(&init.pipes, &mut state, vtx);
    engine.run(&mut state);
    assert_eq!(engine.jobs, [1, 0, 0], "{:?}", engine.notes);
    let aborted: Vec<_> = engine
        .said
        .iter()
        .filter(|line| line.starts_with("a channel error"))
        .collect();
    assert_eq!(aborted.len(), 1, "{:?}", engine.said);
    let line = aborted[0];
    assert!(
        line.contains(&format!("pipe {}", pipe::FRAGMENT))
            && line.contains(&format!("slot {}", fuzzing::FRAG_SLOT))
            && line.ends_with("a reason of the test"),
        "{line}"
    );
}

/// A renderer that stores 16 bytes for each job, as a write-back does.
struct Stores;

impl Renderer for Stores {
    fn run(&mut self, job: &Job, users: &mut UserVm) -> Result<(), RenderError> {
        users
            .write(job.vm_slot, fuzzing::ATTACHMENT, &[7; 16])
            .map_err(|f| RenderError::Refused(f.to_string()))
    }
}

/// Card #3179, the check of late writes: a line for the end of each job in
/// ticks of the guest's counter, and one for each write that comes after
/// it. Those are the two pointers of the work queue, then the event and its
/// ring's pointer, and no other: a store of a job is before its end.
#[test]
fn the_late_writes_of_a_render_are_its_queue_pointers_and_its_event() {
    use super::late::LateWrites;
    use super::queue::{Engine, QueueState, queue_info};
    use super::thread::Hardware;
    let scene = Scene::new();
    scene.map_user();
    scene.write_render_job();
    let off = Firmware::new("apple/agx-test", scene.memory.clone(), REGIONS);
    assert!(!off.checks_late_writes());
    let said = Arc::new(Mutex::new(Vec::new()));
    let (lines, tick) = (said.clone(), std::sync::atomic::AtomicU64::new(100));
    let late = LateWrites::new(
        Arc::new(move || tick.fetch_add(1, std::sync::atomic::Ordering::Relaxed)),
        Box::new(move |line| lines.lock().unwrap().push(line)),
    );
    let mut vm = KernelVm::new(scene.memory.clone(), fuzzing::TTBS);
    let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
    vm.late = Some(late.clone());
    users.late = Some(late);
    let init = initdata::read(&vm, fuzzing::INIT, initdata::Version::V13_5).unwrap();
    let mut hardware = Some(Hardware {
        renderer: Box::new(Stores),
        users,
        lost: false,
    });
    let (mut flight, mut next, mut ran) = (None, None, 0);
    let clock = || 7u64;
    let fault_info = std::sync::atomic::AtomicU64::new(0);
    let mut engine = Engine {
        vm: &vm,
        hardware: &mut hardware,
        thread: None,
        flight: &mut flight,
        held: false,
        next: &mut next,
        handoff: fuzzing::HANDOFF,
        ran: &mut ran,
        clock: &clock,
        notes: Vec::new(),
        jobs: [0; 3],
        table: init.version.table(),
        globals: init.globals,
        fw_status: init.fw_status,
        fault_info: &fault_info,
        said: Vec::new(),
    };
    let mut state = QueueState::default();
    let vtx = scene.kick(pipe::VERTEX, fuzzing::VTX_INFO, 2, fuzzing::VTX_SLOT);
    engine.pipe_doorbell(&init.pipes, &mut state, vtx);
    engine.run(&mut state);
    assert_eq!(engine.jobs, [1, 0, 0], "{:?}", engine.notes);
    assert!(engine.send_events(&init.event, &mut state));
    let end = format!("the vertex job at {:#x}", fuzzing::RUN_VERTEX);
    let event_state = fuzzing::ring_state(fuzzing::EVENT);
    let addresses = [
        fuzzing::VTX_RING_STATE + queue_info::GPU_RPTR,
        fuzzing::VTX_RING_STATE + queue_info::GPU_DONEPTR,
        fuzzing::ring_messages(fuzzing::EVENT),
        event_state + 0x20,
    ];
    let all = said;
    let said = all.lock().unwrap().clone();
    assert_eq!(said[0], format!("{end} ended at tick 100"), "{said:#?}");
    assert_eq!(said.len(), 1 + addresses.len(), "{said:#?}");
    for (n, (line, va)) in said[1..].iter().zip(addresses).enumerate() {
        assert!(
            line.starts_with(&format!(
                "a late write, {} ticks after the end of {end}:",
                n + 1
            )) && line.contains(&format!(" at {va:#x} of the kernel's half")),
            "{line}, wanted {va:#x}"
        );
    }
    // Each kind of store into a user context after the end is named, and
    // none once the next job began.
    let mut users = hardware.unwrap().users;
    let late = users.late.clone().unwrap();
    let store = |users: &mut UserVm| {
        let (slot, va) = (fuzzing::VM_SLOT, fuzzing::ATTACHMENT);
        users.write(slot, va, &[1; 4]).unwrap();
        users.write_bound(slot, va, &[2; 4]).unwrap();
        users.write_changed(slot, va, &[2; 4], &[3; 4]).unwrap();
    };
    let count = |lines: &[String]| {
        let context = format!("4 bytes at {:#x} of context", fuzzing::ATTACHMENT);
        lines.iter().filter(|line| line.contains(&context)).count()
    };
    store(&mut users);
    assert_eq!(count(&all.lock().unwrap()), 3);
    late.begins();
    store(&mut users);
    assert_eq!(count(&all.lock().unwrap()), 3);
}

/// GD8 and reviewer note N3 of #1711: the fragment job's finalize names a
/// firmware stamp that does not map. Its microsequence fails at the end,
/// so none of its timestamps is written; the job gives `ChannelError`
/// (`Aborted`, its pipe, slot and value) after the vertex job's `Flag`,
/// and its queue waits. The driver's `RecoverChannel` names the queue: the
/// job retires with the driver's value, the queue moves on, and a `Flag`
/// says so.
#[test]
fn a_refused_job_gives_channel_error_and_its_queue_waits_for_recover_channel() {
    use queue_info::*;
    let (mut asc, scene, _) = gpu_with_job();
    let finalize = fuzzing::FRAG_MICROSEQ + 0x1ac + 2 * 0x3c + 4;
    assert_eq!(
        scene.kread32(finalize) & 0xff,
        super::queue::op::FINALIZE_FRAGMENT
    );
    scene.kwrite64(finalize + 0xc, KVA + PAGES * uat::PAGE);
    doorbell(
        &mut asc,
        scene.kick(pipe::FRAGMENT, fuzzing::FRAG_INFO, 2, fuzzing::FRAG_SLOT),
    );
    doorbell(
        &mut asc,
        scene.kick(pipe::VERTEX, fuzzing::VTX_INFO, 2, fuzzing::VTX_SLOT),
    );
    assert_eq!(poll(&mut asc), vec![RX_DOORBELL]);
    assert_eq!(
        event(&scene, 0),
        (event_msg::FLAG, [1 << fuzzing::VTX_SLOT, 0, 0, 0])
    );
    let at = fuzzing::ring_messages(fuzzing::EVENT) + initdata::event::SIZE;
    assert_eq!(scene.kread32(at), event_msg::CHANNEL_ERROR);
    assert_eq!(
        scene.kread32(at + event_msg::ERROR_TYPE),
        event_msg::ABORTED
    );
    assert_eq!(scene.kread32(at + event_msg::ERROR_PIPE), pipe::FRAGMENT);
    assert_eq!(
        scene.kread32(at + event_msg::ERROR_SLOT),
        fuzzing::FRAG_SLOT
    );
    assert_eq!(
        scene.kread32(at + event_msg::ERROR_VALUE),
        fuzzing::FRAG_VALUE
    );
    // N3: no timestamp of the failed job, and no stamp.
    assert_eq!(scene.kread64(fuzzing::TIMESTAMPS + 0x10), 0);
    assert_eq!(scene.kread64(fuzzing::USER_TIMESTAMPS), 0);
    assert_eq!(scene.kread64(fuzzing::RUN_FRAGMENT + 0x918), 0);
    assert_eq!(
        stamp(&scene, fuzzing::STAMPS, fuzzing::FRAG_SLOT),
        fuzzing::FRAG_SLOT << 24
    );
    // The queue waits on the job: the barrier is done, the job is not.
    assert_eq!(scene.kread32(fuzzing::FRAG_RING_STATE + GPU_DONEPTR), 1);
    doorbell(&mut asc, DOORBELL_KICKFW);
    assert_eq!(scene.kread32(fuzzing::FRAG_RING_STATE + GPU_DONEPTR), 1);
    // A RecoverChannel of another queue changes nothing.
    put_device_control_with(
        &scene.memory,
        device_control::RECOVER_CHANNEL,
        &[
            (
                device_control_fields::RECOVER_PIPE,
                &pipe::FRAGMENT.to_le_bytes(),
            ),
            (
                device_control_fields::RECOVER_QUEUE,
                &fuzzing::VTX_INFO.to_le_bytes(),
            ),
            (
                device_control_fields::RECOVER_VALUE,
                &fuzzing::FRAG_VALUE.to_le_bytes(),
            ),
        ],
    );
    doorbell(&mut asc, DOORBELL_DEVCTRL);
    assert_eq!(poll(&mut asc), vec![]);
    let wptr = put_device_control_with(
        &scene.memory,
        device_control::RECOVER_CHANNEL,
        &[
            (
                device_control_fields::RECOVER_PIPE,
                &pipe::FRAGMENT.to_le_bytes(),
            ),
            (
                device_control_fields::RECOVER_QUEUE,
                &fuzzing::FRAG_INFO.to_le_bytes(),
            ),
            (
                device_control_fields::RECOVER_VALUE,
                &fuzzing::FRAG_VALUE.to_le_bytes(),
            ),
        ],
    );
    doorbell(&mut asc, DOORBELL_DEVCTRL);
    assert_eq!(poll(&mut asc), vec![RX_DOORBELL]);
    assert_eq!(
        kread32(&scene.memory, ring_state(DEVICE_CONTROL) + state::READ_PTR),
        wptr
    );
    assert_eq!(
        stamp(&scene, fuzzing::STAMPS, fuzzing::FRAG_SLOT),
        fuzzing::FRAG_VALUE
    );
    assert_eq!(scene.kread32(fuzzing::FRAG_RING_STATE + GPU_DONEPTR), 2);
    assert_eq!(scene.kread32(fuzzing::FRAG_RING_STATE + GPU_RPTR), 2);
    assert_eq!(
        event(&scene, 2),
        (event_msg::FLAG, [1 << fuzzing::FRAG_SLOT, 0, 0, 0])
    );
    let queues = &asc.agx_function().unwrap().state().queues;
    assert!(queues.errored.is_empty() && queues.queues.is_empty());
}

/// Card #2860 (GPU YC4c): Apple's driver of 13.5 gave a job a
/// microsequence whose size runs past its `RetireStamp`, and the model
/// refused the job at the operation 0x0 there (run g7 on helios). A
/// microsequence ends at its `RetireStamp` (m1n1's `EndCmd`, the end of
/// its `MicroSequence`), and what follows inside its size is not read: here
/// zeros and an operation no driver emits, made up (P3). The job runs, its
/// stamps are written and its slot fires. An operation no driver emits
/// before the end is still refused, and the line names the one before it.
#[test]
fn a_microsequence_ends_at_its_retire_stamp_and_the_rest_of_its_size_is_not_read() {
    use queue::layout::vertex::MICROSEQUENCE_SIZE;
    use queue_info::*;
    let (mut asc, scene, seen) = gpu_with_job();
    let size = scene.kread32(fuzzing::RUN_VERTEX + MICROSEQUENCE_SIZE);
    let after = fuzzing::VTX_MICROSEQ + u64::from(size);
    scene.kwrite(after, &[0u8; 0x40]);
    scene.kwrite32(after + 0x20, 0x33);
    scene.kwrite32(fuzzing::RUN_VERTEX + MICROSEQUENCE_SIZE, size + 0x40);
    doorbell(
        &mut asc,
        scene.kick(pipe::FRAGMENT, fuzzing::FRAG_INFO, 2, fuzzing::FRAG_SLOT),
    );
    doorbell(
        &mut asc,
        scene.kick(pipe::VERTEX, fuzzing::VTX_INFO, 2, fuzzing::VTX_SLOT),
    );
    assert_eq!(poll(&mut asc), vec![RX_DOORBELL]);
    assert_eq!(seen.0.lock().unwrap().len(), 2, "both jobs ran");
    assert_eq!(
        event(&scene, 0),
        (
            event_msg::FLAG,
            [1 << fuzzing::VTX_SLOT | 1 << fuzzing::FRAG_SLOT, 0, 0, 0]
        )
    );
    assert_eq!(
        stamp(&scene, fuzzing::STAMPS, fuzzing::VTX_SLOT),
        fuzzing::VTX_VALUE
    );
    assert_eq!(scene.kread32(fuzzing::VTX_RING_STATE + GPU_DONEPTR), 2);

    // An operation no driver emits before the end, in place of the
    // FinalizeVertex after the WaitForIdle: refused, by name.
    use super::queue::{QueueState, op};
    let scene = Scene::new();
    scene.kwrite32(fuzzing::VTX_MICROSEQ + 0x18c + 4, 0x33);
    let vm = KernelVm::new(scene.memory.clone(), fuzzing::TTBS);
    let init = initdata::read(&vm, fuzzing::INIT, initdata::Version::V13_5).unwrap();
    let mut parts =
        fuzzing::EngineParts::new(&scene.memory, Box::new(queue::NullRenderer::default()));
    let mut engine = parts.engine(&vm, &init);
    let mut state = QueueState::default();
    let vtx = scene.kick(pipe::VERTEX, fuzzing::VTX_INFO, 2, fuzzing::VTX_SLOT);
    engine.pipe_doorbell(&init.pipes, &mut state, vtx);
    engine.run(&mut state);
    assert_eq!(engine.jobs, [0, 0, 0]);
    let line = engine
        .said
        .iter()
        .find(|line| line.starts_with("a channel error"))
        .expect("a channel error");
    assert!(
        line.contains(&format!(
            "operation 0x33 at {:#x} (after operation {:#x})",
            fuzzing::VTX_MICROSEQ + 0x18c + 4,
            op::WAIT_FOR_IDLE
        )),
        "{line}"
    );
}

/// GD8 with no stamp to fail: an operation the driver does not emit gives
/// `ChannelError`; a command of no type that the model knows is taken with no
/// effect; a pipe message with an event slot past the 128 is not a queue.
#[test]
fn commands_the_driver_does_not_queue_are_refused_by_name() {
    use queue_info::*;
    let (mut asc, scene, _) = gpu_with_job();
    // The vertex job's microsequence starts with an unknown operation.
    scene.kwrite32(fuzzing::VTX_MICROSEQ, 0x33);
    doorbell(
        &mut asc,
        scene.kick(pipe::VERTEX, fuzzing::VTX_INFO, 2, fuzzing::VTX_SLOT),
    );
    assert_eq!(poll(&mut asc), vec![RX_DOORBELL]);
    assert_eq!(event(&scene, 0).0, event_msg::CHANNEL_ERROR);
    assert_eq!(scene.kread32(fuzzing::VTX_RING_STATE + GPU_DONEPTR), 1);
    // Type 5, which m1n1 does not name, on the fragment queue, after its
    // barrier.
    scene.kwrite32(fuzzing::RUN_FRAGMENT, 5);
    scene.kwrite64(fuzzing::FRAG_RING, fuzzing::RUN_FRAGMENT);
    doorbell(
        &mut asc,
        scene.kick(pipe::FRAGMENT, fuzzing::FRAG_INFO, 2, fuzzing::FRAG_SLOT),
    );
    assert_eq!(poll(&mut asc), vec![]);
    assert_eq!(scene.kread32(fuzzing::FRAG_RING_STATE + GPU_DONEPTR), 2);
    // A pipe message with an event slot past the 128 is not a queue.
    doorbell(
        &mut asc,
        scene.kick(pipe::FRAGMENT, fuzzing::FRAG_INFO, 2, 200),
    );
    let queues = &asc.agx_function().unwrap().state().queues;
    assert_eq!(queues.queues.len(), 1, "the vertex queue that waits");
}

/// A `RunBlitter` of 50 by 38 pixels in place of the fragment job, alone in its
/// queue and with its stamps. Its list is at the start of the user's pages.
fn blitter_for_fragment(scene: &Scene) {
    use super::queue::{
        layout::{blitter, meta as fields},
        op,
    };
    let command = fuzzing::RUN_FRAGMENT;
    scene.kwrite(command, &vec![0u8; blitter::SIZE as usize]);
    scene.kwrite32(command, super::queue::command::RUN_BLITTER);
    scene.kwrite32(command + blitter::VM_SLOT, fuzzing::VM_SLOT);
    let config = blitter::PARAMS + super::queue::layout::fragment::UTILE_CONFIG;
    // Tiles of 32 by 32 pixels.
    scene.kwrite32(command + config, 2 << 12 | 2 << 14);
    scene.kwrite64(command + blitter::TILE_LIST, fuzzing::UVA);
    scene.kwrite64(command + blitter::USC_EXEC_BASE, 0x11_0000_0000);
    for (n, side) in [(0, 50.0f32), (1, 38.0)] {
        let value = 3f32.sqrt() / side;
        scene.kwrite32(command + blitter::SIDES + 4 * n, value.to_bits());
    }
    scene.kwrite32(command + blitter::TILES, 2 << 16 | 2);
    let slot = 4 * u64::from(fuzzing::FRAG_SLOT);
    let meta = command + blitter::META;
    scene.kwrite64(meta + fields::STAMP, fuzzing::STAMPS + slot);
    scene.kwrite64(meta + fields::FW_STAMP, fuzzing::FW_STAMPS + slot);
    scene.kwrite32(meta + fields::STAMP_VALUE, fuzzing::FRAG_VALUE);
    scene.kwrite32(meta + fields::STAMP_SLOT, fuzzing::FRAG_SLOT);
    let at = fuzzing::FRAG_MICROSEQ;
    let mut ops = vec![0u8; 0x16c + 4 + 0xf4];
    ops.extend_from_slice(&(op::RETIRE_STAMP | 0x4000_0000).to_le_bytes());
    scene.kwrite(at, &ops);
    scene.kwrite32(at, op::START_BLIT);
    scene.kwrite32(at + op::start_blit::VM_SLOT, fuzzing::VM_SLOT);
    scene.kwrite32(at + 0x16c, op::WAIT_FOR_IDLE | 1 << 16);
    let finalize = at + 0x170;
    scene.kwrite32(finalize, op::FINALIZE_BLIT);
    let stamp = fuzzing::FW_STAMPS + slot;
    scene.kwrite64(finalize + op::finalize_blit::FW_STAMP, stamp);
    let value = finalize + op::finalize_blit::STAMP_VALUE;
    scene.kwrite32(value, fuzzing::FRAG_VALUE);
    scene.kwrite64(command + blitter::MICROSEQUENCE, at);
    // The driver's size ends inside the finalize operation.
    let size = ops.len() as u32 - blitter::MICROSEQUENCE_REST;
    scene.kwrite32(command + blitter::MICROSEQUENCE_SIZE, size);
    scene.kwrite64(fuzzing::FRAG_RING, command);
    scene.kwrite32(
        fuzzing::FRAG_RING_STATE + super::queue::queue_info::CPU_WPTR,
        1,
    );
}

/// G2561 (card #3640), mark TR: a `RunBlitter` of 13.5 hands the renderer a kernel
/// over the tiles of a pass and completes both stamps, so the program that waits
/// for the levels of its texture goes on. One whose sides do not agree with its
/// tiles is refused and answers with an error event.
#[test]
fn a_run_blitter_runs_a_kernel_over_the_tiles_of_its_pass() {
    let (mut asc, scene, seen) = gpu_with_job();
    blitter_for_fragment(&scene);
    let kick = scene.kick(pipe::FRAGMENT, fuzzing::FRAG_INFO, 1, fuzzing::FRAG_SLOT);
    doorbell(&mut asc, kick);
    assert_eq!(poll(&mut asc), vec![RX_DOORBELL]);
    let jobs = seen.0.lock().unwrap().clone();
    assert_eq!(jobs.len(), 1);
    assert_eq!(
        (jobs[0].pipe, jobs[0].stream),
        (pipe::COMPUTE, fuzzing::UVA)
    );
    assert_eq!(jobs[0].usc_base, 0x11_0000_0000);
    let pass = jobs[0].fragment.unwrap();
    assert_eq!((pass.width, pass.height), (50, 38));
    assert_eq!(pass.tile_size, Some((32, 32)));
    for base in [fuzzing::STAMPS, fuzzing::FW_STAMPS] {
        assert_eq!(stamp(&scene, base, fuzzing::FRAG_SLOT), fuzzing::FRAG_VALUE);
    }

    let (mut asc, scene, seen) = gpu_with_job();
    blitter_for_fragment(&scene);
    let tiles = super::queue::layout::blitter::TILES;
    scene.kwrite32(fuzzing::RUN_FRAGMENT + tiles, 3 << 16 | 2);
    let kick = scene.kick(pipe::FRAGMENT, fuzzing::FRAG_INFO, 1, fuzzing::FRAG_SLOT);
    doorbell(&mut asc, kick);
    assert_eq!(poll(&mut asc), vec![RX_DOORBELL]);
    assert_eq!(event(&scene, 0).0, event_msg::CHANNEL_ERROR);
    assert!(seen.0.lock().unwrap().is_empty());
}

/// `DestroyContext` of a context drops its queues, also one that waits
/// at its barrier; one that is a cache flush (a context byte of 0xff)
/// keeps them.
#[test]
fn destroy_context_drops_the_queues_of_its_context() {
    let (mut asc, scene, _) = gpu_with_job();
    const CONTEXT: u64 = KVA + 0xe_0000;
    scene.kwrite64(fuzzing::FRAG_INFO + queue_info::GPU_CONTEXT, CONTEXT);
    doorbell(
        &mut asc,
        scene.kick(pipe::FRAGMENT, fuzzing::FRAG_INFO, 2, fuzzing::FRAG_SLOT),
    );
    let queues = |asc: &mut Asc| asc.agx_function().unwrap().state().queues.queues.len();
    assert_eq!(queues(&mut asc), 1);
    let destroy = |ctx: u8| {
        put_device_control_with(
            &scene.memory,
            device_control::DESTROY_CONTEXT,
            &[
                (device_control_fields::DESTROY_CTX_0, &[ctx]),
                (device_control_fields::DESTROY_CTX_1, &[1]),
                (
                    device_control_fields::DESTROY_GPU_CONTEXT,
                    &CONTEXT.to_le_bytes(),
                ),
            ],
        )
    };
    destroy(0xff);
    doorbell(&mut asc, DOORBELL_DEVCTRL);
    assert_eq!(queues(&mut asc), 1);
    let wptr = destroy(0);
    doorbell(&mut asc, DOORBELL_DEVCTRL);
    assert_eq!(queues(&mut asc), 0);
    assert_eq!(asc.agx_function().unwrap().users().cached(), 0);
    assert_eq!(
        kread32(&scene.memory, ring_state(DEVICE_CONTROL) + state::READ_PTR),
        wptr
    );
}

/// A `DestroyContext` with the context byte `ctx` and `context`, taken.
fn destroy_context(asc: &mut Asc, scene: &Scene, ctx: u8, context: u64) {
    put_device_control_with(
        &scene.memory,
        device_control::DESTROY_CONTEXT,
        &[
            (device_control_fields::DESTROY_CTX_0, &[ctx]),
            (device_control_fields::DESTROY_CTX_1, &[1]),
            (
                device_control_fields::DESTROY_GPU_CONTEXT,
                &context.to_le_bytes(),
            ),
        ],
    );
    doorbell(asc, DOORBELL_DEVCTRL);
}

/// The vertex streams and the passed barriers that wait.
fn left(asc: &mut Asc) -> (usize, usize) {
    let queues = &asc.agx_function().unwrap().state().queues;
    (queues.streams.len(), queues.passed.len())
}

/// The vertex job of the scene runs and its fragment queue goes past the
/// barrier, with no fragment job behind it, both queues of `context`.
fn render_without_its_fragment_job(asc: &mut Asc, scene: &Scene, context: u64) {
    for info in [fuzzing::VTX_INFO, fuzzing::FRAG_INFO] {
        scene.kwrite64(info + queue_info::GPU_CONTEXT, context);
    }
    let vtx = scene.kick(pipe::VERTEX, fuzzing::VTX_INFO, 2, fuzzing::VTX_SLOT);
    doorbell(asc, vtx);
    scene.kwrite32(fuzzing::FRAG_RING_STATE + queue_info::CPU_WPTR, 1);
    let frag = scene.kick(pipe::FRAGMENT, fuzzing::FRAG_INFO, 1, fuzzing::FRAG_SLOT);
    doorbell(asc, frag);
    assert_eq!(left(asc), (1, 1));
}

/// The fragment job behind the barrier runs: the stream it got, 0 for none.
fn stream_of_the_fragment_job(asc: &mut Asc, scene: &Scene, seen: &Seen) -> u64 {
    scene.kwrite32(fuzzing::FRAG_RING_STATE + queue_info::CPU_WPTR, 2);
    let frag = scene.kick(pipe::FRAGMENT, fuzzing::FRAG_INFO, 2, fuzzing::FRAG_SLOT);
    doorbell(asc, frag);
    let jobs = seen.0.lock().unwrap();
    let job = jobs.last().unwrap();
    assert_eq!((job.pipe, job.vm_slot), (pipe::FRAGMENT, fuzzing::VM_SLOT));
    job.stream
}

/// Card #3456: `DestroyContext` drops the vertex streams and the passed
/// barriers of its context, so a later context in the same slot gets none of
/// them. The guest has freed the queues of the old context by then, and the
/// new one has its queues at the same addresses. A cache flush and a
/// `DestroyContext` of another context drop nothing.
#[test]
fn destroy_context_drops_what_the_vertex_jobs_of_its_context_left() {
    const OLD: u64 = KVA + 0xe_0000;
    const NEW: u64 = KVA + 0xe_4000;
    let (mut asc, scene, seen) = gpu_with_job();
    render_without_its_fragment_job(&mut asc, &scene, OLD);
    for info in [fuzzing::VTX_INFO, fuzzing::FRAG_INFO] {
        scene.kwrite64(info + queue_info::GPU_CONTEXT, NEW);
    }
    for (ctx, context) in [(0xff, OLD), (0, 0), (0, NEW)] {
        destroy_context(&mut asc, &scene, ctx, context);
        assert_eq!(left(&mut asc), (1, 1), "{ctx:#x} {context:#x}");
    }
    destroy_context(&mut asc, &scene, 0, OLD);
    let after = left(&mut asc);
    assert_eq!(stream_of_the_fragment_job(&mut asc, &scene, &seen), 0);
    assert_eq!(after, (0, 0));
}

/// Card #3456: a snapshot keeps the owner of a stream and of a passed
/// barrier. One from before the card names none: it loads, `DestroyContext`
/// leaves its entries, and the fragment job takes its stream.
#[test]
fn a_snapshot_with_and_without_the_owners_of_the_streams_loads() {
    const CONTEXT: u64 = KVA + 0xe_0000;
    let (mut asc, scene, _) = gpu_with_job();
    render_without_its_fragment_job(&mut asc, &scene, CONTEXT);
    let saved = asc.save_state().unwrap();
    let restored = |saved: &[u8]| {
        let seen = Seen::default();
        let firmware = Firmware::new("apple/agx-test", scene.memory.clone(), REGIONS)
            .with_renderer(Box::new(seen.clone()));
        let mut other = gpu_of(&scene.memory, firmware);
        other.restore_state(saved).unwrap();
        assert_eq!(left(&mut other), (1, 1));
        destroy_context(&mut other, &scene, 0, CONTEXT);
        (other, seen)
    };
    let (mut new, _) = restored(&saved);
    assert_eq!(left(&mut new), (0, 0));

    let mut old: serde_json::Value = serde_json::from_slice(&saved).unwrap();
    for list in ["streams", "passed"] {
        let entry = old["agx"]["queues"][list][0].as_object_mut().unwrap();
        assert!(entry.remove("context").is_some());
    }
    let (mut old, seen) = restored(&serde_json::to_vec(&old).unwrap());
    assert_eq!(left(&mut old), (1, 1));
    let stream = stream_of_the_fragment_job(&mut old, &scene, &seen);
    assert_eq!(stream, fuzzing::VDM_STREAM);
}

/// Reviewer note N2 of #1711: after a restore in a new process, whose
/// clock starts again near 0, the next job's timestamps are not before
/// the last ones of the snapshot.
#[test]
fn timestamps_carry_on_after_a_restore_in_a_new_process() {
    let (mut asc, scene, _) = gpu_with_job();
    doorbell(
        &mut asc,
        scene.kick(pipe::FRAGMENT, fuzzing::FRAG_INFO, 2, fuzzing::FRAG_SLOT),
    );
    doorbell(
        &mut asc,
        scene.kick(pipe::VERTEX, fuzzing::VTX_INFO, 2, fuzzing::VTX_SLOT),
    );
    let end = scene.kread64(fuzzing::TIMESTAMPS + 0x18);
    assert!(end > 0);
    let saved = asc.save_state().unwrap();
    assert!(asc.agx_function().unwrap().save().last_timestamp >= end);
    // The new process: a clock that reads 5.
    let firmware =
        Firmware::new("apple/agx-test", scene.memory.clone(), REGIONS).with_clock(Arc::new(|| 5));
    let mut other = Asc::agx(
        "apple/asc-agx-test",
        firmware,
        Firmware::dma(scene.memory.clone(), REGIONS),
    );
    let lines: [Arc<Line>; 4] = Default::default();
    other
        .mailbox()
        .set_irqs(lines.map(|line| line as Arc<dyn IrqLine>));
    other.restore_state(&saved).unwrap();
    // The same job again, as the driver queues its next one.
    scene.write_render_job();
    doorbell(
        &mut other,
        scene.kick(pipe::FRAGMENT, fuzzing::FRAG_INFO, 2, fuzzing::FRAG_SLOT),
    );
    doorbell(
        &mut other,
        scene.kick(pipe::VERTEX, fuzzing::VTX_INFO, 2, fuzzing::VTX_SLOT),
    );
    let start = scene.kread64(fuzzing::TIMESTAMPS + 0x10);
    assert!(start >= end, "{start} after {end}");
    assert!(scene.kread64(fuzzing::TIMESTAMPS + 0x18) >= start);
}

/// A snapshot taken while the firmware is halted keeps the halt and the
/// fault information: the restored firmware resumes on the driver's
/// `resume`.
#[test]
fn a_snapshot_keeps_the_halt_and_the_fault_information() {
    let (mut asc, scene, _) = gpu_with_job();
    scene.kwrite64(fuzzing::RUN_VERTEX + 0x40 + 0x90, UNMAPPED);
    doorbell(
        &mut asc,
        scene.kick(pipe::VERTEX, fuzzing::VTX_INFO, 2, fuzzing::VTX_SLOT),
    );
    let info = fault_register(&mut asc);
    assert_ne!(info, 0);
    let saved = asc.save_state().unwrap();
    let mut other = gpu(&scene.memory);
    other.restore_state(&saved).unwrap();
    assert_eq!(fault_register(&mut other), info);
    assert!(other.agx_function().unwrap().state().queues.halt.is_some());
    driver_recovers(&scene);
    other.poll_firmware();
    assert_eq!(fault_register(&mut other), 0);
    assert_eq!(
        stamp(&scene, fuzzing::STAMPS, fuzzing::VTX_SLOT),
        fuzzing::VTX_VALUE
    );
}

/// The power domain `ps_gfx` goes off under the driver (an unbind): the
/// GPU's CPU stops and the firmware keeps nothing, the fault information
/// included. On again, the driver's next `RUN` brings the magic back, as
/// at the first probe.
#[test]
fn ps_gfx_off_takes_the_gpu_state_and_the_next_run_starts_it_again() {
    let (mut asc, scene, _) = gpu_with_job();
    scene.kwrite64(fuzzing::RUN_VERTEX + 0x40 + 0x90, UNMAPPED);
    doorbell(
        &mut asc,
        scene.kick(pipe::VERTEX, fuzzing::VTX_INFO, 2, fuzzing::VTX_SLOT),
    );
    assert_ne!(fault_register(&mut asc), 0);
    asc.power(false);
    assert!(!asc.running());
    assert_eq!(fault_register(&mut asc), 0);
    assert_eq!(
        asc.agx_function().unwrap().state(),
        &FirmwareState::default()
    );
    asc.power(true);
    assert!(!asc.running());
    scene
        .memory
        .write_obj(0u64, GuestAddress(REGIONS.handoff + handoff::MAGIC_FW))
        .unwrap();
    start_cpu(&mut asc);
    let handoff = Handoff::new(&scene.memory, REGIONS.handoff);
    assert_eq!(handoff.read_u64(handoff::MAGIC_FW), MAGIC);
}

/// Card #3095, stop G604: at a system sleep the AP stops the GPU's CPU and
/// then `ps_gfx`. At the wake it starts the CPU and names in its replies to
/// the map the endpoints that it keeps. RTKit is on again with the buffers
/// that it had, and a job runs with no second init message.
#[test]
fn a_system_sleep_keeps_the_firmware_state_and_a_warm_start_takes_it_back() {
    let (mut asc, scene, _) = gpu_with_job();
    let before = asc.agx_function().unwrap().state().clone();
    assert!(before.init.is_some() && before.initialized);
    poll(&mut asc);
    asc.write(asc::CPU_CTRL, &0u32.to_le_bytes());
    asc.power(false);
    assert!(asc.agx_function().unwrap().state().init.is_none());
    let saved = asc.save_state().unwrap();
    asc.restore_state(&saved).unwrap();
    asc.power(true);
    start_cpu(&mut asc);
    send(
        &mut asc,
        EP_MGMT,
        with_kind(MGMT_HELLO_REPLY, 12 | (12 << 16)),
    );
    // Each group of the map, answered with its own bits.
    for _ in 0..2 {
        for (ep, msg) in poll(&mut asc) {
            if (ep, kind(msg)) == (EP_MGMT, MGMT_EPMAP) {
                let more = if msg & EPMAP_LAST != 0 { 0 } else { EPMAP_MORE };
                send(&mut asc, EP_MGMT, msg | more);
            }
        }
    }
    assert_eq!(asc.rtkit().phase(), Phase::Running);
    assert_eq!(asc.agx_function().unwrap().state().init, before.init);
    assert!(asc.agx_function().unwrap().state().initialized);
    doorbell(
        &mut asc,
        scene.kick(pipe::VERTEX, fuzzing::VTX_INFO, 2, fuzzing::VTX_SLOT),
    );
    assert_eq!(
        stamp(&scene, fuzzing::STAMPS, fuzzing::VTX_SLOT),
        fuzzing::VTX_VALUE
    );
}

/// The power manager tells the GPU when `ps_gfx` is gated and when it is
/// on again, once each.
#[test]
fn the_power_manager_tells_a_wired_domain_when_it_is_gated() {
    use crate::apple::pmgr::{PS_ACTIVE, PowerManager};
    let told = Arc::new(Mutex::new(Vec::new()));
    let mut pmgr = PowerManager::pmgr();
    pmgr.set_power_hook(0x3f8, {
        let told = told.clone();
        move |on| told.lock().unwrap().push(on)
    });
    pmgr.write_register(0x3f8, PS_ACTIVE);
    pmgr.write_register(0x3f8, 0);
    pmgr.write_register(0x3f8, 0);
    pmgr.write_register(0x3f0, 0);
    pmgr.write_register(0x3f8, PS_ACTIVE);
    assert_eq!(*told.lock().unwrap(), vec![false, true]);
}

/// A full event channel keeps the fired slots until the driver reads, and
/// the firmware's next look delivers them.
#[test]
fn fired_slots_wait_for_room_in_the_event_channel() {
    let (mut asc, scene, _) = gpu_with_job();
    let event_state = fuzzing::ring_state(fuzzing::EVENT);
    // The firmware's write pointer one behind the driver's read pointer.
    scene.kwrite32(event_state + 0x20, 9);
    scene.kwrite32(event_state, 10);
    doorbell(
        &mut asc,
        scene.kick(pipe::FRAGMENT, fuzzing::FRAG_INFO, 2, fuzzing::FRAG_SLOT),
    );
    doorbell(
        &mut asc,
        scene.kick(pipe::VERTEX, fuzzing::VTX_INFO, 2, fuzzing::VTX_SLOT),
    );
    assert_eq!(poll(&mut asc), vec![]);
    assert_ne!(asc.agx_function().unwrap().state().queues.fired, [0; 4]);
    // The driver reads one message. The firmware's next look (at any
    // access of the mailbox) writes the Flag, whose doorbell the look after
    // finds.
    scene.kwrite32(event_state, 11);
    read32(&mut asc, M + mailbox::I2A_CONTROL);
    assert_eq!(poll(&mut asc), vec![RX_DOORBELL]);
    assert_eq!(
        event(&scene, 9),
        (
            1,
            [1 << fuzzing::VTX_SLOT | 1 << fuzzing::FRAG_SLOT, 0, 0, 0]
        )
    );
    assert_eq!(scene.kread32(event_state + 0x20), 10);
}

/// A snapshot between the fragment kick and the vertex kick keeps the
/// waiting queue: the restored firmware completes both jobs.
#[test]
fn a_snapshot_keeps_a_queue_that_waits_at_its_barrier() {
    let (mut asc, scene, _) = gpu_with_job();
    doorbell(
        &mut asc,
        scene.kick(pipe::FRAGMENT, fuzzing::FRAG_INFO, 2, fuzzing::FRAG_SLOT),
    );
    let saved = asc.save_state().unwrap();
    let mut other = gpu(&scene.memory);
    other.restore_state(&saved).unwrap();
    assert_eq!(other.agx_function().unwrap().state().queues.queues.len(), 1);
    doorbell(
        &mut other,
        scene.kick(pipe::VERTEX, fuzzing::VTX_INFO, 2, fuzzing::VTX_SLOT),
    );
    assert_eq!(poll(&mut other), vec![RX_DOORBELL]);
    assert_eq!(
        stamp(&scene, fuzzing::STAMPS, fuzzing::FRAG_SLOT),
        fuzzing::FRAG_VALUE
    );
}

/// The layouts of G13 at 13.5: the sizes of the commands and operations,
/// and the offsets that the driver's field names give where they are of
/// an older layout plus the fields 13.5 added before them.
#[test]
fn the_job_layouts_of_g13_at_13_5_match_the_driver() {
    use super::queue::{layout, op};
    assert_eq!(super::queue::pipe::SIZE, 0x30);
    assert_eq!(super::queue::queue_info::SIZE, 0xb8);
    assert_eq!(super::queue::fwctl::SIZE, 0x14);
    assert_eq!(layout::barrier::SIZE, 0x40);
    assert_eq!(layout::init_buffer::SIZE, 0x20);
    assert_eq!(layout::meta::SIZE, 0x2c);
    assert_eq!(layout::vertex::SIZE, 0x608);
    // RunFragment: `unk_878` is named by its offset before `counter` and
    // the two `unk3` of `AuxFBInfo` (8 bytes each) came in; after it the
    // encoder parameters (0x28) and five words, then the meta.
    assert_eq!(layout::fragment::SIZE, 0x96c);
    assert_eq!(layout::fragment::META, 0x878 + 0x18 + 4 + 0x28 + 5 * 4);
    assert_eq!(layout::compute::SIZE, 0x31c);
    // The operations: `unk_178` of StartVertex is at 0x178 before
    // `counter` and `notifier_buf` came in.
    assert_eq!(op::size(op::START_VERTEX), Some(0x178 + 0x10 + 4));
    assert_eq!(op::size(op::START_FRAGMENT), Some(0x1ac));
    assert_eq!(op::size(op::START_COMPUTE), Some(0x16c));
    assert_eq!(op::size(op::FINALIZE_VERTEX), Some(0x84));
    assert_eq!(op::size(op::FINALIZE_FRAGMENT), Some(0xb4));
    assert_eq!(op::size(op::FINALIZE_COMPUTE), Some(0x7c));
    assert_eq!(op::size(op::TIMESTAMP), Some(0x3c));
    assert_eq!(op::size(0x33), None);
    assert_eq!(
        op::start_fragment::ATTACHMENTS + op::ATTACHMENTS_COUNT + 4 + 4 + 8 + 8,
        0x1ac
    );
}

// Card GZ32x (GD35): the machine's poll does not wait for a job, and a
// long call is named.

/// A renderer that says it is inside a job and waits for the test to let
/// it go.
struct Gate {
    entered: std::sync::mpsc::Sender<()>,
    release: std::sync::mpsc::Receiver<()>,
}

impl Renderer for Gate {
    fn run(&mut self, _: &Job, _: &mut UserVm) -> Result<(), RenderError> {
        self.entered.send(()).unwrap();
        self.release.recv().unwrap();
        Ok(())
    }
}

/// GD35, GF66: while a doorbell write is inside a job on one thread, the
/// machine's GPU step on another returns and polls nothing; after the
/// release the job's `Flag` is in the event channel, with the receive
/// doorbell, and the step polls again.
#[test]
fn the_machines_gpu_step_does_not_wait_for_a_job_in_a_doorbell_write() {
    let (entered, inside) = std::sync::mpsc::channel();
    let (release, held) = std::sync::mpsc::channel();
    let gate = Gate {
        entered,
        release: held,
    };
    let ticks = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let clock: Clock = Arc::new(move || ticks.fetch_add(1000, Ordering::SeqCst) + 1000);
    let (asc, scene) = gpu_with(Box::new(gate), clock);
    let asc = Arc::new(parking_lot::Mutex::new(asc));
    let vtx = scene.kick(pipe::VERTEX, fuzzing::VTX_INFO, 2, fuzzing::VTX_SLOT);
    let vcpu = {
        let asc = asc.clone();
        std::thread::Builder::new()
            .name("vcpu-test".into())
            .spawn(move || doorbell(&mut asc.lock(), vtx))
            .unwrap()
    };
    inside.recv().unwrap();
    // The job is inside the renderer: the step returns without the ASC.
    assert!(!Asc::poll_unless_busy(&asc));
    assert_eq!(event(&scene, 0), (0, [0; 4]));
    release.send(()).unwrap();
    vcpu.join().unwrap();
    assert_eq!(
        event(&scene, 0),
        (event_msg::FLAG, [1 << fuzzing::VTX_SLOT, 0, 0, 0])
    );
    assert_eq!(poll(&mut asc.lock()), vec![RX_DOORBELL]);
    assert!(Asc::poll_unless_busy(&asc));
}

/// A renderer that takes `self.1` ns of the call clock it shares and
/// nothing of the job clock.
struct Takes(Arc<std::sync::atomic::AtomicU64>, u64);

impl Renderer for Takes {
    fn run(&mut self, _: &Job, _: &mut UserVm) -> Result<(), RenderError> {
        self.0.fetch_add(self.1, Ordering::SeqCst);
        Ok(())
    }
}

/// The render job of [`Scene`] as one call: the fragment queue's doorbell
/// waits at its barrier, and the vertex queue's runs both jobs, each of
/// `each` ns of the test's call clock. The last line of a long call.
fn render_in_one_call(each: u64) -> Option<String> {
    let now = Arc::new(std::sync::atomic::AtomicU64::new(1));
    let ticks = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let clock: Clock = Arc::new(move || ticks.fetch_add(1000, Ordering::SeqCst) + 1000);
    let (mut asc, scene) = gpu_with(Box::new(Takes(now.clone(), each)), clock);
    asc.agx_function()
        .unwrap()
        .set_call_clock(Arc::new(move || now.load(Ordering::SeqCst)));
    let frag = scene.kick(pipe::FRAGMENT, fuzzing::FRAG_INFO, 2, fuzzing::FRAG_SLOT);
    doorbell(&mut asc, frag);
    assert_eq!(asc.agx_function().unwrap().long_call(), None);
    let vtx = scene.kick(pipe::VERTEX, fuzzing::VTX_INFO, 2, fuzzing::VTX_SLOT);
    doorbell(&mut asc, vtx);
    assert_eq!(poll(&mut asc), vec![RX_DOORBELL]);
    assert_eq!(asc.agx_function().unwrap().state().queues.jobs, [1, 1, 0]);
    asc.agx_function().unwrap().long_call().map(str::to_owned)
}

/// GD35, GU32: a call that runs two jobs of 3 s gives one line that names
/// 6 s, two jobs and the thread; a call of 0.5 s gives none. The clock is
/// the test's.
#[test]
fn a_call_past_one_second_is_named_with_its_time_its_jobs_and_its_thread() {
    let thread = std::thread::current().name().unwrap().to_owned();
    assert_eq!(
        render_in_one_call(3_000_000_000),
        Some(format!(
            "one call on the thread {thread} ran 2 jobs in 6.000 s"
        ))
    );
    assert_eq!(render_in_one_call(250_000_000), None);
    assert_eq!(long_call_line(LONG_CALL_NS, 1, "t"), None);
    assert_eq!(long_call_line(3_000_000_000, 0, "t"), None);
    assert_eq!(
        long_call_line(LONG_CALL_NS + 1_500_000, 1, "vcpu-4").as_deref(),
        Some("one call on the thread vcpu-4 ran 1 job in 1.001 s")
    );
}

/// GZ32t (Q2 of GZ32o): a probe's keys of which one has a 32-bit offset
/// below zero (`translate::BELOW_ZERO_KEY`) are refused as rung 3 before
/// a descriptor is read, even where the address of that key is mapped;
/// the same keys without the bit read their descriptors.
#[test]
fn a_table_with_a_key_below_zero_is_refused_as_rung_3_before_it_is_read() {
    use vmlab_hv_agx::translate::BELOW_ZERO_KEY;
    let scene = Scene::new();
    let mut users = UserVm::new(scene.memory.clone(), REGIONS.ttbs);
    let first = fuzzing::ATTACHMENT + 0x40;
    let second = fuzzing::ATTACHMENT + 0x80;
    let keys = [first, second];
    let table = draw::read_table(&mut users, fuzzing::VM_SLOT, &keys).unwrap();
    assert_eq!(table.textures.len(), 2);
    let marked = [first, second | BELOW_ZERO_KEY];
    let why = draw::read_table(&mut users, fuzzing::VM_SLOT, &marked).unwrap_err();
    assert!(why.starts_with("rung 3 of GD18 (GX16): 1 key(s)"), "{why}");
    assert!(why.contains(&format!("{second:#x}")), "{why}");
}
