//! Helpers: the work of an instruction that a lifter does not express in
//! scalar operations of the graph (DESIGN.md G3d, R10). A lifter calls a
//! helper through `Builder::call`, and the interpreter loop runs its function.

pub mod crypto;
pub mod fp;
pub mod pauth;
pub mod sha3;
pub mod simd;
pub mod softfloat;

/// A function for `InRegisters`, by how many words it takes.
#[derive(Clone, Copy, Debug)]
pub enum Direct {
    /// At most six.
    Six(vmlab_hv_tcg_jit::RegisterFn),
    /// Seven, the last one on the stack.
    Seven(vmlab_hv_tcg_jit::StackedFn),
}

impl Direct {
    pub fn address(self) -> u64 {
        match self {
            Direct::Six(function) => function as usize as u64,
            Direct::Seven(function) => function as usize as u64,
        }
    }

    /// The count of words that a call with `given` words has to have.
    pub fn words(self, given: usize) -> usize {
        match self {
            Direct::Six(_) => given.min(6),
            Direct::Seven(_) => 7,
        }
    }
}

/// The function that compiled code calls for a call of a helper, in place
/// of the function of the helper (3e DESIGN.md J13, G780).
#[derive(Clone, Copy, Debug)]
pub struct InRegisters {
    pub function: Direct,
    /// The arguments of the helper whose words go into the argument
    /// registers, in that order.
    pub args: &'static [u8],
    /// How many of them, from the first, are values of 128 bits. The others
    /// are one word each.
    pub wide: usize,
    /// Whether the result is a value of 128 bits, in RAX and RDX. Else it is
    /// one of 64 bits, in RAX (macos-m1 card #3170).
    pub wide_result: bool,
}

/// The function for a call of `helper`, for the helpers that have one: each
/// operation of `crypto`, the signing and checking of a pointer in `pauth`,
/// the lane operations and table lookups of `simd::native`, and the float
/// arithmetic of `simd::float`. `code` is the first argument where it is a
/// constant, which names the operation of a lane helper.
pub fn in_registers_of(
    helper: &vmlab_hv_tcg_ir::native::Helper,
    code: Option<u128>,
) -> Option<InRegisters> {
    if let Some(function) = crypto::in_registers_of(helper) {
        return Some(InRegisters {
            function: Direct::Six(function),
            args: &[0, 1, 2],
            wide: 3,
            wide_result: true,
        });
    }
    if let Some(function) = pauth::in_registers_of(helper) {
        return Some(InRegisters {
            function: Direct::Six(function),
            args: &[0, 1, 2, 3, 4, 5],
            wide: 0,
            wide_result: false,
        });
    }
    #[cfg(target_arch = "x86_64")]
    if let Some(code) = code.and_then(|code| u64::try_from(code).ok()) {
        let flags = std::ptr::eq(helper, &simd::SIMD_FLAGS);
        if (flags || std::ptr::eq(helper, &simd::SIMD))
            && let Some([value, bits]) = simd::float::functions_of(simd::Code::decode(code))
        {
            return Some(InRegisters {
                function: Direct::Seven(if flags { bits } else { value }),
                args: &[1, 2, 3, 4],
                wide: 3,
                wide_result: !flags,
            });
        }
        if std::ptr::eq(helper, &simd::SIMD) {
            return Some(InRegisters {
                function: Direct::Six(simd::native::function_of(simd::Code::decode(code))?),
                args: &[1, 2, 0],
                wide: 2,
                wide_result: true,
            });
        }
        if std::ptr::eq(helper, &simd::SIMD_TABLE) {
            return Some(InRegisters {
                function: Direct::Six(simd::native::table_of(code)?),
                args: &[2, 3, 4],
                wide: 3,
                wide_result: true,
            });
        }
    }
    None
}
