# virgil-dante

A Dante-compatible audio-over-IP library for [Virgil](https://github.com/Audbol/Virgil-Virtual-Soundcard),
licensed **MIT OR Apache-2.0**.

It replaces the Inferno-derived code that Virgil uses today. It is written from
scratch and is not derived from Inferno's source.

## Goals

The goal is to be faster than what Virgil ships today in every respect. The current
numbers come from Virgil 0.8.x on an x86 cloud VM, with two instances in network
namespaces. The Raspberry Pi 4 numbers are still to be measured with `tools/measure-pi.sh`.

| Measure | Today | Target |
|---|---|---|
| CPU at 64 channels (Pi 4) | to be measured | half of today |
| Minimum transmit latency | 3.5 ms (1 ms tick), 2.5 ms (0.5 ms tick) | 2 ms |
| Channels per direction | 64 unicast | 128+, with multicast |

Design rules that follow from these goals:

* **Sans-IO protocol core** (`crates/dante-proto`). Parsing and building packets
  are pure functions over byte slices. They have no sockets, clocks, threads or
  allocation on the audio path. Everything can be unit-tested and fuzzed.
* **Batched I/O** (`crates/dante-net`). Use `sendmmsg`/`recvmmsg` on Linux,
  and fewer wake-ups per tick. There is one real-time audio thread and no async
  runtime on the audio path.
* **Hardware-tested.** Each release is checked against real Dante devices
  (Focusrite RedNet, Audinate AVIO, Tio, Dante Controller) and recorded in
  `docs/interop.md`.

## Provenance (read this before contributing)

**Never read, copy or paraphrase Inferno source code** while working here. Allowed
sources are listed in [PROVENANCE.md](PROVENANCE.md). Every new file gets a line
in that file's origin log. Protocol knowledge goes through
[docs/protocol-facts.md](docs/protocol-facts.md): each fact there names its
source.

## Layout

```
crates/dante-proto     sans-IO packet formats and state machines (no_std-friendly)
crates/dante-net       sockets, batching, real-time thread, PTP clock glue
fuzz/                  cargo-fuzz targets, one per parser (nightly)
docs/                  plan, progress, protocol facts, interop log
tools/measure-pi.sh    CPU / latency measurement on a Raspberry Pi 4 (or any Linux)
tools/netns-pair.sh    two network namespaces on a bridge, for the bench
tools/virgil-peer.sh   released Virgil as the reference peer in a namespace
```

Progress per milestone is in [docs/progress.md](docs/progress.md).

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option. Unless you state otherwise, any
contribution you intentionally submit for inclusion is dual-licensed the same
way, without any additional terms or conditions.

"Dante" is a trademark of Audinate Pty Ltd. This project is not affiliated with
or endorsed by Audinate.
