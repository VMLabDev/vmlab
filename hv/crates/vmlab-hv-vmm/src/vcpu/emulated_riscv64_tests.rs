//! A test VM of one emulated riscv64 hart behind the vCPU seam (phase 3b,
//! card C6): RAM, and the devices of `virt` at their addresses (the CLINT,
//! the PLIC, the 16550 over MMIO and the test device). The guest writes to
//! the UART, takes the interrupts of the CLINT and of the UART through the
//! PLIC, and powers the machine off through the test device.
//!
//! The tests wait for the machine to end, without a time limit: each guest
//! ends itself.

use std::io::Write;
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use parking_lot::{Condvar, Mutex};
use vm_memory::{Bytes, GuestAddress};
use vmlab_hv_devices::pl031::Clock;
use vmlab_hv_devices::riscv::clint::{self, Clint, ClintRegisters};
use vmlab_hv_devices::riscv::plic::{self, Plic, PlicRegisters};
use vmlab_hv_devices::riscv::sifive_test::{self, Action, SifiveTest};
use vmlab_hv_devices::riscv::uart::{self, Uart};
use vmlab_hv_devices::serial::{Serial, SerialOut};
use vmlab_hv_devices::{BusDevice, GuestMemory};
use vmlab_hv_proto::control::ShutdownReason;
use vmlab_hv_tcg_rv64::{Privilege, State};

use super::emulated::riscv64::Rv64Vcpu;
use super::guest_bus::GuestBus;
use super::{Kick, VcpuBackend, VcpuHost, VcpuState, VcpuThread};
use crate::bus::MmioBus;
use crate::vm::ExitReason;

const RAM: u64 = 0x8000_0000;
const RAM_SIZE: usize = 2 << 20;
const TEST: u64 = 0x0010_0000;
const CLINT: u64 = 0x0200_0000;
const PLIC: u64 = 0x0c00_0000;
const UART: u64 = 0x1000_0000;
const UART_SOURCE: usize = 10;
/// Where the trap handler and the data of a program are.
const HANDLER: u64 = RAM + 0x400;
const MESSAGE: u64 = RAM + 0x800;

/// The time of the host since the machine was made.
struct HostClock(Instant);

impl Clock for HostClock {
    fn now_ns(&self) -> u64 {
        self.0.elapsed().as_nanos() as u64
    }
}

/// The machine of the tests: a run state, a bus, and the test device's
/// power-off and reset.
#[derive(Default)]
struct TestHost {
    bus: OnceLock<MmioBus>,
    test: OnceLock<Arc<Mutex<SifiveTest>>>,
    exit: Mutex<Option<ExitReason>>,
    ended: Condvar,
    kicks: Mutex<Vec<(u8, Kick)>>,
    resets: Mutex<usize>,
}

impl TestHost {
    fn wait_exit(&self) -> ExitReason {
        let mut exit = self.exit.lock();
        while exit.is_none() {
            self.ended.wait(&mut exit);
        }
        exit.clone().unwrap()
    }
}

impl VcpuHost for TestHost {
    fn should_run(&self, _id: u8) -> bool {
        self.exit.lock().is_none()
    }

    fn exited(&self) -> bool {
        self.exit.lock().is_some()
    }

    fn park(&self, _id: u8) {}

    fn register(&self, id: u8, kick: Kick) {
        self.kicks.lock().push((id, kick));
    }

    fn unregister(&self, id: u8, _kick: &Kick) {
        self.kicks.lock().retain(|(vcpu, _)| *vcpu != id);
    }

    fn mmio_read(&self, address: u64, data: &mut [u8]) -> bool {
        match self.bus.get().filter(|bus| bus.covers(address)) {
            Some(bus) => {
                bus.read(address, data);
                true
            }
            None => {
                data.fill(0xff);
                false
            }
        }
    }

    fn mmio_write(&self, address: u64, data: &[u8]) -> bool {
        let Some(bus) = self.bus.get().filter(|bus| bus.covers(address)) else {
            return false;
        };
        bus.write(address, data);
        // The test device asks; the machine does, at once.
        let action = self.test.get().and_then(|test| test.lock().take_action());
        match action {
            Some(Action::PowerOff) => {
                self.request_exit(ExitReason::Shutdown(ShutdownReason::GuestShutdown))
            }
            Some(Action::Fail(code)) => {
                self.request_exit(ExitReason::Error(format!("the guest failed with {code}")))
            }
            Some(Action::Reset) => self.request_reset(),
            None => {}
        }
        true
    }

    fn request_exit(&self, reason: ExitReason) {
        self.exit.lock().get_or_insert(reason);
        self.ended.notify_all();
        for (_, kick) in self.kicks.lock().iter() {
            kick.kick();
        }
    }

    fn request_reset(&self) {
        *self.resets.lock() += 1;
    }
}

#[derive(Clone, Default)]
struct Output(Arc<Mutex<Vec<u8>>>);

impl Write for Output {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Output {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock()).into_owned()
    }
}

// ---- a few instructions of RV64I and Zicsr ---------------------------------

const ZERO: u32 = 0;
const T0: u32 = 5;
const T1: u32 = 6;
const T2: u32 = 7;

fn i_type(opcode: u32, funct3: u32, rd: u32, rs1: u32, imm: i32) -> u32 {
    ((imm as u32 & 0xfff) << 20) | rs1 << 15 | funct3 << 12 | rd << 7 | opcode
}

fn addi(rd: u32, rs1: u32, imm: i32) -> u32 {
    i_type(0x13, 0, rd, rs1, imm)
}

fn addiw(rd: u32, rs1: u32, imm: i32) -> u32 {
    i_type(0x1b, 0, rd, rs1, imm)
}

fn lbu(rd: u32, rs1: u32, imm: i32) -> u32 {
    i_type(0x03, 4, rd, rs1, imm)
}

fn lw(rd: u32, rs1: u32, imm: i32) -> u32 {
    i_type(0x03, 2, rd, rs1, imm)
}

fn ld(rd: u32, rs1: u32, imm: i32) -> u32 {
    i_type(0x03, 3, rd, rs1, imm)
}

fn store(funct3: u32, rs2: u32, rs1: u32, imm: i32) -> u32 {
    let imm = imm as u32;
    ((imm >> 5) & 0x7f) << 25 | rs2 << 20 | rs1 << 15 | funct3 << 12 | (imm & 0x1f) << 7 | 0x23
}

fn sb(rs2: u32, rs1: u32, imm: i32) -> u32 {
    store(0, rs2, rs1, imm)
}

fn sw(rs2: u32, rs1: u32, imm: i32) -> u32 {
    store(2, rs2, rs1, imm)
}

fn sd(rs2: u32, rs1: u32, imm: i32) -> u32 {
    store(3, rs2, rs1, imm)
}

/// `beq rs1, rs2, offset`, the offset in bytes.
fn beq(rs1: u32, rs2: u32, offset: i32) -> u32 {
    let imm = offset as u32;
    ((imm >> 12) & 1) << 31
        | ((imm >> 5) & 0x3f) << 25
        | rs2 << 20
        | rs1 << 15
        | ((imm >> 1) & 0xf) << 8
        | ((imm >> 11) & 1) << 7
        | 0x63
}

/// `jal rd, offset`, the offset in bytes.
fn jal(rd: u32, offset: i32) -> u32 {
    let imm = offset as u32;
    ((imm >> 20) & 1) << 31
        | ((imm >> 1) & 0x3ff) << 21
        | ((imm >> 11) & 1) << 20
        | ((imm >> 12) & 0xff) << 12
        | rd << 7
        | 0x6f
}

fn lui(rd: u32, upper: u32) -> u32 {
    (upper << 12) | rd << 7 | 0x37
}

fn auipc(rd: u32, upper: u32) -> u32 {
    (upper << 12) | rd << 7 | 0x17
}

fn csrrw(rd: u32, csr: u16, rs1: u32) -> u32 {
    (u32::from(csr) << 20) | rs1 << 15 | 1 << 12 | rd << 7 | 0x73
}

fn csrrs(rd: u32, csr: u16, rs1: u32) -> u32 {
    (u32::from(csr) << 20) | rs1 << 15 | 2 << 12 | rd << 7 | 0x73
}

const WFI: u32 = 0x1050_0073;
const MSTATUS: u16 = 0x300;
const MIE: u16 = 0x304;
const MTVEC: u16 = 0x305;
const MCAUSE: u16 = 0x342;
const MHARTID: u16 = 0xf14;

/// A program at `base`, built one instruction at a time.
struct Asm {
    base: u64,
    words: Vec<u32>,
}

impl Asm {
    fn at(base: u64) -> Self {
        Self {
            base,
            words: Vec::new(),
        }
    }

    fn pc(&self) -> u64 {
        self.base + 4 * self.words.len() as u64
    }

    fn push(&mut self, words: impl IntoIterator<Item = u32>) -> &mut Self {
        self.words.extend(words);
        self
    }

    /// `rd` = `value`, a value below 2^31.
    fn li(&mut self, rd: u32, value: u64) -> &mut Self {
        assert!(value < 1 << 31);
        let upper = ((value + 0x800) >> 12) as u32;
        let lower = (value as i64 - (i64::from(upper) << 12)) as i32;
        self.push([lui(rd, upper & 0xf_ffff), addiw(rd, rd, lower)])
    }

    /// `rd` = the address `target`, relative to the PC.
    fn la(&mut self, rd: u32, target: u64) -> &mut Self {
        let offset = target.wrapping_sub(self.pc()) as i64;
        let upper = ((offset + 0x800) >> 12) as u32;
        let lower = (offset - (i64::from(upper as i32) << 12)) as i32;
        self.push([auipc(rd, upper & 0xf_ffff), addi(rd, rd, lower)])
    }

    /// Write the byte in `rs` to the UART.
    fn putc(&mut self, rs: u32) -> &mut Self {
        self.li(T0, UART).push([sb(rs, T0, 0)])
    }

    /// Power the machine off through the test device, and spin.
    fn power_off(&mut self) -> &mut Self {
        self.li(T0, TEST)
            .li(T1, 0x5555)
            .push([sw(T1, T0, 0), jal(ZERO, 0)])
    }

    fn bytes(&self) -> Vec<u8> {
        self.words
            .iter()
            .flat_map(|word| word.to_le_bytes())
            .collect()
    }
}

/// The trap handler of the tests: write `'0'` plus the low bits of
/// `mcause`, then `'0'` plus what the claim register of context 0 of the
/// PLIC gives, and power off.
fn report_handler() -> Asm {
    let mut handler = Asm::at(HANDLER);
    handler
        .push([csrrs(T2, MCAUSE, ZERO), addi(T2, T2, 0x30)])
        .putc(T2)
        .li(T1, PLIC + 0x20_0004)
        .push([lw(T2, T1, 0), addi(T2, T2, 0x30)])
        .putc(T2)
        .power_off();
    handler
}

/// One emulated hart with RAM and the devices of `virt`.
struct TestVm {
    host: Arc<TestHost>,
    output: Output,
    vcpu: Arc<Mutex<Rv64Vcpu>>,
    thread: Option<VcpuThread>,
}

impl TestVm {
    /// A machine that runs `program` from the start of RAM in M-mode, with
    /// `handler` at `HANDLER` and `message` at `MESSAGE`.
    fn start(program: &Asm, handler: &Asm, message: &[u8]) -> Self {
        let host = Arc::new(TestHost::default());
        let memory = GuestMemory::from_ranges(&[(GuestAddress(RAM), RAM_SIZE)]).unwrap();
        memory
            .write_slice(&program.bytes(), GuestAddress(program.base))
            .unwrap();
        memory
            .write_slice(&handler.bytes(), GuestAddress(handler.base))
            .unwrap();
        memory.write_slice(message, GuestAddress(MESSAGE)).unwrap();
        let bus = GuestBus::new(memory, host.clone(), 1).unwrap();
        let state = State {
            pc: RAM,
            privilege: Privilege::Machine,
            ..State::default()
        };
        let mut vcpu = Rv64Vcpu::new(0, bus, state);
        let lines = vcpu.lines();
        let clint = Clint::new(Arc::new(HostClock(Instant::now())), vec![lines.clint()]);
        vcpu.set_clint(clint.clone());
        let plic = Plic::new(vec![
            lines.machine_external.clone(),
            lines.supervisor_external.clone(),
        ]);
        let output = Output::default();
        let uart = Uart::new(Serial::new(
            "uart",
            SerialOut::new(Box::new(output.clone())),
            Plic::input(&plic, UART_SOURCE),
        ));
        let test = Arc::new(Mutex::new(SifiveTest::new()));
        let mut devices = MmioBus::new();
        let mut on_bus = |base, size, device: Arc<Mutex<dyn BusDevice>>| {
            devices.register(base, size, device).unwrap();
        };
        on_bus(TEST, sifive_test::SIZE, test.clone());
        on_bus(
            CLINT,
            clint::SIZE,
            Arc::new(Mutex::new(ClintRegisters(clint))),
        );
        on_bus(PLIC, plic::SIZE, Arc::new(Mutex::new(PlicRegisters(plic))));
        on_bus(UART, uart::SIZE, Arc::new(Mutex::new(uart)));
        assert!(host.bus.set(devices).is_ok());
        assert!(host.test.set(test).is_ok());
        let vcpu = Arc::new(Mutex::new(vcpu));
        let thread = VcpuThread::spawn_backend(0, vcpu.clone(), host.clone()).unwrap();
        Self {
            host,
            output,
            vcpu,
            thread: Some(thread),
        }
    }

    /// Wait for the guest to end the machine, and for the vCPU thread.
    fn finish(&mut self) -> ExitReason {
        let reason = self.host.wait_exit();
        self.thread.take().unwrap().join();
        reason
    }
}

impl Drop for TestVm {
    fn drop(&mut self) {
        self.host
            .request_exit(ExitReason::Shutdown(ShutdownReason::HostRequest));
        if let Some(thread) = self.thread.take() {
            thread.join();
        }
    }
}

const POWERED_OFF: ExitReason = ExitReason::Shutdown(ShutdownReason::GuestShutdown);

/// Interrupts on: the handler at `mtvec`, the enables of `mie`, then
/// `mstatus.MIE`.
fn interrupts_on(program: &mut Asm, mie: u64) {
    program
        .la(T0, HANDLER)
        .push([csrrw(ZERO, MTVEC, T0)])
        .li(T0, mie)
        .push([csrrs(ZERO, MIE, T0)])
        .li(T0, 8)
        .push([csrrs(ZERO, MSTATUS, T0)]);
}

#[test]
fn one_emulated_hart_writes_to_the_uart_and_powers_off() {
    let mut program = Asm::at(RAM);
    // `mhartid` as a digit, then the message, byte by byte.
    program
        .push([csrrs(T2, MHARTID, ZERO), addi(T2, T2, 0x30)])
        .putc(T2)
        .la(T1, MESSAGE)
        .li(T0, UART);
    let top = program.pc();
    program.push([
        lbu(T2, T1, 0),
        beq(T2, ZERO, 16),
        sb(T2, T0, 0),
        addi(T1, T1, 1),
    ]);
    let back = top as i64 - program.pc() as i64;
    program.push([jal(ZERO, back as i32)]).power_off();
    let mut vm = TestVm::start(
        &program,
        &Asm::at(HANDLER),
        b": hello from a riscv64 hart\n\0",
    );
    assert_eq!(vm.finish(), POWERED_OFF);
    assert_eq!(vm.output.text(), "0: hello from a riscv64 hart\n");
    // The state of the stopped hart: in M-mode, at the spin after the
    // store to the test device.
    let VcpuState::Riscv64(state) = vm.vcpu.lock().state().unwrap() else {
        panic!("an emulated riscv64 vCPU has riscv64 registers");
    };
    assert_eq!(state.privilege, Privilege::Machine);
    assert_eq!(state.pc, program.pc() - 4);
    assert_eq!(state.x[T1 as usize], 0x5555);
}

#[test]
fn the_uart_interrupts_the_hart_through_the_plic() {
    let mut program = Asm::at(RAM);
    // Source 10 at priority 1 on context 0 (M-mode of hart 0), threshold 0.
    program
        .li(T0, PLIC + 4 * UART_SOURCE as u64)
        .li(T1, 1)
        .push([sw(T1, T0, 0)])
        .li(T0, PLIC + 0x2000)
        .li(T1, 1 << UART_SOURCE)
        .push([sw(T1, T0, 0)]);
    // MEIE, then the transmit interrupt of the UART, which is pending at
    // once with an empty transmitter.
    interrupts_on(&mut program, 1 << 11);
    program
        .li(T0, UART)
        .li(T1, 2)
        .push([sb(T1, T0, 1), WFI, jal(ZERO, -4)]);
    let mut vm = TestVm::start(&program, &report_handler(), &[]);
    assert_eq!(vm.finish(), POWERED_OFF);
    // Machine external interrupt 11, and the claim of source 10.
    assert_eq!(vm.output.text(), ";:");
}

#[test]
fn the_clint_timer_wakes_a_halted_hart() {
    let mut program = Asm::at(RAM);
    // `mtimecmp` of hart 0 a millisecond ahead of `mtime`, MTIE, and wait.
    program
        .li(T0, CLINT + 0xbff8)
        .push([ld(T1, T0, 0), addi(T1, T1, 2000), addi(T1, T1, 2000)])
        .push([addi(T1, T1, 2000), addi(T1, T1, 2000), addi(T1, T1, 2000)])
        .li(T0, CLINT + 0x4000)
        .push([sd(T1, T0, 0)]);
    interrupts_on(&mut program, 1 << 7);
    program.push([WFI, jal(ZERO, -4)]);
    let mut vm = TestVm::start(&program, &report_handler(), &[]);
    assert_eq!(vm.finish(), POWERED_OFF);
    // Machine timer interrupt 7, and nothing to claim.
    assert_eq!(vm.output.text(), "70");
    assert!(vm.vcpu.lock().instructions() > 0);
}

#[test]
fn the_software_interrupt_of_the_clint_reaches_the_hart() {
    let mut program = Asm::at(RAM);
    interrupts_on(&mut program, 1 << 3);
    program
        .li(T0, CLINT)
        .li(T1, 1)
        .push([sw(T1, T0, 0), WFI, jal(ZERO, -4)]);
    let mut vm = TestVm::start(&program, &report_handler(), &[]);
    assert_eq!(vm.finish(), POWERED_OFF);
    assert_eq!(vm.output.text(), "30");
}

#[test]
fn the_test_device_resets_and_fails_the_machine() {
    let mut program = Asm::at(RAM);
    program
        .li(T0, TEST)
        .li(T1, 0x7777)
        .push([sw(T1, T0, 0)])
        .li(T1, 0x2a_3333)
        .push([sw(T1, T0, 0), jal(ZERO, 0)]);
    let mut vm = TestVm::start(&program, &Asm::at(HANDLER), &[]);
    assert_eq!(
        vm.finish(),
        ExitReason::Error("the guest failed with 42".into())
    );
    assert_eq!(*vm.host.resets.lock(), 1);
}

/// `jalr rd, imm(rs1)`
fn jalr(rd: u32, rs1: u32, imm: i32) -> u32 {
    i_type(0x67, 0, rd, rs1, imm)
}

const FENCE_I: u32 = 0x0000_100f;

#[test]
fn a_store_into_code_that_the_hart_ran_is_seen_at_the_next_call() {
    // A function in a page of its own: written, called, written again
    // with another body, called again. `GuestBus` lets a hart write a page
    // that holds no translated code without a stamp, so the second call
    // runs the new body only if the translation said that the page holds
    // code (card C7: EDK2 loads a driver over freed code and jumps in).
    const FUNCTION: u64 = RAM + 0x1_0000;
    const RA: u32 = 1;
    const A0: u32 = 10;
    let body = |digit: i32| [addi(A0, ZERO, digit), jalr(ZERO, RA, 0)];
    let mut program = Asm::at(RAM);
    for (round, digit) in [0x31, 0x32].into_iter().enumerate() {
        program.la(T1, FUNCTION);
        for (index, word) in body(digit).into_iter().enumerate() {
            program
                .li(T2, u64::from(word))
                .push([sw(T2, T1, 4 * index as i32)]);
        }
        if round > 0 {
            program.push([FENCE_I]);
        }
        program.push([jalr(RA, T1, 0)]).putc(A0);
    }
    program.power_off();
    let mut vm = TestVm::start(&program, &Asm::at(HANDLER), &[]);
    assert_eq!(vm.finish(), POWERED_OFF);
    assert_eq!(vm.output.text(), "12");
}

/// An `sc` on the bus of a machine of two harts (C10): a store of the other
/// hart into the reserved word after the `lr` fails it, although that store
/// went straight into RAM and moved no stamp; without the store it
/// succeeds. A lost unlock of a ticket lock, and two harts that both took
/// it, looked like this before.
#[test]
fn a_store_of_the_other_hart_after_lr_fails_the_sc_on_a_bus_of_two_harts() {
    use vmlab_hv_tcg::Memory;
    use vmlab_hv_tcg_rv64::exec::{Cpu, Exit};
    const WORD: u64 = RAM + 0x1000;
    // lr.w a0, (t0); sc.w a1, a2, (t0); ecall
    const LR_W: u32 = 0x1002_a52f;
    const SC_W: u32 = 0x18c2_a5af;
    const ECALL: u32 = 0x0000_0073;
    let run = |other_stores: bool| {
        let memory = GuestMemory::from_ranges(&[(GuestAddress(RAM), RAM_SIZE)]).unwrap();
        for (at, word) in [LR_W, SC_W, ECALL].iter().enumerate() {
            memory
                .write_obj(*word, GuestAddress(RAM + at as u64 * 4))
                .unwrap();
        }
        memory.write_obj(5u32, GuestAddress(WORD)).unwrap();
        let bus = GuestBus::new(memory.clone(), Arc::new(TestHost::default()), 2).unwrap();
        let mut other = bus.clone();
        let straight = bus.writes_straight();
        let mut cpu = Cpu::new(bus);
        cpu.trap_exits = true;
        cpu.state = State {
            pc: RAM,
            privilege: Privilege::Machine,
            ..State::default()
        };
        cpu.state.x[5] = WORD;
        cpu.state.x[12] = 7;
        assert_eq!(cpu.run(1), Exit::Budget);
        assert_eq!(cpu.state.x[10], 5);
        if other_stores {
            other.write(WORD, &6u32.to_le_bytes()).unwrap();
        }
        assert!(matches!(cpu.run(10), Exit::Trap(_)));
        let word: u32 = memory.read_obj(GuestAddress(WORD)).unwrap();
        (cpu.state.x[11], word, straight)
    };
    let (failed, word, straight) = run(true);
    assert!(straight, "a host with the barrier writes straight");
    assert_eq!((failed, word), (1, 6), "the store of the other hart stays");
    let (failed, word, _) = run(false);
    assert_eq!((failed, word), (0, 7));
}
