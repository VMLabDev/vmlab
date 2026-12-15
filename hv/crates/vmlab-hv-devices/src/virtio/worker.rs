//! Queue service on a worker thread, with a snapshot barrier.
//!
//! Each queue has an eventfd, and a kick is a write to it. The transport
//! writes it on a notify that reached userspace. The VMM can also register
//! it with KVM as an ioeventfd, and then the kernel writes it and the vCPU
//! never leaves guest mode for userspace ([`VirtioDevice::queue_events`]).

use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;

use parking_lot::Mutex;
use virtio_queue::Queue;
use vmm_sys_util::eventfd::EventFd;

use crate::{DeviceError, GuestMemory, Snapshot, VirtioDevice, VirtioInterrupt};

enum Command {
    Barrier(mpsc::SyncSender<()>),
    Quiesce(mpsc::SyncSender<()>),
    Resume,
    Stop,
}

/// The epoll key of the command event. Queue `index` has `index + 1`.
const COMMAND_KEY: u64 = 0;

/// What the worker thread sleeps on: one eventfd for commands and one per
/// queue, in an edge-triggered epoll set. Every write to an eventfd is one
/// edge, so the worker never reads the counters, and a wake costs it one
/// system call.
struct Wake {
    epoll: OwnedFd,
    command: EventFd,
    queues: Vec<Arc<EventFd>>,
}

impl Wake {
    fn new(queues: usize) -> std::io::Result<Self> {
        // SAFETY: the call takes no pointer, and the descriptor it returns
        // is owned by nothing else.
        let epoll = unsafe { libc::epoll_create1(libc::EPOLL_CLOEXEC) };
        if epoll < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: `epoll` is a descriptor this function just opened.
        let epoll = unsafe { OwnedFd::from_raw_fd(epoll) };
        let event = || EventFd::new(libc::EFD_NONBLOCK | libc::EFD_CLOEXEC);
        let wake = Self {
            epoll,
            command: event()?,
            queues: (0..queues)
                .map(|_| event().map(Arc::new))
                .collect::<Result<_, _>>()?,
        };
        wake.watch(&wake.command, COMMAND_KEY)?;
        for (index, queue) in wake.queues.iter().enumerate() {
            wake.watch(queue, index as u64 + 1)?;
        }
        Ok(wake)
    }

    fn watch(&self, event: &EventFd, key: u64) -> std::io::Result<()> {
        let mut interest = libc::epoll_event {
            events: (libc::EPOLLIN | libc::EPOLLET) as u32,
            u64: key,
        };
        // SAFETY: both descriptors are open, and `interest` is valid for
        // the call, which copies it.
        let result = unsafe {
            libc::epoll_ctl(
                self.epoll.as_raw_fd(),
                libc::EPOLL_CTL_ADD,
                event.as_raw_fd(),
                &mut interest,
            )
        };
        if result < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }

    /// Take the edges that arrived: mark each kicked queue in `kicked` and
    /// return whether the command event was among them. `wait` blocks until
    /// there is one.
    fn collect(&self, wait: bool, kicked: &mut [bool]) -> std::io::Result<bool> {
        let mut events = [libc::epoll_event { events: 0, u64: 0 }; 16];
        let mut command = false;
        let mut timeout = if wait { -1 } else { 0 };
        loop {
            // SAFETY: `events` is writable for the length the call is given.
            let count = unsafe {
                libc::epoll_wait(
                    self.epoll.as_raw_fd(),
                    events.as_mut_ptr(),
                    events.len() as libc::c_int,
                    timeout,
                )
            };
            if count < 0 {
                let error = std::io::Error::last_os_error();
                if error.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(error);
            }
            for event in &events[..count as usize] {
                let key = event.u64;
                if key == COMMAND_KEY {
                    command = true;
                } else if let Some(queue) = kicked.get_mut(key as usize - 1) {
                    *queue = true;
                }
            }
            // A full buffer can leave edges behind. Take them without a wait.
            if (count as usize) < events.len() {
                return Ok(command);
            }
            timeout = 0;
        }
    }

    fn serve(kicked: &mut [bool], device: &Mutex<Box<dyn VirtioDevice>>) {
        for (index, queue) in kicked.iter_mut().enumerate() {
            if std::mem::take(queue) {
                device.lock().queue_notify(index as u16);
            }
        }
    }

    fn run(&self, device: &Mutex<Box<dyn VirtioDevice>>, commands: &mpsc::Receiver<Command>) {
        // The kicks that arrived and are not served yet. A paused worker
        // keeps them here, where they coalesce, and serves them after the
        // resume.
        let mut kicked = vec![false; self.queues.len()];
        let mut paused = false;
        let failed = |error: std::io::Error| log::error!("virtio queue worker: epoll: {error}");
        loop {
            let command = match self.collect(true, &mut kicked) {
                Ok(command) => command,
                Err(error) => return failed(error),
            };
            if !paused {
                Self::serve(&mut kicked, device);
            }
            if !command {
                continue;
            }
            while let Ok(command) = commands.try_recv() {
                // A kick that was written before the command was sent is
                // served before it: a barrier promises that, and a
                // snapshot must not lose a kick.
                if let Err(error) = self.collect(false, &mut kicked) {
                    return failed(error);
                }
                if !paused {
                    Self::serve(&mut kicked, device);
                }
                match command {
                    Command::Barrier(done) => {
                        let _ = done.send(());
                    }
                    Command::Quiesce(done) => {
                        paused = true;
                        device.lock().quiesce();
                        let _ = done.send(());
                    }
                    Command::Resume => {
                        device.lock().resume_snapshot();
                        paused = false;
                        Self::serve(&mut kicked, device);
                    }
                    Command::Stop => return,
                }
            }
        }
    }
}

/// Adapt a device whose queue service can block to non-blocking vCPU kicks.
/// Configuration and snapshot bytes remain those of the wrapped device.
/// Device type, offered features, config length, and queue limits must be fixed.
pub struct QueueWorker {
    device: Arc<Mutex<Box<dyn VirtioDevice>>>,
    sizes: Vec<u16>,
    kind: u32,
    features: u64,
    config_len: u64,
    wake: Arc<Wake>,
    sender: mpsc::Sender<Command>,
    worker: Option<JoinHandle<()>>,
    // Reset and snapshot barriers cannot return errors to the transport.
    failure: Option<String>,
}

impl QueueWorker {
    pub fn new(device: Box<dyn VirtioDevice>) -> Result<Self, DeviceError> {
        // Capability reads can hold the transport's interrupt lock. Cache
        // them so they never wait for a queue issuing an interrupt.
        let sizes = device.queue_max_sizes().to_vec();
        let kind = device.device_type();
        let features = device.features();
        let config_len = device.config_len();
        let name = format!("{}-queues", device.state_id());
        let device = Arc::new(Mutex::new(device));
        let wake = Arc::new(Wake::new(sizes.len())?);
        // A request that the device finishes on a thread of its own (a
        // flush, card #1625) is a kick of its queue, served here.
        let kicks = wake.queues.clone();
        device.lock().set_queue_wake(Arc::new(move |index| {
            if let Some(kick) = kicks.get(usize::from(index)) {
                let _ = kick.write(1);
            }
        }));
        let (sender, receiver) = mpsc::channel();
        let work = wake.clone();
        let inner = device.clone();
        let worker = std::thread::Builder::new()
            .name(name)
            .spawn(move || work.run(&inner, &receiver))?;
        Ok(Self {
            device,
            sizes,
            kind,
            features,
            config_len,
            wake,
            sender,
            worker: Some(worker),
            failure: None,
        })
    }

    fn check_worker(&self) -> Result<(), DeviceError> {
        if let Some(error) = &self.failure {
            return Err(DeviceError::Other(error.clone()));
        }
        if self.worker.as_ref().is_none_or(JoinHandle::is_finished) {
            return Err(DeviceError::Other("virtio queue worker stopped".into()));
        }
        Ok(())
    }

    fn send(&self, command: Command) -> Result<(), DeviceError> {
        self.sender
            .send(command)
            .map_err(|_| DeviceError::Other("virtio queue worker stopped".into()))?;
        // Only this thread writes the command counter. If it filled up,
        // drain it and generate a fresh edge for the queued command.
        if let Err(error) = self.wake.command.write(1) {
            if error.kind() != std::io::ErrorKind::WouldBlock {
                return Err(error.into());
            }
            self.wake.command.read()?;
            self.wake.command.write(1)?;
        }
        Ok(())
    }

    fn record_failure(&mut self, result: Result<(), DeviceError>) {
        if let Err(error) = result
            && self.failure.is_none()
        {
            let message = format!("virtio queue worker command failed: {error}");
            log::error!("{message}");
            self.failure = Some(message);
        }
    }

    fn barrier(&mut self, quiesce: bool) {
        let (done, wait) = mpsc::sync_channel(0);
        let command = if quiesce {
            Command::Quiesce(done)
        } else {
            Command::Barrier(done)
        };
        let result = self.send(command).and_then(|()| {
            wait.recv().map_err(|_| {
                DeviceError::Other("virtio queue worker stopped during barrier".into())
            })
        });
        self.record_failure(result);
    }
}

impl Drop for QueueWorker {
    fn drop(&mut self) {
        let _ = self.send(Command::Stop);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl VirtioDevice for QueueWorker {
    fn device_type(&self) -> u32 {
        self.kind
    }
    fn queue_max_sizes(&self) -> &[u16] {
        &self.sizes
    }
    fn features(&self) -> u64 {
        self.features
    }
    fn ack_features(&mut self, features: u64) {
        self.device.lock().ack_features(features);
    }
    fn config_len(&self) -> u64 {
        self.config_len
    }
    fn read_config(&self, offset: u64, data: &mut [u8]) {
        self.device.lock().read_config(offset, data);
    }
    fn write_config(&mut self, offset: u64, data: &[u8]) {
        self.device.lock().write_config(offset, data);
    }
    fn activate(
        &mut self,
        mem: GuestMemory,
        interrupt: Arc<dyn VirtioInterrupt>,
        queues: Vec<Queue>,
    ) -> Result<(), DeviceError> {
        self.check_worker()?;
        self.device.lock().activate(mem, interrupt, queues)
    }
    fn queue_notify(&mut self, index: u16) {
        if let Some(queue) = self.wake.queues.get(index as usize) {
            // The worker counts edges and never reads the counter. The
            // write fails only when the counter is full, after 2^64 kicks.
            let _ = queue.write(1);
        }
    }
    fn queue_events(&self) -> Option<Vec<Arc<EventFd>>> {
        Some(self.wake.queues.clone())
    }
    fn reset(&mut self) {
        // The barrier serves the kicks written before it. One that the
        // kernel delivers after it finds a reset device, which ignores it.
        self.barrier(false);
        self.device.lock().reset();
    }
}

impl Snapshot for QueueWorker {
    fn quiesce(&mut self) {
        self.barrier(true);
    }
    fn resume_snapshot(&mut self) {
        self.record_failure(self.send(Command::Resume));
    }
    fn state_id(&self) -> String {
        self.device.lock().state_id()
    }
    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        self.check_worker()?;
        self.device.lock().save_state()
    }
    fn restore_state(&mut self, state: &[u8]) -> Result<(), DeviceError> {
        self.check_worker()?;
        self.device.lock().restore_state(state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::virtio::{block::Block, testing::MemDisk};
    use std::sync::atomic::Ordering;
    use std::time::Duration;

    fn block_worker() -> QueueWorker {
        let block = Block::new("test", Box::new(MemDisk::new(4096)));
        QueueWorker::new(Box::new(block)).unwrap()
    }

    #[test]
    fn stopped_worker_refuses_snapshots_and_reactivation_without_panicking() {
        struct Interrupt;
        impl VirtioInterrupt for Interrupt {
            fn notify_queue(&self, _: u16) {}
            fn notify_config(&self) {}
        }

        let mut device = block_worker();
        let state = device.save_state().unwrap();
        device.sender.send(Command::Stop).unwrap();
        device.wake.command.write(1).unwrap();
        device.worker.take().unwrap().join().unwrap();

        device.reset();
        device.quiesce();
        let error = device.save_state().unwrap_err().to_string();
        assert!(error.contains("queue worker stopped"), "{error}");
        device.resume_snapshot();
        assert_eq!(device.restore_state(&state).unwrap_err().to_string(), error);
        let mem = GuestMemory::from_ranges(&[(vm_memory::GuestAddress(0), 4096)]).unwrap();
        let result = device.activate(mem, Arc::new(Interrupt), Vec::new());
        assert_eq!(result.unwrap_err().to_string(), error);
    }

    #[test]
    fn lost_barrier_reply_invalidates_the_snapshot() {
        let mut device = block_worker();
        // Accept the command but drop its reply, as on a worker panic.
        let (sender, receiver) = mpsc::channel();
        let original = std::mem::replace(&mut device.sender, sender);
        let handle = std::thread::spawn(move || drop(receiver.recv().unwrap()));
        device.quiesce();
        device.sender = original;
        handle.join().unwrap();
        let error = device.save_state().unwrap_err().to_string();
        assert!(error.contains("during barrier"), "{error}");
    }

    #[test]
    fn full_command_counter_still_wakes_the_worker() {
        let mut device = block_worker();
        device.wake.command.write(u64::MAX - 1).unwrap();
        device.quiesce();
        device.save_state().unwrap();
    }

    struct Slow {
        inner: Block,
        entered: mpsc::Sender<()>,
        release: mpsc::Receiver<()>,
        completed: Arc<std::sync::atomic::AtomicUsize>,
    }
    impl Snapshot for Slow {
        fn state_id(&self) -> String {
            self.inner.state_id()
        }
        fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
            self.inner.save_state()
        }
        fn restore_state(&mut self, state: &[u8]) -> Result<(), DeviceError> {
            self.inner.restore_state(state)
        }
    }
    impl VirtioDevice for Slow {
        fn device_type(&self) -> u32 {
            self.inner.device_type()
        }
        fn queue_max_sizes(&self) -> &[u16] {
            self.inner.queue_max_sizes()
        }
        fn features(&self) -> u64 {
            self.inner.features()
        }
        fn ack_features(&mut self, features: u64) {
            self.inner.ack_features(features);
        }
        fn config_len(&self) -> u64 {
            self.inner.config_len()
        }
        fn read_config(&self, offset: u64, data: &mut [u8]) {
            self.inner.read_config(offset, data);
        }
        fn write_config(&mut self, offset: u64, data: &[u8]) {
            self.inner.write_config(offset, data);
        }
        fn activate(
            &mut self,
            mem: GuestMemory,
            interrupt: Arc<dyn VirtioInterrupt>,
            queues: Vec<Queue>,
        ) -> Result<(), DeviceError> {
            self.inner.activate(mem, interrupt, queues)
        }
        fn queue_notify(&mut self, _: u16) {
            self.entered.send(()).unwrap();
            self.release.recv_timeout(Duration::from_secs(2)).unwrap();
            self.completed.fetch_add(1, Ordering::SeqCst);
        }
        fn reset(&mut self) {
            self.inner.reset();
        }
    }

    /// A device that hands on the wake the worker gives it and says on
    /// which thread each kick reached it.
    struct Waking {
        inner: Block,
        wake: mpsc::Sender<crate::QueueWake>,
        kicked: mpsc::Sender<(u16, Option<String>)>,
    }
    impl Snapshot for Waking {
        fn state_id(&self) -> String {
            self.inner.state_id()
        }
        fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
            self.inner.save_state()
        }
        fn restore_state(&mut self, state: &[u8]) -> Result<(), DeviceError> {
            self.inner.restore_state(state)
        }
    }
    impl VirtioDevice for Waking {
        fn device_type(&self) -> u32 {
            self.inner.device_type()
        }
        fn queue_max_sizes(&self) -> &[u16] {
            self.inner.queue_max_sizes()
        }
        fn features(&self) -> u64 {
            self.inner.features()
        }
        fn ack_features(&mut self, features: u64) {
            self.inner.ack_features(features);
        }
        fn read_config(&self, offset: u64, data: &mut [u8]) {
            self.inner.read_config(offset, data);
        }
        fn write_config(&mut self, offset: u64, data: &[u8]) {
            self.inner.write_config(offset, data);
        }
        fn activate(
            &mut self,
            mem: GuestMemory,
            interrupt: Arc<dyn VirtioInterrupt>,
            queues: Vec<Queue>,
        ) -> Result<(), DeviceError> {
            self.inner.activate(mem, interrupt, queues)
        }
        fn queue_notify(&mut self, index: u16) {
            let thread = std::thread::current().name().map(str::to_owned);
            self.kicked.send((index, thread)).unwrap();
        }
        fn set_queue_wake(&mut self, wake: crate::QueueWake) {
            self.wake.send(wake).unwrap();
        }
        fn reset(&mut self) {
            self.inner.reset();
        }
    }

    /// The worker gives its device a wake (card #1625): a call of it from
    /// any thread is a kick of that queue, served on the worker's thread.
    #[test]
    fn the_wake_of_a_device_kicks_its_queue_on_the_worker() {
        let (wake, woken) = mpsc::channel();
        let (kicked, kicks) = mpsc::channel();
        let device = QueueWorker::new(Box::new(Waking {
            inner: Block::new("test", Box::new(MemDisk::new(4096))),
            wake,
            kicked,
        }))
        .unwrap();
        let wake = woken.recv().unwrap();
        std::thread::spawn(move || wake(0)).join().unwrap();
        assert_eq!(kicks.recv().unwrap(), (0, Some("test-queues".to_owned())));
        drop(device);
    }

    #[test]
    fn kicks_do_not_wait_for_io_and_quiesce_waits_for_completion() {
        let (entered, started) = mpsc::channel();
        let (release, released) = mpsc::channel();
        let completed = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let block = Block::new("test", Box::new(MemDisk::new(4096)));
        let expected = block.save_state().unwrap();
        let capabilities = (block.device_type(), block.features(), block.config_len());
        let sizes = block.queue_max_sizes().to_vec();
        let mut device = QueueWorker::new(Box::new(Slow {
            inner: block,
            entered,
            release: released,
            completed: completed.clone(),
        }))
        .unwrap();
        device.queue_notify(0);
        started.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(completed.load(Ordering::SeqCst), 0);
        assert_eq!(
            (device.device_type(), device.features(), device.config_len()),
            capabilities,
            "transport capability reads must not wait for blocked queue I/O"
        );
        assert_eq!(device.queue_max_sizes(), sizes);
        let (quiesced, parked) = mpsc::channel();
        let handle = std::thread::spawn(move || {
            device.quiesce();
            quiesced
                .send(device)
                .unwrap_or_else(|_| panic!("quiesce receiver is alive"));
        });
        assert!(parked.recv_timeout(Duration::from_millis(20)).is_err());
        release.send(()).unwrap();
        let mut device = parked.recv_timeout(Duration::from_secs(2)).unwrap();
        handle.join().unwrap();
        assert_eq!(completed.load(Ordering::SeqCst), 1);
        assert_eq!(device.save_state().unwrap(), expected);
        device.queue_notify(0);
        assert!(started.recv_timeout(Duration::from_millis(20)).is_err());
        device.resume_snapshot();
        started.recv_timeout(Duration::from_secs(2)).unwrap();
        release.send(()).unwrap();
        device.quiesce();
        assert_eq!(completed.load(Ordering::SeqCst), 2);
        device.restore_state(&expected).unwrap();
        assert_eq!(device.save_state().unwrap(), expected);
        device.reset();
    }

    #[test]
    fn paused_kicks_are_coalesced_without_losing_queues() {
        let (entered, started) = mpsc::channel();
        let (release, released) = mpsc::channel();
        let completed = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let inner = Block::new("test", Box::new(MemDisk::new(4096)))
            .with_num_queues(4)
            .unwrap();
        let mut device = QueueWorker::new(Box::new(Slow {
            inner,
            entered,
            release: released,
            completed: completed.clone(),
        }))
        .unwrap();
        device.quiesce();
        for _ in 0..1000 {
            for index in [0, 2, 3] {
                device.queue_notify(index);
            }
        }
        device.queue_notify(4);
        assert!(started.recv_timeout(Duration::from_millis(20)).is_err());
        device.resume_snapshot();
        for _ in 0..3 {
            started.recv_timeout(Duration::from_secs(2)).unwrap();
            release.send(()).unwrap();
        }
        device.quiesce();
        assert_eq!(completed.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn a_write_to_a_queue_event_is_a_kick() {
        let (entered, started) = mpsc::channel();
        let (release, released) = mpsc::channel();
        let completed = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let inner = Block::new("test", Box::new(MemDisk::new(4096)))
            .with_num_queues(2)
            .unwrap();
        let mut device = QueueWorker::new(Box::new(Slow {
            inner,
            entered,
            release: released,
            completed: completed.clone(),
        }))
        .unwrap();
        let events = device.queue_events().unwrap();
        assert_eq!(events.len(), 2);
        // What KVM does for a registered ioeventfd: no call into the device.
        events[1].write(1).unwrap();
        started.recv_timeout(Duration::from_secs(2)).unwrap();
        release.send(()).unwrap();
        device.quiesce();
        assert_eq!(completed.load(Ordering::SeqCst), 1);
        // A kick the kernel delivers while the worker is paused is kept.
        events[0].write(1).unwrap();
        events[0].write(1).unwrap();
        assert!(started.recv_timeout(Duration::from_millis(20)).is_err());
        device.resume_snapshot();
        started.recv_timeout(Duration::from_secs(2)).unwrap();
        release.send(()).unwrap();
        device.quiesce();
        assert_eq!(completed.load(Ordering::SeqCst), 2);
        device.resume_snapshot();
        // A reset leaves no kick behind.
        device.reset();
        assert!(started.recv_timeout(Duration::from_millis(20)).is_err());
    }

    #[test]
    fn a_barrier_serves_the_kicks_written_before_it() {
        let (entered, started) = mpsc::channel();
        let (release, released) = mpsc::channel();
        let completed = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let inner = Block::new("test", Box::new(MemDisk::new(4096)));
        let mut device = QueueWorker::new(Box::new(Slow {
            inner,
            entered,
            release: released,
            completed: completed.clone(),
        }))
        .unwrap();
        let events = device.queue_events().unwrap();
        for round in 1..=50 {
            events[0].write(1).unwrap();
            release.send(()).unwrap();
            device.quiesce();
            assert_eq!(completed.load(Ordering::SeqCst), round);
            started.try_recv().unwrap();
            device.resume_snapshot();
        }
    }
}
