//! The boot arguments that the boot stage hands m1n1 in `x0` (phase asahi
//! V1), in the layout that m1n1 v1.9.9 reads (W2, `src/xnuboot.h`): a C
//! structure with natural alignment, and its second revision, whose command
//! line is 608 bytes. m1n1 takes the revision from this structure for any
//! firmware version string past iBoot 5539, which ours is.
//!
//! **Two places of the command line.** m1n1's structure holds the command
//! line in a union with 64-bit words, so C aligns it to 8: m1n1 reads it at
//! +112 ([`BootArgs::encode`]). The published kernel's structure (T3,
//! `pexpert/pexpert/arm64/boot.h` of `xnu-8796.141.3`, read for the layout
//! only) has it as an array of bytes right after the 32-bit length of the
//! tree, with no padding: the kernel reads it at +108
//! ([`BootArgs::encode_for_kernel`], card MC6y). The 608 bytes end at +716
//! there, and the 64-bit flags after them are 8-aligned, so every other
//! field is at the same place in both. A kernel handed m1n1's layout reads
//! four bytes of zeros first, which is an empty command line.

/// The revision that the boot stage writes, and the length of its command
/// line with the NUL.
pub const REVISION: u16 = 2;
pub const CMDLINE_LEN: usize = 608;
/// The revision of a kernel that runs under the page table monitor, and
/// the length of its command line with the NUL (card #3258; m1n1's
/// `BootArgs_r3`, and the published `BOOT_LINE_LENGTH` of 1024).
pub const REVISION_3: u16 = 3;
pub const CMDLINE_LEN_3: usize = 1024;
/// The version field: 2, as with the revision.
pub const VERSION: u16 = 2;

const VIRT_BASE: usize = 8;
const PHYS_BASE: usize = 16;
const MEM_SIZE: usize = 24;
const TOP_OF_KERNEL_DATA: usize = 32;
const VIDEO: usize = 40;
const MACHINE_TYPE: usize = 88;
const DEVTREE: usize = 96;
const DEVTREE_SIZE: usize = 104;
/// The command line where m1n1 reads it: 8-aligned.
const CMDLINE: usize = 112;
/// The command line where the published kernel reads it: right after the
/// length of the tree.
const CMDLINE_KERNEL: usize = DEVTREE_SIZE + 4;
/// The size of the structure of [`REVISION`]: its command line and the two
/// fields after it.
pub const SIZE: usize = CMDLINE + CMDLINE_LEN + 16;

/// The framebuffer that the boot stage hands over: none until N23.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Video {
    pub base: u64,
    pub display: u64,
    pub stride: u64,
    pub width: u64,
    pub height: u64,
    pub depth: u64,
}

/// The fields of the boot arguments.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BootArgs {
    /// The virtual address that `phys_base` has in the addresses of the
    /// Mach-O: `devtree` is one of them.
    pub virt_base: u64,
    pub phys_base: u64,
    /// The memory from `phys_base` that the next stage may use.
    pub mem_size: u64,
    /// The first byte past what the boot stage loaded: m1n1's heap starts
    /// here.
    pub top_of_kernel_data: u64,
    pub video: Video,
    pub machine_type: u32,
    /// The virtual address of the ADT, and its size.
    pub devtree: u64,
    pub devtree_size: u32,
    pub cmdline: String,
    pub boot_flags: u64,
    /// All of RAM.
    pub mem_size_actual: u64,
}

impl BootArgs {
    /// The bytes of the structure as m1n1 reads it. Fails on a command
    /// line that does not fit with its NUL.
    pub fn encode(&self) -> Result<Vec<u8>, String> {
        self.encode_with(REVISION, CMDLINE, CMDLINE_LEN)
    }

    /// The bytes of the structure as the published kernel reads it: the
    /// command line right after the length of the tree (card MC6y). The
    /// last byte of its 608 is then the NUL, as in the other layout.
    pub fn encode_for_kernel(&self) -> Result<Vec<u8>, String> {
        self.encode_with(REVISION, CMDLINE_KERNEL, CMDLINE_LEN)
    }

    /// The bytes of the structure of [`REVISION_3`], in the kernel's
    /// layout: the longer command line moves the two fields after it.
    pub fn encode_revision_3(&self) -> Result<Vec<u8>, String> {
        self.encode_with(REVISION_3, CMDLINE_KERNEL, CMDLINE_LEN_3)
    }

    fn encode_with(
        &self,
        revision: u16,
        cmdline_at: usize,
        cmdline_len: usize,
    ) -> Result<Vec<u8>, String> {
        if self.cmdline.len() >= cmdline_len || self.cmdline.contains('\0') {
            return Err(format!(
                "the command line of the boot arguments is at most {} bytes with no NUL",
                cmdline_len - 1
            ));
        }
        // The two fields are 8-aligned, after either place of the line.
        let boot_flags = CMDLINE + cmdline_len;
        let mem_size_actual = boot_flags + 8;
        let mut out = vec![0u8; mem_size_actual + 8];
        let mut put = |at: usize, bytes: &[u8]| out[at..at + bytes.len()].copy_from_slice(bytes);
        put(0, &revision.to_le_bytes());
        put(2, &VERSION.to_le_bytes());
        put(VIRT_BASE, &self.virt_base.to_le_bytes());
        put(PHYS_BASE, &self.phys_base.to_le_bytes());
        put(MEM_SIZE, &self.mem_size.to_le_bytes());
        put(TOP_OF_KERNEL_DATA, &self.top_of_kernel_data.to_le_bytes());
        let video = self.video;
        for (index, value) in [
            video.base,
            video.display,
            video.stride,
            video.width,
            video.height,
            video.depth,
        ]
        .iter()
        .enumerate()
        {
            put(VIDEO + 8 * index, &value.to_le_bytes());
        }
        put(MACHINE_TYPE, &self.machine_type.to_le_bytes());
        put(DEVTREE, &self.devtree.to_le_bytes());
        put(DEVTREE_SIZE, &self.devtree_size.to_le_bytes());
        put(cmdline_at, self.cmdline.as_bytes());
        put(boot_flags, &self.boot_flags.to_le_bytes());
        put(mem_size_actual, &self.mem_size_actual.to_le_bytes());
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u64_at(bytes: &[u8], at: usize) -> u64 {
        u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap())
    }

    #[test]
    fn the_fields_sit_where_m1n1_v1_9_9_reads_them() {
        let args = BootArgs {
            virt_base: 0xffff_fe00_0000_0000,
            phys_base: 0x8_0000_0000,
            mem_size: 0x2_0000_0000,
            top_of_kernel_data: 0x8_0500_0000,
            video: Video {
                base: 1,
                display: 2,
                stride: 3,
                width: 4,
                height: 5,
                depth: 6,
            },
            machine_type: 7,
            devtree: 0xffff_fe00_0040_0000,
            devtree_size: 0x1234,
            cmdline: "debug".into(),
            boot_flags: 8,
            mem_size_actual: 0x2_0000_0000,
        };
        let bytes = args.encode().unwrap();
        assert_eq!(bytes.len(), 736);
        assert_eq!(&bytes[..4], &[2, 0, 2, 0]);
        assert_eq!(u64_at(&bytes, 8), args.virt_base);
        assert_eq!(u64_at(&bytes, 16), args.phys_base);
        assert_eq!(u64_at(&bytes, 24), args.mem_size);
        assert_eq!(u64_at(&bytes, 32), args.top_of_kernel_data);
        for (index, value) in (1..=6).enumerate() {
            assert_eq!(u64_at(&bytes, 40 + 8 * index), value);
        }
        assert_eq!(&bytes[88..92], &7u32.to_le_bytes());
        // The pointer after the 32-bit machine type is 8-aligned.
        assert_eq!(u64_at(&bytes, 96), args.devtree);
        assert_eq!(&bytes[104..108], &0x1234u32.to_le_bytes());
        // The union after the 32-bit size is 8-aligned too.
        assert_eq!(&bytes[112..118], b"debug\0");
        assert_eq!(u64_at(&bytes, 720), 8);
        assert_eq!(u64_at(&bytes, 728), args.mem_size_actual);
    }

    /// Card MC6y: the kernel's command line starts right after the length
    /// of the tree, and every other field is where m1n1's layout has it.
    #[test]
    fn the_kernel_reads_the_command_line_right_after_the_length_of_the_tree() {
        let args = BootArgs {
            virt_base: 0xffff_fe00_0000_0000,
            phys_base: 0x8_0000_0000,
            devtree_size: 0x5678,
            cmdline: "one=1 two".into(),
            boot_flags: 9,
            mem_size_actual: 0x3_0000_0000,
            ..BootArgs::default()
        };
        let kernel = args.encode_for_kernel().unwrap();
        let m1n1 = args.encode().unwrap();
        assert_eq!(kernel.len(), m1n1.len());
        assert_eq!(&kernel[104..108], &0x5678u32.to_le_bytes());
        assert_eq!(&kernel[108..118], b"one=1 two\0");
        // m1n1's layout has zeros there: an empty command line to a kernel.
        assert_eq!(&m1n1[108..112], &[0; 4]);
        assert_eq!(&m1n1[112..122], b"one=1 two\0");
        // The fields before and after the command line agree.
        assert_eq!(kernel[..108], m1n1[..108]);
        assert_eq!(kernel[720..], m1n1[720..]);
        assert_eq!(u64_at(&kernel, 720), 9);
        // The longest command line ends with its NUL before the padding.
        let long = BootArgs {
            cmdline: "y".repeat(CMDLINE_LEN - 1),
            ..BootArgs::default()
        };
        let bytes = long.encode_for_kernel().unwrap();
        assert_eq!(bytes[108 + CMDLINE_LEN - 2], b'y');
        assert_eq!(&bytes[108 + CMDLINE_LEN - 1..720], &[0; 5]);
    }

    /// Card #3258: revision 3 has a command line of 1024 bytes, and the two
    /// fields after it move by the difference; all before it stays.
    #[test]
    fn revision_3_has_the_longer_command_line() {
        let args = BootArgs {
            virt_base: 0xffff_fe00_0000_0000,
            cmdline: "z".repeat(CMDLINE_LEN_3 - 1),
            boot_flags: 9,
            mem_size_actual: 0x3_0000_0000,
            ..BootArgs::default()
        };
        assert!(args.encode_for_kernel().is_err());
        let bytes = args.encode_revision_3().unwrap();
        assert_eq!(bytes.len(), 736 + 1024 - 608);
        assert_eq!(&bytes[..4], &[3, 0, 2, 0]);
        assert_eq!((bytes[108], bytes[108 + 1022]), (b'z', b'z'));
        assert_eq!(&bytes[108 + 1023..1136], &[0; 5]);
        assert_eq!(u64_at(&bytes, 1136), 9);
        assert_eq!(u64_at(&bytes, 1144), args.mem_size_actual);
        let short = BootArgs {
            cmdline: "-v".into(),
            ..args
        };
        let (old, new) = (
            short.encode_for_kernel().unwrap(),
            short.encode_revision_3().unwrap(),
        );
        assert_eq!(old[2..720], new[2..720]);
    }

    #[test]
    fn a_command_line_must_fit_with_its_nul() {
        let mut args = BootArgs {
            cmdline: "x".repeat(CMDLINE_LEN - 1),
            ..BootArgs::default()
        };
        assert!(args.encode().is_ok());
        args.cmdline.push('x');
        assert!(args.encode().is_err());
    }
}
