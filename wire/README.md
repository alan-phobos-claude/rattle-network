# wire

Packet formats, so far:

| Module | Format |
|---|---|
| `checksum`, `pseudo` | The internet checksum (RFC 1071), and that over a pseudo-header and a segment |
| `ipv4` | The IPv4 header (RFC 791) |
| `ipv6` | The fixed IPv6 header (RFC 8200). Extension headers are not walked: the caller sees `next_header` |
| `udp` | The UDP header (RFC 768), over IPv4 and IPv6 |
| `tcp` | The TCP header (RFC 9293), with MSS, window scale, SACK-permitted, SACK and timestamps (RFC 7323, RFC 2018) |

| Folder | Contents | Checked by |
|---|---|---|
| `specs/` | What a checksum and a header are, from the RFCs. Review these. | AnTT |
| `lemmas/` | The mathematics that the proofs rest on, and published test vectors | AnTT |
| `src/` | The code and its contracts | Rattle |
| `proofs/` | Loop invariants, and the goals that the default tactic doesn't prove | Rattle |

`bazel build //wire` proves all of it, with no axioms or unproved parts. `tools/check-specs.sh` checks the first two with AnTT alone, in seconds and with no Rattle compiler.

## What is proved

About the code, for every input that meets its `requires`:

- `sum` and `checksum` give RFC 1071's result, up to 2^32 bytes.
- Each `parse` gives what its spec decodes, and refuses exactly the packets that the spec refuses.
- Each `emit` writes the header that its spec encodes, with its checksum. For UDP and TCP that covers the payload,
  which is neither copied nor changed.
- None of them panics, overflows or reads out of bounds.

This is as good as the specs are right, and rests on Rattle's [trusted base](https://github.com/roflcopterpanda/rattle/blob/main/rattle/docs/THREAT_MODEL.md).
`compare/rattle` isn't proved, since foreign code calls it, and no theorem covers such a program.
`compare/timing` is proved.

About the specs:

- `ones_sum-norm`: adding plain numbers and reducing once at the end gives RFC 1071's sum, which folds in each carry.
- `ones_sum-swapped`: so does adding little-endian words and swapping the result's two bytes.
- `word_sum-append`: a sum can be taken in pieces of even length.
- `filled-verifies`: once a checksum is filled in, the receiver's test passes.
- `ones_sum-append`: the checksum of a whole is the ones' complement sum of its pieces' checksums, if all but the last
  piece have an even length. So a pseudo-header and a payload are summed apart.
- `decode-encode`, for each format: a header that is written and read back is the same header, whatever payload
  follows. For TCP that includes the options.

## Decisions to review

The specs say these too, each at its place.

- **UDP:** bytes behind the UDP length are ignored. A length of 0 (an RFC 2675 jumbogram) is refused, and so is a
  datagram without a checksum over IPv6. Ports are not looked at, not even 0.
- **IPv6:** only the version and the lengths are checked. Extension headers are for the caller.
- **TCP:** a segment is refused only for its lengths and checksum. If its options are malformed, `options` is `None`
  and the caller decides, where RFC 9293 (MUST-7) suggests to reset the connection. A known option with a wrong length
  counts as malformed, an unknown one is skipped, and of two of a kind the later counts. The reserved bits are ignored.
  `emit` fills up each option to whole words with No-Operations in front of it.

## Differences from smoltcp 0.14.0

`tools/compare.sh` tests that these are the only ones.

| | smoltcp | here |
|---|---|---|
| UDP over IPv6 without a checksum | read | refused (RFC 8200, 8.1) |
| UDP to port 0 | refused | read |
| TCP to or from port 0, or with two of SYN, FIN and RST | refused by `TcpRepr` | read |
| Malformed TCP options | the segment is refused by `TcpRepr` | the segment is read, with `options: None` |
| A timestamp option of a wrong length | skipped | malformed |
| A fourth SACK block | dropped | kept |
| Traffic class and flow label of IPv6 | not in `Ipv6Repr` | read and written |

## Speed

`sum` is a plain loop over little-endian 32-bit words, which Rattle's `-O3` turns into AVX2. We dropped a version with
hand-written SIMD, since that was no faster there. Nanoseconds a call inside a proved program, each the minimum of
several runs on a shared 4-core cloud machine (`bazel run //compare/timing` and `:timing_dev`):

| Bytes | 20 | 64 | 256 | 576 | 1460 | 9000 | 65535 |
|---|---|---|---|---|---|---|---|
| `-O3`, `sum` | 2.4 | 2.9 | 5.0 | 8.4 | 18.2 | 100.7 | 774 |
| `-O3`, by hand | 2.9 | 2.7 | 4.5 | 7.6 | 19.8 | 101.7 | 783 |
| Dev build, `sum` | 5.8 | 10.2 | 28.4 | 44.1 | 93.3 | 574 | 4199 |
| Dev build, by hand | 4.1 | 4.9 | 11.1 | 21.4 | 51.1 | 293 | 2118 |

So build with `o3 = True` and `whole_program = True`. A dev build doesn't vectorize the loop as well.

`tools/compare.sh` checks the compiled code against smoltcp 0.14.0 on a million random packets of each format and the packets of
smoltcp's fuzzer, and times both on the same buffers through C's calling convention, with smoltcp compiled for
`x86-64-v3` as Rattle's code is:

| | ours | smoltcp |
|---|---|---|
| Checksum, 20 bytes | 12.4 | 2.8 |
| 64 bytes | 11.0 | 4.2 |
| 256 bytes | 12.9 | 5.0 |
| 1460 bytes | 24.6 | 19.8 |
| 9000 bytes | 111 | 108 |
| 65535 bytes | 994 | 961 |

The headers, each the least of three runs, since other work on the machine makes a run up to twice as slow. The number is
the payload's length. The checksums of UDP and TCP are included:

| | ours | smoltcp |
|---|---|---|
| IPv4 parse | 20.0 | 15.8 |
| IPv4 emit | 12.0 | 18.8 |
| UDP/IPv4 parse, 0 | 14.8 | 12.6 |
| UDP/IPv4 emit, 0 | 15.2 | 22.8 |
| UDP/IPv4 parse, 1472 | 30.5 | 27.9 |
| UDP/IPv4 emit, 1472 | 33.8 | 65.1 |
| UDP/IPv6 parse, 1452 | 34.1 | 34.1 |
| UDP/IPv6 emit, 1452 | 36.3 | 64.8 |
| IPv6 parse | 14.6 | 11.9 |
| IPv6 emit | 11.4 | 7.9 |
| TCP parse, ACK | 28.0 | 32.2 |
| TCP emit, ACK | 36.1 | 19.5 |
| TCP parse, data | 45.7 | 47.8 |
| TCP emit, data | 51.5 | 45.4 |
| TCP parse, SYN | 39.5 | 76.2 |
| TCP emit, SYN | 37.5 | 30.3 |

smoltcp's UDP and TCP `emit` copy the payload into the packet too, and ours only sum it. For TCP, smoltcp's side is
`TcpRepr`. Our TCP `emit` is the slow one: it builds the options in a buffer of their own.

About 8.5 ns of each of our numbers is the switch from C into Rattle, by the time of an empty call. A Rattle program
that uses the crate doesn't pay it. smoltcp's side has no such cost. Without it, the checksums are about as fast as
each other: smoltcp has no SIMD of its own either, and the compiler vectorizes its loop. Don't compare the two tables,
whose buffers aren't aligned alike.
