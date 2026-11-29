//! Unit tests of the register files (P3 of phase asahi) against what m1n1
//! v1.9.9 and Linux do with the cluster frequency control (W2, W4).

use super::*;

fn read64(device: &mut dyn BusDevice, offset: u64) -> u64 {
    let mut data = [0; 8];
    device.read(offset, &mut data);
    u64::from_le_bytes(data)
}

fn write64(device: &mut dyn BusDevice, offset: u64, value: u64) {
    device.write(offset, &value.to_le_bytes());
}

#[test]
fn a_register_file_keeps_what_is_written_at_every_width() {
    let mut file = RegisterFile::new(0x1000);
    write64(&mut file, 0x10, 0x1122_3344_5566_7788);
    let mut word = [0; 4];
    file.read(0x14, &mut word);
    assert_eq!(u32::from_le_bytes(word), 0x1122_3344);
    file.write(0x10, &[0xaa]);
    assert_eq!(read64(&mut file, 0x10), 0x1122_3344_5566_77aa);
    write64(&mut file, 0xffc, u64::MAX);
    assert_eq!(
        read64(&mut file, 0xff8) >> 32,
        0xffff_ffff,
        "the end is kept"
    );
    file.reset().unwrap();
    assert_eq!(read64(&mut file, 0x10), 0);
}

#[test]
fn a_p_state_command_takes_effect_at_once_and_is_never_busy() {
    // m1n1's set_pstate: the two desired fields and SET, then a poll of
    // BUSY; Linux's set_target the same through the command at +0x20 of its
    // node, and get_rate reads bits 7:4 of the status at +0x50.
    let mut cpufreq = Cpufreq::new();
    write64(&mut cpufreq, CPUFREQ_CMD, CPUFREQ_CMD_SET | 5 << 12 | 5);
    let command = read64(&mut cpufreq, CPUFREQ_CMD);
    assert_eq!(command & (CPUFREQ_CMD_BUSY | CPUFREQ_CMD_SET), 0);
    assert_eq!(command & 0x1f, 5, "the desired p-state reads back");
    assert_eq!(read64(&mut cpufreq, CPUFREQ_STATUS) & 0xff, 0x55);
    // m1n1 writes the APSC disable bit and polls APSC_BUSY.
    write64(&mut cpufreq, CPUFREQ_CMD, command | 1 << 22);
    assert_eq!(read64(&mut cpufreq, CPUFREQ_CMD) & CPUFREQ_CMD_APSC_BUSY, 0);
    assert_eq!(read64(&mut cpufreq, CPUFREQ_STATUS) & 0xff, 0x55, "no SET");
    // The other words are stored.
    write64(&mut cpufreq, 0x4_40f8, 1);
    assert_eq!(read64(&mut cpufreq, 0x4_40f8), 1);
}
