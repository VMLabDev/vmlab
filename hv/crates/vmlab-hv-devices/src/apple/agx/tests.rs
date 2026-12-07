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
    let firmware = Firmware::new("apple/agx-test", memory.clone(), REGIONS);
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
    assert!(!handoff.write_magic());
    assert_eq!(memory.read_obj::<u8>(at(handoff::LOCK_FW)).unwrap(), 0);
    assert_eq!(handoff.read_u64(handoff::MAGIC_FW), 0);
    // The AP holds it and gave the turn to the firmware (its unlock sets
    // 1): the firmware still waits for its lock to drop.
    memory.write_obj(1u32, at(handoff::TURN)).unwrap();
    assert!(!handoff.try_lock());
    assert_eq!(memory.read_obj::<u8>(at(handoff::LOCK_FW)).unwrap(), 0);
    // The AP unlocks: the magic goes in.
    memory.write_obj(0u8, at(handoff::LOCK_AP)).unwrap();
    assert!(handoff.write_magic());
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
    let wptr = put_device_control(&memory, device_control::INITIALIZE);
    send(
        &mut asc,
        EP_FIRMWARE,
        (MSG_INIT << MSG_SHIFT) | (INIT & ((1 << INIT_DATA_BITS) - 1)),
    );
    assert!(!asc.agx_function().unwrap().state().initialized);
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
    let refusal = initdata::read(&vm, INIT).unwrap_err().to_string();
    assert!(refusal.contains("not G13 at 13.5"), "{refusal}");
    // A pointer that does not map is named.
    write_init_data(&memory, initdata::VER_INFO);
    kwrite(&memory, RUNTIME, &(KVA + PAGES * uat::PAGE).to_le_bytes());
    let refusal = initdata::read(&vm, INIT).unwrap_err().to_string();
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
