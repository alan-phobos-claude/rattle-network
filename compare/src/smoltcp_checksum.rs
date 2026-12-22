//! smoltcp 0.14.0's `wire::ip::checksum::data`, copied since it is private, so that it can be timed.
//! Copyright (C) smoltcp contributors. SPDX-License-Identifier: 0BSD

const fn propagate_carries(word: u32) -> u16 {
    let sum = (word >> 16) + (word & 0xffff);
    ((sum >> 16) as u16) + (sum as u16)
}

pub fn data(data: &[u8]) -> u16 {
    // We calculate the sum in native-endian before converting to big-endian at the end
    // see RFC 1071 section 2.(B) for details
    let mut accum: u32 = 0;

    // We manually unroll this hot loop.
    // When optimizing for size (as is common for microcontrollers) the compiler will not unroll
    // this. Manually unrolling allows us to do more work per loop tax (compare and branch).
    // It does not seem to affect the auto-vectorization on bigger machines.
    let (chunks, mut rem) = data.as_chunks::<4>();
    for chunk in chunks {
        let val_0 = u16::from_ne_bytes(chunk[..2].try_into().unwrap());
        let val_1 = u16::from_ne_bytes(chunk[2..4].try_into().unwrap());
        accum += val_0 as u32;
        accum += val_1 as u32;
    }

    // Handle 2 bytes of tail, if present.
    if rem.len() >= 2 {
        let val = u16::from_ne_bytes(rem[..2].try_into().unwrap());
        accum += val as u32;
        rem = &rem[2..];
    }

    // Add the last remaining odd byte, if any.
    if let Some(&value) = rem.first() {
        accum += u16::from_ne_bytes([value, 0]) as u32;
    }

    let collapsed = propagate_carries(accum);
    u16::to_be(collapsed)
}
