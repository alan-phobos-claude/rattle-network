# rattle-network: plan

A formally verified, high-performance IPv4 TCP/UDP stack written in
[Rattle](https://github.com/anthropics/rattle). Think of smoltcp's scope, with two differences:
- **Proved correct:** every packet path is proved, down to the x86 executable, to match a small
  RFC-derived specification.
- **Built for throughput:** zero-copy, batched, allocation-free on the hot path, with SIMD where it pays.

## 1. What Rattle gives us, and what it doesn't

Facts from the Rattle repo (December 2026 research preview) that shape this plan:

| Fact | Consequence for us |
|---|---|
| Rattle only targets x86-64 Linux user processes. | The stack runs as a Linux user process on a TAP device or raw packet socket. That is fine for a network library. |
| `#![total]` code is proved to terminate and never panic, but it cannot do IO. | The design is **sans-IO**: a total, pure core, plus a thin IO driver that is not total. |
| Proofs are about MIR. The backend theorem carries them to the executable **only without foreign code**. | The verified core and its drivers stay pure Rattle. The C export layer is a separate, unverified binary. |
| `os::linux` already wraps `socket`, `bind`, `sendto`, `recvfrom`, `ioctl`, `epoll_*` and `poll`. It **lacks `mmap` and `io_uring`.** | TAP and `AF_PACKET` work today. Kernel-bypass fast paths (AF_XDP, `PACKET_MMAP`) need `mmap`, which means either a foreign-function axiom or adding the wrapper to Rattle's generated syscall table. |
| `Simd<T, N>` lanes need no proofs, and `asm fn` is verified against its contract. | Checksums and copies can be vectorised without giving up the proof. |
| The `zlib` example proves an optimised implementation equal to a ~500-line reference twin. | We use the same pattern: **a reference spec, then a fast implementation proved equal to it**. |
| There is no package manager, the build uses Bazel, and bootstrapping the compiler takes 4–6 h and **32 GiB of RAM**. | We pin a Rattle commit as a Bazel dependency. We need a ≥32 GiB build machine once, then cache the `rattle` binary (see §6). |
| The proofs trust Rattle's models of x86 and of Linux 6.18. | We test on Linux 6.18 or later and document this in our threat model. |

## 2. Architecture

```
            ┌───────────────────────────────────────────────────────┐
  apps ───▶ │ api/       sockets-like API (TcpSocket, UdpSocket),    │ total
            │            proved: byte-stream and datagram semantics  │
            ├───────────────────────────────────────────────────────┤
            │ core/      sans-IO engine: Interface::poll(now, rx) →  │ total, no alloc
            │            (tx batch, events); fixed pools; timers     │ on the hot path
            │  ├ tcp/    state machine, reassembly, retransmit, RTO, │
            │  │         congestion control (NewReno, then CUBIC)    │
            │  ├ udp/ icmp/ arp/ ipv4/                               │
            │  └ wire/   zero-copy parse/emit views over &[u8]       │
            ├───────────────────────────────────────────────────────┤
            │ spec/      slow reference twins + AnTT specs from RFCs │ the source of truth
            ├───────────────────────────────────────────────────────┤
  Linux ◀── │ drivers/   tap, af_packet, (later) af_xdp; epoll loop  │ unconfined, thin
            └───────────────────────────────────────────────────────┘
            ffi/  C ABI exports (`proved = False`) so C and Rust can embed the stack
```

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
| P2 | `parse(emit(h)) == h`, and `emit` produces canonical bytes. Parsing rejects exactly what the spec rejects. | `wire/` against `spec/wire` |
| P3 | The fast checksum (SIMD or `asm fn`) equals the RFC 1071 reference, including incremental update (RFC 1624). | `wire/checksum` |
| P4 | Sequence-number arithmetic modulo 2³² is correct (RFC 9293 §3.4 comparisons). | `tcp/seq` |
| P5 | The TCP engine **refines** the RFC 9293 event-processing spec: every transition the fast engine makes is one the spec allows. | `tcp/` against `spec/tcp` |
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
| **M1** | `spec/wire` plus `wire/`: Ethernet II, ARP, IPv4 (options parsed but not acted on), ICMP echo, UDP, the TCP header and options (MSS, window scale, SACK-permitted, timestamps), checksum | P1–P3 proved. Round-trips over a pcap corpus pass. Fuzzed differentially against smoltcp's parsers. |
| **M2** | `core/` with ARP and ICMP, plus the TAP driver | `ping` from the Linux host to our stack succeeds |
| **M3** | UDP and `api::UdpSocket` | A UDP echo server answers `nc -u`. P8 proved. |
| **M4** | TCP part 1: `spec/tcp` (the RFC 9293 state machine), handshake, data transfer, FIN/RST, retransmission, RTO (RFC 6298) | `curl` gets a page from our HTTP demo. packetdrill basics pass. P4–P7 proved. |
| **M5** | TCP part 2: window scaling, timestamps, SACK, NewReno (RFC 5681/6582), delayed ACK, Nagle, keepalive, TIME_WAIT | 30 s of `iperf3` with 1 % injected loss (`tc netem`) delivers correct data. P5 extended. |
| **M6** | Performance: SIMD checksum, `recvmmsg`/`sendmmsg` batching, AF_XDP driver (needs `mmap`), CUBIC | Beats smoltcp on throughput, packets per second and p99 latency. Approaches the Linux kernel stack on one core. |
| **M7** | `ffi/` C ABI and a Rust wrapper crate, API docs, threat model | An example C program and an example Rust program each embed the stack |

## 5. Test strategy

Proofs cover the implementation against the spec. Tests cover the spec against reality.

1. **Rattle `#[test]`s:** unit tests and RFC worked examples, such as the checksum examples in RFC 1071.
2. **Spec conformance against real traffic:** replay pcap corpora (our own captures between
   Linux hosts) through `spec/` and the fast path, and check both accept and decode identically.
3. **Interop in Linux network namespaces:** one namespace holds our stack on a TAP device, the other
   the real Linux stack. We run `ping`, `nc`, `curl`, `iperf3` and `wrk`, with `tc netem` for loss, reorder,
   duplication and delay.
4. **packetdrill (GPL-2, run as an external tool only):** scripted TCP edge cases, using scripts we write ourselves.
5. **Differential fuzzing against smoltcp (0BSD):** feed both the same frames and compare the parse results and responses.
6. **Benchmarks:** a repeatable `bench/` harness (pps, Gbit/s, p50/p99 latency, CPU per packet)
   against smoltcp and Linux, tracked per commit.

## 6. Risks and open questions

| Risk | Mitigation |
|---|---|
| **The bootstrap needs 32 GiB of RAM; the current cloud container has 15 GiB.** | Bootstrap once on a ≥32 GiB machine (yours, or a bigger CI runner), publish `build/rattle` as a CI artifact or cache, and pin it by SHA-256. Daily work after that needs about 16 GiB. |
| Rattle is unmaintained, with known holes in the front end and AnTT | Pin one commit and keep the stack's specs small and reviewable. Keep a "known Rattle issues" list. Interop tests guard against miscompilation. |
| Proof effort for TCP is large | Prove P1–P4 first (cheap, high value). Develop TCP in the Rust dialect, which gets automatic safety proofs, and then tighten it to full contracts module by module. |
| `mmap` is missing, which blocks AF_XDP | Phase 1 uses TAP and AF_PACKET. Phase 2 either adds `mmap` to Rattle's generated syscall wrappers in our pinned fork, or uses one documented foreign axiom. |
| A spec bug means we prove the wrong thing | Specs are written straight from the RFCs, kept short, reviewed line by line, and tested against real traffic (§5.2). |
| Licensing | rattle-network is MIT. Rattle (a build dependency, and its std is linked in) is Apache-2.0, which is compatible. smoltcp and packetdrill are used only as external test tools, never vendored. |
