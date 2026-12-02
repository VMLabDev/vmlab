//! The upload speed limit of a template push (`oci_upload_limit`,
//! `vmlab template push --limit`).
//!
//! One [`Bucket`] per daemon ([`Bucket::shared`]) is a single send timeline
//! every limited upload books its bytes on, so the chunks of one push and
//! the pushes that run at the same time share it. Each booking is charged at
//! the rate of the push that makes it: no push goes faster than its own
//! limit, and together they go no faster than the highest limit among them.
//! An unlimited push books nothing.

use std::future::Future as _;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use bytes::Bytes;
use tokio::time::Instant;

use crate::sync::LockRecover;

/// How far ahead of the timeline a booking may start: the burst the limit
/// allows, as time. Small, so the rate holds over any second.
const ALLOWANCE: Duration = Duration::from_millis(100);

/// The bytes one booking covers, at most: what the stream yields at a time.
pub const PIECE: usize = 64 * 1024;

/// A send timeline shared by limited uploads (generic cell rate algorithm).
#[derive(Debug, Default)]
pub struct Bucket {
    /// When the bytes booked so far have been sent at their rates.
    tat: Mutex<Option<Instant>>,
}

impl Bucket {
    /// The daemon's one timeline.
    pub fn shared() -> Arc<Bucket> {
        static SHARED: std::sync::OnceLock<Arc<Bucket>> = std::sync::OnceLock::new();
        SHARED.get_or_init(|| Arc::new(Bucket::default())).clone()
    }

    /// Book `n` bytes at `rate` bytes per second; the answer is when they
    /// may go.
    pub fn reserve(&self, n: usize, rate: u64, now: Instant) -> Instant {
        let cost = Duration::from_secs_f64(n as f64 / rate.max(1) as f64);
        let mut tat = self.tat.lock_recover();
        let start = tat.map_or(now, |t| t.max(now));
        let next = start + cost;
        *tat = Some(next);
        next.checked_sub(ALLOWANCE).map_or(now, |t| t.max(now))
    }
}

/// A rate and the timeline it books on.
#[derive(Debug, Clone)]
pub struct UploadLimit {
    pub bucket: Arc<Bucket>,
    /// Bytes per second.
    pub rate: u64,
}

impl UploadLimit {
    /// `rate` on the daemon's timeline; `None` when there is no limit.
    pub fn shared(rate: Option<u64>) -> Option<UploadLimit> {
        rate.map(|rate| UploadLimit {
            bucket: Bucket::shared(),
            rate,
        })
    }

    /// `data` as a stream that yields it no faster than the limit.
    pub fn stream(&self, data: Bytes) -> Throttled {
        Throttled {
            data,
            limit: self.clone(),
            sleep: None,
        }
    }
}

/// A body that waits for its booking before each piece.
pub struct Throttled {
    data: Bytes,
    limit: UploadLimit,
    /// The wait for the booked piece at the front of `data`.
    sleep: Option<Pin<Box<tokio::time::Sleep>>>,
}

impl futures::Stream for Throttled {
    type Item = Result<Bytes, std::io::Error>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        if self.data.is_empty() {
            return Poll::Ready(None);
        }
        let n = self.data.len().min(PIECE);
        if self.sleep.is_none() {
            let now = Instant::now();
            let at = self.limit.bucket.reserve(n, self.limit.rate, now);
            if at <= now {
                return Poll::Ready(Some(Ok(self.data.split_to(n))));
            }
            self.sleep = Some(Box::pin(tokio::time::sleep_until(at)));
        }
        let sleep = self.sleep.as_mut().expect("set above");
        match sleep.as_mut().poll(cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(()) => {
                self.sleep = None;
                Poll::Ready(Some(Ok(self.data.split_to(n))))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The timeline: past the allowance, each booking waits for the bytes
    /// before it, at the rate of whoever booked it.
    #[test]
    fn bookings_queue_at_their_rates() {
        let bucket = Bucket::default();
        let t0 = Instant::now();
        // 100 ms of bytes at 1 MB/s go at once: within the allowance.
        assert_eq!(bucket.reserve(100_000, 1_000_000, t0), t0);
        // The next 100 ms end 200 ms in, and may start 100 ms before that.
        let at = bucket.reserve(100_000, 1_000_000, t0);
        assert_eq!(at - t0, Duration::from_millis(100));
        // A slower push's booking costs it more of the timeline.
        let at = bucket.reserve(100_000, 500_000, t0);
        assert_eq!(at - t0, Duration::from_millis(300));
        // An idle line does not bank credit past the allowance.
        let later = t0 + Duration::from_secs(10);
        assert_eq!(bucket.reserve(100_000, 1_000_000, later), later);
        let at = bucket.reserve(100_000, 1_000_000, later);
        assert_eq!(at - later, Duration::from_millis(100));
    }

    /// The stream keeps the rate over seconds on the clock.
    #[tokio::test(start_paused = true)]
    async fn the_stream_yields_at_the_rate() {
        use futures::StreamExt as _;
        let limit = UploadLimit {
            bucket: Arc::new(Bucket::default()),
            rate: 1024 * 1024,
        };
        let start = Instant::now();
        let mut stream = limit.stream(Bytes::from(vec![0u8; 4 * 1024 * 1024]));
        let mut total = 0;
        while let Some(piece) = stream.next().await {
            total += piece.unwrap().len();
        }
        assert_eq!(total, 4 * 1024 * 1024);
        let took = start.elapsed().as_secs_f64();
        assert!((3.8..=4.1).contains(&took), "4 MiB at 1 MiB/s took {took}s");
    }
}
