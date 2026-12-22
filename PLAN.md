# rattle-network: plan

A formally verified, high-performance TCP/UDP stack for IPv4 and IPv6 written in
[Rattle](https://github.com/anthropics/rattle). Think of smoltcp's scope, with two differences:
- **Proved correct:** every packet path is proved, down to the x86 executable, to match a small
  RFC-derived specification.
- **Built for throughput:** zero-copy, batched, allocation-free on the hot path, and written in loops
  that the compiler vectorizes.

## Status

As of 22 December 2026. "Proved" means that a full `bazel build` accepts it, with no axioms or unproved parts.

| Part | State |
|---|---|
| `wire/`: checksum, IPv4, IPv6, UDP and TCP headers | Proved, and tested against smoltcp 0.14.0 |
| `tcp/`: sequence numbers, send buffer, receive buffer with reassembly, connection states | Proved, and tested against smoltcp 0.14.0 |
| `tcp/`: timers and retransmission, congestion control (NewReno) | Proved, and tested in smoltcp's scenarios and over a simulated network with loss |
| `tcp/`: `endpoint`, the step that joins it all | Proved, up to two endpoints and a lossy network between them. Tested in smoltcp's scenarios, and against itself and smoltcp over a simulated network |
| UDP sockets, IP fragments, ARP, ICMP, neighbor discovery, Ethernet, the interface, drivers | Not started |
| The goal: bandwidth, round trips and packet rate no worse than smoltcp's | TCP segments in memory: `compare/stack` runs `endpoint` with small IP and TCP glue next to smoltcp's whole stack, and it is no slower but for some noise at the largest packets. UDP and a whole stack are still to come |

## 1. What Rattle gives us, and what it doesn't

Facts from the Rattle repo (December 2026 research preview) that shape this plan:

| Fact | Consequence for us |
|---|---|
| Rattle only targets x86-64 Linux user processes. | The stack runs as a Linux user process on a TAP device or raw packet socket. That is fine for a network library. |
| `#![total]` code is proved to terminate and never panic, but it cannot do IO. | The design is **sans-IO**: a total, pure core, plus a thin IO driver that is not total. |
| Proofs are about MIR. The backend theorem carries them to the executable **only without foreign code**. | The verified core and its drivers stay pure Rattle. The C export layer is a separate, unverified binary. |
| `os::linux` already wraps `socket`, `bind`, `sendto`, `recvfrom`, `ioctl`, `epoll_*` and `poll`. It **lacks `mmap` and `io_uring`.** | TAP and `AF_PACKET` work today. Kernel-bypass fast paths (AF_XDP, `PACKET_MMAP`) need `mmap`, which means either a foreign-function axiom or adding the wrapper to Rattle's generated syscall table. |
| `Simd<T, N>` lanes need no proofs, and `asm fn` is verified against its contract. | SIMD by hand is there if we need it. The checksum didn't: at O3 its plain loop is as fast as our SIMD version was. |
| The `zlib` example proves an optimised implementation equal to a ~500-line reference twin. | We use the same pattern: **a reference spec, then a fast implementation proved equal to it**. |
| There is no package manager, the build uses Bazel, and Anthropic publishes no compiler binary. | Anyone can bootstrap it from upstream's source. For convenience, our fork's CI does so (4 h on a standard GitHub runner) and publishes the result. We need nothing else from the fork. |
| The proofs trust Rattle's models of x86 and of Linux 6.18. | We test on Linux 6.18 or later and document this in our threat model. |

## 2. Architecture

```
  apps ───▶ api/      TCP and UDP sockets                                     total, proved
            core/     Interface::poll(now, rx) → (tx batch, events); ARP,     total, proved,
                      ICMP, neighbor discovery, UDP; fixed pools              no allocation
            tcp/      sequence numbers, buffers, states, timers, congestion   total, proved
            wire/     reading and writing headers in &[u8]                    total, proved
  Linux ◀── drivers/  TAP, AF_PACKET, (later) AF_XDP; the epoll loop          unconfined, thin
            ffi/      C ABI exports, so C and Rust can embed the stack        unproved
```

`wire/` and `tcp/` exist. Each crate has its own `specs/` (what is claimed, from the RFCs: review these), `lemmas/`,
`src/` and `proofs/`. `compare/` tests and times them against smoltcp, and is no part of the stack.

Design rules:
- **The core never calls the OS.** Time, randomness (ISNs, ephemeral ports) and frames are passed in.
  That keeps the core total and deterministic, so it can be replayed in tests.
- **No allocation per packet.** Socket buffers are ring buffers sized at socket creation.
  Connections live in a fixed-capacity slab, so running out is a `Result` and never an abort.
- **Batching everywhere.** `poll` takes a slice of RX frames and fills a slice of TX frames,
  so one syscall moves many packets (`recvmmsg`/`sendmmsg`, then AF_XDP rings).

## 3. What we prove

Proofs only mean something if the spec is right, so specs stay small, follow the RFCs closely, and are tested against real traffic (§5).

| # | Property | Where |
|---|---|---|
| P1 | Every parser is total and never panics, for every input. Every out-of-range access is ruled out. | `wire/` (mostly from borrow checking and bounds obligations) |
| P2 | `parse(emit(h)) == h`, and `emit` produces canonical bytes. Parsing rejects exactly what the spec rejects. | `wire/` against `wire/specs` |
| P3 | The fast checksum equals the RFC 1071 reference. Incremental update (RFC 1624) is only needed for forwarding, and isn't planned yet. | `wire/checksum` |
| P4 | Sequence-number arithmetic modulo 2³² is correct (RFC 9293 §3.4 comparisons). | `tcp/seq` |
| P5 | The TCP engine **refines** the RFC 9293 event-processing spec: every transition the fast engine makes is one the spec allows. | `tcp/` against `tcp/specs` |
| P6 | **Stream safety:** bytes delivered to the application are exactly a prefix of the peer's in-order stream. No duplication, no reordering, no gaps. | `tcp/` and `api/` |
| P7 | The receive window is never exceeded, and no buffer overflows or leaks a connection slot. | `tcp/`, `core/` |
| P8 | UDP delivers a datagram whole or not at all, and only to the bound socket. | `udp/`, `api/` |
| P9 | `poll` is total, with work bounded by the batch size. Liveness: timers fire, and RTO backoff is bounded. | `core/` |

We do not try to prove performance, timing or side channels (Rattle makes no claims there), or congestion-control fairness.

## 4. Milestones

Each milestone ends with green proofs **and** green interop tests.

| M | Deliverable | Done when |
|---|---|---|
| **M0** | Toolchain and repo: pinned Rattle, Bazel module, CI, a "hello" crate proved and run, a TAP test harness using Linux network namespaces | `bazel test //...` passes in CI |
| **M1** (part done, see Status) | `wire/`: Ethernet II, ARP, IPv4 (options parsed but not acted on), IPv6 (the fixed header; extension headers not walked), ICMP and ICMPv6 echo, neighbor discovery (RFC 4861), UDP, the TCP header and options (MSS, window scale, SACK-permitted, timestamps), checksum | P1–P3 proved. Round-trips over a pcap corpus pass. Fuzzed differentially against smoltcp's parsers. |
| **M2** | `core/` with ARP and ICMP, neighbor discovery and ICMPv6, plus the TAP driver | `ping` from the Linux host to our stack succeeds over IPv4 and IPv6 |
| **M2b** | Routes, a default gateway and several addresses per interface | Our stack reaches a host behind a router. Proved: the longest matching route is taken |
| **M3** | UDP and `api::UdpSocket` | A UDP echo server answers `nc -u`. P8 proved. |
| **M4** (started, before M2 and M3) | TCP part 1: the RFC 9293 state machine, handshake, data transfer, FIN/RST, retransmission, RTO (RFC 6298) | `curl` gets a page from our HTTP demo. packetdrill basics pass. P4–P7 proved. |
| **M4b** | IP fragments. IPv4: reassemble what arrives (RFC 791, 815) in a fixed number of buffers with a time limit, and split UDP datagrams that don't fit. IPv6: the same with its fragment header (RFC 8200). Overlapping fragments are dropped (RFC 5722, and the same for IPv4). TCP never needs to send any. Until then, the interface drops fragments | Proved: a datagram is delivered only if it is whole, and its bytes are the fragments' bytes at their offsets. A 4000-byte `ping` works at MTU 1500 |
| **M5** | TCP part 2: window scaling, timestamps, SACK, NewReno (RFC 5681/6582), delayed ACK, Nagle, keepalive, TIME_WAIT | 30 s of `iperf3` with 1 % injected loss (`tc netem`) delivers correct data. P5 extended. |
| **M6** | Performance: `recvmmsg`/`sendmmsg` batching, AF_XDP driver (needs `mmap`), CUBIC | Beats smoltcp on throughput, packets per second and p99 latency. Approaches the Linux kernel stack on one core. |
| **M7** | `ffi/` C ABI and a Rust wrapper crate, API docs, threat model | An example C program and an example Rust program each embed the stack |
| **M8** | DHCPv4, DNS, SLAAC, ICMP and raw sockets, multicast | Each works against its usual Linux counterpart |

### Features, against smoltcp 0.14.0

| Feature of smoltcp | Here |
|---|---|
| TCP and UDP over IPv4 and IPv6, window scaling, delayed ACKs, Nagle, keep-alive, probes, Reno | M3 to M5, most of TCP's parts proved |
| CUBIC | M6 |
| Ethernet, ARP with a cache, neighbor discovery, echo replies, ICMP errors | M2 |
| IP fragments | M4b |
| Routes and a default gateway, several addresses | M2b: needed to leave the local network |
| DHCPv4, DNS, IPv6 autoconfiguration (SLAAC) | M8: needed for a host that configures itself |
| ICMP and raw sockets, multicast (IGMP, MLD), mDNS, IPv6 extension headers | M8 |
| IEEE 802.15.4, 6LoWPAN, RPL (low-power radio), IPsec headers | Not planned |
| Bare-metal and other processors than x86-64 | Impossible with Rattle today |

Planned here, and not in smoltcp: SACK, TCP timestamps, silly window avoidance, batches of packets, and the proofs.

## 5. Test strategy

Proofs cover the implementation against the spec. Tests cover the spec against reality.

1. **Rattle `#[test]`s:** unit tests and RFC worked examples, such as the checksum examples in RFC 1071.
2. **Spec conformance against real traffic:** replay pcap corpora (our own captures between
   Linux hosts) through the specs and the code, and check both accept and decode identically.
3. **Interop in Linux network namespaces:** one namespace holds our stack on a TAP device, the other
   the real Linux stack. We run `ping`, `nc`, `curl`, `iperf3` and `wrk`, with `tc netem` for loss, reorder,
   duplication and delay.
4. **packetdrill (GPL-2, run as an external tool only):** scripted TCP edge cases, using scripts we write ourselves.
5. **Differential fuzzing against smoltcp (0BSD):** feed both the same frames and compare the parse results and responses.
6. **Benchmarks:** `tools/compare.sh` times each layer against smoltcp, and `compare/stack` times smoltcp's whole
   stack: two hosts joined in memory. Ours goes in there next to it. The same test varies up to 2x between runs on the
   development machine, so both have to run in turn, in one program. Then TAP, against Linux too.
7. **smoltcp's own tests:** its 697 tests call its Rust API, so they can't run on ours. Port the scenarios worth
   having, mainly the 204 in `socket/tcp.rs`, and `tests/netsim.rs` (loss and delay). Its fuzz corpus is in use.

## 6. Risks and open questions

| Risk | Mitigation |
|---|---|
| Solved: bootstrapping the compiler | The fork's CI built it in 4 h, and its last two stages matched byte for byte. A weekly job that follows upstream and rebuilds is written, and starts once `ci` is the fork's default branch. Rerun the proofs before moving to a new compiler. |
| Rattle is unmaintained, with known holes in the front end and AnTT | Pin one commit and keep the stack's specs small and reviewable. Keep a "known Rattle issues" list. Interop tests guard against miscompilation. |
| Proof effort for TCP is large | Prove P1–P4 first (cheap, high value). Develop TCP in the Rust dialect, which gets automatic safety proofs, and then tighten it to full contracts module by module. |
| `mmap` is missing, which blocks AF_XDP | Phase 1 uses TAP and AF_PACKET. Phase 2 either adds `mmap` to Rattle's generated syscall wrappers (upstream, or in a patched copy), or uses one documented foreign axiom. |
| A spec bug means we prove the wrong thing | Specs are written straight from the RFCs, kept short, reviewed line by line, and tested against real traffic (§5.2). |
| Licensing | rattle-network is MIT. Rattle (a build dependency, and its std is linked in) is Apache-2.0, which is compatible. smoltcp (0BSD) and packetdrill are used only as test tools. `compare/` copies one private smoltcp function in order to time it. |

## 7. Design: the TCP state machine (M4)

All of it is written and proved, and `endpoint` has the step. The
wire formats that it needs are done: the TCP header with its options, and the checksum over an IPv4 or IPv6 pseudo-header.

**IP versions.** The state machine never looks at an address. It gets segments that `wire::tcp::parse` accepted, and
connections are found by a key that holds `pseudo::Addresses` and the ports. IPv4 and IPv6 differ in that key, in the
checksum, and in the MSS (RFC 9293, 3.7.1).

**Pure steps.** `endpoint` has a call for each event: `arrives` for a segment, `write`, `read`, `close` and `abort` for the
application, and `next`, which gives one segment to send at a time until there is none. `deadline` says when to ask
again. None does IO, and they get the time, the initial sequence number and the rings as arguments.

**States.** The eleven of RFC 9293, 3.3.2: LISTEN, SYN-SENT, SYN-RECEIVED, ESTABLISHED, FIN-WAIT-1, FIN-WAIT-2,
CLOSE-WAIT, CLOSING, LAST-ACK, TIME-WAIT, and CLOSED, which is the free slot. LISTEN is a type of its own, since it
has no peer and no sequence numbers. The others share one record: SND.UNA, SND.NXT, SND.WND, SND.WL1, RCV.NXT, RCV.WND
and what the options agreed on. SND.WL2, ISS and IRS are only in the spec, since they never make a difference.

**Modules**, all in the crate `tcp/`, with one spec file each.

| Module | What it has | What gets proved |
|---|---|---|
| `seq` (done) | `is_acceptable`, `part` (what a receiver takes of a segment's text) and `acked` (what an ACK newly covers) | P4: for positions in the unbounded stream that are at most 2^31 apart, and at most 2^32 in flight. `is_acceptable` is the table of 3.10.7.4 |
| `state` (done) | The step for segments: RST, SYN, ACK and FIN, with the challenge ACKs of RFC 5961, and the user's open, close and abort | P5: each step is one that the spec's relation allows. No state is left by an edge that 3.3.2 lacks, but for resets |
| `ring` (done) | Copies to and from the caller's ring of bytes, for `send` and `receive` | Each byte lands where a read finds it, and no other changes |
| `send` (done) | The send buffer, and what an ACK frees, by `seq::acked`. The caller says how much to send next | SND.UNA ≤ SND.NXT, both inside the buffer. Every segment carries the application's bytes for its sequence numbers |
| `receive` (done) | The receive buffer and reassembly, with a fixed number of gaps. `seq::part` says what to copy and where | P6: what the application gets is a prefix of the peer's stream (`gets-prefix`). P7: nothing is stored beyond the window, whose end never moves back |
| `timer` (done) | RTO (RFC 6298), zero-window probes, delayed ACKs, TIME-WAIT, keep-alive, the user timeout, and a limit on challenge ACKs | P9: while anything is in flight, or waits for a window, a timer runs and expires within a minute (`kept` in `tcp/lemmas/Timer.antt`). RTO stays between its bounds, and no text waits 500 ms for its ACK |
| `congestion` (done) | Slow start, congestion avoidance, fast retransmit and NewReno's fast recovery, or none of its limits. What to send again after a timeout | Each rule of RFC 5681 and 6582 as they give it. It never widens what the peer's window allows, and cwnd is never less than one segment |
| `endpoint` (done) | The steps, which call the others: what to send and when, silly windows and Nagle's algorithm, duplicate ACKs, timestamps and PAWS | `Sound` in `tcp/specs/Endpoint.antt` ties the parts' numbers together and holds after every step. P5, P6, P7 and P9 for a whole endpoint, and `delivered` in `tcp/lemmas/Network.antt` for two of them |

**The spec.** `tcp/specs` has a relation for the step, since the RFC leaves choices open (when to acknowledge, how much to send). It
follows 3.10 section by section, so that it can be read next to the RFC, and works on the unbounded stream and
positions in ℕ, as `tcp/specs/Seq.antt` does. An invariant ties each 32-bit field to its position. The wrap-around is
then only in `seq` and in that invariant.

**P6 has two halves.** The first is for one endpoint: if the segments that it accepts carry bytes of one stream, it
delivers a prefix of that stream. The second joins two endpoints and a network that may lose, repeat, reorder and
delay segments. It needs an assumption, which goes into its statement: no segment lives longer than it takes the
sequence numbers to come around (RFC 9293, 3.4.3; RFC 7323's PAWS makes that realistic at high speeds). Both are proved:
the second is `Correct` in `tcp/specs/Network.antt`, where that assumption is `IsRecent`. It says nothing of progress.

**Order.** `receive`, `send`, `state`, `timer`, and then `step`. The first two are functions with contracts like those
of `wire/` and need no state machine. Each is also tested against smoltcp's
scenarios (§5.7) before the next starts.

**Decided by the wire layer already.** Malformed options reach the state machine as `options: None`, and it resets
the connection (MUST-7). It ignores MSS, window scale and SACK-permitted without SYN, and caps a window scale at 14.

**Also decided.** We send no data on a SYN, and neither keep nor acknowledge what a peer sends on one, so it sends
that again. `receive` keeps four gaps, as smoltcp does. Urgent data is ordinary data, and the urgent pointer is ignored.

**Where `state` had to choose.** `tcp/specs/State.antt` has a rule for each case, and these are not the RFC's only way:
- Malformed options reset a connection only at exactly RCV.NXT, like a RST. Elsewhere in the window they get a challenge ACK.
- A SYN in SYN-RECEIVED gets a challenge ACK, and never sends a passive connection back to LISTEN.
- A FIN outside of the window waits, by the table of 3.10.7.4. smoltcp and Linux take one at a full window.
- An ACK older than SND.UNA changes no window but moves SND.WL1, which could otherwise fall 2^31 behind.
- A FIN behind a gap isn't remembered, so the peer sends it again. smoltcp does the same.

**Where `timer` and `congestion` had to choose.**
- Times are microseconds in 64 bits. Milliseconds would make every round trip in a data center 0.
- RTO is 1 s to 60 s, like smoltcp's. The minimum is a setting, as Linux has 200 ms.
- SND.NXT never moves back. A fast retransmit sends one segment from SND.UNA. After a timeout, `congestion` goes through
  the flight once more from SND.UNA, as cwnd allows, and what the peer acknowledges meanwhile is skipped.
- A window of 0 is probed on the persist timer also while something is in flight.
- The user timeout counts from the peer's last progress, or its last answer to a probe. An idle connection has none.
- Limited transmit (RFC 3042), SACK and undoing a spurious timeout are still missing.

**Where `endpoint` had to choose.**
- `next` settles the timers, so `deadline` holds once `next` has given `None`.
- Nagle's algorithm is a setting. A segment also goes out if it fills half of the peer's largest window.
- The window's edge never moves back but by rounding: with window scaling a header can't say the last few bytes.
- A segment without the agreed timestamps is dropped, but for a RST. An old one gets an ACK, at most one a second.
- TS.Recent also comes from a segment that ends at Last.ACK.sent, so that a segment sent again has its time echoed.
- What waits behind a gap is forgotten when a FIN arrives, since nothing can come after that.
- A fast retransmit stays inside the peer's window, which smoltcp's doesn't.

**The goal** is smoltcp's bandwidth, round-trip time and packet rate in `compare/stack`, or better. So the data path
copies a byte at most twice from application to application on each side, and allocates nothing.
