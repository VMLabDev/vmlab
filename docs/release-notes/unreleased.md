# Unreleased

- The vCPUs of the emulated Apple M1 machine share one store of compiled code,
  which needs less memory and fewer host CPU cycles. `VMLAB_HV_JIT_SHARED=0`
  gives each vCPU its own again.
