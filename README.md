# rattle-network

A formally verified, high-performance TCP/UDP network stack for IPv4 and IPv6, written in
[Rattle](https://github.com/anthropics/rattle).

Status: the first crate, [`wire`](wire/README.md), has proved IPv4, IPv6, UDP and TCP headers and their checksums. `tcp` has begun
with sequence numbers. See [PLAN.md](PLAN.md) for the rest.

## Building

You need x86-64 Linux with AVX2, 16 GiB of memory, gcc, rustup, and
[Bazelisk](https://bazel.build/install/bazelisk) installed as `bazel`. Clone
[our fork of Rattle](https://github.com/roflcopterpanda/rattle) beside this repository, download `rattle` from its
[releases](https://github.com/roflcopterpanda/rattle/releases), check its SHA-256, and put it at
`../rattle/rattle/build/rattle`, executable. Then:

```sh
bazel build --output_groups=code //wire   # compile without proving
bazel build //wire                        # prove; the first run also checks Rattle's library
tools/check-specs.sh                      # only the specs and lemmas, with AnTT (`cargo build` in ../rattle/antt)
tools/compare.sh                          # test and time against smoltcp
bazel run //compare/timing                # time the checksum in a proved program
bazel run //compare/buffers               # time TCP's buffers in a proved program
(cd compare && cargo run --release --bin buffers)   # the same with smoltcp's
```

License: MIT.
