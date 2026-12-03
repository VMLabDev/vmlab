//! The mode `console` of the app channel on Windows (DESIGN.md B1 to B7):
//! one app session as [`crate::app::ConsoleApp`]. It makes the session's job,
//! has the capture helper watch it, starts the program in the console session
//! inside it, turns the helper's lines into the channel's records, and
//! reports the program's code once the job has no process left (B3). Closing
//! the session closes the job, which ends every program in it (B7).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::Duration;

use vmlab_agent_proto::app::AppRecord;
use windows_sys::Win32::System::JobObjects::{
    JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JobObjectBasicAccountingInformation,
    QueryInformationJobObject,
};
use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};

use super::manager::{self, Watch};
use crate::app::{ConsoleApp, ConsoleEvent};
use crate::appwin::lines::ToHelper;
use crate::windows::proc::Owned;

/// How often [`ConsoleApp::wait`] looks at the program and at the job.
const POLL: Duration = Duration::from_millis(250);
/// `WAIT_OBJECT_0`.
const SIGNALED: u32 = 0;

/// What closing the session releases: the helper's watch, then the job.
struct Held {
    watch: Watch,
    job: Owned,
    relay: thread::JoinHandle<()>,
}

pub struct Console {
    held: Mutex<Option<Held>>,
    process: Owned,
    closed: AtomicBool,
}

/// Start `argv` as a console app session; its records go to `events`.
pub fn open(
    argv: &[String],
    cwd: Option<&str>,
    events: mpsc::Sender<ConsoleEvent>,
) -> Result<Arc<dyn ConsoleApp>, String> {
    let job = manager::new_job()?;
    let (lines_tx, lines) = mpsc::channel();
    // The watch goes first, so a window the program shows at once is served.
    let watch = manager::watch(&job, lines_tx)?;
    let (process, _pid) = manager::launch_in_console(argv, cwd, &job)?;
    let relay = thread::spawn(move || {
        for line in lines {
            let event = match line.record() {
                None => continue,
                Some(Ok(record)) => ConsoleEvent::Record(record),
                Some(Err(why)) => ConsoleEvent::Failed(format!("the capture helper: {why}")),
            };
            let failed = matches!(event, ConsoleEvent::Failed(_));
            if events.send(event).is_err() || failed {
                return;
            }
        }
    });
    Ok(Arc::new(Console {
        held: Mutex::new(Some(Held { watch, job, relay })),
        process,
        closed: AtomicBool::new(false),
    }))
}

impl Console {
    /// Processes still in the job; 0 once it is closed.
    fn active(&self) -> u32 {
        let held = self.held.lock().unwrap();
        let Some(held) = held.as_ref() else { return 0 };
        // SAFETY: a live job handle and a plain-data out structure.
        unsafe {
            let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = std::mem::zeroed();
            if QueryInformationJobObject(
                held.job.0,
                JobObjectBasicAccountingInformation,
                &mut info as *mut _ as *mut core::ffi::c_void,
                size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                std::ptr::null_mut(),
            ) == 0
            {
                return 0;
            }
            info.ActiveProcesses
        }
    }
}

impl ConsoleApp for Console {
    fn request(&self, record: &AppRecord) -> Result<(), String> {
        let request = ToHelper::of_record(record).ok_or("not a request of the host")?;
        let held = self.held.lock().unwrap();
        let Some(held) = held.as_ref() else {
            return Err("the session is closed".into());
        };
        match request {
            ToHelper::Raise { id } => held.watch.raise(id),
            ToHelper::Focus { id, seq } => held.watch.focus(id, seq),
            ToHelper::Close { id } => held.watch.close(id),
            ToHelper::Resize { id, width, height } => held.watch.resize(id, width, height),
            ToHelper::Drop { id, x, y, paths } => held.watch.drop_files(id, x, y, paths),
            _ => Err("not a request of the host".into()),
        }
    }

    fn wait(&self) -> i32 {
        // SAFETY: our own child's handle, live as long as `self`.
        while unsafe { WaitForSingleObject(self.process.0, POLL.as_millis() as u32) } != SIGNALED {
            if self.closed.load(Ordering::SeqCst) {
                return 1;
            }
        }
        let mut code = 1u32;
        // SAFETY: as above; the process has ended.
        unsafe { GetExitCodeProcess(self.process.0, &mut code) };
        // A program that started others ends when the last of them does.
        while !self.closed.load(Ordering::SeqCst) && self.active() > 0 {
            thread::sleep(POLL);
        }
        code as i32
    }

    fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        // The watch goes before the job: the helper stops serving the
        // windows, then closing the job ends the programs.
        let mut held = self.held.lock().unwrap();
        if let Some(Held { watch, job, relay }) = held.take() {
            drop(watch);
            drop(job);
            // Queue the watch's final drop replies before close returns.
            let _ = relay.join();
        }
    }
}
