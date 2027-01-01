#[path = "../../../build/git.rs"]
mod git;
#[path = "../../../build/kvm-tests.rs"]
mod kvm_tests;

fn watch(path: &str) {
    if std::path::Path::new(path).exists() {
        println!("cargo:rerun-if-changed={path}");
    }
}

fn main() {
    kvm_tests::configure();
    git::watch_head();
    let revision = git::git(&["describe", "--always", "--dirty", "--abbrev=40"])
        .unwrap_or_else(|| "unknown".into());
    println!("cargo:rustc-env=VMLAB_HV_GIT_REV={revision}");
    // Refresh --dirty for source edits across the binary's local dependency
    // tree (cargo tree -p vmlab-hv -e normal,build). Unrelated edits such as
    // README changes are sampled only when another input triggers a rebuild.
    for package in [
        "vmlab-disk",
        "vmlab-hv",
        "vmlab-hv-agx",
        "vmlab-hv-audio",
        "vmlab-hv-devices",
        "vmlab-hv-display",
        "vmlab-hv-firmware",
        "vmlab-hv-lockstep",
        "vmlab-hv-proto",
        "vmlab-hv-sail-ir",
        "vmlab-hv-tcg",
        "vmlab-hv-tcg-aarch64",
        "vmlab-hv-tcg-ir",
        "vmlab-hv-tcg-jit",
        "vmlab-hv-tcg-riscv64",
        "vmlab-hv-tcg-rv64",
        "vmlab-hv-vmm",
    ] {
        for input in ["src", "Cargo.toml", "build.rs"] {
            watch(&format!("../{package}/{input}"));
        }
    }
    watch("../vmlab-hv-tcg/vendor/softfloat");
    // The AArch64 oracle compiles these fixtures into its library.
    for fixture in [
        "outside.txt",
        "qemu-cortex-a53-sysregs.txt",
        "qemu-max-pauth-sysregs.txt",
        "qemu-max-sysregs.txt",
        "qemu-neoverse-n1-sysregs.txt",
    ] {
        watch(&format!("../vmlab-hv-tcg-aarch64/tests/{fixture}"));
    }
    // Production include_bytes! and include_str! inputs outside the crates.
    // scripts/ci_test.py checks these and the crates above against Cargo.
    for capture in [
        "pc-templeos/acpi/DSDT",
        "pc-templeos/acpi/FACP",
        "pc-templeos/acpi/FACS",
        "pc-templeos/acpi/HPET",
        "pc-templeos/acpi/WAET",
        "q35-macos-tahoe/cpuid.json",
        "q35-ovmf-win11/guest/acpi/DSDT",
        "q35-ovmf-win11-secureboot/guest/acpi/DSDT",
        "q35-seabios-linux-generic/guest/acpi/DSDT",
        "q35-seabios-linux-generic/guest/acpi/FACP",
        "q35-seabios-linux-generic/guest/acpi/FACS",
        "q35-seabios-linux-generic/guest/acpi/HPET",
        "q35-seabios-linux-generic/guest/acpi/WAET",
        "ubuntu-26.04-display/guest/drm/Virtual-1.edid",
        "virt-fwcfg/smp1-2g/acpi/DSDT",
    ] {
        watch(&format!("../../docs/hwref/{capture}"));
    }
    watch("../../../Cargo.toml");
    watch("../../../Cargo.lock");
}
