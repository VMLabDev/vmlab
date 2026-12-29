//! Bytes that wait in a channel. They are copied into blocks of their own, so
//! that the memory a channel holds follows its window. Slices of the read
//! buffer would not do that: one byte of a frame would keep the whole buffer.

use std::collections::VecDeque;

const BLOCK: usize = 16 * 1024;

#[derive(Default)]
pub struct ByteQueue {
    blocks: VecDeque<Vec<u8>>,
    /// What was taken from the first block already.
    taken: usize,
    len: usize,
}

impl ByteQueue {
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn push(&mut self, mut data: &[u8]) {
        self.len += data.len();
        while !data.is_empty() {
            if self.blocks.back().is_none_or(|b| b.len() == BLOCK) {
                self.blocks.push_back(Vec::with_capacity(BLOCK));
            }
            let block = self.blocks.back_mut().expect("a block was just added");
            let (now, rest) = data.split_at(data.len().min(BLOCK - block.len()));
            block.extend_from_slice(now);
            data = rest;
        }
    }

    /// Takes up to `most` bytes from the front and hands them to `sink`, block
    /// by block.
    pub fn take(&mut self, most: usize, mut sink: impl FnMut(&[u8])) -> usize {
        let mut left = most.min(self.len);
        let count = left;
        self.len -= count;
        while left > 0 {
            let block = self.blocks.front().expect("the length counts the blocks");
            let end = block.len().min(self.taken + left);
            sink(&block[self.taken..end]);
            left -= end - self.taken;
            self.taken = end;
            if end == block.len() {
                self.blocks.pop_front();
                self.taken = 0;
            }
        }
        count
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_come_out_in_order_across_blocks() {
        let data: Vec<u8> = (0..100_000u32).map(|n| (n * 7 % 251) as u8).collect();
        let mut queue = ByteQueue::default();
        let mut out = Vec::new();
        let mut rest = &data[..];
        for step in [1, 16_383, 2, 40_000, 5].iter().cycle() {
            let (now, later) = rest.split_at(rest.len().min(*step));
            queue.push(now);
            rest = later;
            queue.take(step / 2 + 1, |part| out.extend_from_slice(part));
            if rest.is_empty() {
                break;
            }
        }
        queue.take(usize::MAX, |part| out.extend_from_slice(part));
        assert!(out == data && queue.is_empty() && queue.blocks.is_empty());
    }
}
