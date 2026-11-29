//! The window boot lockstep of riscv64 against QEMU (DESIGN.md O3, card
//! C7): follow each window that a boot of our machine wrote with
//! `VMLAB_HV_RV64_WINDOWS=<dir>,<first>,<every>,<count>` against a QEMU
//! that starts from it.
//!
//!   rv64_window_lockstep --plugin <rv64lock.so> --dir <scratch directory>
//!       --windows <directory of the windows> --ram-mib N [--budget N]
//!       [--qemu qemu-system-riscv64] [--only N]
//!
//! For each window it writes the leader's flash image (the prelude of
//! `oracle::window`), starts QEMU with the CPU of M2, `-bios none`, the
//! window's RAM as a private file mapping and the plugin on a FIFO, and
//! follows the stream. One line per window says where it started, how many
//! instructions it compared, why it ended and what it adopted. The exit
//! code is 1 when a window ended at a difference.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use vmlab_hv_tcg::FlatMemory;
use vmlab_hv_tcg_rv64::oracle::window::{self, End, Start, Stream};

/// The CPU of the measurement M2: RV64GC with Zba, Zbb and Zbs, Sv48.
const CPU: &str = "rv64,h=off,zbc=off,zfa=off,zawrs=off,zicbom=off,zicbop=off,zicboz=off,sstc=off,svadu=off,svvptc=off,zihintntl=off,sv57=off,sdtrig=off";
const RAM_BASE: u64 = 0x8000_0000;
const FLASH_SIZE: usize = 32 << 20;

struct Leader(Child);

impl Drop for Leader {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Args {
    plugin: PathBuf,
    dir: PathBuf,
    windows: PathBuf,
    ram_mib: u64,
    budget: u64,
    qemu: String,
    only: Option<u32>,
}

fn args() -> Result<Args, String> {
    let mut plugin = None;
    let mut dir = None;
    let mut windows = None;
    let mut ram_mib = None;
    let mut budget = 20_000_000;
    let mut qemu = "qemu-system-riscv64".to_string();
    let mut only = None;
    let mut list = std::env::args().skip(1);
    while let Some(flag) = list.next() {
        let mut value = || list.next().ok_or(format!("{flag} needs a value"));
        match flag.as_str() {
            "--plugin" => plugin = Some(PathBuf::from(value()?)),
            "--dir" => dir = Some(PathBuf::from(value()?)),
            "--windows" => windows = Some(PathBuf::from(value()?)),
            "--ram-mib" => ram_mib = Some(value()?.parse().map_err(|e| format!("{e}"))?),
            "--budget" => budget = value()?.parse().map_err(|e| format!("{e}"))?,
            "--qemu" => qemu = value()?,
            "--only" => only = Some(value()?.parse().map_err(|e| format!("{e}"))?),
            other => return Err(format!("unknown argument {other}")),
        }
    }
    Ok(Args {
        plugin: plugin.ok_or("give --plugin <rv64lock.so>")?,
        dir: dir.ok_or("give --dir <scratch directory>")?,
        windows: windows.ok_or("give --windows <directory>")?,
        ram_mib: ram_mib.ok_or("give --ram-mib N")?,
        budget,
        qemu,
        only,
    })
}

/// Run one window: its outcome as a line.
fn run(args: &Args, number: u32) -> Result<(String, bool), String> {
    let text_path = args.windows.join(format!("window-{number}.txt"));
    let ram_path = args.windows.join(format!("window-{number}.ram"));
    let start = Start::from_text(
        &std::fs::read_to_string(&text_path)
            .map_err(|e| format!("{}: {e}", text_path.display()))?,
    )?;
    let ram_size = args.ram_mib << 20;
    let ram = std::fs::read(&ram_path).map_err(|e| format!("{}: {e}", ram_path.display()))?;
    if ram.len() as u64 != ram_size {
        return Err(format!(
            "{} has {} bytes, and the machine {ram_size}",
            ram_path.display(),
            ram.len()
        ));
    }
    // QEMU writes its device tree into the last 2 MiB of RAM: the prelude
    // puts our bytes back.
    let low_at = RAM_BASE + ram_size - window::LOW_MAX;
    let low = &ram[(low_at - RAM_BASE) as usize..];
    let mut flash = window::prelude(&start, low, low_at, Some(window::CLINT_MTIMECMP))?;
    flash.resize(FLASH_SIZE, 0);
    let flash_path = args.dir.join("flash.fd");
    std::fs::write(&flash_path, &flash).map_err(|e| e.to_string())?;
    let fifo = args.dir.join("rv64lock.fifo");
    let _ = std::fs::remove_file(&fifo);
    let made = Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .map_err(|e| format!("mkfifo: {e}"))?;
    if !made.success() {
        return Err("mkfifo failed".into());
    }
    let log = std::fs::File::create(args.dir.join(format!("qemu-{number}.log")))
        .map_err(|e| e.to_string())?;
    let _leader = Leader(
        Command::new(&args.qemu)
            .args(["-machine", "virt,acpi=off", "-cpu", CPU, "-smp", "1"])
            .args(["-m", &format!("{}M", args.ram_mib), "-bios", "none"])
            .arg("-object")
            .arg(format!(
                "memory-backend-file,id=ram,size={}M,mem-path={},share=off",
                args.ram_mib,
                ram_path.display()
            ))
            .args(["-machine", "memory-backend=ram"])
            .arg("-drive")
            .arg(format!(
                "if=pflash,format=raw,unit=0,file={},readonly=on",
                flash_path.display()
            ))
            .args(["-display", "none", "-nodefaults"])
            .arg("-plugin")
            .arg(format!(
                "{},out={},regs={},pipe=1048576",
                args.plugin.display(),
                fifo.display(),
                window::plugin_registers()
            ))
            .stdin(Stdio::null())
            .stdout(log.try_clone().map_err(|e| e.to_string())?)
            .stderr(log)
            .spawn()
            .map_err(|e| format!("{}: {e}", args.qemu))?,
    );
    let reader = std::fs::File::open(&fifo).map_err(|e| e.to_string())?;
    let mut stream = Stream::new(std::io::BufReader::with_capacity(1 << 20, reader))?;
    // RV64_WINDOW_TRACE=N prints the first N records of the stream.
    stream.trace = std::env::var("RV64_WINDOW_TRACE")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(0);
    let memory = FlatMemory::new(RAM_BASE, ram);
    let outcome = window::follow(&start, memory, &mut stream, args.budget)?;
    let failed = matches!(outcome.end, End::Difference { .. });
    Ok((
        format!(
            "window {number}: after {} instructions at {:#x} in {:?}: compared {}, end {:?}, adopted {:?}",
            start.instructions,
            start.state.pc,
            start.state.privilege,
            outcome.compared,
            outcome.end,
            outcome.adopted
        ),
        failed,
    ))
}

fn windows(directory: &Path) -> Result<Vec<u32>, String> {
    let mut numbers: Vec<u32> = std::fs::read_dir(directory)
        .map_err(|e| format!("{}: {e}", directory.display()))?
        .filter_map(|entry| {
            let name = entry.ok()?.file_name().into_string().ok()?;
            name.strip_prefix("window-")?
                .strip_suffix(".txt")?
                .parse()
                .ok()
        })
        .collect();
    numbers.sort_unstable();
    Ok(numbers)
}

fn main() {
    let args = match args() {
        Ok(args) => args,
        Err(error) => {
            eprintln!("rv64_window_lockstep: {error}");
            std::process::exit(2);
        }
    };
    let numbers = match windows(&args.windows) {
        Ok(numbers) => numbers,
        Err(error) => {
            eprintln!("rv64_window_lockstep: {error}");
            std::process::exit(2);
        }
    };
    let (mut compared_windows, mut differences) = (0, 0);
    for number in numbers {
        if args.only.is_some_and(|only| only != number) {
            continue;
        }
        match run(&args, number) {
            Ok((line, failed)) => {
                println!("{line}");
                compared_windows += 1;
                differences += u32::from(failed);
            }
            Err(error) => {
                println!("window {number}: {error}");
                differences += 1;
            }
        }
    }
    println!("{compared_windows} windows, {differences} with a difference or an error");
    std::process::exit(i32::from(differences > 0));
}
