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
    watch("../../../Cargo.toml");
    watch("../../../Cargo.lock");
}
