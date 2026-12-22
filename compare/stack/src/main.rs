// SPDX-License-Identifier: MIT

//! The numbers to match: smoltcp's whole stack, with two hosts joined in memory on one core.
//! `cargo run --release`, and with RATTLE_SO it also runs ours (`tools/compare.sh stack`), whose hosts are in
//! `../rattle/src/stack.rt`. All checksums are computed and checked. The clock is virtual, so no time is spent
//! waiting or reading it, and a time here is the work of both hosts.

use smoltcp::iface::{Config, Interface, SocketHandle, SocketSet};
use smoltcp::phy::{Device, DeviceCapabilities, Medium, RxToken, TxToken};
use smoltcp::socket::{tcp, udp};
use smoltcp::time::Instant;
use smoltcp::wire::{HardwareAddress, IpAddress, IpCidr};
use std::ffi::{CString, c_char, c_int, c_void};
use std::hint::black_box;
use std::mem::transmute;
use std::time::Instant as Clock;

/// Packets on their way in one direction, in buffers that are made once.
struct Wire {
    packets: Vec<Vec<u8>>,
    lens: Vec<usize>,
    first: usize,
    count: usize,
}

impl Wire {
    fn new(mtu: usize, slots: usize) -> Self {
        Wire { packets: vec![vec![0; mtu]; slots], lens: vec![0; slots], first: 0, count: 0 }
    }
}

struct Port<'a> {
    from: &'a mut Wire,
    to: &'a mut Wire,
    mtu: usize,
}

struct Rx<'a>(&'a mut Wire);
struct Tx<'a>(&'a mut Wire);

impl RxToken for Rx<'_> {
    fn consume<R, F: FnOnce(&[u8]) -> R>(self, read: F) -> R {
        let at = self.0.first;
        let result = read(&self.0.packets[at][..self.0.lens[at]]);
        self.0.first = (at + 1) % self.0.packets.len();
        self.0.count -= 1;
        result
    }
}

impl TxToken for Tx<'_> {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(self, len: usize, write: F) -> R {
        let at = (self.0.first + self.0.count) % self.0.packets.len();
        self.0.lens[at] = len;
        self.0.count += 1;
        write(&mut self.0.packets[at][..len])
    }
}

impl Device for Port<'_> {
    type RxToken<'b> = Rx<'b> where Self: 'b;
    type TxToken<'b> = Tx<'b> where Self: 'b;

    fn receive(&mut self, _: Instant) -> Option<(Rx<'_>, Tx<'_>)> {
        (self.from.count > 0 && self.to.count < self.to.packets.len()).then_some((Rx(self.from), Tx(self.to)))
    }
    fn transmit(&mut self, _: Instant) -> Option<Tx<'_>> {
        (self.to.count < self.to.packets.len()).then_some(Tx(self.to))
    }
    fn capabilities(&self) -> DeviceCapabilities {
        let mut caps = DeviceCapabilities::default();
        caps.medium = Medium::Ip;
        caps.max_transmission_unit = self.mtu;
        caps
    }
}

/// Two hosts with a socket each. Host 0 is the client.
struct Pair {
    wires: [Wire; 2],
    hosts: [(Interface, SocketSet<'static>, SocketHandle); 2],
    mtu: usize,
    now: i64,
}

impl Pair {
    fn new(v6: bool, mtu: usize, mut socket: impl FnMut(&mut SocketSet<'static>) -> SocketHandle) -> Self {
        let mut wires = [Wire::new(mtu, 256), Wire::new(mtu, 256)];
        let hosts = [0, 1].map(|side| {
            let [a, b] = &mut wires;
            let mut iface = Interface::new(Config::new(HardwareAddress::Ip), &mut Port { from: a, to: b, mtu }, Instant::ZERO);
            iface.update_ip_addrs(|all| all.push(IpCidr::new(address(v6, side), if v6 { 64 } else { 24 })).unwrap());
            let mut sockets = SocketSet::new(vec![]);
            let handle = socket(&mut sockets);
            (iface, sockets, handle)
        });
        Pair { wires, hosts, mtu, now: 0 }
    }

    fn poll(&mut self, side: usize) {
        self.now += 1;
        let [a, b] = &mut self.wires;
        let (from, to) = if side == 0 { (a, b) } else { (b, a) };
        let (iface, sockets, _) = &mut self.hosts[side];
        iface.poll(Instant::from_micros(self.now), &mut Port { from, to, mtu: self.mtu }, sockets);
    }

    fn tcp(&mut self, side: usize) -> &mut tcp::Socket<'static> {
        let (_, sockets, handle) = &mut self.hosts[side];
        sockets.get_mut(*handle)
    }

    fn udp(&mut self, side: usize) -> &mut udp::Socket<'static> {
        let (_, sockets, handle) = &mut self.hosts[side];
        sockets.get_mut(*handle)
    }
}

fn address(v6: bool, side: usize) -> IpAddress {
    if v6 { IpAddress::v6(0xfd00, 0, 0, 0, 0, 0, 0, side as u16 + 1) } else { IpAddress::v4(10, 0, 0, side as u8 + 1) }
}

fn connected(v6: bool, mtu: usize, buffer: usize) -> Pair {
    let mut pair = Pair::new(v6, mtu, |sockets| {
        let [rx, tx] = [0, 0].map(|_| tcp::SocketBuffer::new(vec![0; buffer]));
        let mut socket = tcp::Socket::new(rx, tx);
        socket.set_nagle_enabled(false);
        sockets.add(socket)
    });
    pair.tcp(1).listen(80).unwrap();
    let (iface, sockets, handle) = &mut pair.hosts[0];
    sockets.get_mut::<tcp::Socket>(*handle).connect(iface.context(), (address(v6, 1), 80), 50_000).unwrap();
    while !(pair.tcp(0).may_send() && pair.tcp(1).may_send()) {
        pair.poll(0);
        pair.poll(1);
    }
    pair
}

/// Two connected hosts, of either stack.
trait Hosts {
    fn poll(&mut self, side: usize);
    /// Takes as much of `text` as there is room for.
    fn write(&mut self, side: usize, text: &[u8]);
    fn read(&mut self, side: usize, out: &mut [u8]) -> usize;
}

impl Hosts for Pair {
    #[inline(always)]
    fn poll(&mut self, side: usize) {
        Pair::poll(self, side)
    }
    #[inline(always)]
    fn write(&mut self, side: usize, text: &[u8]) {
        self.tcp(side).send_slice(text).unwrap();
    }
    #[inline(always)]
    fn read(&mut self, side: usize, out: &mut [u8]) -> usize {
        self.tcp(side).recv_slice(out).unwrap()
    }
}

type World = [u64; 1200];

#[derive(Clone, Copy)]
struct Calls {
    open: unsafe extern "C" fn(*mut World, *mut u8, bool, usize, usize),
    poll: unsafe extern "C" fn(*mut World, usize),
    write: unsafe extern "C" fn(*mut World, usize, *const u8, usize) -> usize,
    read: unsafe extern "C" fn(*mut World, usize, *mut u8, usize) -> usize,
    is_open: unsafe extern "C" fn(*const World) -> bool,
}

unsafe extern "C" {
    fn dlopen(path: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(library: *mut c_void, name: *const c_char) -> *mut c_void;
}

impl Calls {
    fn load() -> Option<Calls> {
        let path = CString::new(std::env::var("RATTLE_SO").ok()?).unwrap();
        let library = unsafe { dlopen(path.as_ptr(), 2) };
        assert!(!library.is_null(), "RATTLE_SO can't be loaded");
        let find = |name: &str| {
            let function = unsafe { dlsym(library, CString::new(name).unwrap().as_ptr()) };
            assert!(!function.is_null(), "no {name}");
            function
        };
        unsafe {
            let size: unsafe extern "C" fn() -> usize =
                transmute::<*mut c_void, unsafe extern "C" fn() -> usize>(find("rattle_stack_size"));
            assert!(size() <= size_of::<World>(), "a world has {} bytes", size());
            Some(Calls {
                open: transmute(find("rattle_stack_open")),
                poll: transmute(find("rattle_stack_poll")),
                write: transmute(find("rattle_stack_write")),
                read: transmute(find("rattle_stack_read")),
                is_open: transmute(find("rattle_stack_is_open")),
            })
        }
    }
}

struct Ours {
    calls: Calls,
    world: Box<World>,
    /// What `world` points into.
    memory: Vec<u8>,
}

impl Ours {
    fn connected(calls: Calls, v6: bool, mtu: usize, buffer: usize) -> Ours {
        let mut ours = Ours { calls, world: Box::new([0; 1200]), memory: vec![0; 512 * (mtu + 63) + 4 * buffer + 64] };
        let start = ours.memory.as_ptr().align_offset(64);
        unsafe { (calls.open)(&mut *ours.world, ours.memory.as_mut_ptr().add(start), v6, mtu, buffer) };
        for _ in 0..4 {
            ours.poll(0);
            ours.poll(1);
        }
        assert!(unsafe { (calls.is_open)(&*ours.world) });
        ours
    }
}

impl Hosts for Ours {
    #[inline(always)]
    fn poll(&mut self, side: usize) {
        unsafe { (self.calls.poll)(&mut *self.world, side) }
    }
    #[inline(always)]
    fn write(&mut self, side: usize, text: &[u8]) {
        unsafe { (self.calls.write)(&mut *self.world, side, text.as_ptr(), text.len()) };
    }
    #[inline(always)]
    fn read(&mut self, side: usize, out: &mut [u8]) -> usize {
        unsafe { (self.calls.read)(&mut *self.world, side, out.as_mut_ptr(), out.len()) }
    }
}

/// Gbit/s from one application's buffer to the other's.
fn bulk(mut pair: impl Hosts, buffer: usize) -> f64 {
    let data: Vec<u8> = (0..buffer).map(|i| (i * 31 >> 3) as u8).collect();
    let mut into = vec![0; buffer];
    let mut run = |total: usize| {
        let mut got = 0;
        let start = Clock::now();
        while got < total {
            pair.write(0, &data);
            pair.poll(0);
            pair.poll(1);
            got += pair.read(1, &mut into);
            black_box(&into);
            pair.poll(1);
        }
        got as f64 * 8.0 / start.elapsed().as_nanos() as f64
    };
    run(50_000_000);
    run(200_000_000)
}

/// The time of every round trip in ns, in order: a request to the other application, and its reply.
fn round_trips(mut trip: impl FnMut()) -> (f64, f64) {
    (0..20_000).for_each(|_| trip());
    let mut times: Vec<u64> = (0..100_000)
        .map(|_| {
            let start = Clock::now();
            trip();
            start.elapsed().as_nanos() as u64
        })
        .collect();
    times.sort();
    (times[times.len() / 2] as f64, times[times.len() * 99 / 100] as f64)
}

fn tcp_trips(mut pair: impl Hosts, len: usize) -> (f64, f64) {
    let mut bytes = vec![7; len];
    round_trips(|| {
        for side in [0, 1] {
            pair.write(side, &bytes);
            pair.poll(side);
            pair.poll(1 - side);
            assert_eq!(pair.read(1 - side, &mut bytes), len);
        }
    })
}

fn udp_pair(v6: bool) -> Pair {
    let mut pair = Pair::new(v6, 1500, |sockets| {
        let [rx, tx] = [0, 0].map(|_| udp::PacketBuffer::new(vec![udp::PacketMetadata::EMPTY; 256], vec![0; 1 << 20]));
        sockets.add(udp::Socket::new(rx, tx))
    });
    (0..2).for_each(|side| pair.udp(side).bind(1000 + side as u16).unwrap());
    pair
}

fn udp_trips(v6: bool, len: usize) -> (f64, f64) {
    let mut pair = udp_pair(v6);
    let mut bytes = vec![7; len];
    round_trips(|| {
        for side in [0, 1] {
            pair.udp(side).send_slice(&bytes, (address(v6, 1 - side), 1001 - side as u16)).unwrap();
            pair.poll(side);
            pair.poll(1 - side);
            assert_eq!(pair.udp(1 - side).recv_slice(&mut bytes).unwrap().0, len);
        }
    })
}

/// Millions of datagrams a second from one application to the other, in batches of 64.
fn udp_rate(v6: bool, len: usize) -> f64 {
    let mut pair = udp_pair(v6);
    let mut bytes = vec![7; len];
    let mut run = || {
        let start = Clock::now();
        for _ in 0..5_000 {
            for _ in 0..64 {
                pair.udp(0).send_slice(&bytes, (address(v6, 1), 1001)).unwrap();
            }
            pair.poll(0);
            pair.poll(1);
            for _ in 0..64 {
                assert_eq!(pair.udp(1).recv_slice(&mut bytes).unwrap().0, len);
            }
        }
        320_000.0 * 1e3 / start.elapsed().as_nanos() as f64
    };
    (0..8).map(|_| run()).fold(0.0, f64::max)
}

const ROUNDS: usize = 11;

/// The best and the median of the rounds.
fn sum_up(mut all: Vec<f64>, is_rate: bool) -> String {
    all.sort_by(f64::total_cmp);
    if is_rate {
        all.reverse();
    }
    format!("{:7.1} {:7.1}", all[0], all[all.len() / 2])
}

/// Runs both stacks in turn, so that noise on the machine hits both.
fn compare(name: String, is_rate: bool, mut smoltcp: impl FnMut() -> f64, mut ours: impl FnMut() -> Option<f64>) {
    let (mut theirs, mut own) = (vec![], vec![]);
    for _ in 0..ROUNDS {
        theirs.push(smoltcp());
        own.extend(ours());
    }
    let own = if own.is_empty() { String::new() } else { sum_up(own, is_rate) };
    println!("{name:42} {} {own}", sum_up(theirs, is_rate));
}

fn main() {
    let calls = Calls::load();
    println!("{:42} {:>15} {:>15}   best and median of {ROUNDS} rounds", "", "smoltcp 0.14.0", if calls.is_some() { "ours" } else { "" });
    for v6 in [false, true] {
        let ip = if v6 { "IPv6" } else { "IPv4" };
        for (mtu, buffer) in [(1500, 65536), (1500, 1 << 20), (9000, 1 << 20), (65535, 1 << 20)] {
            compare(format!("{ip} TCP, MTU {mtu:5}, {:4} KiB, Gbit/s", buffer >> 10), true,
                || bulk(connected(v6, mtu, buffer), buffer),
                || calls.map(|c| bulk(Ours::connected(c, v6, mtu, buffer), buffer)));
        }
        for len in [1, 64, 1024] {
            compare(format!("{ip} TCP round trip, {len:4} bytes, median ns"), false,
                || tcp_trips(connected(v6, 1500, 65536), len).0,
                || calls.map(|c| tcp_trips(Ours::connected(c, v6, 1500, 65536), len).0));
        }
        for len in [18, 1024] {
            compare(format!("{ip} UDP round trip, {len:4} bytes, median ns"), false, || udp_trips(v6, len).0, || None);
            compare(format!("{ip} UDP one way, {len:4} bytes, million/s"), true, || udp_rate(v6, len), || None);
        }
    }
}
