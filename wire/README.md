# wire

Packet formats: the internet checksum (RFC 1071) and the IPv4 header (RFC 791) so far.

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
- `ipv4::parse` gives what `specs/Ipv4.antt` decodes, and refuses exactly the packets that it refuses.
- `ipv4::emit` writes the header that the spec encodes, with its checksum.
- None of them panics, overflows or reads out of bounds.

This is as good as the specs are right, and rests on Rattle's [trusted base](https://github.com/roflcopterpanda/rattle/blob/main/rattle/docs/THREAT_MODEL.md).
`compare/rattle` isn't proved, since foreign code calls it, and no theorem covers such a program.
`compare/timing` is proved.

About the specs:

- `ones_sum-norm`: adding plain numbers and reducing once at the end gives RFC 1071's sum, which folds in each carry.
- `ones_sum-swapped`: so does adding little-endian words and swapping the result's two bytes.
- `word_sum-append`: a sum can be taken in pieces of even length.
- `filled-verifies`: once a checksum is filled in, the receiver's test passes.
- `decode-encode`: a header that is written and read back is the same header, whatever payload follows.

## Speed

`sum` is a plain loop over little-endian 32-bit words, which Rattle's `-O3` turns into AVX2. We dropped a version with
hand-written SIMD, since that was no faster there. Nanoseconds a call inside a proved program, each the minimum of
several runs on a shared 4-core cloud machine (`bazel run //compare/timing` and `:timing_dev`):

| Bytes | 20 | 64 | 256 | 576 | 1460 | 9000 | 65535 |
|---|---|---|---|---|---|---|---|
| `-O3`, `sum` | 2.4 | 2.9 | 5.0 | 8.4 | 18.2 | 98.7 | 663 |
| `-O3`, by hand | 2.9 | 2.7 | 4.5 | 7.6 | 19.8 | 99.7 | 671 |
| Dev build, `sum` | 5.8 | 10.2 | 28.4 | 44.1 | 93.3 | 563 | 3599 |
| Dev build, by hand | 4.1 | 4.9 | 11.1 | 21.4 | 51.1 | 287 | 1815 |

So build with `o3 = True` and `whole_program = True`. A dev build doesn't vectorize the loop as well.

`tools/compare.sh` checks the compiled code against smoltcp 0.14.0 on a million random packets and the packets of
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
| IPv4 parse | 20.0 | 15.9 |
| IPv4 emit | 12.1 | 18.5 |

About 8.5 ns of each of our numbers is the switch from C into Rattle, by the time of an empty call. A Rattle program
that uses the crate doesn't pay it. smoltcp's side has no such cost. Without it, the checksums are about as fast as
each other: smoltcp has no SIMD of its own either, and the compiler vectorizes its loop. Don't compare the two tables,
whose buffers aren't aligned alike.
