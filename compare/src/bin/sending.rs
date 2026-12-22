// SPDX-License-Identifier: MIT

//! Times how smoltcp writes TCP segments and UDP datagrams. `compare/sending` does the same with ours, in Rattle.
//!
//! Each step copies the payload into a packet, and writes the header with the checksum of both. It prints the best
//! nanoseconds a packet.

use smoltcp::phy::ChecksumCapabilities;
use smoltcp::wire::{IpAddress, Ipv4Address, Ipv6Address, TcpControl, TcpPacket, TcpRepr, TcpSeqNumber, TcpTimestampRepr};
use smoltcp::wire::{UdpPacket, UdpRepr};
use std::{hint::black_box, time::Instant};

fn time(name: &str, version: u8, len: usize, mut call: impl FnMut()) {
    let calls = 1_000_000 / (len + 100) + 10;
    let mut best = f64::MAX;
    for _ in 0..200 {
        let start = Instant::now();
        (0..calls).for_each(|_| call());
        best = best.min(start.elapsed().as_nanos() as f64 / calls as f64);
    }
    println!("{name} IPv{version} {len} {best:.1}");
}

fn main() {
    let caps = ChecksumCapabilities::default();
    let bytes = [165; 65483];
    let mut packet = vec![0; 65535];
    let v4 = [1, 2].map(|n| IpAddress::Ipv4(Ipv4Address::new(10, 0, 0, n)));
    let v6 = [7, 9].map(|n| IpAddress::Ipv6(Ipv6Address::from([n; 16])));
    for (version, [source, destination]) in [(4, v4), (6, v6)] {
        let plain = TcpRepr {
            src_port: 1234, dst_port: 80, control: TcpControl::None, seq_number: TcpSeqNumber(7_000_000),
            ack_number: Some(TcpSeqNumber(8_000_000)), window_len: 64240, window_scale: None, max_seg_size: None,
            sack_permitted: false, sack_ranges: [None; 3], timestamp: None, payload: &[],
        };
        let timed = TcpRepr { timestamp: Some(TcpTimestampRepr::new(123456, 654321)), ..plain };
        let syn = TcpRepr {
            control: TcpControl::Syn, ack_number: None, window_scale: Some(7), max_seg_size: Some(1460), sack_permitted: true,
            ..timed
        };
        let mut tcp = |name: &str, repr: TcpRepr| {
            let buffer = &mut packet[..repr.buffer_len()];
            time(name, version, repr.payload.len(), || {
                let mut packet = TcpPacket::new_unchecked(black_box(&mut *buffer));
                black_box(&repr).emit(&mut packet, black_box(&source), black_box(&destination), &caps);
            });
        };
        tcp("syn", syn);
        for len in [0, 64, 536, 1448, 65483] {
            tcp("tcp", TcpRepr { payload: &bytes[..len], ..plain });
            tcp("tcp-timestamps", TcpRepr { payload: &bytes[..len], ..timed });
        }
        for len in [0, 64, 536, 1448, 65483] {
            let payload = &bytes[..len];
            let buffer = &mut packet[..8 + len];
            let repr = UdpRepr { src_port: 1234, dst_port: 53 };
            time("udp", version, len, || {
                let payload = black_box(payload);
                black_box(&repr).emit(
                    &mut UdpPacket::new_unchecked(black_box(&mut *buffer)), black_box(&source), black_box(&destination),
                    payload.len(), |to| to.copy_from_slice(payload), &caps,
                );
            });
        }
    }
}
