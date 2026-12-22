// SPDX-License-Identifier: MIT

//! Times smoltcp's buffers as its TCP socket uses them. `compare/buffers` does the same with ours, in Rattle.
//!
//! Each step prints the best nanoseconds a segment. `send` includes the checksum's sum of the text, which ours gives
//! with the copy and smoltcp takes when it writes the header.

#[path = "../smoltcp_checksum.rs"]
mod smoltcp_checksum;

use smoltcp::storage::{Assembler, RingBuffer};
use std::{hint::black_box, time::Instant};

const RING: usize = 65536;
const CALLS: usize = 20000;

struct Receive {
    ring: RingBuffer<'static, u8>,
    assembler: Assembler,
}

impl Receive {
    /// What the socket's `process` does with a payload.
    #[inline(always)]
    fn store(&mut self, offset: usize, text: &[u8]) -> usize {
        let Ok(contiguous) = self.assembler.add_then_remove_front(offset, text.len()) else { return 0 };
        black_box(self.ring.write_unallocated(offset, text));
        if contiguous != 0 {
            self.ring.enqueue_unallocated(contiguous);
        }
        contiguous
    }
}

fn in_order(receive: &mut Receive, text: &[u8], out: &mut [u8]) {
    for _ in 0..CALLS {
        let text = black_box(text);
        black_box(receive.store(0, text));
        black_box(receive.ring.dequeue_slice(out));
        black_box(&mut *out);
    }
}

fn borrowed(receive: &mut Receive, text: &[u8]) {
    for _ in 0..CALLS {
        let text = black_box(text);
        let mut more = receive.store(0, text);
        while more > 0 {
            more -= black_box(receive.ring.dequeue_many(more)).len();
        }
    }
}

fn swapped(receive: &mut Receive, text: &[u8], out: &mut [u8]) {
    for _ in 0..CALLS / 2 {
        let text = black_box(text);
        black_box(receive.store(text.len(), text));
        black_box(receive.store(0, text));
        black_box(receive.ring.dequeue_slice(out));
        black_box(&mut *out);
        black_box(receive.ring.dequeue_slice(out));
        black_box(&mut *out);
    }
}

fn sent(ring: &mut RingBuffer<'static, u8>, text: &[u8], packet: &mut [u8]) {
    for _ in 0..CALLS {
        let text = black_box(text);
        let count = ring.enqueue_slice(text);
        black_box(ring.read_allocated(0, packet));
        black_box(smoltcp_checksum::data(packet));
        black_box(&mut *packet);
        ring.dequeue_allocated(black_box(count));
    }
}

fn main() {
    let mut out = [0; 1448];
    for len in [64, 536, 1448] {
        let text = &[165; 1448][..len];
        let out = &mut out[..len];
        let mut receive = Receive { ring: RingBuffer::new(vec![0; RING]), assembler: Assembler::new() };
        let mut ring = RingBuffer::new(vec![0; RING]);
        let mut best = [f64::MAX; 4];
        for _ in 0..200 {
            let mut took = [0.0; 4];
            let start = Instant::now();
            in_order(&mut receive, text, out);
            took[0] = start.elapsed().as_nanos() as f64;
            let start = Instant::now();
            borrowed(&mut receive, text);
            took[1] = start.elapsed().as_nanos() as f64;
            let start = Instant::now();
            swapped(&mut receive, text, out);
            took[2] = start.elapsed().as_nanos() as f64;
            let start = Instant::now();
            sent(&mut ring, text, out);
            took[3] = start.elapsed().as_nanos() as f64;
            best = std::array::from_fn(|i| best[i].min(took[i]));
        }
        for (name, best) in ["in-order", "borrowed", "swapped", "send"].iter().zip(best) {
            println!("{name} {len} {:.1}", best / CALLS as f64);
        }
    }
}
