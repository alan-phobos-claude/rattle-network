# wire

Packet formats: the internet checksum (RFC 1071) and the IPv4 header (RFC 791) so far.

| Folder | Contents | Checked by |
|---|---|---|
| `specs/` | What a checksum and a header are, from the RFCs. Review these. | AnTT |
| `lemmas/` | The mathematics that the proofs rest on, and published test vectors | AnTT |
| `src/` | The code and its contracts | Not yet: only parsed by Rattle's reference front end |
| `proofs/` | Loop invariants and the default tactic | Not yet: the goals come from the compiler |

`tools/check-specs.sh` checks the first two with AnTT alone, in seconds and with no Rattle compiler.

## Proved so far

These are about the specs. That `src/` meets its contracts is still open.

- `ones_sum-norm`: adding plain numbers and reducing once at the end gives RFC 1071's sum, which folds in each carry.
- `ones_sum-swapped`: so does adding little-endian words and swapping the result's two bytes.
- `word_sum-append`: a sum can be taken in pieces of even length.
- `filled-verifies`: once a checksum is filled in, the receiver's test passes.
- `decode-encode`: a header that is written and read back is the same header, whatever payload follows.

## Next

The loop in `checksum.rt` is the plain version. In a Rust prototype it was about 20% slower than smoltcp's on
1460 bytes, and an AVX2 loop over little-endian words was 4 times faster than smoltcp's. So the fast version
should use `Simd` with `ones_sum-swapped`, under the same contract. Time it in Rattle before proving it.
