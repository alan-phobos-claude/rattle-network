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

- `sum`, `plain_sum` and `checksum` give RFC 1071's result, up to 2^32 bytes.
- `ipv4::parse` gives what `specs/Ipv4.antt` decodes, and refuses exactly the packets that it refuses.
- `ipv4::emit` writes the header that the spec encodes, with its checksum.
- None of them panics, overflows or reads out of bounds.

This is as good as the specs are right, and rests on Rattle's [trusted base](https://github.com/roflcopterpanda/rattle/blob/main/rattle/docs/THREAT_MODEL.md).
`compare/` isn't proved: it uses `-O3` over the whole program, which no theorem covers.

About the specs:

- `ones_sum-norm`: adding plain numbers and reducing once at the end gives RFC 1071's sum, which folds in each carry.
- `ones_sum-swapped`: so does adding little-endian words and swapping the result's two bytes.
- `word_sum-append`: a sum can be taken in pieces of even length.
- `added`, `block-step`, `reduced`: the vector loop's steps keep the sum, from the contracts of Rattle's SIMD library.
- `filled-verifies`: once a checksum is filled in, the receiver's test passes.
- `decode-encode`: a header that is written and read back is the same header, whatever payload follows.

## Speed

`tools/compare.sh` checks the compiled Rattle code against smoltcp 0.12.0 on a million random packets and the packets
of smoltcp's fuzzer, and times both. Nanoseconds a call, on a shared 4-core cloud machine:

| | `sum` | `plain_sum` | smoltcp |
|---|---|---|---|
| Checksum, 20 bytes | 9.9 | 11.8 | 3.6 |
| 64 bytes | 10.1 | 11.2 | 3.6 |
| 256 bytes | 10.7 | 16.9 | 29.0 |
| 1460 bytes | 26.0 | 56.5 | 118.4 |
| 65535 bytes | 830 | 2212 | 5494 |

| | ours | smoltcp |
|---|---|---|
| IPv4 parse | 21.1 | 18.5 |
| IPv4 emit | 14.4 | 20.7 |

About 8.3 ns of each of our numbers is the switch from C into Rattle, by the time of an empty call. A Rattle program
that uses the crate doesn't pay it. smoltcp's side has no such cost.
