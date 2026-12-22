// SPDX-License-Identifier: MIT

//! UDP and IPv6 against smoltcp's.
//!
//! Where the two differ on purpose, `udp_refused_only_by_smoltcp` and `udp_accepted_only_by_smoltcp` say so. The tests
//! count those packets and check that nothing else differs.

use crate::{Random, by_definition, rattle_function, time};
use smoltcp::phy::ChecksumCapabilities;
use smoltcp::wire::{IpAddress, Ipv4Address, Ipv6Address, Ipv6Packet, UdpPacket, UdpRepr};
use std::ffi::c_void;
use std::hint::black_box;
use std::mem::transmute;
use std::slice::{from_raw_parts, from_raw_parts_mut};

/// The source and the destination. An IPv4 address is in the first four bytes.
pub type Pair = [[u8; 16]; 2];
/// source_port, destination_port and len.
type UdpFields = [u32; 3];
type UdpParse = unsafe extern "C" fn(bool, *const Pair, *const u8, usize, *mut UdpFields) -> bool;
type UdpEmit = unsafe extern "C" fn(bool, *const Pair, *const UdpFields, *const u8, usize, usize, *mut u8);
/// traffic_class, flow_label, payload_len, next_header and hop_limit.
type Ipv6Fields = [u32; 5];
type Ipv6Parse = unsafe extern "C" fn(*const u8, usize, *mut Ipv6Fields, *mut Pair) -> bool;
type Ipv6Emit = unsafe extern "C" fn(*const Ipv6Fields, *const Pair, *mut [u8; 40]);

#[derive(Clone, Copy)]
struct Stack {
    ipv6_parse: Ipv6Parse,
    ipv6_emit: Ipv6Emit,
    udp_parse: UdpParse,
    udp_emit: UdpEmit,
}

impl Stack {
    fn ipv6_parse(&self, packet: &[u8]) -> Option<(Ipv6Fields, Pair)> {
        let (mut fields, mut pair) = ([0; 5], [[0; 16]; 2]);
        unsafe { (self.ipv6_parse)(packet.as_ptr(), packet.len(), &mut fields, &mut pair) }.then_some((fields, pair))
    }
    fn ipv6_emit(&self, fields: &Ipv6Fields, pair: &Pair) -> [u8; 40] {
        let mut header = [0; 40];
        unsafe { (self.ipv6_emit)(fields, pair, &mut header) };
        header
    }
    fn udp_parse(&self, is_v6: bool, pair: &Pair, datagram: &[u8]) -> Option<UdpFields> {
        let mut fields = [0; 3];
        unsafe { (self.udp_parse)(is_v6, pair, datagram.as_ptr(), datagram.len(), &mut fields) }.then_some(fields)
    }
    /// Writes the datagram, with the payload in two parts, which meet at `split`.
    fn udp_emit(&self, is_v6: bool, pair: &Pair, fields: &UdpFields, payload: &[u8], split: usize, packet: &mut [u8]) {
        assert!(split <= payload.len() && packet.len() == 8 + payload.len());
        unsafe { (self.udp_emit)(is_v6, pair, fields, payload.as_ptr(), payload.len(), split, packet.as_mut_ptr()) };
    }
    fn datagram(&self, is_v6: bool, pair: &Pair, fields: &UdpFields, payload: &[u8], split: usize) -> Vec<u8> {
        let mut packet = vec![0; 8 + payload.len()];
        self.udp_emit(is_v6, pair, fields, payload, split, &mut packet);
        packet
    }
}

fn rattle() -> Stack {
    unsafe {
        Stack {
            ipv6_parse: transmute::<*mut c_void, Ipv6Parse>(rattle_function("rattle_ipv6_parse")),
            ipv6_emit: transmute::<*mut c_void, Ipv6Emit>(rattle_function("rattle_ipv6_emit")),
            udp_parse: transmute::<*mut c_void, UdpParse>(rattle_function("rattle_udp_parse")),
            udp_emit: transmute::<*mut c_void, UdpEmit>(rattle_function("rattle_udp_emit")),
        }
    }
}

pub fn addresses(is_v6: bool, pair: &Pair) -> [IpAddress; 2] {
    pair.map(|a| {
        if is_v6 {
            IpAddress::Ipv6(Ipv6Address::from(a))
        } else {
            IpAddress::Ipv4(Ipv4Address::new(a[0], a[1], a[2], a[3]))
        }
    })
}

unsafe extern "C" fn smoltcp_udp_parse(
    is_v6: bool, pair: *const Pair, start: *const u8, len: usize, fields: *mut UdpFields,
) -> bool {
    let [source, destination] = addresses(is_v6, unsafe { &*pair });
    let Ok(p) = UdpPacket::new_checked(unsafe { from_raw_parts(start, len) }) else { return false };
    let Ok(h) = UdpRepr::parse(&p, &source, &destination, &ChecksumCapabilities::default()) else { return false };
    unsafe { *fields = [h.src_port as u32, h.dst_port as u32, p.len() as u32] };
    true
}

/// smoltcp copies the payload in one part.
unsafe extern "C" fn smoltcp_udp_emit(
    is_v6: bool, pair: *const Pair, fields: *const UdpFields, start: *const u8, len: usize, _split: usize, packet: *mut u8,
) {
    let [source, destination] = addresses(is_v6, unsafe { &*pair });
    let (f, payload, packet) = unsafe { (&*fields, from_raw_parts(start, len), from_raw_parts_mut(packet, 8 + len)) };
    let repr = UdpRepr { src_port: f[0] as u16, dst_port: f[1] as u16 };
    repr.emit(
        &mut UdpPacket::new_unchecked(packet), &source, &destination, len,
        |to| to.copy_from_slice(payload), &ChecksumCapabilities::default(),
    );
}

/// `Ipv6Repr` has no traffic class or flow label, so both of these use `Ipv6Packet`.
unsafe extern "C" fn smoltcp_ipv6_parse(start: *const u8, len: usize, fields: *mut Ipv6Fields, pair: *mut Pair) -> bool {
    let Ok(p) = Ipv6Packet::new_checked(unsafe { from_raw_parts(start, len) }) else { return false };
    // `new_checked` leaves this to `Ipv6Repr::parse`.
    if p.version() != 6 {
        return false;
    }
    unsafe {
        *fields = [
            p.traffic_class() as u32, p.flow_label(), p.payload_len() as u32, u8::from(p.next_header()) as u32,
            p.hop_limit() as u32,
        ];
        *pair = [p.src_addr().octets(), p.dst_addr().octets()];
    }
    true
}

unsafe extern "C" fn smoltcp_ipv6_emit(fields: *const Ipv6Fields, pair: *const Pair, header: *mut [u8; 40]) {
    let (f, pair, bytes) = unsafe { (&*fields, &*pair, &mut *header) };
    let mut p = Ipv6Packet::new_unchecked(&mut bytes[..]);
    p.set_version(6);
    p.set_traffic_class(f[0] as u8);
    p.set_flow_label(f[1]);
    p.set_payload_len(f[2] as u16);
    p.set_next_header((f[3] as u8).into());
    p.set_hop_limit(f[4] as u8);
    p.set_src_addr(pair[0].into());
    p.set_dst_addr(pair[1].into());
}

const SMOLTCP: Stack = Stack {
    ipv6_parse: smoltcp_ipv6_parse, ipv6_emit: smoltcp_ipv6_emit,
    udp_parse: smoltcp_udp_parse, udp_emit: smoltcp_udp_emit,
};

pub fn random_pair(random: &mut Random) -> Pair {
    [0; 2].map(|_: u8| [0; 16].map(|_: u8| random.next() as u8))
}

/// The pseudo-header as the RFCs draw it, written apart from Rattle's code and its spec.
fn pseudo_header(is_v6: bool, pair: &Pair, protocol: u8, len: usize) -> Vec<u8> {
    let mut all = Vec::new();
    for address in pair {
        all.extend_from_slice(&address[..if is_v6 { 16 } else { 4 }]);
    }
    if is_v6 {
        all.extend_from_slice(&(len as u32).to_be_bytes());
        all.extend_from_slice(&[0, 0, 0, protocol]);
    } else {
        all.extend_from_slice(&[0, protocol]);
        all.extend_from_slice(&(len as u16).to_be_bytes());
    }
    all
}

pub fn sum_with_pseudo_header(is_v6: bool, pair: &Pair, protocol: u8, segment: &[u8]) -> u16 {
    let mut all = pseudo_header(is_v6, pair, protocol, segment.len());
    all.extend_from_slice(segment);
    by_definition(&all)
}

#[derive(Default, Debug)]
struct Counts {
    both_read: u32,
    both_refused: u32,
    only_ours: u32,
    only_smoltcp: u32,
}

/// smoltcp refuses the destination port 0. We leave ports to the caller.
fn udp_refused_only_by_smoltcp(datagram: &[u8]) -> bool {
    datagram[2..4] == [0, 0]
}

/// smoltcp accepts a datagram without a checksum over IPv6, which RFC 8200, 8.1 says to discard.
fn udp_accepted_only_by_smoltcp(is_v6: bool, datagram: &[u8]) -> bool {
    is_v6 && datagram[6..8] == [0, 0]
}

fn same_udp(ours: &Stack, is_v6: bool, pair: &Pair, datagram: &[u8], counts: &mut Counts) {
    let (a, b) = (ours.udp_parse(is_v6, pair, datagram), SMOLTCP.udp_parse(is_v6, pair, datagram));
    match (a, b) {
        (Some(a), Some(b)) => {
            assert_eq!(a, b, "{datagram:x?}");
            counts.both_read += 1;
        }
        (None, None) => counts.both_refused += 1,
        (Some(_), None) => {
            assert!(udp_refused_only_by_smoltcp(datagram), "only we read {is_v6} {datagram:x?}");
            counts.only_ours += 1;
        }
        (None, Some(_)) => {
            assert!(udp_accepted_only_by_smoltcp(is_v6, datagram), "only smoltcp reads {is_v6} {datagram:x?}");
            counts.only_smoltcp += 1;
        }
    }
    let Some(f) = a else { return };
    let payload = &datagram[8..f[2] as usize];
    let written = ours.datagram(is_v6, pair, &f, payload, counts.both_read as usize % (payload.len() + 1));
    assert_eq!(written, SMOLTCP.datagram(is_v6, pair, &f, payload, 0), "{datagram:x?}");
    assert_ne!(written[6..8], [0, 0]);
    assert_eq!(sum_with_pseudo_header(is_v6, pair, 17, &written), 65535);
    assert_eq!(ours.udp_parse(is_v6, pair, &written), Some(f));
}

/// Changes some packets, and cuts some short or adds to them.
pub fn mutate(random: &mut Random, round: usize, packet: &mut Vec<u8>) {
    match round % 7 {
        0 => packet.truncate(random.below(packet.len())),
        1 => packet.extend_from_slice(&[0xa5; 5]),
        _ => {}
    }
    // After the cut, which would otherwise take the changed byte with it.
    if round % 2 == 0 && !packet.is_empty() {
        let at = random.below(packet.len());
        packet[at] ^= 1 + random.below(255) as u8;
    }
}

fn test_udp(ours: &Stack) {
    let mut random = Random(0x9876_5432_1abc);
    let mut counts = Counts::default();
    for round in 0..1_000_000 {
        let is_v6 = random.next() % 2 == 0;
        let pair = random_pair(&mut random);
        let len = 8 + random.below(40);
        let mut datagram: Vec<u8> = (0..len).map(|_| random.next() as u8).collect();
        datagram[4..6].copy_from_slice(&(len as u16).to_be_bytes());
        datagram[6..8].fill(0);
        if round % 50 == 0 {
            datagram[2..4].fill(0);
        }
        if round % 5 != 0 {
            let sum = !sum_with_pseudo_header(is_v6, &pair, 17, &datagram);
            datagram[6..8].copy_from_slice(&(if sum == 0 { 0xffff } else { sum }).to_be_bytes());
        }
        mutate(&mut random, round, &mut datagram);
        same_udp(ours, is_v6, &pair, &datagram, &mut counts);
    }
    println!("UDP: {counts:?}");
    assert!(counts.only_ours > 0 && counts.only_smoltcp > 0);

    // A checksum that comes out as 0 has to be sent as all ones.
    for is_v6 in [false, true] {
        let pair = random_pair(&mut random);
        let zeros = ours.datagram(is_v6, &pair, &[1, 2, 10], &[0, 0], 0);
        let datagram = ours.datagram(is_v6, &pair, &[1, 2, 10], &zeros[6..8], 1);
        assert_eq!(datagram[6..8], [0xff, 0xff]);
        assert_eq!(ours.udp_parse(is_v6, &pair, &datagram), Some([1, 2, 10]));
        // Large ones, up to the largest that fits in an IP packet.
        for len in [2048, 2049, if is_v6 { 65535 } else { 65515 }] {
            let payload = vec![0xa5; len - 8];
            let datagram = ours.datagram(is_v6, &pair, &[1234, 5678, len as u32], &payload, 0);
            let mut counts = Counts::default();
            same_udp(ours, is_v6, &pair, &datagram, &mut counts);
            assert_eq!(counts.both_read, 1);
        }
    }
}

/// Nothing differs here.
fn same_ipv6(ours: &Stack, packet: &[u8], counts: &mut Counts) {
    let read = ours.ipv6_parse(packet);
    assert_eq!(read, SMOLTCP.ipv6_parse(packet), "{packet:x?}");
    let Some((fields, pair)) = read else {
        counts.both_refused += 1;
        return;
    };
    counts.both_read += 1;
    let header = ours.ipv6_emit(&fields, &pair);
    assert_eq!(header, SMOLTCP.ipv6_emit(&fields, &pair));
    assert_eq!(header, packet[..40]);
}

fn test_ipv6(ours: &Stack) {
    let mut random = Random(0x6666_5432_1abc);
    let mut counts = Counts::default();
    for round in 0..1_000_000 {
        let payload_len = random.below(40);
        let mut packet: Vec<u8> = (0..40 + payload_len).map(|_| random.next() as u8).collect();
        packet[0] = 0x60 + packet[0] % 16;
        packet[4..6].copy_from_slice(&(payload_len as u16).to_be_bytes());
        if round % 9 == 0 {
            packet[0] = random.next() as u8;
        }
        mutate(&mut random, round, &mut packet);
        same_ipv6(ours, &packet, &mut counts);
    }
    println!("IPv6: {counts:?}");
}

/// Every place in every file of smoltcp's fuzzer's corpus, as if a packet started there.
pub fn corpus(mut each: impl FnMut(&[u8])) {
    let Some(smoltcp) = std::env::var_os("SMOLTCP") else { return };
    for file in std::fs::read_dir(std::path::Path::new(&smoltcp).join("fuzz/corpus/packet_parser")).unwrap() {
        let frame = std::fs::read(file.unwrap().path()).unwrap();
        (0..frame.len()).for_each(|start| each(&frame[start..]));
    }
}

/// The addresses of a packet that has an IPv4 header just before its last `len` bytes, if the header has no options.
pub fn addresses_before(packet: &[u8]) -> Option<(Pair, &[u8])> {
    let mut pair = [[0; 16]; 2];
    pair[0][..4].copy_from_slice(packet.get(12..16)?);
    pair[1][..4].copy_from_slice(packet.get(16..20)?);
    let total_len = u16::from_be_bytes([packet[2], packet[3]]) as usize;
    (packet[0] == 0x45).then_some((pair, packet.get(20..total_len)?))
}

pub fn test() {
    let ours = rattle();
    test_udp(&ours);
    test_ipv6(&ours);

    let (mut udp, mut ipv6) = (Counts::default(), Counts::default());
    corpus(|packet| {
        same_ipv6(&ours, packet, &mut ipv6);
        for is_v6 in [false, true] {
            same_udp(&ours, is_v6, &[[0; 16]; 2], packet, &mut udp);
        }
        if let Some((pair, payload)) = addresses_before(packet) {
            same_udp(&ours, false, &pair, payload, &mut udp);
        }
    });
    println!("smoltcp's corpus: UDP {udp:?}, IPv6 {ipv6:?}");
}

pub fn bench() {
    let ours = rattle();
    let mut random = Random(77);
    let line = |what: String, ours: f64, smoltcp: f64| println!("{what:24} {ours:8.1} {smoltcp:8.1}");
    for (is_v6, len) in [(false, 0), (false, 1472), (true, 1452)] {
        let pair = random_pair(&mut random);
        let payload: Vec<u8> = (0..len).map(|_| random.next() as u8).collect();
        let fields = [1234, 53, 8 + len as u32];
        let datagram = ours.datagram(is_v6, &pair, &fields, &payload, len);
        let mut packet = datagram.clone();
        let version = if is_v6 { 6 } else { 4 };
        let took = |s: &Stack| time(50_000, || {
            black_box(black_box(s).udp_parse(is_v6, black_box(&pair), black_box(&datagram)));
        });
        line(format!("UDP/IPv{version} parse, {len}"), took(&ours), took(&SMOLTCP));
        let mut took = |s: &Stack| time(50_000, || {
            black_box(s).udp_emit(is_v6, black_box(&pair), &fields, black_box(&payload), len, black_box(&mut packet));
        });
        line(format!("UDP/IPv{version} emit, {len}"), took(&ours), took(&SMOLTCP));
    }

    let (fields, pair) = ([0xb8, 0x12345, 100, 17, 64], random_pair(&mut random));
    let packet = [&ours.ipv6_emit(&fields, &pair)[..], &[0; 100]].concat();
    let took = |s: &Stack| time(200_000, || { black_box(black_box(s).ipv6_parse(black_box(&packet))); });
    line("IPv6 parse".into(), took(&ours), took(&SMOLTCP));
    let took = |s: &Stack| time(200_000, || { black_box(black_box(s).ipv6_emit(black_box(&fields), black_box(&pair))); });
    line("IPv6 emit".into(), took(&ours), took(&SMOLTCP));
}
