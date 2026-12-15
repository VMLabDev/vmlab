//! The fw_cfg items of the riscv64 `virt` machine (phase 3b, DESIGN.md V1):
//! the numeric items, and the five files that QEMU 11.1.3 offers with
//! `acpi=off` — `bios-geometry`, `bootorder`, `etc/boot-fail-wait` and the
//! two SMBIOS 3.0 files.
//!
//! Every byte is pinned by a running QEMU through qtest
//! (`docs/hwref/riscv-virt-machine.json`, L10), at seven sizes of RAM and
//! counts of harts. The structures follow the SMBIOS specification
//! (DMTF DSP0134 3.0, L11): types 1, 3, 4, 16, 17, 19, 32 and 127. No QEMU
//! source was read.

use super::map;

/// The SMBIOS 3.0 entry point: the firmware fills the table address and
/// the checksum.
fn anchor(tables: usize) -> Vec<u8> {
    let mut entry = vec![0u8; 24];
    entry[..5].copy_from_slice(b"_SM3_");
    entry[6] = 24; // length
    entry[7] = 3; // major
    entry[8] = 0; // minor
    entry[9] = 0; // docrev
    entry[10] = 1; // entry point revision
    entry[12..16].copy_from_slice(&(tables as u32).to_le_bytes());
    // The checksum stays zero, as QEMU's: the firmware sets it with the
    // address of the tables.
    entry
}

/// One structure: its formatted area, and its strings.
fn structure(out: &mut Vec<u8>, formatted: &[u8], strings: &[&str]) {
    out.extend_from_slice(formatted);
    if strings.is_empty() {
        out.extend_from_slice(&[0, 0]);
        return;
    }
    for text in strings {
        out.extend_from_slice(text.as_bytes());
        out.push(0);
    }
    out.push(0);
}

fn put16(data: &mut [u8], at: usize, value: u16) {
    data[at..at + 2].copy_from_slice(&value.to_le_bytes());
}

fn put32(data: &mut [u8], at: usize, value: u32) {
    data[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

/// The SMBIOS tables of a machine with `harts` and `ram_size` bytes of RAM.
pub fn smbios(harts: u8, ram_size: u64, uuid: [u8; 16]) -> (Vec<u8>, Vec<u8>) {
    let kib = ram_size >> 10;
    let mut tables = Vec::new();

    // Type 1, system: the manufacturer, the product and the version.
    let mut system = [0u8; 0x1b];
    system[..4].copy_from_slice(&[1, 0x1b, 0, 1]);
    system[4] = 1;
    system[5] = 2;
    system[6] = 3;
    system[8..24].copy_from_slice(&vmlab_hv_firmware::smbios::swap_uuid_fields(uuid));
    system[0x18] = 6; // wake-up: power switch
    structure(
        &mut tables,
        &system,
        &["QEMU", "QEMU Virtual Machine", "virt"],
    );

    // Type 3, chassis.
    let mut chassis = [0u8; 0x16];
    chassis[..4].copy_from_slice(&[3, 0x16, 0, 3]);
    chassis[4] = 1; // manufacturer
    chassis[5] = 1; // type: other
    chassis[6] = 2; // version
    chassis[9] = 3; // boot-up state: safe
    chassis[10] = 3; // power supply state
    chassis[11] = 3; // thermal state
    chassis[12] = 2; // security: unknown
    structure(&mut tables, &chassis, &["QEMU", "virt"]);

    // Type 4, the processor socket, with every hart as a core.
    let mut processor = [0u8; 0x30];
    processor[..4].copy_from_slice(&[4, 0x30, 0, 4]);
    processor[4] = 1; // socket designation
    processor[5] = 3; // type: central
    processor[6] = 0xfe; // family: see family 2
    processor[7] = 2; // manufacturer
    processor[0x10] = 3; // version
    put16(&mut processor, 0x14, 2000); // max speed, MHz
    put16(&mut processor, 0x16, 2000); // current speed
    processor[0x18] = 0x41; // populated, enabled
    processor[0x19] = 1; // upgrade: other
    put16(&mut processor, 0x1a, 0xffff);
    put16(&mut processor, 0x1c, 0xffff);
    put16(&mut processor, 0x1e, 0xffff);
    processor[0x23] = harts; // core count
    processor[0x24] = harts; // cores enabled
    processor[0x25] = harts; // thread count
    put16(&mut processor, 0x26, 2); // characteristics: unknown
    put16(&mut processor, 0x28, 0x0201); // family 2: RISC-V RV64
    put16(&mut processor, 0x2a, u16::from(harts));
    put16(&mut processor, 0x2c, u16::from(harts));
    put16(&mut processor, 0x2e, u16::from(harts));
    structure(&mut tables, &processor, &["CPU 0", "QEMU", "virt"]);

    // Type 16, the memory array.
    let mut array = [0u8; 0x17];
    array[..4].copy_from_slice(&[16, 0x17, 0, 0x10]);
    array[4] = 1; // location: other
    array[5] = 3; // use: system memory
    array[6] = 6; // correction: multi-bit ECC
    put32(&mut array, 7, kib as u32);
    put16(&mut array, 0x0b, 0xfffe); // no error information
    put16(&mut array, 0x0d, 1); // one device
    structure(&mut tables, &array, &[]);

    // Type 17, the one memory device.
    let mut device = [0u8; 0x28];
    device[..4].copy_from_slice(&[17, 0x28, 0, 0x11]);
    put16(&mut device, 4, 0x1000); // the array
    put16(&mut device, 6, 0xfffe);
    put16(&mut device, 8, 0xffff); // total width unknown
    put16(&mut device, 0x0a, 0xffff); // data width unknown
    put16(&mut device, 0x0c, (ram_size >> 20) as u16); // MiB
    device[0x0e] = 9; // form factor: DIMM
    device[0x10] = 1; // device locator
    device[0x12] = 7; // type: RAM
    put16(&mut device, 0x13, 2); // type detail: other
    device[0x17] = 2; // manufacturer
    structure(&mut tables, &device, &["DIMM 0", "QEMU"]);

    // Type 19, the address of the array.
    let mut address = [0u8; 0x1f];
    address[..4].copy_from_slice(&[19, 0x1f, 0, 0x13]);
    let start = (map::RAM_BASE >> 10) as u32;
    put32(&mut address, 4, start);
    put32(&mut address, 8, start + kib as u32 - 1);
    put16(&mut address, 0x0c, 0x1000);
    address[0x0e] = 1; // partition width
    structure(&mut tables, &address, &[]);

    // Type 32, boot status: no errors.
    let mut boot = [0u8; 0x0b];
    boot[..4].copy_from_slice(&[32, 0x0b, 0, 0x20]);
    structure(&mut tables, &boot, &[]);

    // Type 127, the end.
    structure(&mut tables, &[127, 4, 0, 0x7f], &[]);

    (anchor(tables.len()), tables)
}

/// The numeric items: the UUID and the count of harts.
pub fn numeric_items(harts: u8, uuid: [u8; 16]) -> Vec<(u16, Vec<u8>)> {
    vec![
        (0x02, uuid.to_vec()),
        (0x05, u16::from(harts).to_le_bytes().to_vec()),
    ]
}

/// Every file, in directory order.
pub fn files(
    harts: u8,
    ram_size: u64,
    bootorder: &[String],
    uuid: [u8; 16],
) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut order = Vec::new();
    for path in bootorder {
        if !path.starts_with('/') || !path.is_ascii() || path.contains(['\n', '\r', '\0']) {
            return Err("boot paths must be absolute NUL-free ASCII without newlines".into());
        }
        if !order.is_empty() {
            order.push(b'\n');
        }
        order.extend_from_slice(path.as_bytes());
    }
    if !order.is_empty() {
        order.push(0);
    }
    let (anchor, tables) = smbios(harts, ram_size, uuid);
    Ok(vec![
        ("bios-geometry".to_string(), Vec::new()),
        ("bootorder".into(), order),
        // No boot-failure timeout: the firmware waits for ever.
        ("etc/boot-fail-wait".into(), u32::MAX.to_le_bytes().to_vec()),
        ("etc/smbios/smbios-anchor".into(), anchor),
        ("etc/smbios/smbios-tables".into(), tables),
    ])
}
