use super::*;

fn write(device: &mut dyn BusDevice, offset: u64, value: u32) {
    device.write(offset, &value.to_le_bytes());
}

fn read(device: &mut dyn BusDevice, offset: u64) -> u32 {
    let mut word = [0; 4];
    device.read(offset, &mut word);
    u32::from_le_bytes(word)
}

/// The power-on and power-off of `atcphy_power_on` and `atcphy_power_off`:
/// each sleep bit of the status follows the control at once, and the
/// other bits of the control stay where the driver puts them.
#[test]
fn the_power_status_follows_the_sleep_bits_of_the_control() {
    let mut core = AtcCore::named("apple/atcphy-core0");
    assert_eq!(read(&mut core, ATCPHY_POWER_STAT) & 3, 0);
    write(
        &mut core,
        ATCPHY_POWER_CTRL,
        ATCPHY_POWER_SLEEP_SMALL | 1 << 2,
    );
    assert_eq!(
        read(&mut core, ATCPHY_POWER_STAT) & 3,
        ATCPHY_POWER_SLEEP_SMALL
    );
    write(&mut core, ATCPHY_POWER_CTRL, 3 | 1 << 3);
    assert_eq!(read(&mut core, ATCPHY_POWER_STAT) & 3, 3);
    assert_eq!(read(&mut core, ATCPHY_POWER_CTRL), 3 | 1 << 3);
    write(&mut core, ATCPHY_POWER_CTRL, 1 << 3);
    assert_eq!(read(&mut core, ATCPHY_POWER_STAT) & 3, 0);
}

/// The BIST of host mode in `atcphy_configure_pipehandler_usb3` finds the
/// lane ready, the AUSPLL command is acknowledged, a write of the status
/// does not change what it reads, and a reset keeps the fixed bits.
#[test]
fn the_status_registers_read_what_the_driver_waits_for() {
    let mut core = AtcCore::named("apple/atcphy-core0");
    let stat = read(&mut core, ACIOPHY_TOP_PHY_STAT);
    assert_eq!(
        stat & ACIOPHY_TOP_PHY_STAT_LN0_UNK0,
        ACIOPHY_TOP_PHY_STAT_LN0_UNK0
    );
    assert_eq!(stat & ACIOPHY_TOP_PHY_STAT_LN0_UNK23, 0);
    write(
        &mut core,
        ACIOPHY_TOP_PHY_STAT,
        ACIOPHY_TOP_PHY_STAT_LN0_UNK23,
    );
    assert_eq!(
        read(&mut core, ACIOPHY_TOP_PHY_STAT),
        ACIOPHY_TOP_PHY_STAT_LN0_UNK0
    );
    write(
        &mut core,
        AUSPLL_APB_CMD_OVERRIDE,
        AUSPLL_APB_CMD_OVERRIDE_REQ | 1 << 28,
    );
    assert_eq!(
        read(&mut core, AUSPLL_APB_CMD_OVERRIDE),
        AUSPLL_APB_CMD_OVERRIDE_REQ | AUSPLL_APB_CMD_OVERRIDE_ACK | 1 << 28
    );
    write(&mut core, AUSPLL_APB_CMD_OVERRIDE, 1 << 28);
    assert_eq!(read(&mut core, AUSPLL_APB_CMD_OVERRIDE), 1 << 28);
    assert_ne!(
        read(&mut core, ACIOPHY_CMN_SHM_STS_REG0) & ACIOPHY_CMN_SHM_STS_REG0_CMD_READY,
        0
    );
    assert_ne!(
        read(&mut core, ACIOPHY_DP_PCLK_STAT) & ACIOPHY_AUSPLL_LOCK,
        0
    );
    // A plain register keeps what is written, at the far end of the block.
    write(&mut core, CORE_SIZE - 4, 0xdead_beef);
    assert_eq!(read(&mut core, CORE_SIZE - 4), 0xdead_beef);
    core.reset().unwrap();
    assert_eq!(read(&mut core, CORE_SIZE - 4), 0);
    assert_eq!(
        read(&mut core, ACIOPHY_TOP_PHY_STAT),
        ACIOPHY_TOP_PHY_STAT_LN0_UNK0
    );
}

/// `atcphy_pipehandler_lock` and `_unlock`: the acknowledgement follows the
/// request, and the other registers keep what is written.
#[test]
fn the_pipe_handler_acknowledges_its_lock() {
    let mut pipe = Pipehandler::named("apple/regs@382a84000");
    write(&mut pipe, 0x0c, 0x0a);
    write(&mut pipe, PIPEHANDLER_LOCK_REQ, PIPEHANDLER_LOCK_EN);
    assert_eq!(read(&mut pipe, PIPEHANDLER_LOCK_ACK), PIPEHANDLER_LOCK_EN);
    write(&mut pipe, PIPEHANDLER_LOCK_REQ, 0);
    assert_eq!(read(&mut pipe, PIPEHANDLER_LOCK_ACK), 0);
    assert_eq!(read(&mut pipe, 0x0c), 0x0a);
}

/// The state of each block is in its snapshot section.
#[test]
fn both_blocks_keep_their_state_in_a_snapshot() {
    let mut core = AtcCore::named("apple/atcphy-core1");
    write(&mut core, ATCPHY_POWER_CTRL, 3);
    write(&mut core, 0x48, 0x249);
    let saved = core.save_state().unwrap();
    let mut other = AtcCore::named("apple/atcphy-core1");
    other.restore_state(&saved).unwrap();
    assert_eq!(other.read32(ATCPHY_POWER_STAT) & 3, 3);
    assert_eq!(other.read32(0x48), 0x249);
    assert_eq!(other.state_id(), "apple/atcphy-core1");

    let mut pipe = Pipehandler::named("apple/regs@502a84000");
    write(&mut pipe, PIPEHANDLER_LOCK_REQ, PIPEHANDLER_LOCK_EN);
    let saved = pipe.save_state().unwrap();
    let mut other = Pipehandler::named("apple/regs@502a84000");
    other.restore_state(&saved).unwrap();
    assert_eq!(other.read32(PIPEHANDLER_LOCK_ACK), PIPEHANDLER_LOCK_EN);
}

/// The ADT's form of a tunable entry (W2): offset and size 32 in the first
/// word, then mask and value.
#[test]
fn a_tunable_entry_has_the_adt_form() {
    let entry = adt_tunable(0x2a38, 0x7f, 5);
    assert_eq!(&entry[..4], &(0x2000_2a38u32).to_le_bytes());
    assert_eq!(&entry[4..8], &0x7fu32.to_le_bytes());
    assert_eq!(&entry[8..], &5u32.to_le_bytes());
    assert_eq!(adt_tunable_value(), adt_tunable(0, 0, 0).to_vec());
}
