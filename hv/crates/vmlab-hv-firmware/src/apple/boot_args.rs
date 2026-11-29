//! The boot arguments that the boot stage hands m1n1 in `x0` (phase asahi
//! V1), in the layout that m1n1 v1.9.9 reads (W2, `src/xnuboot.h`): a C
//! structure with natural alignment, and its second revision, whose command
//! line is 608 bytes. m1n1 takes the revision from this structure for any
//! firmware version string past iBoot 5539, which ours is.

/// The revision that the boot stage writes, and the length of its command
/// line with the NUL.
pub const REVISION: u16 = 2;
pub const CMDLINE_LEN: usize = 608;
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
const CMDLINE: usize = 112;
const BOOT_FLAGS: usize = CMDLINE + CMDLINE_LEN;
const MEM_SIZE_ACTUAL: usize = BOOT_FLAGS + 8;
/// The size of the structure.
pub const SIZE: usize = MEM_SIZE_ACTUAL + 8;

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
    /// The bytes of the structure. Fails on a command line that does not
    /// fit with its NUL.
    pub fn encode(&self) -> Result<Vec<u8>, String> {
        if self.cmdline.len() >= CMDLINE_LEN || self.cmdline.contains('\0') {
            return Err(format!(
                "the command line of the boot arguments is at most {} bytes with no NUL",
                CMDLINE_LEN - 1
            ));
        }
        let mut out = vec![0u8; SIZE];
        let mut put = |at: usize, bytes: &[u8]| out[at..at + bytes.len()].copy_from_slice(bytes);
        put(0, &REVISION.to_le_bytes());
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
        put(CMDLINE, self.cmdline.as_bytes());
        put(BOOT_FLAGS, &self.boot_flags.to_le_bytes());
        put(MEM_SIZE_ACTUAL, &self.mem_size_actual.to_le_bytes());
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
