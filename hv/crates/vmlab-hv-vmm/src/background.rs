//! Output files that no vCPU waits for.
//!
//! A vCPU thread logs, and it writes the guest's console. A `write` to a
//! file on a busy host disk can sleep for a second while the filesystem
//! commits. The guest's CPU stands still for that time, and a guest that
//! holds a spinlock then panics: macOS waits 0.125 to 0.5 s for one (card
//! #2923). A [`Background`] takes the bytes into memory and a thread of its
//! own writes them, in order and without a loss.

use std::io::{self, Write};
use std::sync::{Arc, Once, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex};

/// The bytes in the queue at which a writer waits. The queue holds this and
/// one write at most, and the thread holds as much again while it writes
/// what it took: a guest that writes without pause takes about 2 MiB, and
/// not more.
const LIMIT: usize = 1 << 20;

/// How long the exit of the process waits for the last bytes.
const EXIT_WAIT: Duration = Duration::from_secs(10);

/// What is not in its file yet when the process exits.
static ALL: Mutex<Vec<Weak<Queue>>> = Mutex::new(Vec::new());

#[derive(Default)]
struct State {
    bytes: Vec<u8>,
    /// The thread has taken bytes and has not written them all.
    writing: bool,
    closed: bool,
    /// What the file said last, for the next writer.
    error: Option<io::Error>,
}

#[derive(Default)]
struct Queue {
    state: Mutex<State>,
    /// The state changed, either way.
    changed: Condvar,
}

impl Queue {
    /// Wait until every byte is written, at most until `deadline`. Whether
    /// they are.
    fn drain(&self, deadline: Instant) -> bool {
        let mut state = self.state.lock();
        while state.writing || !state.bytes.is_empty() {
            if self.changed.wait_until(&mut state, deadline).timed_out() {
                return false;
            }
        }
        true
    }

    fn run(&self, mut file: impl Write) {
        let mut bytes = Vec::new();
        loop {
            {
                let mut state = self.state.lock();
                state.writing = false;
                self.changed.notify_all();
                while state.bytes.is_empty() {
                    if state.closed {
                        return;
                    }
                    self.changed.wait(&mut state);
                }
                std::mem::swap(&mut bytes, &mut state.bytes);
                state.writing = true;
                self.changed.notify_all();
            }
            if let Err(error) = file.write_all(&bytes).and_then(|()| file.flush()) {
                self.state.lock().error = Some(error);
            }
            bytes.clear();
        }
    }
}

/// A file that a thread of its own writes. An error of the file is the
/// error of the next write, which takes no bytes: the caller can offer them
/// again. Dropping it writes what is left.
pub(crate) struct Background {
    queue: Arc<Queue>,
    thread: Option<JoinHandle<()>>,
}

impl Background {
    pub(crate) fn new(name: &str, file: impl Write + Send + 'static) -> io::Result<Self> {
        let queue = Arc::new(Queue::default());
        let thread = {
            let queue = queue.clone();
            without_signals(|| {
                std::thread::Builder::new()
                    .name(name.into())
                    .spawn(move || queue.run(file))
            })?
        };
        static AT_EXIT: Once = Once::new();
        AT_EXIT.call_once(|| {
            // SAFETY: the handler is a plain function that does not unwind.
            unsafe { libc::atexit(drain_all) };
        });
        let mut all = ALL.lock();
        all.retain(|queue| queue.strong_count() > 0);
        all.push(Arc::downgrade(&queue));
        Ok(Self {
            queue,
            thread: Some(thread),
        })
    }

    /// Wait until every byte is written, at most for `wait`. Whether they
    /// are.
    pub(crate) fn drain(&self, wait: Duration) -> bool {
        self.queue.drain(Instant::now() + wait)
    }

    /// Take `bytes`. This waits only while [`LIMIT`] bytes are ahead. An
    /// error is one of the bytes before, and then none of `bytes` is taken
    /// (card #2959): a UART offers them again after some errors, and the
    /// file would have them twice.
    pub(crate) fn push(&self, bytes: &[u8]) -> io::Result<()> {
        let mut state = self.queue.state.lock();
        while state.bytes.len() >= LIMIT && state.error.is_none() {
            self.queue.changed.wait(&mut state);
        }
        if let Some(error) = state.error.take() {
            return Err(error);
        }
        state.bytes.extend_from_slice(bytes);
        self.queue.changed.notify_all();
        Ok(())
    }
}

impl Write for Background {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.push(bytes)?;
        Ok(bytes.len())
    }

    /// The bytes are on their way. A vCPU does not wait for them.
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Drop for Background {
    fn drop(&mut self) {
        self.queue.state.lock().closed = true;
        self.queue.changed.notify_all();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Wait until the bytes of every [`Background`] are in their files: at the
/// exit of the process, and in a test before it reads one.
pub(crate) extern "C" fn drain_all() {
    let deadline = Instant::now() + EXIT_WAIT;
    let all: Vec<_> = ALL.lock().iter().filter_map(Weak::upgrade).collect();
    for queue in all {
        queue.drain(deadline);
    }
}

/// Run `spawn` with every signal blocked, for a thread that inherits the
/// mask: the process waits for its signals in a thread of their own.
fn without_signals<T>(spawn: impl FnOnce() -> T) -> T {
    // SAFETY: a signal set of zeros is a valid value, and it is overwritten.
    let (mut before, mut all): (libc::sigset_t, libc::sigset_t) = unsafe { std::mem::zeroed() };
    // SAFETY: both sets are local, and the call changes only this thread's
    // mask, which goes back below.
    unsafe {
        libc::sigfillset(&mut all);
        libc::pthread_sigmask(libc::SIG_SETMASK, &all, &mut before);
    }
    let result = spawn();
    // SAFETY: as above.
    unsafe { libc::pthread_sigmask(libc::SIG_SETMASK, &before, std::ptr::null_mut()) };
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{Receiver, Sender, channel};

    /// A file on a disk that stands still until the test lets a write go.
    struct Stalled {
        go: Receiver<()>,
        file: Arc<Mutex<Vec<u8>>>,
    }

    impl Write for Stalled {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self.go.recv().is_err() {
                return Err(io::Error::other("the disk is gone"));
            }
            self.file.lock().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn stalled() -> (Background, Sender<()>, Arc<Mutex<Vec<u8>>>) {
        let (disk, go) = channel();
        let file = Arc::new(Mutex::new(Vec::new()));
        let out = Background::new(
            "test-output",
            Stalled {
                go,
                file: file.clone(),
            },
        )
        .unwrap();
        (out, disk, file)
    }

    #[test]
    fn a_writer_does_not_wait_for_a_disk_that_stands_still() {
        let (mut out, disk, file) = stalled();
        // Each of these would wait for ever on the file itself.
        for n in 0..100u8 {
            out.write_all(&[n]).unwrap();
            out.flush().unwrap();
        }
        assert!(file.lock().is_empty());
        for _ in 0..100 {
            disk.send(()).unwrap();
        }
        out.drain(Duration::from_secs(60));
        assert_eq!(*file.lock(), (0..100).collect::<Vec<u8>>());
    }

    #[test]
    fn dropping_it_writes_what_is_left() {
        let (mut out, disk, file) = stalled();
        out.write_all(b"the last line\n").unwrap();
        for _ in 0..2 {
            disk.send(()).unwrap();
        }
        drop(out);
        assert_eq!(*file.lock(), b"the last line\n");
    }

    #[test]
    fn an_error_of_the_file_is_the_error_of_a_later_write() {
        let (mut out, disk, _file) = stalled();
        drop(disk);
        out.write_all(b"lost").unwrap();
        out.drain(Duration::from_secs(60));
        assert_eq!(
            out.write_all(b"next").unwrap_err().to_string(),
            "the disk is gone"
        );
    }

    /// Card #2959: the write that gets the error queued its bytes too, and a
    /// caller that offered them again had them in the file twice.
    #[test]
    fn a_write_that_gets_the_error_takes_no_bytes() {
        struct FailsOnce(bool, Arc<Mutex<Vec<u8>>>);
        impl Write for FailsOnce {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                if std::mem::replace(&mut self.0, false) {
                    return Err(io::ErrorKind::WouldBlock.into());
                }
                self.1.lock().extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let file = Arc::new(Mutex::new(Vec::new()));
        let mut out = Background::new("test-output", FailsOnce(true, file.clone())).unwrap();
        out.write_all(b"lost").unwrap();
        assert!(out.drain(Duration::from_secs(60)));
        let error = out.write(b"next").unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        assert_eq!(out.write(b"next").unwrap(), 4);
        drop(out);
        assert_eq!(*file.lock(), b"next");
    }

    #[test]
    fn a_full_queue_makes_the_writer_wait_and_loses_nothing() {
        let (out, disk, file) = stalled();
        let block = vec![7u8; LIMIT];
        let writer = std::thread::spawn(move || {
            for _ in 0..4 {
                out.push(&block).unwrap();
            }
        });
        std::thread::sleep(Duration::from_millis(50));
        assert!(!writer.is_finished());
        for _ in 0..4 {
            disk.send(()).unwrap();
        }
        writer.join().unwrap();
        assert_eq!(file.lock().len(), 4 * LIMIT);
    }
}
