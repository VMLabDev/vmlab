//! The vCPU state past the legacy ioctls (snapshots N7): the XSAVE area
//! beyond its first 4096 bytes (`KVM_GET_XSAVE2`), the PAE page-directory
//! pointers (`KVM_GET_SREGS2`) and the nested virtualization state
//! (`KVM_GET_NESTED_STATE`) of a guest that runs its own hypervisor.
//!
//! Each rides a section of its own beside the legacy ones, so a snapshot an
//! older vmlab-hv wrote still loads, and an older vmlab-hv ignores what it
//! does not know.

use std::os::fd::AsRawFd;

use kvm_bindings::{kvm_sregs, kvm_sregs2, kvm_xsave};
use kvm_ioctls::{Cap, Kvm, KvmNestedStateBuffer, VcpuFd, VmFd};
use zerocopy::IntoBytes;

use super::SnapshotError;

/// The `struct kvm_xsave` every kernel takes: the area a snapshot always
/// carries in its `xsave` section.
pub(super) const XSAVE_LEGACY_BYTES: usize = std::mem::size_of::<kvm_xsave>();

/// `struct kvm_nested_state` without its data: what KVM reports for a vCPU
/// that holds no nested state.
const NESTED_HEADER_BYTES: usize = std::mem::size_of::<kvm_bindings::kvm_nested_state>();
const NESTED_FORMAT_VMX: u16 = kvm_bindings::KVM_STATE_NESTED_FORMAT_VMX as u16;
const NESTED_FORMAT_SVM: u16 = kvm_bindings::KVM_STATE_NESTED_FORMAT_SVM as u16;
const NESTED_GIF_SET: u16 = kvm_bindings::KVM_STATE_NESTED_GIF_SET as u16;

// _IOR/_IOW(KVMIO, 0xcc/0xcd, struct kvm_sregs2): kvm-ioctls wraps neither.
const KVM_GET_SREGS2: u64 = ioc(2, 0xcc);
const KVM_SET_SREGS2: u64 = ioc(1, 0xcd);

const fn ioc(dir: u64, nr: u64) -> u64 {
    (dir << 30) | ((std::mem::size_of::<kvm_sregs2>() as u64) << 16) | (0xae << 8) | nr
}

fn io(what: &str) -> impl Fn(kvm_ioctls::Error) -> SnapshotError + '_ {
    move |e| SnapshotError::Internal(format!("{what}: {e}"))
}

// ---- XSAVE -------------------------------------------------------------

/// The XSAVE area this VM's vCPUs use, in bytes: KVM_CAP_XSAVE2's size, and
/// never less than the legacy struct.
fn xsave_bytes(vm: &VmFd) -> usize {
    (vm.check_extension_int(Cap::Xsave2).max(0) as usize).max(XSAVE_LEGACY_BYTES)
}

/// The whole XSAVE area of a vCPU, split into the legacy 4096 bytes and
/// what follows them (empty unless the VM's area is larger).
pub(super) fn save_xsave(vm: &VmFd, fd: &VcpuFd) -> Result<(Vec<u8>, Vec<u8>), SnapshotError> {
    let size = xsave_bytes(vm);
    if size == XSAVE_LEGACY_BYTES {
        let xsave = fd.get_xsave().map_err(io("KVM_GET_XSAVE"))?;
        return Ok((words_to_bytes(&xsave.region), Vec::new()));
    }
    let mut xsave = kvm_bindings::Xsave::new((size - XSAVE_LEGACY_BYTES).div_ceil(4))
        .map_err(|e| SnapshotError::Internal(format!("sizing the XSAVE area: {e}")))?;
    // SAFETY: the wrapper holds KVM_CAP_XSAVE2's size, which is what the
    // kernel writes.
    unsafe { fd.get_xsave2(&mut xsave) }.map_err(io("KVM_GET_XSAVE2"))?;
    Ok((
        words_to_bytes(&xsave.as_fam_struct_ref().xsave.region),
        words_to_bytes(xsave.as_slice()),
    ))
}

/// Put a saved XSAVE area back, sized for this VM.
pub(super) fn restore_xsave(
    vm: &VmFd,
    fd: &VcpuFd,
    legacy: &[u8],
    extended: &[u8],
) -> Result<(), SnapshotError> {
    let size = xsave_bytes(vm);
    let area = fit_xsave(legacy, extended, size)?;
    let (head, tail) = area.split_at(XSAVE_LEGACY_BYTES);
    if tail.is_empty() {
        let mut xsave = kvm_xsave::default();
        bytes_to_words(head, &mut xsave.region);
        // SAFETY: this VM's area is the 4096-byte struct, so the kernel
        // reads no further than its end.
        return unsafe { fd.set_xsave(&xsave) }.map_err(io("KVM_SET_XSAVE"));
    }
    let mut xsave = kvm_bindings::Xsave::new(tail.len() / 4)
        .map_err(|e| SnapshotError::Internal(format!("sizing the XSAVE area: {e}")))?;
    // SAFETY: the wrapper's entries are plain u32 words; the length is kept.
    bytes_to_words(head, unsafe { &mut xsave.as_mut_fam_struct().xsave.region });
    bytes_to_words(tail, xsave.as_mut_slice());
    // SAFETY: the wrapper holds KVM_CAP_XSAVE2's size, the most the kernel
    // reads.
    unsafe { fd.set_xsave2(&xsave) }.map_err(io("KVM_SET_XSAVE2"))
}

/// The saved area laid out in `size` bytes: zero past what was saved, and
/// refused when it holds state past `size` that this VM cannot take.
pub(super) fn fit_xsave(
    legacy: &[u8],
    extended: &[u8],
    size: usize,
) -> Result<Vec<u8>, SnapshotError> {
    if legacy.len() != XSAVE_LEGACY_BYTES
        || !extended.len().is_multiple_of(4)
        || !size.is_multiple_of(4)
    {
        return Err(SnapshotError::Internal("bad xsave state".into()));
    }
    let mut area = [legacy, extended].concat();
    if area.len() > size {
        if area[size..].iter().any(|&b| b != 0) {
            return Err(SnapshotError::Incompatible(format!(
                "the snapshot's XSAVE area holds state past this host's {size} bytes"
            )));
        }
        area.truncate(size);
    }
    area.resize(size, 0);
    Ok(area)
}

fn words_to_bytes(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|word| word.to_le_bytes()).collect()
}

fn bytes_to_words(bytes: &[u8], words: &mut [u32]) {
    for (word, chunk) in words.iter_mut().zip(bytes.as_chunks::<4>().0) {
        *word = u32::from_le_bytes(*chunk);
    }
}

// ---- PDPTRs ------------------------------------------------------------

/// The PAE page-directory pointers a vCPU holds, which `KVM_SET_SREGS`
/// reloads from guest memory instead of restoring.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct Pdptrs {
    pub flags: u64,
    pub pdptrs: [u64; 4],
}

fn has_sregs2(kvm: &Kvm) -> bool {
    kvm.check_extension_raw(u64::from(kvm_bindings::KVM_CAP_SREGS2) as _) > 0
}

/// `KVM_GET_SREGS2`.
pub(crate) fn get_sregs2(fd: &VcpuFd) -> Result<kvm_sregs2, kvm_ioctls::Error> {
    let mut sregs = kvm_sregs2::default();
    // SAFETY: fd is a live vCPU; the kernel writes one kvm_sregs2.
    let ret = unsafe { libc::ioctl(fd.as_raw_fd(), KVM_GET_SREGS2 as _, &mut sregs) };
    if ret < 0 {
        return Err(kvm_ioctls::Error::last());
    }
    Ok(sregs)
}

fn set_sregs2(fd: &VcpuFd, sregs: &kvm_sregs2) -> Result<(), kvm_ioctls::Error> {
    // SAFETY: fd is a live vCPU; the kernel reads one kvm_sregs2.
    let ret = unsafe { libc::ioctl(fd.as_raw_fd(), KVM_SET_SREGS2 as _, sregs) };
    if ret < 0 {
        return Err(kvm_ioctls::Error::last());
    }
    Ok(())
}

/// The vCPU's PDPTRs, or `None` where the kernel has no `KVM_GET_SREGS2`.
pub(super) fn save_pdptrs(kvm: &Kvm, fd: &VcpuFd) -> Result<Option<Pdptrs>, SnapshotError> {
    if !has_sregs2(kvm) {
        return Ok(None);
    }
    let sregs = get_sregs2(fd).map_err(io("KVM_GET_SREGS2"))?;
    Ok(Some(Pdptrs {
        flags: sregs.flags,
        pdptrs: sregs.pdptrs,
    }))
}

/// Restore the special registers, with the saved PDPTRs where the guest was
/// in PAE paging and the kernel can take them; else as `KVM_SET_SREGS`
/// always did.
pub(super) fn restore_sregs(
    kvm: &Kvm,
    fd: &VcpuFd,
    sregs: &kvm_sregs,
    pdptrs: Option<Pdptrs>,
) -> Result<(), SnapshotError> {
    match pdptrs {
        Some(pdptrs)
            if pdptrs.flags & u64::from(kvm_bindings::KVM_SREGS2_FLAGS_PDPTRS_VALID) != 0
                && has_sregs2(kvm) =>
        {
            set_sregs2(fd, &sregs2(sregs, pdptrs)).map_err(io("KVM_SET_SREGS2"))
        }
        _ => fd.set_sregs(sregs).map_err(io("KVM_SET_SREGS")),
    }
}

/// `kvm_sregs2` from the saved `kvm_sregs` and PDPTRs. The interrupt bitmap
/// has no place in it: the vCPU events carry the injected interrupt.
pub(super) fn sregs2(sregs: &kvm_sregs, pdptrs: Pdptrs) -> kvm_sregs2 {
    kvm_sregs2 {
        cs: sregs.cs,
        ds: sregs.ds,
        es: sregs.es,
        fs: sregs.fs,
        gs: sregs.gs,
        ss: sregs.ss,
        tr: sregs.tr,
        ldt: sregs.ldt,
        gdt: sregs.gdt,
        idt: sregs.idt,
        cr0: sregs.cr0,
        cr2: sregs.cr2,
        cr3: sregs.cr3,
        cr4: sregs.cr4,
        cr8: sregs.cr8,
        efer: sregs.efer,
        apic_base: sregs.apic_base,
        flags: pdptrs.flags,
        pdptrs: pdptrs.pdptrs,
    }
}

// ---- nested state ------------------------------------------------------

fn has_nested(kvm: &Kvm) -> bool {
    kvm.check_extension(Cap::NestedState)
}

/// The vCPU's nested state as KVM reports it, or `None` where the kernel
/// keeps none (nested virtualization off).
pub(super) fn save_nested(kvm: &Kvm, fd: &VcpuFd) -> Result<Option<Vec<u8>>, SnapshotError> {
    if !has_nested(kvm) {
        return Ok(None);
    }
    let mut state = KvmNestedStateBuffer::empty();
    fd.nested_state(&mut state)
        .map_err(io("KVM_GET_NESTED_STATE"))?;
    let len = state.size as usize;
    Ok(Some(state.as_bytes()[..len].to_vec()))
}

/// A saved nested state, checked: a header at least, no more than the
/// buffer, and the length it says.
pub(super) fn decode_nested(bytes: &[u8]) -> Result<KvmNestedStateBuffer, SnapshotError> {
    let bad = || SnapshotError::Internal("bad nested state".into());
    let mut state = KvmNestedStateBuffer::empty();
    if bytes.len() < NESTED_HEADER_BYTES || bytes.len() > state.as_bytes().len() {
        return Err(bad());
    }
    zerocopy::IntoBytes::as_mut_bytes(&mut state)[..bytes.len()].copy_from_slice(bytes);
    if state.size as usize != bytes.len() {
        return Err(bad());
    }
    Ok(state)
}

/// Whether a nested state holds nothing: VMX with no VMXON region, or SVM
/// with GIF set and no guest mode. A vCPU KVM has just made is in it.
pub(super) fn nested_is_idle(state: &KvmNestedStateBuffer) -> bool {
    let bytes = state.as_bytes();
    let vmxon_pa = u64::from_le_bytes(bytes[8..16].try_into().unwrap());
    match state.format {
        NESTED_FORMAT_VMX => state.flags == 0 && vmxon_pa == u64::MAX,
        NESTED_FORMAT_SVM => state.flags == NESTED_GIF_SET,
        _ => false,
    }
}

/// The idle nested state of a format: setting it takes a vCPU out of any
/// nested state it holds.
pub(super) fn idle_nested(format: u16) -> KvmNestedStateBuffer {
    let mut bytes = [0u8; NESTED_HEADER_BYTES];
    let flags = if format == NESTED_FORMAT_SVM {
        NESTED_GIF_SET
    } else {
        0
    };
    bytes[0..2].copy_from_slice(&flags.to_le_bytes());
    bytes[2..4].copy_from_slice(&format.to_le_bytes());
    bytes[4..8].copy_from_slice(&(NESTED_HEADER_BYTES as u32).to_le_bytes());
    if format == NESTED_FORMAT_VMX {
        // vmxon_pa and vmcs12_pa: none.
        bytes[8..24].fill(0xff);
    }
    decode_nested(&bytes).expect("a header is a valid nested state")
}

/// Take the live vCPU out of any nested state it holds, before the saved
/// registers go in: a load into a running machine can find it in VMX root
/// or in a nested guest, and leaving that later would overwrite them.
/// Returns this vCPU's nested format, `None` without nested support.
pub(super) fn leave_nested(kvm: &Kvm, fd: &VcpuFd) -> Result<Option<u16>, SnapshotError> {
    let Some(live) = save_nested(kvm, fd)? else {
        return Ok(None);
    };
    let live = decode_nested(&live)?;
    if !nested_is_idle(&live) {
        fd.set_nested_state(&idle_nested(live.format))
            .map_err(io("KVM_SET_NESTED_STATE"))?;
    }
    Ok(Some(live.format))
}

/// The saved nested state this load must put back, or `None` when it is
/// idle. Refused when this host cannot take it.
pub(super) fn nested_to_restore(
    saved: Option<&[u8]>,
    live_format: Option<u16>,
) -> Result<Option<KvmNestedStateBuffer>, SnapshotError> {
    let Some(saved) = saved else {
        return Ok(None);
    };
    let saved = decode_nested(saved)?;
    if nested_is_idle(&saved) {
        return Ok(None);
    }
    match live_format {
        None => Err(SnapshotError::Incompatible(
            "the snapshot holds nested virtualization state and this host's KVM has nested \
             virtualization off"
                .into(),
        )),
        Some(format) if format != saved.format => Err(SnapshotError::Incompatible(
            "the snapshot's nested virtualization state is of another CPU vendor".into(),
        )),
        Some(_) => Ok(Some(saved)),
    }
}

/// `KVM_SET_NESTED_STATE`.
pub(super) fn restore_nested(
    fd: &VcpuFd,
    state: &KvmNestedStateBuffer,
) -> Result<(), SnapshotError> {
    fd.set_nested_state(state)
        .map_err(io("KVM_SET_NESTED_STATE"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sregs2_ioctl_numbers_match_the_kernel() {
        assert_eq!(std::mem::size_of::<kvm_sregs2>(), 320);
        assert_eq!(KVM_GET_SREGS2, 0x8140_aecc);
        assert_eq!(KVM_SET_SREGS2, 0x4140_aecd);
    }

    #[test]
    fn xsave_fits_a_larger_area_and_refuses_state_past_a_smaller_one() {
        let legacy = vec![1u8; XSAVE_LEGACY_BYTES];
        // An old snapshot into a larger area: zero after the legacy bytes.
        let area = fit_xsave(&legacy, &[], 8192).unwrap();
        assert_eq!(area.len(), 8192);
        assert!(area[..4096].iter().all(|&b| b == 1));
        assert!(area[4096..].iter().all(|&b| b == 0));
        // A large area into the legacy size: zeros past it go, state stays.
        let mut extended = vec![0u8; 4096];
        assert_eq!(fit_xsave(&legacy, &extended, 4096).unwrap(), legacy);
        extended[100] = 7;
        let area = fit_xsave(&legacy, &extended, 8192).unwrap();
        assert_eq!(area[4196], 7);
        assert!(matches!(
            fit_xsave(&legacy, &extended, 4096),
            Err(SnapshotError::Incompatible(_))
        ));
        assert!(fit_xsave(&legacy[1..], &[], 4096).is_err());
    }

    #[test]
    fn idle_nested_states_are_idle_and_others_are_not() {
        for format in [NESTED_FORMAT_VMX, NESTED_FORMAT_SVM] {
            let idle = idle_nested(format);
            assert!(nested_is_idle(&idle));
            assert_eq!(idle.size as usize, NESTED_HEADER_BYTES);
            let bytes = &idle.as_bytes()[..NESTED_HEADER_BYTES];
            assert_eq!(
                nested_to_restore(Some(bytes), None)
                    .unwrap()
                    .map(|s| s.size),
                None
            );
        }
        // VMX root: a VMXON region.
        let mut vmx = idle_nested(NESTED_FORMAT_VMX).as_bytes()[..NESTED_HEADER_BYTES].to_vec();
        vmx[8..16].copy_from_slice(&0x1000u64.to_le_bytes());
        let state = decode_nested(&vmx).unwrap();
        assert!(!nested_is_idle(&state));
        assert!(
            nested_to_restore(Some(&vmx), Some(NESTED_FORMAT_VMX))
                .unwrap()
                .is_some()
        );
        assert!(matches!(
            nested_to_restore(Some(&vmx), None),
            Err(SnapshotError::Incompatible(_))
        ));
        assert!(matches!(
            nested_to_restore(Some(&vmx), Some(NESTED_FORMAT_SVM)),
            Err(SnapshotError::Incompatible(_))
        ));
        // SVM with GIF clear.
        let mut svm = idle_nested(NESTED_FORMAT_SVM).as_bytes()[..NESTED_HEADER_BYTES].to_vec();
        svm[0..2].copy_from_slice(&0u16.to_le_bytes());
        assert!(!nested_is_idle(&decode_nested(&svm).unwrap()));
    }

    #[test]
    fn decode_nested_refuses_a_length_its_header_does_not_say() {
        let idle = idle_nested(NESTED_FORMAT_VMX);
        let bytes = idle.as_bytes();
        assert!(decode_nested(&bytes[..NESTED_HEADER_BYTES - 1]).is_err());
        assert!(decode_nested(&bytes[..NESTED_HEADER_BYTES + 8]).is_err());
        assert!(decode_nested(&vec![0; bytes.len() + 1]).is_err());
    }
}
