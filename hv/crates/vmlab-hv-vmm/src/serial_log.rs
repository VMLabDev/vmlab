//! The serial log file, kept under a size cap.
//!
//! The guest decides how much it writes to its serial port: a container's
//! stdout and stderr land here (PRD §18). Without a cap a workload that
//! writes without pause fills the host disk that holds the lab. The file
//! keeps its newest output: past the cap it is cut to its last half, at a
//! line start, and written on.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::FileExt;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use vmlab_hv_proto::machine::MachineDescription;

use crate::background::Background;
use crate::error::VmmError;

/// The size a serial log is cut at. A cut keeps the newest half.
pub const SERIAL_LOG_CAP: u64 = 64 * 1024 * 1024;

/// The line a cut leaves at the top of the file.
const CUT_NOTE: &[u8] = b"[vmlab-hv: older serial output was dropped at the log size cap]\n";

/// An append-only log file that never stays above `cap` bytes.
///
/// The file is opened with `O_APPEND`, so a second writer of the same path
/// keeps landing at the end after a cut. The size is read from the file, not
/// counted, so each check sees every writer's bytes. The check runs after the
/// write that brings the bytes written here to `cap / 16`, so one writer can
/// take the file past the cap by that and one write.
pub struct CappedLog {
    file: File,
    line_target: Option<&'static str>,
    cap: u64,
    since_check: u64,
}

impl CappedLog {
    /// Opens `path` for append, creating it, and cuts a file that a run
    /// before the cap existed left above it.
    pub fn open(path: &Path, cap: u64) -> io::Result<Self> {
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .append(true)
            .open(path)?;
        let mut log = Self {
            file,
            line_target: None,
            cap,
            since_check: 0,
        };
        log.cut_if_over()?;
        Ok(log)
    }

    /// Correlate console lines with device diagnostics without copying guest
    /// text into the host log. The UART writes one byte at a time.
    pub(crate) fn trace_lines(mut self, target: &'static str) -> Self {
        self.line_target = Some(target);
        self
    }

    fn cut_if_over(&mut self) -> io::Result<()> {
        self.since_check = 0;
        let len = self.file.metadata()?.len();
        if len <= self.cap {
            return Ok(());
        }
        let keep = self.cap / 2;
        let mut tail = vec![0u8; keep as usize];
        self.file.read_exact_at(&mut tail, len - keep)?;
        // Start the kept half at a line, where it has one.
        let from = tail
            .iter()
            .position(|&b| b == b'\n')
            .map_or(0, |newline| newline + 1);
        self.file.set_len(0)?;
        self.file.write_all(CUT_NOTE)?;
        self.file.write_all(&tail[from..])
    }
}

impl Write for CappedLog {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let written = self.file.write(buf)?;
        if let Some(target) = self.line_target
            && buf[..written].ends_with(b"\n")
            && crate::diagnostics::report::stderr_enabled(log::Level::Trace, target)
            && let Ok(metadata) = self.file.metadata()
        {
            log::trace!(target: target, "{}", metadata.len());
        }
        self.since_check += written as u64;
        if self.since_check >= (self.cap / 16).max(1) {
            // The bytes are in the file: a cut that fails costs the cap, not
            // the guest's write.
            let _ = self.cut_if_over();
        }
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

/// The serial log of a machine. A thread of its own writes the file, so no
/// vCPU waits for a busy disk of the host (card #2948).
///
/// Every device that writes the log holds a clone of one `SerialLog`: the
/// UART and the firmware debug port of a PC. The file gets their bytes in
/// the order of their writes, and the cap sees all of them.
#[derive(Clone)]
pub struct SerialLog(Arc<Background>);

impl SerialLog {
    /// Opens the log at `path` under `cap` (`CappedLog::open`).
    pub fn open(path: &Path, cap: u64) -> io::Result<Self> {
        let file = CappedLog::open(path, cap)?;
        Ok(Self(Arc::new(Background::new("serial-log", file)?)))
    }

    /// The log of the machine `desc`, for its console `device`.
    pub(crate) fn of(desc: &MachineDescription, device: &'static str) -> Result<Self, VmmError> {
        Self::open(&desc.serial_log, SERIAL_LOG_CAP).map_err(|e| VmmError::DeviceUnavailable {
            device,
            reason: format!("cannot open serial log {}: {e}", desc.serial_log.display()),
        })
    }

    /// Wait until every byte is in the file, as long as the disk takes: the
    /// end of a VM loses none.
    pub(crate) fn finish(&self) {
        while !self.0.drain(Duration::from_secs(60)) {
            log::warn!("the serial log waits for the disk of the host");
        }
    }
}

impl Write for SerialLog {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.push(bytes)?;
        Ok(bytes.len())
    }

    /// The bytes are on their way. A vCPU does not wait for them.
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// A serial log whose disk stands still, for the tests of the machines: a
/// FIFO that nobody reads takes 64 KiB, then every write to it sleeps.
#[cfg(test)]
pub(crate) mod stalled {
    use std::io::Read;
    use std::path::Path;
    use std::time::Duration;

    /// More than the FIFO takes, and less than the queue of the log.
    const BYTES: usize = 200_000;

    pub(crate) fn make(path: &Path) {
        use std::os::unix::ffi::OsStrExt;
        let path = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: the path is a C string that lives through the call.
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
    }

    /// Write through `put`, a byte at a time as a guest does, while nobody
    /// reads the log at `path`. Then every byte is in it, in order.
    pub(crate) fn check(path: &Path, mut put: impl FnMut(u8) + Send) {
        let bytes: Vec<u8> = (0..BYTES).map(|n| (n % 251) as u8).collect();
        let mut reader = std::fs::File::open(path).unwrap();
        std::thread::scope(|scope| {
            let (done, wait) = std::sync::mpsc::channel();
            let bytes_ref = &bytes;
            scope.spawn(move || {
                bytes_ref.iter().for_each(|byte| put(*byte));
                done.send(()).unwrap();
            });
            let free = wait.recv_timeout(Duration::from_secs(60)).is_ok();
            // Read first, so that a writer that waits ends too.
            let mut read = vec![0; BYTES];
            reader.read_exact(&mut read).unwrap();
            assert!(free, "the guest waits for the disk of its serial log");
            assert!(read == bytes, "the log lost bytes or their order");
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CAP: u64 = 4096;

    fn line(n: usize) -> Vec<u8> {
        format!("line {n:06}\n").into_bytes()
    }

    #[test]
    fn trace_lines_reports_case_header_offsets_across_a_cut() {
        const HEADER: &[u8] = b"Test case 'a'..\r\n";
        const RESULT: &[u8] = b"  Pass\n";
        // Install the process-wide logger only in the child.
        if let Some(path) = std::env::var_os("VMLAB_HV_TRACE_TEST_PATH") {
            crate::diagnostics::report::init_logging().unwrap();
            let mut log = CappedLog::open(Path::new(&path), 256)
                .unwrap()
                .trace_lines("apple_uart0_lines");
            log.write_all(&[b'x'; 255]).unwrap();
            log.write_all(b"\n").unwrap();
            log.write_all(HEADER).unwrap();
            log.write_all(RESULT).unwrap();
            return;
        }

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("serial.log");
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "serial_log::tests::trace_lines_reports_case_header_offsets_across_a_cut",
                "--nocapture",
            ])
            .env("VMLAB_HV_TRACE_TEST_PATH", &path)
            .env("VMLAB_HV_LOG", "apple_uart0_lines=trace")
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{stderr}");
        let offsets: Vec<usize> = stderr
            .lines()
            .map(|line| {
                let record: serde_json::Value = serde_json::from_str(line).unwrap();
                assert_eq!(record["target"], "apple_uart0_lines");
                assert_eq!(record["level"], "TRACE");
                record["message"].as_str().unwrap().parse().unwrap()
            })
            .collect();
        // The header's newline is traced before the cut. The next offset
        // counts from the new start of the file, including the cut note.
        let kept = [CUT_NOTE, HEADER, RESULT].concat();
        assert_eq!(std::fs::read(path).unwrap(), kept);
        assert_eq!(offsets, [256, 256 + HEADER.len(), kept.len()]);
    }

    /// A guest that writes without pause does not grow the file past the cap
    /// (containers review F4), and the newest output is what stays.
    #[test]
    fn a_log_written_without_pause_stays_under_its_cap() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("console.log");
        let mut log = CappedLog::open(&path, CAP).unwrap();
        let mut largest = 0;
        for n in 0..100_000 {
            log.write_all(&line(n)).unwrap();
            largest = largest.max(std::fs::metadata(&path).unwrap().len());
        }
        assert!(
            largest <= CAP + CAP / 16 + line(0).len() as u64,
            "the file reached {largest} bytes under a cap of {CAP}"
        );
        let text = std::fs::read_to_string(&path).unwrap();
        let mut lines = text.lines();
        assert_eq!(
            lines.next().unwrap().as_bytes(),
            &CUT_NOTE[..CUT_NOTE.len() - 1]
        );
        assert!(text.ends_with("line 099999\n"), "the newest line is kept");
        // What is kept is whole lines, in order, with no gap.
        let kept: Vec<&str> = lines.collect();
        let first: usize = kept[0].strip_prefix("line ").unwrap().parse().unwrap();
        for (i, l) in kept.iter().enumerate() {
            assert_eq!(l.as_bytes(), &line(first + i)[..11]);
        }
    }

    /// A log under the cap is appended to and left alone.
    #[test]
    fn a_log_under_its_cap_is_not_cut() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("serial.log");
        std::fs::write(&path, b"an earlier boot\n").unwrap();
        let mut log = CappedLog::open(&path, CAP).unwrap();
        log.write_all(b"this boot\n").unwrap();
        assert_eq!(
            std::fs::read(&path).unwrap(),
            b"an earlier boot\nthis boot\n"
        );
    }

    /// A file left above the cap by an earlier run is cut when it is opened,
    /// and a second appender of the same file lands after the cut.
    #[test]
    fn an_oversized_log_is_cut_at_open_and_other_appenders_follow() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("serial.log");
        let mut other = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .unwrap();
        for n in 0..1000 {
            other.write_all(&line(n)).unwrap();
        }
        let _log = CappedLog::open(&path, CAP).unwrap();
        let cut = std::fs::metadata(&path).unwrap().len();
        assert!(cut <= CAP / 2 + CUT_NOTE.len() as u64, "cut to {cut} bytes");
        other.write_all(b"firmware\n").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.len() as u64, cut + 9, "no hole after the cut");
        assert!(text.ends_with("line 000999\nfirmware\n"));
    }

    /// A guest that writes to the firmware debug port alone, and nothing to
    /// the UART, does not grow the file past the cap (firmware review F1).
    #[test]
    fn the_debug_port_cannot_pass_the_serial_log_cap() {
        use vmlab_hv_devices::BusDevice;

        const CAP: u64 = 64 * 1024;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("serial.log");
        let log = SerialLog::open(&path, CAP).unwrap();
        let mut port = crate::q35::DebugPort(log.clone());
        let page = [b'x'; 4096];
        let mut largest = 0;
        for _ in 0..256 {
            port.write(0, &page);
            log.finish();
            largest = largest.max(std::fs::metadata(&path).unwrap().len());
        }
        assert!(
            largest <= CAP + CAP / 16,
            "the file reached {largest} bytes under a cap of {CAP}"
        );
    }

    /// The firmware debug port and the UART of a PC write one log: it gets
    /// their bytes in the order of the writes, from a guest that does not
    /// wait for the disk.
    #[test]
    fn two_devices_of_one_log_keep_the_order_of_their_writes() {
        use vmlab_hv_devices::BusDevice;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("serial.log");
        stalled::make(&path);
        let mut uart = SerialLog::open(&path, SERIAL_LOG_CAP).unwrap();
        let mut port = crate::q35::DebugPort(uart.clone());
        let mut turn = 0;
        stalled::check(&path, move |byte| {
            turn += 1;
            if turn % 3 == 0 {
                port.write(0, &[byte]);
            } else {
                uart.write_all(&[byte]).unwrap();
            }
        });
    }
}
