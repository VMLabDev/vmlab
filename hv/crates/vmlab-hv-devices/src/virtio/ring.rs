//! The split-ring helpers the virtio devices share. A module of its own so
//! that a fuzz target can compile a device by its path with them
//! (`fuzz/fuzz_targets/virtio_blk.rs`).

/// Convert the whole snapshot before replacing live queues or staging them
/// for activation. A failed conversion must never restart a ring at zero.
pub(crate) fn restore_queues(
    states: Vec<virtio_queue::QueueState>,
    sizes: &[u16],
) -> Result<Vec<virtio_queue::Queue>, crate::DeviceError> {
    if states.len() != sizes.len() {
        return Err(crate::DeviceError::State("wrong queue count".into()));
    }
    states
        .into_iter()
        .zip(sizes)
        .enumerate()
        .map(|(i, (state, &size))| {
            if state.max_size != size {
                return Err(crate::DeviceError::State(format!(
                    "queue {i}: wrong maximum"
                )));
            }
            virtio_queue::Queue::try_from(state)
                .map_err(|e| crate::DeviceError::State(format!("queue {i}: {e}")))
        })
        .collect()
}

/// Whether the driver's `avail.idx` is one the queue can hold: at most the
/// queue size ahead of the next chain the device takes. A driver that writes
/// an index further ahead has broken the ring. No chain can be taken from it,
/// while `enable_notification` still reports that buffers are waiting, so a
/// drain loop that repeats on that answer must check this first and stop.
pub(crate) fn avail_idx_in_range<M>(queue: &virtio_queue::Queue, mem: &M) -> bool
where
    M: vm_memory::GuestMemory + ?Sized,
{
    use virtio_queue::QueueT as _;
    queue
        .avail_idx(mem, std::sync::atomic::Ordering::Acquire)
        .is_ok_and(|idx| idx.0.wrapping_sub(queue.next_avail()) <= queue.size())
}

/// `VIRTQ_AVAIL_F_NO_INTERRUPT` (VIRTIO 1.2 section 2.7.6).
pub(crate) const AVAIL_F_NO_INTERRUPT: u16 = 1;

/// Whether the device interrupts the driver for the buffers it just used.
/// With `EVENT_IDX` the queue's own `used_event` test decides. Without it
/// `Queue::needs_notification` always answers yes, so this reads the flag
/// the driver sets in `avail.flags` to turn interrupts off. Call it only
/// after the device used a buffer.
pub(crate) fn used_needs_interrupt(
    queue: &mut virtio_queue::Queue,
    mem: &crate::GuestMemory,
) -> bool {
    use virtio_queue::QueueT as _;
    use vm_memory::Bytes as _;
    if !queue.needs_notification(mem).unwrap_or(false) {
        return false;
    }
    queue.event_idx_enabled()
        || mem
            .load::<u16>(
                vm_memory::GuestAddress(queue.avail_ring()),
                std::sync::atomic::Ordering::Relaxed,
            )
            .is_ok_and(|flags| u16::from_le(flags) & AVAIL_F_NO_INTERRUPT == 0)
}
