//! The lifters: one function per format class of the LLVM tables
//! (DESIGN.md G3a). A lifter takes the raw fields of a decoded instruction
//! and appends its semantics to the block of a `Builder`.

pub mod atomic;
pub mod branch;
pub mod builder;
pub mod crypto;
pub mod flagm;
pub mod fp;
pub mod integer;
pub mod loadstore;
pub mod pauth;
pub mod register;
pub mod simd;
pub mod system;

pub use builder::{A64Exit, A64Next, BranchAuth, Builder, ExceptionClass, Flags, PstateField, Trap};

use crate::generated::decode::{Decoded, Features, Fields};
use loadstore::Index;

/// The instruction word of `record` with the raw fields of its class put
/// back: the fixed bits of the record and each named field of `$fields`.
/// The AdvSIMD lifters read the word, because one encoding group is many
/// format classes.
macro_rules! word {
    ($record:expr, $fields:expr; $($name:ident),*) => {{
        let mut word = $record.info().value;
        $(
            word = crate::with_field($record, stringify!($name), word, $fields.$name)
                .unwrap_or(word);
        )*
        word
    }};
}

/// What a lifter did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lifted {
    /// The instruction is in the block, and the next one follows it.
    Next,
    /// The instruction is in the block and set the next PC: the block ends.
    Branch,
    /// No lifter for this record yet. Nothing was added to the block.
    Unsupported,
}

/// Lift one decoded instruction at the PC that `builder.begin` set.
pub fn lift(builder: &mut Builder, decoded: &Decoded) -> Lifted {
    let record = decoded.record;
    // A record of a set after Armv8.0 decodes only for a model that has
    // the set, and has no lifter until the card of its group
    // (phase-aarch64-v8x, Y1): it takes the Undefined Instruction exception.
    if !LIFTED_SETS.contains(record.info().features) {
        return system::undefined(builder);
    }
    // An FP or AdvSIMD instruction while CPACR_EL1.FPEN disables them.
    if !builder.context().fp && needs_fp(record.info().format) {
        builder.trap(Trap::Exception(crate::exception::Exception::FpAccess));
        return Lifted::Branch;
    }
    match &decoded.fields {
        Fields::ADRI(fields) => integer::adr(builder, record, fields),
        Fields::AddSubImmShift(fields) => integer::add_sub_immediate(builder, record, fields),
        Fields::BaseLogicalImm(fields) => integer::logical_immediate(builder, record, fields),
        Fields::BaseMoveImmediate(fields) => integer::move_wide(builder, record, fields),
        Fields::BaseInsertImmediate(fields) => integer::move_keep(builder, record, fields),
        Fields::BaseBitfieldImm(fields) => integer::bitfield(builder, record, fields),
        Fields::BaseBitfieldImmWith2RegArgs(fields) => {
            integer::bitfield_insert(builder, record, fields)
        }
        Fields::BaseExtractImm(fields) => integer::extract(builder, record, fields),
        Fields::BranchImm(fields) => branch::branch(builder, record, fields),
        Fields::CallImm(fields) => branch::call(builder, record, fields),
        Fields::BranchCond(fields) => branch::conditional(builder, record, fields),
        Fields::BaseCmpBranch(fields) => branch::compare(builder, record, fields),
        Fields::BaseTestBranch(fields) => branch::test(builder, record, fields),
        Fields::BranchReg(fields) => branch::register(builder, record, fields),
        Fields::BaseLoadStoreUI(f) => {
            loadstore::unsigned_offset(builder, record, f.offset, f.rn, f.rt)
        }
        Fields::BaseLoadStoreUnscale(f) if record.info().features == Features::RCPC_IMMO => {
            loadstore::ordered_unscaled(builder, record, f.offset, f.rn, f.rt)
        }
        Fields::BaseLoadStoreUnscale(f) => {
            loadstore::signed_offset(builder, record, Index::Offset, f.offset, f.rn, f.rt)
        }
        Fields::BaseLoadStoreUnprivileged(f) => {
            // `LDTR` and `STTR`: the access is made as EL0 (card C8), but
            // at EL1 with PSTATE.UAO set, where it is an access of EL1 (N6).
            if !builder.context().uao {
                builder.unprivileged();
            }
            loadstore::signed_offset(builder, record, Index::Offset, f.offset, f.rn, f.rt)
        }
        Fields::LoadPreIdx(f) => {
            loadstore::signed_offset(builder, record, Index::Pre, f.offset, f.rn, f.rt)
        }
        Fields::StorePreIdx(f) => {
            loadstore::signed_offset(builder, record, Index::Pre, f.offset, f.rn, f.rt)
        }
        Fields::LoadPostIdx(f) => {
            loadstore::signed_offset(builder, record, Index::Post, f.offset, f.rn, f.rt)
        }
        Fields::StorePostIdx(f) => {
            loadstore::signed_offset(builder, record, Index::Post, f.offset, f.rn, f.rt)
        }
        Fields::LoadStore8RO(f) => {
            loadstore::register_offset(builder, record, f.extend, f.rm, f.rn, f.rt)
        }
        Fields::LoadStore16RO(f) => {
            loadstore::register_offset(builder, record, f.extend, f.rm, f.rn, f.rt)
        }
        Fields::LoadStore32RO(f) => {
            loadstore::register_offset(builder, record, f.extend, f.rm, f.rn, f.rt)
        }
        Fields::LoadStore64RO(f) => {
            loadstore::register_offset(builder, record, f.extend, f.rm, f.rn, f.rt)
        }
        Fields::LoadStore128RO(f) => {
            loadstore::register_offset(builder, record, f.extend, f.rm, f.rn, f.rt)
        }
        Fields::LoadLiteral(f) => loadstore::literal(builder, record, f.label, f.rt),
        Fields::BaseLoadStorePairOffset(f) => {
            loadstore::pair(builder, record, Index::Offset, f.offset, f.rn, f.rt, f.rt2)
        }
        Fields::BaseLoadStorePairNoAlloc(f) => {
            loadstore::pair(builder, record, Index::Offset, f.offset, f.rn, f.rt, f.rt2)
        }
        Fields::LoadPairPreIdx(f) => {
            loadstore::pair(builder, record, Index::Pre, f.offset, f.rn, f.rt, f.rt2)
        }
        Fields::StorePairPreIdx(f) => {
            loadstore::pair(builder, record, Index::Pre, f.offset, f.rn, f.rt, f.rt2)
        }
        Fields::LoadPairPostIdx(f) => {
            loadstore::pair(builder, record, Index::Post, f.offset, f.rn, f.rt, f.rt2)
        }
        Fields::StorePairPostIdx(f) => {
            loadstore::pair(builder, record, Index::Post, f.offset, f.rn, f.rt, f.rt2)
        }
        Fields::LoadExclusive(f) => loadstore::load_exclusive(builder, record, f.rn, f.rt),
        Fields::LoadExclusivePair(f) => {
            loadstore::load_exclusive_pair(builder, record, f.rn, f.rt, f.rt2)
        }
        Fields::StoreExclusive(f) => loadstore::store_exclusive(builder, record, f.rn, f.rt, f.ws),
        Fields::StoreExclusivePair(f) => {
            loadstore::store_exclusive_pair(builder, record, f.rn, f.rt, f.rt2, f.ws)
        }
        Fields::BaseCAS(f) => atomic::cas(builder, record, f),
        Fields::BaseCASP(f) => atomic::casp(builder, record, f),
        Fields::BaseLDOPregister(f) => atomic::ldop(builder, record, f),
        Fields::BaseSWP(f) => atomic::swp(builder, record, f),
        Fields::LoadAcquire(f) => loadstore::ordered(builder, record, f.rn, f.rt),
        Fields::StoreRelease(f) => loadstore::ordered(builder, record, f.rn, f.rt),
        Fields::RCPCLoad(f) => loadstore::load_acquire_pc(builder, record, f.rn, f.rt),
        Fields::BaseSIMDLdSt(f) => loadstore::simd_multiple(builder, record, f.rn, f.vt, None),
        Fields::BaseSIMDLdStPost(f) => {
            loadstore::simd_multiple(builder, record, f.rn, f.vt, Some(f.xm))
        }
        Fields::BaseSIMDLdR(f) => loadstore::simd_replicate(builder, record, f.rn, f.vt, None),
        Fields::BaseSIMDLdRPost(f) => {
            loadstore::simd_replicate(builder, record, f.rn, f.vt, Some(f.xm))
        }
        Fields::SIMDLdStSingleB(f) => {
            loadstore::simd_single(builder, record, 1, f.idx, f.rn, f.vt, None)
        }
        Fields::SIMDLdStSingleBPost(f) => {
            loadstore::simd_single(builder, record, 1, f.idx, f.rn, f.vt, Some(f.xm))
        }
        Fields::SIMDLdStSingleBTied(f) => {
            loadstore::simd_single(builder, record, 1, f.idx, f.rn, f.vt, None)
        }
        Fields::SIMDLdStSingleBTiedPost(f) => {
            loadstore::simd_single(builder, record, 1, f.idx, f.rn, f.vt, Some(f.xm))
        }
        Fields::SIMDLdStSingleH(f) => {
            loadstore::simd_single(builder, record, 2, f.idx, f.rn, f.vt, None)
        }
        Fields::SIMDLdStSingleHPost(f) => {
            loadstore::simd_single(builder, record, 2, f.idx, f.rn, f.vt, Some(f.xm))
        }
        Fields::SIMDLdStSingleHTied(f) => {
            loadstore::simd_single(builder, record, 2, f.idx, f.rn, f.vt, None)
        }
        Fields::SIMDLdStSingleHTiedPost(f) => {
            loadstore::simd_single(builder, record, 2, f.idx, f.rn, f.vt, Some(f.xm))
        }
        Fields::SIMDLdStSingleS(f) => {
            loadstore::simd_single(builder, record, 4, f.idx, f.rn, f.vt, None)
        }
        Fields::SIMDLdStSingleSPost(f) => {
            loadstore::simd_single(builder, record, 4, f.idx, f.rn, f.vt, Some(f.xm))
        }
        Fields::SIMDLdStSingleSTied(f) => {
            loadstore::simd_single(builder, record, 4, f.idx, f.rn, f.vt, None)
        }
        Fields::SIMDLdStSingleSTiedPost(f) => {
            loadstore::simd_single(builder, record, 4, f.idx, f.rn, f.vt, Some(f.xm))
        }
        Fields::SIMDLdStSingleD(f) => {
            loadstore::simd_single(builder, record, 8, f.idx, f.rn, f.vt, None)
        }
        Fields::SIMDLdStSingleDPost(f) => {
            loadstore::simd_single(builder, record, 8, f.idx, f.rn, f.vt, Some(f.xm))
        }
        Fields::SIMDLdStSingleDTied(f) => {
            loadstore::simd_single(builder, record, 8, f.idx, f.rn, f.vt, None)
        }
        Fields::SIMDLdStSingleDTiedPost(f) => {
            loadstore::simd_single(builder, record, 8, f.idx, f.rn, f.vt, Some(f.xm))
        }
        Fields::PrefetchUI(_)
        | Fields::PrefetchLiteral(_)
        | Fields::BasePrefetchRO(_)
        | Fields::RPRFM(_) => loadstore::prefetch(),
        Fields::BaseSingleOperandFPData(fields) => fp::single_operand(builder, record, fields),
        Fields::BaseTwoOperandFPData(fields) => fp::two_operand(builder, record, fields),
        Fields::BaseThreeOperandFPData(fields) => fp::three_operand(builder, record, fields),
        Fields::BaseTwoOperandFPComparison(fields) => {
            fp::compare_registers(builder, record, fields)
        }
        Fields::BaseOneOperandFPComparison(fields) => fp::compare_zero(builder, record, fields),
        Fields::BaseFPCondComparison(fields) => fp::conditional_compare(builder, record, fields),
        Fields::BaseFPCondSelect(fields) => fp::conditional_select(builder, record, fields),
        Fields::BaseFPConversion(fields) => fp::convert(builder, record, fields),
        Fields::BaseFPMoveImmediate(fields) => fp::move_immediate(builder, record, fields),
        Fields::BaseFPToIntegerUnscaled(fields) => fp::to_integer_unscaled(builder, record, fields),
        Fields::BaseFPToInteger(fields) => fp::to_integer_scaled(builder, record, fields),
        Fields::BaseIntegerToFPUnscaled(fields) => {
            fp::from_integer_unscaled(builder, record, fields)
        }
        Fields::BaseIntegerToFP(fields) => fp::from_integer_scaled(builder, record, fields),
        Fields::BaseUnscaledConversion(fields) => fp::move_general(builder, record, fields),
        Fields::BaseUnscaledConversionFromHigh(fields) => {
            fp::move_from_high(builder, record, fields)
        }
        Fields::BaseUnscaledConversionToHigh(fields) => fp::move_to_high(builder, record, fields),
        Fields::BaseAddSubSReg(fields) => register::add_sub_shifted(builder, record, fields),
        Fields::BaseAddSubEReg(fields) => register::add_sub_extended(builder, record, fields),
        Fields::BaseAddSubEReg64(fields) => register::add_sub_extended64(builder, record, fields),
        Fields::BaseAddSubCarry(fields) => register::add_sub_carry(builder, record, fields),
        Fields::BaseAddSubCarrySetFlags(fields) => {
            register::add_sub_carry_flags(builder, record, fields)
        }
        Fields::BaseLogicalSReg(fields) => register::logical_shifted(builder, record, fields),
        Fields::BaseCondComparisonImm(fields) => {
            register::conditional_compare_immediate(builder, record, fields)
        }
        Fields::BaseCondComparisonReg(fields) => {
            register::conditional_compare_register(builder, record, fields)
        }
        Fields::BaseCondSelect(fields) => register::conditional_select(builder, record, fields),
        Fields::BaseCondSelectOp(fields) => {
            register::conditional_select_op(builder, record, fields)
        }
        Fields::BaseShift(fields) => register::shift_variable(builder, record, fields),
        Fields::BaseDiv(fields) => register::divide(builder, record, fields),
        Fields::BaseMulAccum(fields) => register::multiply_add(builder, record, fields),
        Fields::WideMulAccum(fields) => register::multiply_add_long(builder, record, fields),
        Fields::MulHi(fields) => register::multiply_high(builder, record, fields),
        Fields::BaseOneOperandData(fields) => register::one_operand(builder, record, fields),
        Fields::OneWRegData(fields) => register::reverse32(builder, record, fields),
        Fields::OneXRegData(fields) => register::reverse64(builder, record, fields),
        Fields::BaseCRC32(fields) => register::crc32(builder, record, fields),
        Fields::AESInst(f) => crypto::lift(builder, record, word!(record, f; rd, rn)),
        Fields::AESTiedInst(f) => crypto::lift(builder, record, word!(record, f; rd, rn)),
        Fields::BaseSIMDAcrossLanes(f) => simd::lift(builder, record, word!(record, f; rd, rn)),
        Fields::BaseSIMDBitwiseExtract(f) => {
            simd::lift(builder, record, word!(record, f; imm, rd, rm, rn))
        }
        Fields::BaseSIMDCmpTwoScalar(f) => simd::lift(builder, record, word!(record, f; rd, rn)),
        Fields::BaseSIMDCmpTwoVector(f) => simd::lift(builder, record, word!(record, f; rd, rn)),
        Fields::BaseSIMDDifferentThreeVector(f) => {
            simd::lift(builder, record, word!(record, f; rd, rm, rn))
        }
        Fields::BaseSIMDDifferentThreeVectorTied(f) => {
            simd::lift(builder, record, word!(record, f; rd, rm, rn))
        }
        Fields::BaseSIMDFPCvtTwoVector(f) => simd::lift(builder, record, word!(record, f; rd, rn)),
        Fields::BaseSIMDFPCvtTwoVectorTied(f) => {
            simd::lift(builder, record, word!(record, f; rd, rn))
        }
        Fields::BaseSIMDIndexed(f) => {
            simd::lift(builder, record, word!(record, f; idx, rd, rm, rn))
        }
        Fields::BaseSIMDIndexedTied(f) => {
            simd::lift(builder, record, word!(record, f; idx, rd, rm, rn))
        }
        Fields::BaseSIMDMixedTwoVector(f) => simd::lift(builder, record, word!(record, f; rd, rn)),
        Fields::BaseSIMDMixedTwoVectorTied(f) => {
            simd::lift(builder, record, word!(record, f; rd, rn))
        }
        Fields::BaseSIMDModifiedImmVectorShift(f) => {
            simd::lift(builder, record, word!(record, f; imm8, rd, shift))
        }
        Fields::BaseSIMDModifiedImmVectorShiftHalf(f) => {
            simd::lift(builder, record, word!(record, f; imm8, rd, shift))
        }
        Fields::BaseSIMDModifiedImmVectorShiftHalfTied(f) => {
            simd::lift(builder, record, word!(record, f; imm8, rd, shift))
        }
        Fields::BaseSIMDModifiedImmVectorShiftTied(f) => {
            simd::lift(builder, record, word!(record, f; imm8, rd, shift))
        }
        Fields::BaseSIMDPairwiseScalar(f) => simd::lift(builder, record, word!(record, f; rd, rn)),
        Fields::BaseSIMDScalarDUP(f) => {
            simd::lift(builder, record, word!(record, f; dst, idx, src))
        }
        Fields::BaseSIMDScalarShift(f) => {
            simd::lift(builder, record, word!(record, f; imm, rd, rn))
        }
        Fields::BaseSIMDScalarShiftTied(f) => {
            simd::lift(builder, record, word!(record, f; imm, rd, rn))
        }
        Fields::BaseSIMDTableLookup(f) => simd::lift(builder, record, word!(record, f; vd, vm, vn)),
        Fields::BaseSIMDTableLookupTied(f) => {
            simd::lift(builder, record, word!(record, f; vd, vm, vn))
        }
        Fields::BaseSIMDThreeSameVector(f) => {
            simd::lift(builder, record, word!(record, f; rd, rm, rn))
        }
        Fields::BaseSIMDThreeSameVectorTied(f) => {
            simd::lift(builder, record, word!(record, f; rd, rm, rn))
        }
        Fields::BaseSIMDThreeScalar(f) => simd::lift(builder, record, word!(record, f; rd, rm, rn)),
        Fields::BaseSIMDThreeScalarMixed(f) => {
            simd::lift(builder, record, word!(record, f; rd, rm, rn))
        }
        Fields::BaseSIMDTwoSameVector(f) => simd::lift(builder, record, word!(record, f; rd, rn)),
        Fields::BaseSIMDTwoSameVectorTied(f) => {
            simd::lift(builder, record, word!(record, f; rd, rn))
        }
        Fields::BaseSIMDTwoScalar(f) => simd::lift(builder, record, word!(record, f; rd, rn)),
        Fields::BaseSIMDTwoScalarTied(f) => simd::lift(builder, record, word!(record, f; rd, rn)),
        Fields::BaseSIMDVectorLShiftLongBySize(f) => {
            simd::lift(builder, record, word!(record, f; rd, rn))
        }
        Fields::BaseSIMDVectorShift(f) => {
            simd::lift(builder, record, word!(record, f; imm, rd, rn))
        }
        Fields::BaseSIMDVectorShiftTied(f) => {
            simd::lift(builder, record, word!(record, f; imm, rd, rn))
        }
        Fields::BaseSIMDZipVector(f) => simd::lift(builder, record, word!(record, f; rd, rm, rn)),
        Fields::SHAInstSS(f) => crypto::lift(builder, record, word!(record, f; rd, rn)),
        Fields::SHATiedInstQQV(f) => crypto::lift(builder, record, word!(record, f; rd, rm, rn)),
        Fields::SHATiedInstQSV(f) => crypto::lift(builder, record, word!(record, f; rd, rm, rn)),
        Fields::SHATiedInstVV(f) => crypto::lift(builder, record, word!(record, f; rd, rn)),
        Fields::SHATiedInstVVV(f) => crypto::lift(builder, record, word!(record, f; rd, rm, rn)),
        Fields::SIMDDup16FromElement(f) => {
            simd::lift(builder, record, word!(record, f; idx, rd, rn))
        }
        Fields::SIMDDup32FromElement(f) => {
            simd::lift(builder, record, word!(record, f; idx, rd, rn))
        }
        Fields::SIMDDup64FromElement(f) => {
            simd::lift(builder, record, word!(record, f; idx, rd, rn))
        }
        Fields::SIMDDup8FromElement(f) => {
            simd::lift(builder, record, word!(record, f; idx, rd, rn))
        }
        Fields::SIMDDupFromMain(f) => simd::lift(builder, record, word!(record, f; rd, rn)),
        Fields::SIMDInexactCvtTwoScalar(f) => simd::lift(builder, record, word!(record, f; rd, rn)),
        Fields::SIMDInsFromElement(f) => {
            simd::lift(builder, record, word!(record, f; idx, idx2, rd, rn))
        }
        Fields::SIMDInsFromMain(f) => simd::lift(builder, record, word!(record, f; idx, rd, rn)),
        Fields::SIMDModifiedImmMoveMSL(f) => {
            simd::lift(builder, record, word!(record, f; imm8, rd, shift))
        }
        Fields::SIMDModifiedImmScalarNoShift(f) => {
            simd::lift(builder, record, word!(record, f; imm8, rd))
        }
        Fields::SIMDModifiedImmVectorNoShift(f) => {
            simd::lift(builder, record, word!(record, f; imm8, rd))
        }
        Fields::SIMDSMov(f) => simd::lift(builder, record, word!(record, f; idx, rd, rn)),
        Fields::SIMDUMov(f) => simd::lift(builder, record, word!(record, f; idx, rd, rn)),
        // The AdvSIMD classes of Armv8.1 to v8.3 (phase-aarch64-v8x L5 to L7).
        Fields::BaseSIMDThreeSameVectorTiedR0(f) => {
            simd::lift(builder, record, word!(record, f; rd, rm, rn))
        }
        Fields::BaseSIMDThreeScalarTied(f) => {
            simd::lift(builder, record, word!(record, f; rd, rm, rn))
        }
        Fields::BaseSIMDThreeSameVectorDot(f) => {
            simd::lift(builder, record, word!(record, f; rd, rm, rn))
        }
        Fields::BaseSIMDThreeSameVectorFML(f) => {
            simd::lift(builder, record, word!(record, f; rd, rm, rn))
        }
        Fields::BaseSIMDThreeSameVectorComplex(f) => {
            simd::lift(builder, record, word!(record, f; rd, rm, rn, rot))
        }
        Fields::BaseSIMDThreeSameVectorTiedComplex(f) => {
            simd::lift(builder, record, word!(record, f; rd, rm, rn, rot))
        }
        Fields::BaseSIMDThreeSameVectorIndexS(f) => {
            simd::lift(builder, record, word!(record, f; idx, rd, rm, rn))
        }
        Fields::BaseSIMDThreeSameVectorIndexH(f) => {
            simd::lift(builder, record, word!(record, f; idx, rd, rm, rn))
        }
        Fields::BaseSIMDIndexedTiedComplex(f) => {
            simd::lift(builder, record, word!(record, f; idx, rd, rm, rn, rot))
        }
        // SHA3 and SHA512 (L8).
        Fields::CryptoRRRR_16B(f) => {
            crypto::lift_sha3(builder, record, word!(record, f; va, vd, vm, vn))
        }
        Fields::CryptoRRRTied(f) => {
            crypto::lift_sha3(builder, record, word!(record, f; vd, vm, vn))
        }
        Fields::CryptoRRRTied_2D(f) => {
            crypto::lift_sha3(builder, record, word!(record, f; vd, vm, vn))
        }
        Fields::CryptoRRR_2D(f) => crypto::lift_sha3(builder, record, word!(record, f; vd, vm, vn)),
        Fields::CryptoRRRi6(f) => {
            crypto::lift_sha3(builder, record, word!(record, f; imm, vd, vm, vn))
        }
        Fields::CryptoRRTied_2D(f) => crypto::lift_sha3(builder, record, word!(record, f; vd, vn)),
        // Pointer authentication (phase-aarch64-v8x I16, card Y13).
        Fields::SignAuthOneData(f) => pauth::one_data(builder, record, f),
        Fields::SignAuthZero(f) => pauth::zero(builder, record, f),
        Fields::ClearAuth(f) => pauth::clear(builder, record, f),
        Fields::SignAuthTwoOperand(f) => pauth::generic(builder, record, f),
        Fields::AuthBranchTwoOperands(f) => pauth::branch_two(builder, record, f),
        Fields::AuthOneOperand(f) => pauth::branch_one(builder, record, f),
        Fields::AuthReturn(_) => pauth::return_auth(builder, record),
        Fields::BaseAuthLoad(f) => pauth::load(builder, record, f),
        Fields::ExceptionGeneration(fields) => system::exception(builder, record, fields),
        Fields::UDFType(fields) => system::udf(builder, record, fields),
        Fields::SpecialReturn(_) => system::special_return(builder, record),
        Fields::HintI(fields) => system::hint(builder, record, fields),
        Fields::SystemNoOperands(_) => system::no_operands(builder, record),
        Fields::SimpleSystemI(_) => system::simple(builder, record),
        Fields::FlagRotate(fields) => flagm::rmif(builder, record, fields),
        Fields::BaseFlagManipulation(fields) => flagm::setf(builder, record, fields),
        Fields::PstateWriteSimple(_) if record == crate::Record::AXFLAG => flagm::axflag(builder),
        Fields::PstateWriteSimple(_) if record == crate::Record::XAFLAG => flagm::xaflag(builder),
        Fields::CRmSystemI(fields) => system::barrier(builder, record, fields),
        Fields::MRSI(fields) => system::mrs(builder, record, fields),
        Fields::MSRI(fields) => system::msr(builder, record, fields),
        Fields::MSRpstateImm0_15(fields) => system::msr_pstate(builder, record, fields),
        Fields::SystemXtI(f) => system::sys(builder, f.op1, f.cn, f.cm, f.op2, f.rt, false),
        Fields::SystemLXtI(f) => system::sys(builder, f.op1, f.cn, f.cm, f.op2, f.rt, true),
        // No PSTATE field with a one-bit immediate, no SVCR and no 128-bit
        // system register is in the 3d set.
        Fields::MSRpstateImm0_1(_) | Fields::PstateWriteSimple(_) | Fields::RtSystemI128(_) => {
            system::undefined(builder)
        }
        _ => Lifted::Unsupported,
    }
}

/// The format classes of the LSE atomics (phase-aarch64-v8x Y4), for the
/// tests and the lockstep group `atomic`.
pub const ATOMIC_FORMATS: [crate::FormatClass; 4] = {
    use crate::FormatClass::*;
    [BaseCAS, BaseCASP, BaseLDOPregister, BaseSWP]
};

/// The instruction sets that have lifters: the base of phase 3d, and the
/// sets of phase-aarch64-v8x whose card has landed (Y3: LOR, LRCPC,
/// LRCPC2, FlagM, FlagM2 and SB; Y4: LSE; Y8: half precision, FHM, RDM,
/// DotProd, SHA3, JSCVT, FCMA and FRINTTS). A record of another set takes the
/// Undefined Instruction exception, whatever the model decodes.
pub const LIFTED_SETS: Features = Features(
    Features::SET_3D.0
        | Features::SET_LOR.0
        | Features::SET_RCPC.0
        | Features::SET_RCPC2.0
        | Features::SET_FLAGM.0
        | Features::SET_FLAGM2.0
        | Features::SET_SB.0
        | Features::SET_LSE.0
        | Features::SET_PAUTH.0
        | crate::sysreg::Y8_SETS.0,
);

/// The format classes of the sets of card Y3 that no set of phase 3d has
/// (phase-aarch64-v8x L2, L3, L9): `LDAPR`, and the flag manipulation with
/// `SB`, which shares `SimpleSystemI` with `CFINV`.
pub const V8X_LOAD_FORMATS: [crate::FormatClass; 1] = [crate::FormatClass::RCPCLoad];
pub const FLAG_FORMATS: [crate::FormatClass; 4] = {
    use crate::FormatClass::*;
    [
        FlagRotate,
        BaseFlagManipulation,
        PstateWriteSimple,
        SimpleSystemI,
    ]
};

/// The format classes of the loads and stores (card C3).
pub const LOAD_STORE_FORMATS: [crate::FormatClass; 49] = {
    use crate::FormatClass::*;
    [
        BaseLoadStoreUI,
        BaseLoadStoreUnscale,
        BaseLoadStoreUnprivileged,
        LoadPreIdx,
        StorePreIdx,
        LoadPostIdx,
        StorePostIdx,
        LoadStore8RO,
        LoadStore16RO,
        LoadStore32RO,
        LoadStore64RO,
        LoadStore128RO,
        LoadLiteral,
        BaseLoadStorePairOffset,
        BaseLoadStorePairNoAlloc,
        LoadPairPreIdx,
        StorePairPreIdx,
        LoadPairPostIdx,
        StorePairPostIdx,
        LoadExclusive,
        LoadExclusivePair,
        StoreExclusive,
        StoreExclusivePair,
        LoadAcquire,
        StoreRelease,
        BaseSIMDLdSt,
        BaseSIMDLdStPost,
        BaseSIMDLdR,
        BaseSIMDLdRPost,
        SIMDLdStSingleB,
        SIMDLdStSingleBPost,
        SIMDLdStSingleBTied,
        SIMDLdStSingleBTiedPost,
        SIMDLdStSingleH,
        SIMDLdStSingleHPost,
        SIMDLdStSingleHTied,
        SIMDLdStSingleHTiedPost,
        SIMDLdStSingleS,
        SIMDLdStSingleSPost,
        SIMDLdStSingleSTied,
        SIMDLdStSingleSTiedPost,
        SIMDLdStSingleD,
        SIMDLdStSingleDPost,
        SIMDLdStSingleDTied,
        SIMDLdStSingleDTiedPost,
        PrefetchUI,
        PrefetchLiteral,
        BasePrefetchRO,
        RPRFM,
    ]
};

/// The format classes of data processing with an immediate (card C1).
pub const IMMEDIATE_FORMATS: [crate::FormatClass; 8] = {
    use crate::FormatClass::*;
    [
        ADRI,
        AddSubImmShift,
        BaseLogicalImm,
        BaseMoveImmediate,
        BaseInsertImmediate,
        BaseBitfieldImm,
        BaseBitfieldImmWith2RegArgs,
        BaseExtractImm,
    ]
};

/// The format classes of the branches (card C1).
pub const BRANCH_FORMATS: [crate::FormatClass; 6] = {
    use crate::FormatClass::*;
    [
        BranchImm,
        CallImm,
        BranchCond,
        BaseCmpBranch,
        BaseTestBranch,
        BranchReg,
    ]
};

/// The format classes of data processing with registers (card C2).
pub const REGISTER_FORMATS: [crate::FormatClass; 19] = {
    use crate::FormatClass::*;
    [
        BaseAddSubSReg,
        BaseAddSubEReg,
        BaseAddSubEReg64,
        BaseAddSubCarry,
        BaseAddSubCarrySetFlags,
        BaseLogicalSReg,
        BaseCondComparisonImm,
        BaseCondComparisonReg,
        BaseCondSelect,
        BaseCondSelectOp,
        BaseShift,
        BaseDiv,
        BaseMulAccum,
        WideMulAccum,
        MulHi,
        BaseOneOperandData,
        OneWRegData,
        OneXRegData,
        BaseCRC32,
    ]
};

/// The format classes of the system instructions (card C6), and `SYS` and
/// `SYSL`: the cache, TLB and address translation operations (card C8).
pub const SYSTEM_FORMATS: [crate::FormatClass; 14] = {
    use crate::FormatClass::*;
    [
        ExceptionGeneration,
        UDFType,
        SpecialReturn,
        HintI,
        SystemNoOperands,
        CRmSystemI,
        MRSI,
        MSRI,
        MSRpstateImm0_15,
        MSRpstateImm0_1,
        PstateWriteSimple,
        RtSystemI128,
        SystemXtI,
        SystemLXtI,
    ]
};

/// Whether the instructions of a format class need FP and AdvSIMD enabled.
/// The cards that add vector and FP load and store classes add them here.
pub fn needs_fp(format: crate::FormatClass) -> bool {
    FP_FORMATS.contains(&format)
        || SIMD_FORMATS.contains(&format)
        || CRYPTO_FORMATS.contains(&format)
        || V8X_SIMD_FORMATS.contains(&format)
        || SHA3_FORMATS.contains(&format)
}

/// The format classes that have a lifter, for the tests and the lockstep.
pub const LIFTED_FORMATS: [crate::FormatClass; 33] = {
    let mut all = [crate::FormatClass::ADRI; 33];
    let mut at = 0;
    while at < 8 {
        all[at] = IMMEDIATE_FORMATS[at];
        at += 1;
    }
    while at < 14 {
        all[at] = BRANCH_FORMATS[at - 8];
        at += 1;
    }
    while at < 33 {
        all[at] = REGISTER_FORMATS[at - 14];
        at += 1;
    }
    all
};

/// The format classes of scalar floating point (card C4), for the tests and
/// the lockstep.
pub const FP_FORMATS: [crate::FormatClass; 16] = {
    use crate::FormatClass::*;
    [
        BaseSingleOperandFPData,
        BaseTwoOperandFPData,
        BaseThreeOperandFPData,
        BaseTwoOperandFPComparison,
        BaseOneOperandFPComparison,
        BaseFPCondComparison,
        BaseFPCondSelect,
        BaseFPConversion,
        BaseFPMoveImmediate,
        BaseFPToIntegerUnscaled,
        BaseFPToInteger,
        BaseIntegerToFPUnscaled,
        BaseIntegerToFP,
        BaseUnscaledConversion,
        BaseUnscaledConversionFromHigh,
        BaseUnscaledConversionToHigh,
    ]
};

/// The format classes of AdvSIMD (card C7), for the tests and the lockstep.
pub const SIMD_FORMATS: [crate::FormatClass; 47] = {
    use crate::FormatClass::*;
    [
        BaseSIMDAcrossLanes,
        BaseSIMDBitwiseExtract,
        BaseSIMDCmpTwoScalar,
        BaseSIMDCmpTwoVector,
        BaseSIMDDifferentThreeVector,
        BaseSIMDDifferentThreeVectorTied,
        BaseSIMDFPCvtTwoVector,
        BaseSIMDFPCvtTwoVectorTied,
        BaseSIMDIndexed,
        BaseSIMDIndexedTied,
        BaseSIMDMixedTwoVector,
        BaseSIMDMixedTwoVectorTied,
        BaseSIMDModifiedImmVectorShift,
        BaseSIMDModifiedImmVectorShiftHalf,
        BaseSIMDModifiedImmVectorShiftHalfTied,
        BaseSIMDModifiedImmVectorShiftTied,
        BaseSIMDPairwiseScalar,
        BaseSIMDScalarDUP,
        BaseSIMDScalarShift,
        BaseSIMDScalarShiftTied,
        BaseSIMDTableLookup,
        BaseSIMDTableLookupTied,
        BaseSIMDThreeSameVector,
        BaseSIMDThreeSameVectorTied,
        BaseSIMDThreeScalar,
        BaseSIMDThreeScalarMixed,
        BaseSIMDTwoSameVector,
        BaseSIMDTwoSameVectorTied,
        BaseSIMDTwoScalar,
        BaseSIMDTwoScalarTied,
        BaseSIMDVectorLShiftLongBySize,
        BaseSIMDVectorShift,
        BaseSIMDVectorShiftTied,
        BaseSIMDZipVector,
        SIMDDup16FromElement,
        SIMDDup32FromElement,
        SIMDDup64FromElement,
        SIMDDup8FromElement,
        SIMDDupFromMain,
        SIMDInexactCvtTwoScalar,
        SIMDInsFromElement,
        SIMDInsFromMain,
        SIMDModifiedImmMoveMSL,
        SIMDModifiedImmScalarNoShift,
        SIMDModifiedImmVectorNoShift,
        SIMDSMov,
        SIMDUMov,
    ]
};

/// The format classes of AES, SHA-1 and SHA-256 (card C7).
pub const CRYPTO_FORMATS: [crate::FormatClass; 7] = {
    use crate::FormatClass::*;
    [
        AESInst,
        AESTiedInst,
        SHAInstSS,
        SHATiedInstQQV,
        SHATiedInstQSV,
        SHATiedInstVV,
        SHATiedInstVVV,
    ]
};

/// The AdvSIMD format classes that the sets of Armv8.1 to v8.3 add
/// (phase-aarch64-v8x L5 to L7): RDM, DotProd, FHM and FCMA.
pub const V8X_SIMD_FORMATS: [crate::FormatClass; 9] = {
    use crate::FormatClass::*;
    [
        BaseSIMDThreeSameVectorTiedR0,
        BaseSIMDThreeScalarTied,
        BaseSIMDThreeSameVectorDot,
        BaseSIMDThreeSameVectorIndexS,
        BaseSIMDThreeSameVectorFML,
        BaseSIMDThreeSameVectorIndexH,
        BaseSIMDIndexedTiedComplex,
        BaseSIMDThreeSameVectorComplex,
        BaseSIMDThreeSameVectorTiedComplex,
    ]
};

/// The format classes of SHA3 and SHA512 (phase-aarch64-v8x L8).
pub const SHA3_FORMATS: [crate::FormatClass; 6] = {
    use crate::FormatClass::*;
    [
        CryptoRRRR_16B,
        CryptoRRRTied,
        CryptoRRRTied_2D,
        CryptoRRR_2D,
        CryptoRRRi6,
        CryptoRRTied_2D,
    ]
};
