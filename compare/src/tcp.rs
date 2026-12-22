// SPDX-License-Identifier: MIT

//! TCP against smoltcp's.
//!
//! `TcpRepr::parse` drops fields that we keep, so this reads smoltcp's `TcpPacket` and `TcpOption`. The differences:
//! * We refuse a segment only for its lengths and checksum, and say apart that its options are malformed.
//!   `TcpRepr::parse` also refuses malformed options, port 0, and some combinations of SYN, FIN and RST.
//! * smoltcp keeps three SACK blocks of four, and skips a timestamp option of a wrong length as if it were unknown.
//!   `as_smoltcp` and `wrong_timestamps` say this, and everything else has to agree.
//! * `TcpRepr::emit` fills up the options at the end, and we fill up each. So the bytes differ, and what they say doesn't.

use crate::transport::{Pair, addresses, corpus, addresses_before, mutate, random_pair, sum_with_pseudo_header};
use crate::{Random, rattle_function, time};
use smoltcp::phy::ChecksumCapabilities;
use smoltcp::wire::{TcpControl, TcpOption, TcpPacket, TcpRepr, TcpSeqNumber, TcpTimestampRepr};
use std::ffi::c_void;
use std::hint::black_box;
use std::mem::transmute;

const LEN: usize = 4;
const FLAGS: usize = 5;
/// 1 if the options could be read. The fields after it are then zeros if an option isn't there.
const OPTIONS: usize = 8;
const MSS: usize = 9;
const SCALE: usize = 11;
const PERMITTED: usize = 13;
const BLOCKS: usize = 14;
const EDGES: usize = 15;
const TIME: usize = 23;
/// The source port, the destination port, sequence, acknowledgment, header_len, the flags' byte, window, urgent and
/// the options. MSS, window scale and timestamps have a field that says whether they are there.
type Fields = [u32; 26];
type Parse = unsafe extern "C" fn(bool, *const Pair, *const u8, usize, *mut Fields) -> bool;
type Emit = unsafe extern "C" fn(bool, *const Pair, *const Fields, *const u8, usize, usize, *mut u8, usize);

struct Rattle {
    parse: Parse,
    emit: Emit,
}

impl Rattle {
    fn load() -> Rattle {
        unsafe {
            Rattle {
                parse: transmute::<*mut c_void, Parse>(rattle_function("rattle_tcp_parse")),
                emit: transmute::<*mut c_void, Emit>(rattle_function("rattle_tcp_emit")),
            }
        }
    }
    fn parse(&self, is_v6: bool, pair: &Pair, segment: &[u8]) -> Option<Fields> {
        let mut fields = [0; 26];
        unsafe { (self.parse)(is_v6, pair, segment.as_ptr(), segment.len(), &mut fields) }.then_some(fields)
    }
    /// Copies the payload in two parts, which meet at `split`.
    fn emit(&self, is_v6: bool, pair: &Pair, fields: &Fields, payload: &[u8], split: usize, packet: &mut [u8]) {
        assert_eq!(fields[LEN] as usize, 20 + options_len(fields));
        assert!(fields[LEN] <= 60 && fields[BLOCKS] <= 4);
        assert!(split <= payload.len() && fields[LEN] as usize + payload.len() <= packet.len());
        let (start, len) = (payload.as_ptr(), payload.len());
        unsafe { (self.emit)(is_v6, pair, fields, start, len, split, packet.as_mut_ptr(), packet.len()) };
    }
}

/// What `emit` needs for the options.
fn options_len(f: &Fields) -> usize {
    let sack = if f[BLOCKS] == 0 { 0 } else { 4 + 8 * f[BLOCKS] };
    (4 * f[MSS] + 4 * f[SCALE] + 4 * f[PERMITTED] + 12 * f[TIME] + sack) as usize
}

fn smoltcp_options(mut options: &[u8], f: &mut Fields) -> Result<(), ()> {
    while !options.is_empty() {
        let (next, option) = TcpOption::parse(options).map_err(|_| ())?;
        match option {
            TcpOption::EndOfList => break,
            TcpOption::NoOperation | TcpOption::Unknown { .. } => {}
            TcpOption::MaxSegmentSize(n) => f[MSS..MSS + 2].copy_from_slice(&[1, n as u32]),
            TcpOption::WindowScale(n) => f[SCALE..SCALE + 2].copy_from_slice(&[1, n as u32]),
            TcpOption::SackPermitted => f[PERMITTED] = 1,
            TcpOption::SackRange(blocks) => {
                f[BLOCKS] = blocks.iter().flatten().count() as u32;
                for (i, block) in blocks.iter().enumerate() {
                    let (left, right) = block.unwrap_or((0, 0));
                    f[EDGES + 2 * i..EDGES + 2 * i + 2].copy_from_slice(&[left, right]);
                }
            }
            TcpOption::TimeStamp { tsval, tsecr } => f[TIME..].copy_from_slice(&[1, tsval, tsecr]),
        }
        options = next;
    }
    f[OPTIONS] = 1;
    Ok(())
}

fn smoltcp_parse(is_v6: bool, pair: &Pair, segment: &[u8]) -> Option<Fields> {
    let [source, destination] = addresses(is_v6, pair);
    let p = TcpPacket::new_checked(segment).ok()?;
    if !p.verify_checksum(&source, &destination) {
        return None;
    }
    let flags = [p.cwr(), p.ece(), p.urg(), p.ack(), p.psh(), p.rst(), p.syn(), p.fin()];
    let mut f = [0; 26];
    f[..OPTIONS].copy_from_slice(&[
        p.src_port() as u32, p.dst_port() as u32, p.seq_number().0 as u32, p.ack_number().0 as u32, p.header_len() as u32,
        flags.iter().fold(0, |byte, flag| byte * 2 + *flag as u32), p.window_len() as u32, p.urgent_at() as u32,
    ]);
    if smoltcp_options(p.options(), &mut f).is_err() {
        f[OPTIONS..].fill(0);
    }
    Some(f)
}

/// smoltcp loses the fourth SACK block.
fn as_smoltcp(mut f: Fields) -> Fields {
    if f[BLOCKS] == 4 {
        f[BLOCKS] = 3;
        f[EDGES + 6..EDGES + 8].fill(0);
    }
    f
}

/// Whether there is a timestamp option of a wrong length, which makes the options malformed for us and not for smoltcp.
fn wrong_timestamps(mut options: &[u8]) -> bool {
    loop {
        match options {
            [] | [0, ..] | [_] => return false,
            [1, rest @ ..] => options = rest,
            [kind, len, ..] => {
                if *kind == 8 && *len != 10 {
                    return true;
                }
                match options.get(*len as usize..) {
                    Some(rest) if *len >= 2 => options = rest,
                    _ => return false,
                }
            }
        }
    }
}

#[derive(Default, Debug)]
struct Counts {
    same: u32,
    both_malformed: u32,
    both_refused: u32,
    fourth_block: u32,
    wrong_timestamps: u32,
    written: u32,
    refused_by_repr: u32,
}

fn same(ours: &Rattle, is_v6: bool, pair: &Pair, segment: &[u8], counts: &mut Counts) {
    let read = ours.parse(is_v6, pair, segment);
    let theirs = smoltcp_parse(is_v6, pair, segment);
    let (Some(mut f), Some(theirs)) = (read, theirs) else {
        assert_eq!(read, theirs, "{segment:x?}");
        counts.both_refused += 1;
        return;
    };
    let options = &segment[20..f[LEN] as usize];
    if f[OPTIONS] == 0 && theirs[OPTIONS] == 1 {
        assert!(wrong_timestamps(options), "{segment:x?}");
        assert_eq!(f[..OPTIONS], theirs[..OPTIONS]);
        counts.wrong_timestamps += 1;
    } else {
        assert_eq!(as_smoltcp(f), theirs, "{segment:x?}");
        match f {
            _ if f[OPTIONS] == 0 => counts.both_malformed += 1,
            _ if f[BLOCKS] == 4 => counts.fourth_block += 1,
            _ => counts.same += 1,
        }
    }
    // Why `TcpRepr` refuses more.
    let [source, destination] = addresses(is_v6, pair);
    let packet = TcpPacket::new_unchecked(segment);
    if TcpRepr::parse(&packet, &source, &destination, &ChecksumCapabilities::default()).is_err() {
        let controls = [2, 1, 4].iter().filter(|bit| f[FLAGS] & *bit != 0).count();
        assert!(theirs[OPTIONS] == 0 || f[0] == 0 || f[1] == 0 || controls > 1, "{segment:x?}");
        counts.refused_by_repr += 1;
    }

    // What we read is written, if its options still fit when each has whole words, and read again by both.
    let payload = &segment[f[LEN] as usize..];
    if options_len(&f) > 40 {
        return;
    }
    f[LEN] = 20 + options_len(&f) as u32;
    // What is behind the segment stays.
    let len = f[LEN] as usize + payload.len();
    let mut written = vec![0xee; len + 9];
    ours.emit(is_v6, pair, &f, payload, counts.written as usize % (payload.len() + 1), &mut written);
    assert_eq!(written[len..], [0xee; 9]);
    written.truncate(len);
    assert_eq!(written[f[LEN] as usize..], *payload);
    f[OPTIONS] = 1;
    assert_eq!(ours.parse(is_v6, pair, &written), Some(f), "{written:x?}");
    assert_eq!(smoltcp_parse(is_v6, pair, &written), Some(as_smoltcp(f)), "{written:x?}");
    assert_eq!(sum_with_pseudo_header(is_v6, pair, 6, &written), 65535);
    counts.written += 1;
}

/// Options that are mostly right, in whole words.
fn random_options(random: &mut Random) -> Vec<u8> {
    let mut options = Vec::new();
    for _ in 0..random.below(5) {
        let (kind, mut len) = [(0, 1), (1, 1), (2, 4), (3, 3), (4, 2), (5, 10), (5, 18), (5, 26), (5, 34), (8, 10), (254, 6), (99, 2)]
            [random.below(24).saturating_sub(12)];
        // The first in that list is the most frequent, so take the end of the list as often.
        let (kind, len) = if kind == 0 && random.below(12) != 0 { (8, 10) } else {
            if random.below(20) == 0 { len = random.below(12) + (kind > 1) as usize; }
            (kind, len)
        };
        let mut option: Vec<u8> = (0..len).map(|_| random.next() as u8).collect();
        for (byte, value) in option.iter_mut().zip([kind, len as u8]) {
            *byte = value;
        }
        if options.len() + option.len() <= 40 {
            options.extend(option);
        }
    }
    let pad = random.below(2) as u8;
    options.resize(options.len().next_multiple_of(4), pad);
    options
}

pub fn test() {
    let ours = Rattle::load();
    let mut random = Random(0x7777_1234_5abc);
    let mut counts = Counts::default();
    for round in 0..1_000_000 {
        let is_v6 = random.next() % 2 == 0;
        let pair = random_pair(&mut random);
        let mut segment: Vec<u8> = (0..20).map(|_| random.next() as u8).collect();
        segment.extend(random_options(&mut random));
        // The reserved bits stay random.
        segment[12] = (segment.len() * 4) as u8 + segment[12] % 16;
        segment.extend((0..random.below(30)).map(|_| random.next() as u8));
        if round % 4 == 0 {
            mutate(&mut random, round / 4, &mut segment);
        }
        if segment.len() >= 18 && round % 8 != 7 {
            segment[16..18].fill(0);
            let sum = !sum_with_pseudo_header(is_v6, &pair, 6, &segment);
            segment[16..18].copy_from_slice(&sum.to_be_bytes());
        }
        same(&ours, is_v6, &pair, &segment, &mut counts);
    }
    println!("TCP: {counts:?}");
    assert!(counts.fourth_block > 0 && counts.wrong_timestamps > 0 && counts.both_malformed > 0);

    let mut counts = Counts::default();
    corpus(|packet| {
        for is_v6 in [false, true] {
            same(&ours, is_v6, &[[0; 16]; 2], packet, &mut counts);
        }
        if let Some((pair, payload)) = addresses_before(packet) {
            same(&ours, false, &pair, payload, &mut counts);
        }
    });
    println!("TCP in smoltcp's corpus: {counts:?}");
}

pub fn bench() {
    let ours = Rattle::load();
    let mut random = Random(78);
    let pair = random_pair(&mut random);
    let [source, destination] = addresses(false, &pair);
    let caps = ChecksumCapabilities::default();
    // An acknowledgment with timestamps, a full segment with them, and a SYN with all that a SYN has.
    for (name, flags, syn, len) in [("ACK", 16, 0, 0), ("data", 16, 0, 1448), ("SYN", 2, 1, 0)] {
        let payload: Vec<u8> = (0..len).map(|_| random.next() as u8).collect();
        let mut f = [0; 26];
        f[..OPTIONS].copy_from_slice(&[1234, 80, 7_000_000, 8_000_000, 0, flags, 64240, 0]);
        f[OPTIONS] = 1;
        f[MSS..BLOCKS].copy_from_slice(&[syn, 1460 * syn, syn, 7 * syn, syn]);
        f[TIME..].copy_from_slice(&[1, 123456, 654321]);
        f[LEN] = 20 + options_len(&f) as u32;
        let repr = TcpRepr {
            src_port: 1234, dst_port: 80, control: if syn == 1 { TcpControl::Syn } else { TcpControl::None },
            seq_number: TcpSeqNumber(7_000_000), ack_number: (syn == 0).then_some(TcpSeqNumber(8_000_000)), window_len: 64240,
            window_scale: (syn == 1).then_some(7), max_seg_size: (syn == 1).then_some(1460), sack_permitted: syn == 1,
            sack_ranges: [None; 3], timestamp: Some(TcpTimestampRepr::new(123456, 654321)), payload: &payload,
        };
        let mut segment = vec![0; f[LEN] as usize + len];
        ours.emit(false, &pair, &f, &payload, len, &mut segment);
        // Ours has longer options.
        let (room, mut buffer) = (repr.buffer_len(), segment.clone());
        println!("{:24} {:8.1} {:8.1}", format!("TCP parse, {name}"),
            time(50_000, || { black_box(black_box(&ours).parse(false, black_box(&pair), black_box(&segment))); }),
            time(50_000, || {
                let packet = TcpPacket::new_unchecked(black_box(&segment[..]));
                let _ = black_box(TcpRepr::parse(&packet, black_box(&source), black_box(&destination), &caps));
            }));
        println!("{:24} {:8.1} {:8.1}", format!("TCP emit, {name}"),
            time(50_000, || {
                black_box(&ours).emit(false, black_box(&pair), black_box(&f), black_box(&payload), len, black_box(&mut buffer));
            }),
            time(50_000, || {
                let mut packet = TcpPacket::new_unchecked(black_box(&mut buffer[..room]));
                black_box(&repr).emit(&mut packet, black_box(&source), black_box(&destination), &caps);
            }));
    }
}
