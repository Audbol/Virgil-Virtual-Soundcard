# Progress

One entry per milestone: what was done, the numbers measured, and what needs
hardware, captures or a machine this session did not have.

## M1: dante-proto codecs (done, 2026-12-08)

### What works

`crates/dante-proto` is `no_std`, has `#![forbid(unsafe_code)]` and allocates
nothing. Parsers return views that borrow the packet and check every record,
pointer and string before they return. Writers fill a buffer the caller owns
and return the length.

| Module | Parse | Build |
|---|---|---|
| `arc` (UDP 4440) | header (cut to its declared length), range requests, 0x1000 counts, 0x1002 name, 0x2000 / 0x2010 / 0x3000 pages in both page forms, paging (0x8112) | the same; page writers keep a full or overflowing page valid and report it, so the caller sets "more pages" |
| `flow` (UDP 4455) | 0x0100 allocate (follows the block pointer and the endpoint pointers instead of fixed offsets), its reply, 0x0101 stop, 0x0102 remap and replies | the same, in netaudio's layout |
| `media` | header, `KEEPALIVE\0` / empty keepalive, frame count | header from a media frame number; 16/24/32-bit sample conversion |

Two facts in `docs/protocol-facts.md` were wrong and are corrected there:
string pointers, and the 0x1000 count offsets, are counted from the start of
the packet, not from the body. Many new facts were added, each with its
netaudio source.

### Acceptance

| Test | Result |
|---|---|
| Round-trip unit tests | 29 pass (`cargo test`). Every parser also gets a damage test: every prefix and single-byte change of a valid packet, no panic. |
| `cargo fuzz`, 10 min per parser | see the table below: no panic, no failed check |
| Byte-for-byte against the RedNet capture | **not run: there is no `captures/` folder yet.** Instead, 6 byte-for-byte tests against the bytes netaudio's builders and responder produce (queries, range requests, a tx page, an rx page, an allocate request, an allocate reply). |
| Sample conversion ≥ 1 GB/s | 24-bit: encode 4.7 GiB/s, decode 5.9 GiB/s (on this PC, not the x86 VM; see below) |

Fuzzing: `cargo +nightly fuzz run <target> -- -max_total_time=600`, each
target on its own core of an Intel i5-9600K under Windows 11 with
AddressSanitizer. Each target also checks that whatever parses re-encodes and
parses back to the same values.

| Target | Parsers | Runs in 10 min | Result |
|---|---|---|---|
| `arc_header` | header, range requests, `resolve_range` | 25.6 M | no panic |
| `arc_channel_counts` | 0x1000 | 32.7 M | no panic |
| `arc_device_name` | 0x1002 | 34.2 M | no panic |
| `arc_tx_channels` | 0x2000, both forms, format descriptors | 11.0 M | no panic |
| `arc_rx_channels` | 0x3000 | 10.2 M | no panic |
| `arc_tx_names` | 0x2010, both forms | 19.0 M | no panic |
| `flow_allocate` | 0x0100 request and reply, endpoints | 24.1 M | no panic |
| `flow_stop_remap` | 0x0101, 0x0102, their replies, the header | 20.9 M | no panic |
| `media` | media packet, keepalive, all three conversions | 6.8 M | no panic |

The corpora started from valid packets written by
`examples/fuzz_seeds.rs`.

Sample conversion, `cargo bench -p dante-proto --bench convert`, i5-9600K
(3.7 GHz, Windows 11, stable Rust 1.100, release build). Throughput is counted
in wire bytes, the smaller side, so it is conservative; the i32 side moves 4/3
as many bytes at 24 bit.

| Conversion | 64 ch × 48 frames (one packet) | 64 ch × 1024 frames |
|---|---|---|
| i32 → 24-bit | 1.54 µs, 5.6 GiB/s | 38.9 µs, 4.7 GiB/s |
| 24-bit → i32 | 1.46 µs, 5.9 GiB/s | 31.2 µs, 5.9 GiB/s |
| i32 → 16-bit | 1.99 µs, 2.9 GiB/s | 42.4 µs, 2.9 GiB/s |
| 16-bit → i32 | 1.53 µs, 3.7 GiB/s | 33.5 µs, 3.6 GiB/s |
| i32 → 32-bit | 1.32 µs, 8.7 GiB/s | 28.4 µs, 8.6 GiB/s |
| 32-bit → i32 | 1.33 µs, 8.6 GiB/s | 28.4 µs, 8.6 GiB/s |

So one 64-channel packet costs about 1.5 µs to convert each way.

### Decisions to confirm later

- **i32 sample convention.** The converters treat the `i32` side as
  left-justified (full scale = the full `i32` range; 24-bit samples are the top
  24 bits). Check this against Virgil's engine before the swap in M6.
- **0x2010 with names.** We write the names table the way netaudio reserves it
  (8 bytes per slot, records at a 6-byte stride). No real device's answer with
  names has been seen yet.

## M0: test bench (partly done, 2026-12-08)

Done:

- **CI** (`.github/workflows/ci.yml`): `cargo fmt --check`, `clippy -D
  warnings` and `cargo test` on ubuntu-latest. Pushes that change only docs are
  skipped, and a new push cancels a running one.
- **`tools/netns-pair.sh`**: namespaces `vd-a` (10.77.0.1) and `vd-b`
  (10.77.0.2) on bridge `vd-br`, with multicast routed and not snooped, and
  `capture FILE` for tcpdump on the bridge.
- **`tools/virgil-peer.sh`**: downloads the Virgil Linux release (0.8.7 by
  default), checks it against the release's SHA256SUMS, and runs `virgild` in a
  namespace with a generated config (PTP leader on one side, its own
  shared-memory name and folder per side).
- **`tools/measure-pi.sh`** accepts `PID=` to pick one of the two `virgild`
  processes.

Not done:

- **Neither script has run.** This session ran on Windows 11 with no WSL,
  Docker or Linux machine, and `ip netns` needs Linux. Both pass `bash -n`.
- **No baseline CPU numbers** (Virgil ↔ Virgil at 8/32/64 channels). Besides
  Linux, the baseline needs something to subscribe vd-b's receive channels to
  vd-a's transmit channels (ARC 0x3010). That is part of the M3 test client;
  netaudio's CLI could do it sooner.

## How to run the checks

```
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo bench -p dante-proto --bench convert
cargo run -p dante-proto --example fuzz_seeds -- fuzz/corpus
cargo +nightly fuzz run arc_tx_channels -- -max_total_time=600
```

On Windows, `cargo fuzz` needs the MSVC AddressSanitizer runtime on `PATH`
(`clang_rt.asan_dynamic-x86_64.dll`, in Visual Studio's
`VC\Tools\MSVC\<version>\bin\Hostx64\x64`).
