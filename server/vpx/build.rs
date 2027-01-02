//! Builds libvpx from `vendor/libvpx` with its own `configure` and `make`, which need
//! `perl` and `nasm`, and `src/shim.c` with it.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Only VP9 with 8 bits, for pictures as they come. The decoder refuses a picture with
/// a longer side than `MAX_SIDE` of `lib.rs`, before it makes room for it.
const CONFIGURE: [&str; 16] = [
    "--target=x86_64-linux-gcc",
    "--enable-pic",
    "--disable-vp8",
    "--enable-vp9",
    "--enable-realtime-only",
    "--disable-vp9-highbitdepth",
    "--disable-postproc",
    "--disable-vp9-postproc",
    "--disable-libyuv",
    "--disable-webm-io",
    "--disable-examples",
    "--disable-tools",
    "--disable-docs",
    "--disable-install-docs",
    "--disable-unit-tests",
    "--size-limit=4096x4096",
];

fn run(command: &mut Command) {
    let output = command
        .output()
        .unwrap_or_else(|error| panic!("{command:?}: {error}"));
    assert!(
        output.status.success(),
        "{command:?}: {}\n{}{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/shim.c");
    println!("cargo:rerun-if-changed=vendor/libvpx");
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("vendor/libvpx");
    let build = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR")).join("libvpx");
    if build.exists() {
        std::fs::remove_dir_all(&build).expect("the folder of the last build");
    }
    std::fs::create_dir_all(&build).expect("a folder for the build");

    // The fuzzer sees faults inside of libvpx only when that is built for it too.
    let sanitize = std::env::var("CARGO_CFG_SANITIZE").unwrap_or_default();
    let is_fuzzed = sanitize.split(',').any(|name| name == "address");
    let mut configure = Command::new("sh");
    configure
        .current_dir(&build)
        .arg(source.join("configure"))
        .args(CONFIGURE);
    let mut shim = cc::Build::new();
    if is_fuzzed {
        let flags = "-fsanitize=address,fuzzer-no-link";
        configure
            .env("CC", "clang")
            .env("CXX", "clang++")
            .env("LD", "clang")
            .args(["--disable-x86-asm", "--extra-cflags"])
            .arg(flags);
        shim.compiler("clang").flag(flags);
    }
    run(&mut configure);
    let jobs = std::env::var("NUM_JOBS").unwrap_or_else(|_| "1".into());
    // Not the job server of cargo: this `make` is no child of its `make`.
    run(Command::new("make")
        .current_dir(&build)
        .env_remove("MAKEFLAGS")
        .env_remove("MFLAGS")
        .arg(format!("-j{jobs}"))
        .arg("libvpx.a"));

    shim.file("src/shim.c")
        .include(&source)
        .include(&build)
        .std("c11")
        .extra_warnings(true)
        .compile("vmlab_vpx_shim");
    println!("cargo:rustc-link-search=native={}", build.display());
    println!("cargo:rustc-link-lib=static=vpx");
}
