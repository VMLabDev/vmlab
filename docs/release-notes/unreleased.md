# Unreleased

- The vCPUs of the emulated Apple M1 machine share one store of compiled code,
  which needs less memory and fewer host CPU cycles. `VMLAB_HV_JIT_SHARED=0`
  gives each vCPU its own again.
- Emulated aarch64 machines run most atomic instructions of the guest in
  compiled code. A macOS login needs about 7 % fewer host instructions.
- Emulated aarch64 machines keep a store with release in front of a later load
  with acquire, as an Arm CPU does. Lock-free code of a guest with several
  vCPUs could see the two the other way round, very rarely.
- A machine that shares its compiled code no longer ends, very rarely, with "a
  block lifted again is not the block that was compiled" while its vCPUs start.
- macOS 27.3.1 no longer ends, in about 3 of 100 boots, with a panic of its
  trusted execution monitor ("Unhandled synchronous exception taken from
  GL0"). The emulated Apple M1 took a right away from some pages that the real
  one leaves.
