//! Unit tests of the SMC (P3 of phase asahi, N15), through its mailbox as
//! Linux drives it: `apple_rtkit_wake` and the boot of RTKit with its
//! buffers in SRAM, then `macsmc.c`'s `INITIALIZE` and its messages for
//! the keys of `macsmc-reboot.c`, `rtc-macsmc.c`, `gpio-macsmc.c` and
//! `macsmc-hwmon.c`, each as that driver packs it.

use super::*;
use crate::apple::asc::{Asc, MAILBOX};
use crate::apple::mailbox;
use crate::apple::pmic::{self, Pmic};
use crate::apple::rtkit::*;
use std::time::Duration;

const SRAM: u64 = 0x2_3fe0_0000;
const M: u64 = MAILBOX;
/// 2026-12-01 00:00:00 UTC.
const NOW: u64 = 1_796_083_200;

struct Rig {
    asc: Asc,
    sram: Sram,
    pmic: Arc<Mutex<Pmic>>,
    id: u64,
}

fn rig() -> Rig {
    let pmic = Arc::new(Mutex::new(Pmic::new(
        "apple/pmic",
        Arc::new(|| Duration::from_secs(NOW)),
    )));
    let sram = Sram::default();
    let dma: Dma = {
        let sram = sram.clone();
        Arc::new(move |address, bytes: &[u8]| {
            address
                .checked_sub(SRAM)
                .is_some_and(|offset| sram.write(offset, bytes))
        })
    };
    let smc = Smc::new(sram.clone(), SRAM, pmic.clone());
    Rig {
        asc: Asc::smc("apple/smc", smc, dma),
        sram,
        pmic,
        id: 0,
    }
}

impl Rig {
    fn send(&mut self, ep: u8, msg: u64) {
        self.asc.write(M + mailbox::A2I_SEND0, &msg.to_le_bytes());
        self.asc
            .write(M + mailbox::A2I_SEND1, &u64::from(ep).to_le_bytes());
    }

    fn read(&mut self, offset: u64) -> u64 {
        let mut bytes = [0; 8];
        self.asc.read(offset, &mut bytes);
        u64::from_le_bytes(bytes)
    }

    fn read32(&mut self, offset: u64) -> u32 {
        let mut bytes = [0; 4];
        self.asc.read(offset, &mut bytes);
        u32::from_le_bytes(bytes)
    }

    /// apple_mbox_poll: every message of I2A.
    fn poll(&mut self) -> Vec<(u8, u64)> {
        let mut got = Vec::new();
        while self.read32(M + mailbox::I2A_CONTROL) & mailbox::CONTROL_EMPTY == 0 {
            let msg0 = self.read(M + mailbox::I2A_RECV0);
            let msg1 = self.read(M + mailbox::I2A_RECV1);
            got.push((msg1 as u8, msg0));
        }
        got
    }

    fn mgmt(&mut self, kind: u64, rest: u64) -> Vec<(u8, u64)> {
        self.send(EP_MGMT, with_kind(kind, rest));
        self.poll()
    }

    /// Linux's probe of the SMC: `apple_rtkit_wake` (the boot of RTKit,
    /// whose buffers the SMC places in SRAM and the AP does not answer),
    /// the start of endpoint 0x20, and `INITIALIZE`, answered with the
    /// address of the shared buffer.
    fn boot(&mut self) {
        let hello = self.mgmt(MGMT_SET_IOP_PWR_STATE, u64::from(PWR_INIT));
        assert_eq!(
            hello,
            vec![(EP_MGMT, with_kind(MGMT_HELLO, 11 | (12 << 16)))]
        );
        self.mgmt(MGMT_HELLO_REPLY, 12 | (12 << 16));
        self.mgmt(MGMT_EPMAP, EPMAP_MORE);
        self.mgmt(MGMT_EPMAP, (1 << 32) | EPMAP_LAST);
        let mut requests = Vec::new();
        for ep in [EP_CRASHLOG, EP_SYSLOG, EP_IOREPORT] {
            requests.extend(self.mgmt(MGMT_STARTEP, (u64::from(ep) << 32) | STARTEP_FLAG));
        }
        for (ep, msg) in &requests {
            if *ep != EP_MGMT && kind(*msg) != SYSLOG_INIT {
                let iova = msg & ((1 << 44) - 1);
                assert!(
                    (SRAM + SERVICE_BUFFERS..SRAM + SRAM_SIZE).contains(&iova),
                    "endpoint {ep:#x}: a buffer in SRAM, as macsmc's shmem_setup asks: {msg:#x}"
                );
            }
        }
        assert_eq!(
            requests.last(),
            Some(&(
                EP_MGMT,
                with_kind(MGMT_SET_IOP_PWR_STATE_ACK, u64::from(PWR_ON))
            ))
        );
        let on = self.mgmt(MGMT_SET_AP_PWR_STATE, u64::from(PWR_ON));
        assert_eq!(on.len(), 2, "the acknowledgement and a system log entry");
        assert!(
            self.mgmt(MGMT_STARTEP, (u64::from(ENDPOINT) << 32) | STARTEP_FLAG)
                .is_empty()
        );
        self.send(ENDPOINT, u64::from(MSG_INITIALIZE));
        assert_eq!(self.poll(), vec![(ENDPOINT, SRAM + SHMEM)]);
    }

    /// `apple_smc_cmd_locked`: the message with the next id, and the
    /// answer: its result, its size and its data.
    fn command(&mut self, cmd: u8, arg: u32, size: usize, wsize: usize) -> (u8, usize, u32) {
        self.id = (self.id + 1) & 0xf;
        let msg = u64::from(cmd)
            | (size as u64) << 16
            | (wsize as u64) << 24
            | self.id << 12
            | u64::from(arg) << 32;
        self.send(ENDPOINT, msg);
        let answers = self.poll();
        assert_eq!(answers.len(), 1, "{answers:x?}");
        let (ep, answer) = answers[0];
        assert_eq!(ep, ENDPOINT);
        assert_eq!((answer >> 12) & 0xf, self.id, "the id comes back");
        (
            answer as u8,
            ((answer >> 16) & 0xff) as usize,
            (answer >> 32) as u32,
        )
    }

    fn read_key(&mut self, name: &[u8; 4], size: usize) -> Result<Vec<u8>, u8> {
        let (result, got, data) = self.command(MSG_READ_KEY, key(name), size, 0);
        if result != 0 {
            return Err(result);
        }
        assert_eq!(got, size, "{name:?}");
        Ok(if size <= 4 {
            data.to_le_bytes()[..size].to_vec()
        } else {
            self.sram.read(SHMEM, size)
        })
    }

    fn write_key(&mut self, name: &[u8; 4], bytes: &[u8]) -> u8 {
        self.sram.write(SHMEM, bytes);
        self.command(MSG_WRITE_KEY, key(name), bytes.len(), 0).0
    }

    fn rw_key(&mut self, name: &[u8; 4], word: u32) -> Result<u32, u8> {
        self.sram.write(SHMEM, &word.to_le_bytes());
        match self.command(MSG_RW_KEY, key(name), 4, 4) {
            (0, 4, data) => Ok(data),
            (result, ..) => Err(result),
        }
    }

    fn key_by_index(&mut self, index: u32) -> [u8; 4] {
        let (result, size, data) = self.command(MSG_GET_KEY_BY_INDEX, index, 0, 0);
        assert_eq!((result, size), (0, 0));
        // Linux swaps the bytes into an SMC_KEY number.
        data.swap_bytes().to_be_bytes()
    }

    fn mbse(&mut self, action: &[u8; 4]) -> u8 {
        self.write_key(b"MBSE", &key(action).to_le_bytes())
    }
}

#[test]
fn linux_boots_the_smc_from_its_wake_and_reads_the_key_count() {
    let mut rig = rig();
    assert!(rig.poll().is_empty(), "a parked SMC says nothing");
    rig.boot();
    let count = rig.read_key(b"#KEY", 4).unwrap();
    assert_eq!(u32::from_be_bytes(count.try_into().unwrap()), 36);
    // Notifications on, as the probe turns them on.
    assert_eq!(rig.write_key(b"NTAP", &[1]), 0);
    assert_eq!(rig.read_key(b"NTAP", 1).unwrap(), vec![1]);
}

/// MC7c (card #2789): the SMC under the client of the 13.5 kernel, in the
/// order of the trace of that kernel on this model (run `a1`: kinds,
/// endpoints and key names, each number a number of the protocol as
/// Linux names it). The client starts the system endpoints before it
/// answers the first page of the endpoint map, sends a buffer request of
/// the SMC back as it got it, acknowledges the system log, and starts
/// endpoint 0x20 last. Then the keys: the info of a key that the SMC of a
/// Mac mini lacks gets the error with the id (K2), the info of `MBSE` is
/// there, and the restart is `rest` and then `phra`.
#[test]
fn the_client_of_macos_boots_the_smc_and_restarts_the_machine() {
    let mut rig = rig();
    let hello = rig.mgmt(MGMT_SET_IOP_PWR_STATE, u64::from(PWR_INIT));
    assert_eq!(kind(hello[0].1), MGMT_HELLO);
    let page = rig.mgmt(MGMT_HELLO_REPLY, 12 | (12 << 16));
    assert_eq!(
        page,
        vec![(EP_MGMT, with_kind(MGMT_EPMAP, 0x16))],
        "the first page: endpoints 1, 2 and 4, and more to come"
    );
    // The system endpoints start before the page is answered.
    let mut crashlog = Vec::new();
    for ep in [EP_CRASHLOG, EP_SYSLOG, EP_IOREPORT] {
        let got = rig.mgmt(MGMT_STARTEP, (u64::from(ep) << 32) | STARTEP_FLAG);
        assert_eq!(got[0].0, ep, "a buffer request on the endpoint");
        assert_eq!(kind(got[0].1), BUFFER_REQUEST);
        if ep == EP_CRASHLOG {
            crashlog = got;
        }
    }
    let page = rig.mgmt(MGMT_EPMAP, EPMAP_MORE);
    assert_eq!(
        page,
        vec![(EP_MGMT, with_kind(MGMT_EPMAP, (1 << 32) | EPMAP_LAST | 1))],
        "the second page: endpoint 0x20, the last"
    );
    let on = rig.mgmt(MGMT_EPMAP, (1 << 32) | EPMAP_LAST);
    assert_eq!(
        on,
        vec![(
            EP_MGMT,
            with_kind(MGMT_SET_IOP_PWR_STATE_ACK, u64::from(PWR_ON))
        )]
    );
    // The buffer request comes back as it was sent: the SMC's own place
    // in SRAM is taken.
    rig.send(EP_CRASHLOG, crashlog[0].1);
    assert!(rig.poll().is_empty());
    let on = rig.mgmt(MGMT_SET_AP_PWR_STATE, u64::from(PWR_ON));
    assert_eq!(on.len(), 2, "a system log entry and the acknowledgement");
    let entry = on.iter().find(|(ep, _)| *ep == EP_SYSLOG).unwrap().1;
    rig.send(EP_SYSLOG, entry);
    assert!(rig.poll().is_empty());
    assert!(
        rig.mgmt(MGMT_STARTEP, (u64::from(ENDPOINT) << 32) | STARTEP_FLAG)
            .is_empty()
    );
    rig.send(ENDPOINT, u64::from(MSG_INITIALIZE));
    assert_eq!(rig.poll(), vec![(ENDPOINT, SRAM + SHMEM)]);

    // Keys of a battery and of a lid, which a Mac mini has not: the error,
    // with the id of the message (`command` checks it).
    for name in [b"B0AV", b"CHCC", b"bHLD", b"mTPL"] {
        let (result, size, data) = rig.command(MSG_GET_KEY_INFO, key(name), 0, 0);
        assert_eq!((result, size, data), (RESULT_ERROR, 0, 0), "{name:?}");
    }
    assert_eq!(rig.read_key(b"Tp2z", 8), Err(RESULT_ERROR));
    assert_eq!(rig.write_key(b"tGMD", &[0; 4]), RESULT_ERROR);
    assert_eq!(rig.write_key(b"NTAP", &[1]), 0);
    // The commands of a GPIO key that the client sends and the SMC does
    // not act on. The read of the interrupt mode fails on an output, as
    // gpio-macsmc's get_direction reads a failure. The write of command 0
    // (`CMD_ACTION`, which no open driver sends) with a field in bits
    // 23:16 (a value of ours here) and the interrupt enable of an output
    // are refused (KX1's third answer).
    assert_eq!(rig.rw_key(b"gP08", 6 << 24), Err(RESULT_ERROR));
    assert_eq!(
        rig.write_key(b"gP0d", &((1 << 16) | 1u32).to_le_bytes()),
        RESULT_ERROR
    );
    assert_eq!(
        rig.write_key(b"gP08", &((4 << 24) | 1u32).to_le_bytes()),
        RESULT_ERROR
    );
    assert_eq!(rig.rw_key(b"gPfa", 6 << 24), Err(RESULT_ERROR));

    // The PMU driver of the SMC asks for the info of `MBSE` when it
    // starts, and the restart routine that it registers writes the
    // warning and then the action.
    let (result, ..) = rig.command(MSG_GET_KEY_INFO, key(b"MBSE"), 0, 0);
    assert_eq!(result, 0);
    let info = rig.sram.read(SHMEM, 6);
    assert_eq!(info[0], 4);
    assert_eq!(info[5] & WRITABLE, WRITABLE);
    assert_eq!(rig.mbse(b"rest"), 0);
    assert_eq!(rig.asc.smc_function().unwrap().take_action(), None);
    assert_eq!(rig.mbse(b"phra"), 0);
    assert_eq!(
        rig.asc.smc_function().unwrap().take_action(),
        Some(Action::Reset)
    );
}

#[test]
fn the_keys_come_by_index_in_the_order_of_their_numbers() {
    let mut rig = rig();
    rig.boot();
    let names: Vec<[u8; 4]> = (0..36).map(|n| rig.key_by_index(n)).collect();
    assert_eq!(&names[0], b"#KEY");
    assert!(names.windows(2).all(|pair| key(&pair[0]) < key(&pair[1])));
    assert_eq!(&names[19], b"gP00", "the GPIOs come after every other key");
    assert_eq!(&names[34], b"gP0f");
    // gpio-macsmc's valid mask walks up to #KEY indices from gP00 on, and stops at
    // the first key after gPff.
    assert!(key(&names[35]) > key(b"gPff"));
    let (result, ..) = rig.command(MSG_GET_KEY_BY_INDEX, 36, 0, 0);
    assert_eq!(result, RESULT_ERROR);
}

#[test]
fn clkm_is_the_pmic_rtc_counter_and_gives_linux_the_host_clock() {
    let mut rig = rig();
    rig.boot();
    let mut counter = [0u8; 8];
    counter[..6].copy_from_slice(&rig.read_key(b"CLKM", 6).unwrap());
    let counter = u64::from_le_bytes(counter);
    assert_eq!(counter, rig.pmic.lock().rtc_counter());
    // rtc-macsmc's read_time.
    let offset = rig.pmic.lock().rtc_offset();
    let seconds = (((counter + offset) << 16) as i64) >> (16 + pmic::RTC_SEC_SHIFT);
    assert_eq!(seconds, NOW as i64);
}

#[test]
fn a_restart_resets_the_machine_and_a_power_off_with_the_flag_stays_off() {
    let mut rig = rig();
    rig.boot();
    // macsmc-reboot's notifier, then its restart handler.
    assert_eq!(rig.mbse(b"rest"), 0);
    assert_eq!(rig.asc.smc_function().unwrap().take_action(), None);
    assert_eq!(rig.mbse(b"phra"), 0);
    let smc = rig.asc.smc_function().unwrap();
    assert_eq!(smc.take_action(), Some(Action::Reset));
    assert_eq!(smc.take_action(), None, "taken once");
    // A power-off without the shutdown flag only reboots.
    assert_eq!(rig.mbse(b"off1"), 0);
    assert_eq!(
        rig.asc.smc_function().unwrap().take_action(),
        Some(Action::Reset)
    );
    // With it, as the notifier sets it for SYS_POWER_OFF.
    rig.pmic
        .lock()
        .write(pmic::SHUTDOWN_FLAG, &[pmic::SHUTDOWN_FLAG_BIT]);
    assert_eq!(rig.mbse(b"offw"), 0);
    assert_eq!(rig.write_key(b"NTAP", &[0]), 0, "enter_atomic");
    assert_eq!(rig.mbse(b"off1"), 0);
    assert_eq!(
        rig.asc.smc_function().unwrap().take_action(),
        Some(Action::PowerOff)
    );
}

#[test]
fn the_gpio_driver_finds_its_keys_and_drives_a_pin() {
    let mut rig = rig();
    rig.boot();
    // get_direction, get and set of gpio-macsmc.
    assert_eq!(rig.rw_key(b"gP03", GPIO_CMD_PINMODE), Ok(GPIO_MODE_OUTPUT));
    assert_eq!(rig.rw_key(b"gP03", GPIO_CMD_OUTPUT), Ok(0));
    assert_eq!(
        rig.write_key(b"gP03", &(GPIO_CMD_OUTPUT | 1).to_le_bytes()),
        0
    );
    assert_eq!(
        rig.rw_key(b"gP03", GPIO_CMD_PINMODE),
        Ok(GPIO_MODE_OUTPUT | GPIO_MODE_VALUE_1)
    );
    assert_eq!(rig.rw_key(b"gP03", GPIO_CMD_OUTPUT), Ok(1));
    assert_eq!(rig.rw_key(b"gP03", 6 << 24), Err(RESULT_ERROR));
    assert_eq!(rig.rw_key(b"gP10", GPIO_CMD_PINMODE), Err(RESULT_ERROR));
}

#[test]
fn the_sensors_have_their_types_and_float_values() {
    let mut rig = rig();
    rig.boot();
    for (name, kind, value) in [
        (b"TW0P", b"flt ", 42.0f32),
        (b"F0Ac", b"flt ", 1700.0),
        (b"F0Mx", b"flt ", 4000.0),
        (b"VD0R", b"flt ", 230.0),
    ] {
        let (result, ..) = rig.command(MSG_GET_KEY_INFO, key(name), 0, 0);
        assert_eq!(result, 0);
        let info = rig.sram.read(SHMEM, 6);
        assert_eq!(info[0], 4, "{name:?}");
        assert_eq!(&info[1..5], kind);
        assert_eq!(info[5] & READABLE, READABLE);
        let bytes = rig.read_key(name, 4).unwrap();
        assert_eq!(f32::from_le_bytes(bytes.try_into().unwrap()), value);
    }
    let (result, ..) = rig.command(MSG_GET_KEY_INFO, key(b"F0Md"), 0, 0);
    assert_eq!(result, 0);
    assert_eq!(&rig.sram.read(SHMEM, 6)[..5], b"\x01ui8 ");
    let (result, ..) = rig.command(MSG_GET_KEY_INFO, key(b"ZZZZ"), 0, 0);
    assert_eq!(result, RESULT_ERROR, "a key it lacks");
    assert_eq!(rig.write_key(b"TW0P", &[0; 4]), RESULT_ERROR, "read-only");
    assert_eq!(rig.read_key(b"NOPE", 4), Err(RESULT_ERROR));
}

/// G1863 (card #3408): the messages of the 27.3.1 kernel on this model, in
/// their order: the count of the measuring channels, the description of
/// each, the info of the key that the description names, and its value.
#[test]
fn a_measuring_channel_names_the_key_of_its_value() {
    let mut rig = rig();
    rig.boot();
    let count = u32::from_le_bytes(rig.read_key(b"aDC#", 4).unwrap().try_into().unwrap());
    assert_eq!(count, 1);
    let named = rig.rw_key(b"aDC?", 0).unwrap();
    assert_eq!(named, key(b"TP8d"));
    let (result, ..) = rig.command(MSG_GET_KEY_INFO, named, 0, 0);
    assert_eq!(result, 0);
    assert_eq!(&rig.sram.read(SHMEM, 6), b"\x08ioft\x80");
    let value = u64::from_le_bytes(rig.read_key(b"TP8d", 8).unwrap().try_into().unwrap());
    assert_eq!(value >> 16, 35, "degrees, with 16 bits after the point");
    // A channel past the count, and a write alone.
    assert_eq!(rig.rw_key(b"aDC?", count), Err(RESULT_ERROR));
    assert_eq!(rig.write_key(b"aDC?", &[0; 4]), RESULT_ERROR);
}

#[test]
fn a_reset_parks_the_smc_again_and_a_snapshot_keeps_its_keys() {
    let mut rig = rig();
    rig.boot();
    rig.write_key(b"NTAP", &[1]);
    rig.write_key(b"gP01", &(GPIO_CMD_OUTPUT | 1).to_le_bytes());
    let saved = crate::Snapshot::save_state(&rig.asc).unwrap();
    let mut other = self::rig();
    crate::Snapshot::restore_state(&mut other.asc, &saved).unwrap();
    other.id = rig.id;
    assert_eq!(other.read_key(b"NTAP", 1).unwrap(), vec![1]);
    assert_eq!(other.rw_key(b"gP01", GPIO_CMD_OUTPUT), Ok(1));
    // The test coprocessor's section is no SMC's.
    let test = Asc::test_coprocessor("apple/smc", Arc::new(|_, _: &[u8]| true));
    let section = crate::Snapshot::save_state(&test).unwrap();
    assert!(crate::Snapshot::restore_state(&mut other.asc, &section).is_err());
    crate::Resettable::reset(&mut rig.asc).unwrap();
    assert!(rig.poll().is_empty());
    rig.boot();
    assert_eq!(
        rig.read_key(b"NTAP", 1).unwrap(),
        vec![0],
        "the keys start again"
    );
}
