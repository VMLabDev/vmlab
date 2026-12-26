//! The buffers, the images and the address tables that a GPU job is done with,
//! kept for a later job (phase macos-m1, card #3455).
//!
//! A job makes a dozen small buffers and a few images, and to make and free one
//! costs a call into the kernel of the host each. What a job gives back stays
//! here, and a later job that asks for one of the same key takes it.
//!
//! No later job may see what an earlier one left. A buffer is filled with
//! zeros when it is taken. An image is taken in the undefined layout, as a new
//! one is, and only for a use that writes all of it before it is read
//! (`vulkan::Gpu::image_of`). An address table is compared with the page
//! tables of the guest when it is taken.

/// The most bytes of the buffers that wait for a job, and the largest of them
/// (GR8). A larger one is made and freed as before.
pub const MAX_SPARE_BUFFER_BYTES: u64 = 64 << 20;
pub const MAX_SPARE_BUFFER: u64 = 4 << 20;
/// The same for the images, in the memory of the device.
pub const MAX_SPARE_IMAGE_BYTES: u64 = 64 << 20;
pub const MAX_SPARE_IMAGE: u64 = 8 << 20;
/// The most bytes that the address tables between the jobs take, with what
/// they are compared with, and the most of them: one for each context.
pub const MAX_KEPT_TABLE_BYTES: u64 = 64 << 20;
pub const MAX_KEPT_TABLES: usize = 16;
/// The most buffers, and the most images, that wait.
pub const MAX_SPARES: usize = 256;

/// The smallest buffer: a page of the host.
const SMALLEST: u64 = 4096;

/// The size of the buffer that serves a request of `size` bytes, a power of
/// two so that jobs of about one size share it, `None` for one that is not
/// kept.
pub fn buffer_size(size: u64) -> Option<u64> {
    (size <= MAX_SPARE_BUFFER).then(|| size.max(SMALLEST).next_power_of_two())
}

/// What waits for a later job, the longest first, within a limit of bytes and
/// of a count.
pub struct Spares<K, T> {
    list: Vec<(K, T, u64)>,
    bytes: u64,
    most_bytes: u64,
    most: usize,
    /// How many were taken so far.
    pub taken: u64,
}

impl<K: PartialEq, T> Spares<K, T> {
    pub fn new(most_bytes: u64, most: usize) -> Self {
        Self {
            list: Vec::new(),
            bytes: 0,
            most_bytes,
            most,
            taken: 0,
        }
    }

    /// The one of `key` that was given back last.
    pub fn take(&mut self, key: &K) -> Option<T> {
        let at = self.list.iter().rposition(|(k, _, _)| k == key)?;
        let (_, item, bytes) = self.list.remove(at);
        self.bytes -= bytes;
        self.taken += 1;
        Some(item)
    }

    /// Keep `item` of `bytes` bytes, and give those that go for it: it alone
    /// where it is past the limit.
    pub fn keep(&mut self, key: K, item: T, bytes: u64) -> Vec<T> {
        if bytes > self.most_bytes {
            return vec![item];
        }
        self.list.push((key, item, bytes));
        self.bytes += bytes;
        let mut out = Vec::new();
        while self.bytes > self.most_bytes || self.list.len() > self.most {
            let (_, item, bytes) = self.list.remove(0);
            self.bytes -= bytes;
            out.push(item);
        }
        out
    }

    /// Give all of them up.
    pub fn clear(&mut self) -> Vec<T> {
        self.bytes = 0;
        self.list.drain(..).map(|(_, item, _)| item).collect()
    }

    /// Each with its key and its bytes, the longest first.
    pub fn entries(&self) -> impl Iterator<Item = &(K, T, u64)> {
        self.list.iter()
    }

    pub fn bytes(&self) -> u64 {
        self.bytes
    }
}
