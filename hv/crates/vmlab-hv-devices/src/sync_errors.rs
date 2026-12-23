//! Which flush reports a sync of an image that failed.
//!
//! The host reports an error of its storage to one sync only. The data that
//! is lost can be that of any write since the sync before, so the error
//! belongs to the flush that covers that write. This can be a later flush
//! than the one whose sync failed: a guest that sent a flush before a write
//! completed does not count on that flush for the write.

#[derive(Debug, Default)]
pub(crate) struct SyncErrors {
    /// The image was written to after the start of the last sync.
    written: bool,
    /// The image was written to before the start of the last sync, which
    /// covers it.
    covered: bool,
    /// The next flush fails, whatever its own sync returns.
    lost: bool,
}

impl SyncErrors {
    /// A command that changes the image starts.
    pub fn wrote(&mut self) {
        self.written = true;
    }

    /// A sync starts. `in_flight` says that a write did not return yet.
    pub fn started(&mut self, in_flight: bool) {
        self.covered |= std::mem::replace(&mut self.written, in_flight);
    }

    /// The sync ended. `flush` says that a flush of the guest hears of it.
    /// The result is whether that flush succeeds.
    ///
    /// The device cannot tell a write that completed before the guest sent
    /// the flush from one that completed after it. So with any write since
    /// the sync before, a failed flush fails the next one too.
    pub fn ended(&mut self, synced: bool, flush: bool) -> bool {
        let covered = std::mem::take(&mut self.covered);
        if !synced {
            self.lost = !flush || covered || self.written;
            return false;
        }
        !(flush && std::mem::take(&mut self.lost))
    }

    pub fn lost(&self) -> bool {
        self.lost
    }

    /// The guest did not hear of a failed flush, or a snapshot says so.
    pub fn set_lost(&mut self, lost: bool) {
        self.lost = lost;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_sync_is_reported_to_the_flush_that_can_cover_the_lost_write() {
        let mut errors = SyncErrors::default();
        // Nothing was written: only the flush itself fails.
        errors.started(false);
        assert!(!errors.ended(false, true));
        errors.started(false);
        assert!(errors.ended(true, true));
        // Written before the start, and so covered by a later flush too.
        errors.wrote();
        errors.started(false);
        assert!(!errors.ended(false, true));
        errors.started(false);
        assert!(!errors.ended(true, true));
        errors.started(false);
        assert!(errors.ended(true, true));
        // No flush heard of the failure.
        errors.started(false);
        assert!(!errors.ended(false, false));
        // A sync that is not a flush's leaves the report to the next flush.
        errors.started(false);
        assert!(errors.ended(true, false));
        assert!(errors.lost());
        errors.started(false);
        assert!(!errors.ended(true, true));
        assert!(!errors.lost());
        // A write in flight at the start of a sync that works is covered by
        // the next one.
        errors.wrote();
        errors.started(true);
        assert!(errors.ended(true, true));
        errors.started(false);
        assert!(!errors.ended(false, true));
        assert!(errors.lost());
    }
}
