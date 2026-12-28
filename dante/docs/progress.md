# Progress

One entry per milestone: what was done, the numbers measured, and what needs
hardware, captures or a machine this session did not have.

## M12: Long runs and failures (started 2026-12-17)

### A failed start is tried again; the link speed (2026-12-23)

Virgil 0.9.0 on Elite1 stayed off the network after a restart of Windows:
it started on the adapter's temporary 169.254 address, which was gone before
mDNS bound to it (error 10049), and Virgil's daemon watched for address
changes only while an engine ran. It now starts the engine again after 5,
10, 20, 40, then every 60 s, and at once when the address changes. Two
failures in network namespaces, before and after: a 169.254 address replaced
while the start fails (before: down until the end of the run; after: up
within 2 s of the change) and the ARC port held for 7 s (before: down; after:
up at the second retry).

On Elite1 (Windows, 2026-12-28, build 2dc58cc): with another program holding
the ARC port for 10 s, the service failed at its start and again at the 5 s
retry, then came up at the next one, 6 s after the port was free, with its
routes and settings, and locked to the leader. A real boot the same day came
up at the first try (it waited 4 s for the adapter), so the 169.254 case
itself has not been seen again on Windows.

The interface answer (0x0011) carried link speed 0 since 0.9.0, as a tester
reported; it now carries the adapter's (`crates/virgil-dante-capi/src/link.rs`):
10000 read back from a veth pair on Linux, this PC's adapters right on
Windows; the macOS code only compiled. Control only, no bench number.

### Virgil 0.9.0 on Elite1 (2026-12-21)

The released Windows setup installed silently over 0.8.7 and kept the
configuration (64 x 64, "Virgil-Elite1"); audio unmuted 9 s after start
[cap] `captures/owner-shop/elite1-2026-12-21-v090.txt`. It advertises
manufacturer and model "virgil-dante". Routes to and from the AVIOs
connected (0x0009) and came back by themselves after a service restart.
Dante Via refused every receiver that day, an AVIO as well as ours (0x0060,
its access control; its saved setup had lost the source the allow list
names); our log named Via and what to allow. The installed program in the
M13 loop: 11.58 ms at the old defaults, 0 gaps (as the test build; 0.8.7
was 14.58 ms); 5.58 ms at 0.5/1.5/2.5 ms for 30 minutes with 3 gaps, each
beside one of Elite1's SSD errors.

### A tester's Dante Via refused the test build (2026-12-19 and 20)

A tester's Dante Via would not send to the 0.8.8 test build on a Pi: Dante
Controller showed "Transmitter setup failed" (0x0015). Reproduced with Dante
Via on Elite1 [cap] `captures/owner-shop/elite1-2026-12-20-via-access.txt`:
Via's access control answers a receiver missing from its allow list with
0x0341 (an AVIO shows that as 0x0060, "access control denied"); with the
name allowed, our receiver (the M13 kit's virgild) got its flow, 0x0009,
asking for Via's advertised 48 frames per packet. Via also refuses 16
frames per packet to anyone. The fix for the tester is to allow the Pi's
Virgil in Via.

Our receiver now shows 0x0341 as 0x0060 (`subscription::refused`), and
keeps each flow's refusals, once per result code, for the log
(`Receiver::pop_refusal`, `Device::pop_refusal`); Virgil's log gets one
warning naming the transmitter, the receive channels, the code and, for
0x0341, the name to allow. Flow control only: the audio path is unchanged,
so there is no bench number.

### 24 hours on Elite1, unicast

`tools/shop-soak.ps1` runs the M13 loop (vd_tone out of vd-virgil TX 1 to
AVIO-DAO2 CH1, cabled into AVIO-DAI2 CH1, routed back to RX 1) without
stopping: vd_tone's listener and Virgil's diagnostics report every hour,
the daemon's working set, private bytes, handles, threads and CPU time
every minute. A 3-minute trial at 0.5 / 1.5 / 2.5 ms: 0 gaps in two
90-second chunks, 16.8 to 16.9 MB working set, 279 to 282 handles. The
24-hour run started 2026-12-17 11:57 on Elite1 with the build of the
priority fix (`virgild-prio.exe`), at 0.5 / 1.5 / 2.5 ms, started through
`Win32_Process` so that it outlives the SSH session.

It ran its 24 hours, to 2026-12-18 11:57
(`captures/owner-shop/elite1-2026-12-18-m12-soak.txt`):

| | 24 hours |
|---|---|
| Click | 5.58 to 5.60 ms throughout |
| Gaps in the loop | **130**, 5.4 an hour |
| Received late, sent late | 100, 112 |
| Oldest packet, worst wake-up of the sending thread | 4.9 ms, 4.4 ms |
| Working set, private bytes | 17.5 MB and 8.3 to 8.5 MB from the second hour to the end |
| Handles, threads | 263 to 267, 12 to 16 |
| CPU | 6.9 % of one core |

* **Memory and handles are flat, and the clock held** (one jump, the first
  lock). That half of the acceptance passes.
* **The gaps fail it at this setting.** Elite1 does not hold 0.5 / 1.5 /
  2.5 ms: the 30 minutes without a gap (M13 below) were a lucky half hour.
* **The long stalls come with errors of Elite1's SSD.** Windows logged 113
  corrected PCI Express errors of its WD_BLACK SN770 in the run (WHEA-Logger
  17, correctable status 0x1, a receiver error), beside 112 late sends:
  the same number in 23 of the 24 hours, and all 83 late sends whose times
  Virgil's reports kept are within a second of one (by chance: 0.3). Each
  is 2.2 to 3.5 ms of nothing running, once 4.4 ms. The earlier runs agree: an
  error at every stall over 2.3 ms, and none logged in the half hour
  without a gap. How the error stops the PC is not known (inferred: the
  link's recovery, or the firmware's handling of the error).
* About 28 gaps are not the SSD's: they fall in three hours (2, 5 and 9) in
  which vd_tone itself was held up, once for 0.5 s while Windows installed
  Store updates. In hour 9 (24 gaps, 4 SSD errors) the Claude app updated
  itself at 20:10; the reports no longer held those minutes, so that cause
  is a guess.
* The 1 to 1.5 ms stalls (9,934 reports) are the late Windows timer found
  before (M11), another matter.

What would help: the SSD, by hand at the shop (reseat it, its firmware,
PCIe Gen 2 for its slot in the BIOS if it offers that, or another SSD; the
link's power saving is already off in Windows). Or latency: of the stalls
listed, none passed 4 ms of packet age or 3.5 ms of wake-up, so 4 ms each
way (9.58 ms) would have lost only the one of 4.4 ms (worked out, not run).

### The fuzz targets

All 20 targets for 60 s each on Windows (`cargo +nightly fuzz run`, with
the address sanitizer's DLL from Visual Studio on `PATH`): no crash, no
failed check, 27,000 (`mdns_handle`) to 3.7 million (`arc_device_name`)
runs each. `.github/workflows/fuzz.yml` does the same on GitHub when
started by hand (`gh workflow run fuzz`), 20 s a target by default. WSL
could not reach the internet that day (its name lookups worked, its
connections did not, also after `wsl --shutdown`), so nightly and
cargo-fuzz were not installed there.

## M13: Virgil's side of the latency (started 2026-12-16)

On the owner's word ("Yes, on a branch"), in the Virgil checkout
(`virgil-src`, sparse: `src/`, `include/`, `tools/`, `tests/`, `docs/`
and the top `CMakeLists.txt`), branch `m13-latency` from
`claude/focused-sagan-w3ro3b` (64beaeb), local, not pushed. It is built
against this library with `tools/build-virgil`; Virgil's own build still
links its bridge, which lies outside the checkout.

### The capture hand-over one tick shorter (Virgil 22edf1e)

Virgil's engine copied received frames [T-3P, T-P) at tick T and its
drivers read frame f at f + 3P: one tick for the copy, one for a second
copy of audio a tick late, and one more that only waited for the bridge's
writes. This library writes each packet at its stamp + the receive
latency as soon as it arrives (M11 step 2), so the engine now copies
[T-2P, T) and drivers read at f + 2P (`Config::rx_latency_frames`, the
capture lag in Virgil's shared header): one tick less from the network
to the apps, 1 ms at Virgil's default tick, 0.5 ms at 0.5 ms. Audio may
then arrive one tick less late before it is lost; a receive latency one
tick higher buys that back at the latency of before. Virgil's unit tests
(61, built with g++ from the same objects as `build-gxx.sh`) pass with
the stall test's frames moved a tick.

Two Virgils on the netns bench, vd_tone A to B (`click` is where the
second's click lands, the transmit plus the receive latency):

| Tick, receive, transmit | Before: gaps | After: gaps |
|---|---|---|
| 1 ms, 4 ms, 4 ms (60 s) | 0 | 0 (a 16 to 22 ms stall of the computer before listening lost 31 ms) |
| 1 ms, 0.5 ms, 3.5 ms (60 s) | 0 | 0 |
| 0.5 ms, 0.5 ms, 2.5 ms (60 s) | 1 (a 14 ms stall) | 0 |
| 0.5 ms, 0.5 ms, 2.5 ms (300 s, twice, in turns) | 4, 1 (stalls to 15.6 ms) | 0, 3 (a 9.5 ms stall: packets 2.2 and 2.9 ms old, too late before as well) |

So on Linux Virgil already holds 0.5 ms tick, 0.5 ms receive and 2.5 ms
transmit between stalls of the computer; WSL's stalls of 5 to 20 ms are
what lose audio at that setting, before and after alike.

### At the shop (Elite1, 2026-12-16)

The branch built for Windows (`tools/build-virgil`, static runtime; its
unit tests pass there too) ran as vd-virgil on Elite1 over SSH at four
settings in turn, 2 minutes each, the installed Virgil stopped meanwhile
and started again after: vd_tone's tone out to AVIO-DAO2 CH1, cabled into
AVIO-DAI2 CH1 and routed back to vd-virgil RX 1, as in check 6d
(`captures/owner-shop/elite1-2026-12-16-m13-latency.txt`):

| Tick, receive, transmit | Click back (round trip) | Gaps in 120 s | Virgil counted |
|---|---|---|---|
| 1 ms, 4 ms, 6 ms (Windows defaults) | 11.58 ms | 0 | nothing late; send wake-ups to 2.3 ms late |
| 1 ms, 1 ms, 3.5 ms | 6.10 ms | 2 | 2 packets in too late, 2 sends too late (wake-ups to 3.4 ms), 6 late ticks |
| 0.5 ms, 1 ms, 2.5 ms | 5.10 ms | 0 | 1 packet in too late, 1 send too late, 12 late ticks |
| 0.5 ms, 0.5 ms, 2.5 ms | 4.60 ms | 38 | 22 packets in too late (ages to 2.7 ms), 14 late ticks |

The click is the transmit latency + what AVIO-DAO2 plays at (1 ms) + the
receive latency + 0.58 ms through the AVIOs; an app's own round trip adds
Virgil's playback lead (two ticks) and capture hand-over (now two ticks)
and its own buffers. AVIO-DAO2 asked for 16 frames a packet (M11 step 2).
So Elite1 halves the round trip at a 1 ms receive latency, but its
threads wake up to 3.4 ms late now and then, which a 2.5 to 3.5 ms
transmit latency does not always cover; a 0.5 ms receive latency is too
little for the AVIO's packets there. Two minutes a setting is short: the
lowest setting Elite1 holds cleanly over a longer run is still to find.

Left on Virgil's side, settings rather than code: its defaults (transmit
6 ms on Windows, 4 ms elsewhere; receive 4 ms; tick 1 ms) and the drivers'
playback lead (two ticks, `tx_lead_us`), which only the drivers, outside
the checkout, use. Lower defaults want the shop first: Elite1's wake-ups
on Windows and the AVIOs at our 16 frames.

### Beside released Virgil (Elite1, 2026-12-16 evening)

The same run, the same settings file and the same cable loop, first with
the branch's virgild (our library, busy wait on, d796db1), then with the
installed release's own `virgild.exe` (built 2026-12-02, the bridge), 2
minutes a setting (`captures/owner-shop/elite1-2026-12-16-side-by-side.txt`):

| Tick, receive, transmit | Ours: click, gaps | Released: click, gaps | Engine stalls, ours / released |
|---|---|---|---|
| 1 ms, 4 ms, 6 ms (Windows defaults) | 11.58 ms, 0 | 14.58 ms, 0 | 0 / 0 |
| 1 ms, 1 ms, 3.5 ms | 6.10 ms, 0 | 6.10 ms, 0 | 13 / 2 |
| 0.5 ms, 1 ms, 2.5 ms | 5.10 ms, 4 | 5.10 ms, 0 | 4,151 / 39 |
| 1 ms, 2 ms, 6 ms (released only) | | 10.60 ms, 0 | 0 |

* **Released Virgil adds its receive latency once more on the way out.**
  Its channels advertise its receive latency (`latency_ns`; 2 ms when run
  at 2 ms receive and 6 ms transmit, as our `discover` read on Elite1,
  which now prints it), and an AVIO plays a flow at what its transmitter
  advertises. So its click comes back at transmit + receive + receive +
  0.58 ms: 14.58 ms at Windows' defaults against our 11.58 ms (we advertise
  1 ms), 10.60 ms at 1 / 2 / 6. At a 1 ms receive latency the two agree.
  Any Dante receiver that honours a transmitter's latency (a mixer too)
  would see the same 3 ms at the defaults (inferred: only the AVIO was
  measured).
* Apps get received audio one tick sooner with ours (M13: two ticks
  behind, not three); that is not in the click, which counts frames, not
  when an app sees them. The same tick is why released Virgil still plays
  packets a tick later than ours can: at 0.5 / 1 / 2.5 it lost one short
  piece of received audio, ours five.
* **Our busy wait starves Virgil's engine at a 0.5 ms tick.** Virgil's own
  count of engine ticks the computer held up, at 0.5 / 1 / 2.5: 66 in the
  first shop run (no busy wait), 5,383 and 4,151 with it, 470 with it on
  High performance, 39 for released Virgil. At a 1 ms tick it makes no
  such difference (7 without, 9 and 13 with). At 16 frames a packet our
  thread wakes every 0.33 ms, and 0.25 ms of busy waiting before each
  wake-up keeps a core about three quarters busy; Elite1 has four. The
  four gaps and five late pieces here, and the three gaps of the earlier
  busy-wait run, fit that; the first run without it had none.
* Sending: both sent their packets to AVIO-DAO2 about as early against
  their media time (ours 0.12 to 0.37 ms later than released Virgil's,
  medians over 5 s), so nothing else in the click differs.

So at the same settings ours is 3 ms quicker through a Dante receiver at
the defaults, equal at a 1 ms receive latency, and one tick quicker for
apps everywhere. At the lowest setting it is not yet as steady as released
Virgil on Elite1, and the busy wait at a 0.5 ms tick is the first thing to
change (spin less, or only where a tick is 1 ms or more).

### The busy wait only at a 1 ms tick (2026-12-16 night)

The same shop run again, 2 minutes a setting
(`captures/owner-shop/elite1-2026-12-16-spin-rule.txt`). First 0.5 / 1 /
2.5 three ways: the evening's build with the busy wait off
(`VIRGIL_DANTE_SPIN_US=0`) and on, then a build whose busy wait looks
for arrivals every 20 us instead of on every turn (a system call each):

| Build at 0.5 / 1 / 2.5 | Gaps | Engine held up | Received late | Oldest packet |
|---|---|---|---|---|
| busy wait off | 4 | 73 | 4 | 2.7 ms |
| busy wait on | 5 | 4,272 | 6 | 3.6 ms |
| on, arrivals every 20 us | 3 | 3,636 | 3 | 2.6 ms |

So the system calls were not it (3,636 against 4,151 to 5,383 in the
three runs with them, the same thousands): the busy CPU itself holds Virgil's engine up at a 0.5 ms tick,
and the packets come no younger for it. At a 1 ms tick the busy wait
helps: at 1 / 1 / 3.5 the three runs without it, with it and with it
again gave 2, 1 and 0 gaps, the sending thread's worst wake-up 3.4, 2.3
and 1.8 ms late and the oldest packet 3.8, 3.1 and 2.9 ms.

Virgil does not tell the C interface its tick, but its send delay is at
least two ticks and 0.5 ms (`docs/protocol-facts.md` section 5), so one
under 2.5 ms means a tick under 1 ms. The C interface now waits busy only
where it did before *and* the send delay is 2.5 ms or more (at a 1 ms
tick it is); `VIRGIL_DANTE_SPIN_US` still overrides. The 20 us look stays:
`load 64 60 --fpp 16 --spin 250` on this PC, before and after in turns,
gave the same ages (each second's worst: median 1.62 and 1.58 ms before,
1.54 and 1.62 after; 99 % 2.44 and 2.12, 2.12 and 2.44) and the same send
lag (0.062 to 0.074 ms) for 2 to 3 points of a core less (63.0 and 60.7 %
a device before, 60.2 and 58.8 % after).

That build at the shop, then:

| Tick, receive, transmit | Click | Gaps | Engine held up | Received late |
|---|---|---|---|---|
| 0.5 ms, 1 ms, 2.5 ms | 5.08 ms | 0 | 43 | 1 |
| 1 ms, 1 ms, 3.5 ms | 6.10 ms | 0 | 8 | 0 |
| 1 ms, 4 ms, 6 ms | 11.60 ms | 0 | 0 | 0 |

At 0.5 / 1 / 2.5 that is released Virgil's 0 gaps, 39 and 1 of the
evening. The same behaviour (no busy wait at a 0.5 ms tick) gave 4 gaps
in the first of these runs, and 0 in the first shop run of the day: two
minutes are too few to tell 0 from 4 at that setting, and a longer run is
what would.

### 30 minutes at a 0.5 ms tick (2026-12-17, small hours)

That build and released Virgil, 30 minutes a run, one after the other
(`captures/owner-shop/elite1-2026-12-17-long-runs.txt`):

| Build, tick / receive / transmit | Click | Gaps | Received late | Sends late | Engine held up | Oldest packet | Packets past the receive latency, played |
|---|---|---|---|---|---|---|---|
| ours, 0.5 / 1 / 2.5 | 5.08 ms | 18 | 18 | 2 | 496 | 3.3 ms | 4,862 |
| released, 0.5 / 1 / 2.5 | 5.10 ms | 3 | 4 | 1 | 395 | 3.5 ms | 17,734 |
| ours, 0.5 / 1.5 / 2.5 | 5.58 ms | 0 | 0 | 0 | 467 | 2.6 ms | 66 |

At the same settings released Virgil lost less, though more of its
packets came past the receive latency: Virgil's engine there takes a
received frame until two to three ticks after its place in the ring, ours
(M13) until one to two (`docs/protocol-facts.md` section 5, "Virgil's
rings"; M13 above). Most of our 18 were 0.1 ms pieces of packets only 1.6 to 1.9 ms
old, which released Virgil still played; its 4 were packets 2.1 to 3.5
ms old and 2 of ours 3.3 ms, Elite1's stalls.

So M13's tick moved, not removed: what an app waits for received audio is
the receive latency plus the capture hand-over, 1 + 1.5 ms with released
Virgil at 1 ms and 1.5 + 1 ms with ours at 1.5 ms, the same 2.5 ms, and
the way out is the same too (both advertise 1 ms there). At that equal
wait ours held 30 minutes with nothing lost where released Virgil lost
four pieces; one run each, at different half hours of Elite1. (2026-12-18:
not a difference between the two. Elite1's SSD logged three errors in
released Virgil's half hour, at three of its four, and none in ours; over
24 hours ours had 5.4 gaps an hour there, M12.) With our
library the receive latency wants one tick more than released Virgil
needed for the same steadiness, at no cost to apps. At Windows' defaults
ours is still 4 ms quicker for apps through a mixer: one tick of
hand-over and 3 ms of advertised latency, with nothing late either way.

### The receive latency hint, and late packets as lost (2026-12-17)

Two things on Virgil's side after the shop runs, on the local branch:

* **The receive latency hint** (Virgil c7c996d). After network audio was
  lost, Virgil's diagnostics asked for 1.2 times the oldest packet's age
  + 0.5 ms from steps of 1, 2, 4, 5 and 10 ms: 4 ms for the 1.9 ms
  packets Elite1 lost at 1 ms, where 1.5 ms held 30 minutes. The M13
  engine copies a received frame until one to two ticks after its place,
  so the hint now asks for the age less one tick, plus 0.5 ms, in the
  panel's 0.5 ms steps: 2 ms there, and 4.5 ms instead of 10 ms for a
  5 ms packet at a 1 ms tick and 4 ms. Virgil's unit tests pass (62, one
  new) against the library in WSL; not rebuilt on Windows.
* **Late packets counted as lost** (open since check 6d): nothing left.
  Since ed1d198 the library writes a late packet unless it is half a ring
  late, and Virgil's engine counts the frames written after its last copy
  as lost (`rx_lost_late_samples`): 18 counted against 18 gaps in the
  tone in the 30-minute run above. A packet half a ring late is dropped
  before the stream's next expected frame moves on, so the next packet
  counts it as a gap (`audio.rs`), which Virgil reports as lost network
  audio.

### Tester builds (2026-12-17)

With the owner's OK to read Virgil's `packaging/` and release workflow,
and to push `m13-latency` to Virgil's repository (no pull request):

- Virgil's build takes this library in place of the bridge when
  `VIRGIL_DANTE_SOURCE_DIR` is set (`cmake/virgil_dante_library.cmake`,
  6b2e91e): cargo builds the C interface's static library only (`cargo
  rustc --crate-type staticlib`; the cdylib needed a linker the Pi's
  cross build lacks) for the build's target (MinGW-w64, aarch64, both
  macOS architectures joined with `lipo`), linked with cargo's
  native-static-libs for it. For MinGW two crates bring their own import
  libraries (`libwindows.0.52.0.a` from `windows_x86_64_gnu`,
  `libwinapi_*.a` from `winapi-x86_64-pc-windows-gnu`), found in cargo's
  registry after a `cargo fetch`. Built on this PC with MinGW (WinLibs):
  Virgil's unit, desktop audio and loopback tests pass.
- The ASIO SDK that steinberg.net/asiosdk serves now has a 32-bit `int`
  for `ASIOInt32`, not `long`, so Virgil's ASIO driver and Virgil
  Control's ASIO host no longer compiled; they use `ASIOInt32` since
  (e24cad8). Virgil's own CI and release met the same, and their
  `macos-14` runner is no longer offered; with the owner's OK the fix
  went onto Virgil's release branch (`claude/focused-sagan-w3ro3b`,
  fast-forward to 6b4b95b: `ASIOInt32` also in `tests/asio_host_test.cpp`,
  `macos-15` in both workflows) after Virgil's CI passed on all four
  platforms and a build-only release run built every platform (the Mac
  on a second try; GitHub's Apple-chip Macs were often at capacity that
  day). Merged into `m13-latency` (ba38948), whose CI passed too.
- `.github/workflows/tester-build.yml` runs Virgil's packaging that way.
  Run 50114975907 (library 7a22d79): Windows installer and portable zip,
  Linux .deb, .rpm and tarball, the Pi's .deb, tarball and one-file
  installer. Run 50121523514 (library 035d6f1, the same Rust code; on
  `macos-15-intel`, as GitHub had no Apple-chip Macs free twice): the
  macOS .pkg and portable zip. In every daemon our library's code, both
  architectures in the macOS one, and Inferno only in Virgil's own text
  (its tagline and help messages); the Windows daemon starts. None has
  been installed on a machine yet; macOS is unsigned and the library's
  first run on a Mac will be a tester's.

## M11: Latency (started 2026-12-16)

### Step 1, first part: the budget

Virgil through our C interface, 48 kHz, its 1 ms tick, 32 frames per
packet, its default transmit latency L = 4 ms, so its send delay d =
2.5 ms (`tx_send_delay_for`: 2 ticks + 0.5 ms, or (L + tick) / 2 when
more). Times are from a frame's place f in Virgil's transmit ring
(`docs/protocol-facts.md` section 5, "Virgil's rings"; Virgil's
`include/virgil/config.h`):

| Part | Whose | When |
|---|---|---|
| Virgil's engine mixes the tick [T - 1 ms, T) at T | Virgil | ready by f + 1 ms, plus the engine's own lag |
| The send delay: frame f may go | Virgil's setting | f + 2.5 ms |
| Our send rule: a packet waits until its last frame may go | library | + 0.67 ms (32 frames) |
| Our tick: a packet due between wake-ups waits for the next | library | + up to 1 ms |
| The audio thread's wake-up lag | system | below |
| The network | | about 0.15 ms (PTP path delay at the shop, 150 to 190 us) |
| The stamp | Virgil | f + L = f + 4 ms |
| The receiver plays it | receiver | stamp + 1 ms (what our channels advertise, `ADVERTISED_LATENCY_NS`) |

So a packet leaves between f + 3.17 ms and f + 4.17 ms plus the wake-up
lag and must be in by f + 5 ms. Virgil's own floor, `min_tx_latency_us`
= 2 ticks + 0.5 ms + 1 ms, is 3.5 ms at a 1 ms tick: its send delay
already counts one packet ("one tick, one packet of up to 0.67 ms at 48
kHz and a little jitter"), so our waiting for the packet's last frame
counts it twice.

Wake-up lag, `wakeups` with the new `--tick`, the audio thread alone, 30 s
(10 s on WSL):

| Tick | This PC, Windows (game running) | WSL 2, Linux |
|---|---|---|
| 1 ms | 29,995 of 30,000; over 0.5 ms 3,959, over 1 ms 6; worst 1.40 ms | 29,998; over 0.5 ms 8, over 1 ms 2; worst 1.90 ms (2.19 in another run) |
| 0.5 ms | 50,038 of 60,000; over 1 ms 160; worst 1.42 ms | 19,999 of 20,000; worst 0.52 ms |
| 0.25 ms | 53,594 of 120,000; worst 1.44 ms | 39,954 of 40,000; worst 1.17 ms |

Elite1's worst at a 1 ms tick was 1.92 ms (check 6d). Windows wakes no
finer than about 0.5 ms however it is asked; Linux keeps a 0.5 ms tick.

What each change would save, and whose it is:

| Change | Saves | Whose |
|---|---|---|
| Wake when the next packet is due instead of on the 1 ms grid | up to 1 ms of waiting, less the timer's grain (about 0.5 ms on Windows) | library (step 2) |
| 16 frames per packet at 48 kHz when the latency is low, as the AVIOs send | 0.33 ms; twice the packets | library (step 2) |
| A 0.5 ms engine tick on Linux and the Pi | 0.5 ms in the engine, 1 ms in the send delay | Virgil (M13) |
| Virgil's send delay and floor without the packet counted twice | 0.67 ms at 32 frames, 0.33 at 16 | Virgil (M13) |

The last is Virgil's, not ours to take by sending a packet once its
first frame may go: Virgil's engine counts a tick overdue past the send
delay less a tick, as frame f is read no sooner than f + the send delay
(its `src/daemon/engine.cpp`), so sending sooner would take that time
from the engine without its knowing.

The 2 ms target is Virgil's transmit latency L. With the library's two
changes and Virgil's two on Linux (0.5 ms tick, 16 frames, the send delay
one tick + one packet + jitter, about 1.1 ms), a packet would leave by
about f + 1.6 ms (0.52 ms worst lag); at L = 2 ms it is due by f + 3 ms.
On Windows the tick stays at 1 ms (send delay about 1.8 ms) and the worst
lag seen is 1.4 ms: a packet leaves by about f + 3.2 ms, so L = 2 ms holds
only while the lag stays under about 1 ms, and 2.5 ms holds at the worst
seen. Step 3 measures these on the bench before and after.

### Step 2, first part: each packet sent when due

The audio thread woke on a 1 ms grid, so a packet whose last frame came
due between two ticks waited for the next: 0.17, 0.5 or 0.83 ms in turn
at 32 frames and 48 kHz. Now it also wakes when the next packet of any
transmit flow is due, if that comes first, and its next tick is a tick
after the last wake-up, so packets due more often than ticks (every 0.67
ms) add no wake-ups of their own: 1,500 a second instead of 1,000 while
sending. A packet still due after a wake-up (a full burst or queue)
waits for the tick, so the thread never spins. New in `Stats`: the send
lag, from a packet's last frame's send time to its going, summed and its
worst; `sine` and `load` print it.

Linux, the netns bench (`audio-bench.sh`), before and after in turns,
twice each:

| | Before | After |
|---|---|---|
| Send lag, mean | 0.366, 0.367; 0.369, 0.367 ms | **0.031, 0.032; 0.031, 0.032 ms** |
| Send lag, worst (last second) | 0.69 ms | 0.02 ms |
| CPU a device, 8 ch both ways, checked | 4.4, 4.4; 4.5, 4.5 % | 5.3, 5.2; 5.2, 5.3 % |
| CPU of the sender, 64 ch one way, no sine or check | 7.6; 8.5 % | 8.6; 8.7 % |
| CPU of the receiver, the same | 4.2; 4.4 % | 3.9; 4.0 % |
| Late, gaps, wrong samples | 0 | 0 |

Windows, this PC, `load 64 30` (two audio threads, 64 ch each way over
loopback with RIO, cycle-counted CPU), in turns:

| | Before | After |
|---|---|---|
| Send lag, mean | 0.492; 0.489 ms | **0.324; 0.335 ms** |
| Send lag, worst | 2.19; 1.98 ms | 1.44; 1.56 ms |
| CPU a device | 14.7; 14.8 % | 15.9; 15.7 % |
| Late, gaps | 33, 3 (a 24.6 ms stall of the PC); 0, 0 | 0, 0; 0, 0 |

On Windows the timer's grain (about 0.5 ms, step 1) keeps a third of a
millisecond: the thread asks to wake when the packet is due and wakes up
to 0.5 ms later. About one point of CPU a device more on both, for the
extra wake-ups.

### Step 3: the floor on the bench

A packet counts as late when it is older than the receive latency when
the receiving thread takes it: the age of its first frame then. So the
lowest latency a pair holds is its worst age, and a run at that latency
confirms it. New: `sine --latency US` (the device's latency both ways)
and `load --latency US`, which also prints the worst age and each
second's worst. Before is the build with the send-lag statistics only,
after is step 2; each run 10 minutes, 8 ch both ways, checked.

Linux, the netns bench (`audio-bench.sh pair 8 600`), ages of both
devices:

| Run | Latency | Late | Worst age | Each second's worst: median, 99 % |
|---|---|---|---|---|
| before | 4 ms | 0 | 3.06 ms | 2.46, 2.69 ms |
| before | **3.25 ms** | **0** | 3.21 ms | 2.48, 2.71 ms |
| after | 4 ms | 0 | 2.88 ms | 1.54, 2.02 ms |
| after | **3 ms** | **0** | 2.27 ms | 1.54, 2.04 ms |
| after | 2.5 ms | 0 | 2.04 ms | 1.56, 1.73 ms |

So the floor on Linux went from 3.25 to 3 ms, and 2.5 ms held once
(the first after run had two seconds over 2.5 ms). No gaps or wrong
samples in any run.

Windows, this PC, `load 64 600` (the audio threads alone, 64 ch each way
over loopback with RIO; the PC in use):

| Run | Latency | Late | Worst age | Each second's worst: median, 99 % | Worst wake-up |
|---|---|---|---|---|---|
| before | 4 ms | some (under 1 a second) | 16.46 ms | 3.52, 4.12 ms | 14.79 ms |
| after | 4 ms | some (under 1 a second) | 4.46 ms | 2.96, 3.85 ms | 1.94 ms |
| after | 4.5 ms | some (under 1 a second) | 18.42 ms | 2.96, 3.73 ms | 17.08 ms |

Two of the four runs met a stall of the PC (a wake-up 15 to 17 ms late),
which no latency under it survives; between stalls the ages fell as on
Linux, but no latency up to 4.5 ms held for 10 minutes here.

What is left in a packet's age after step 2, at 32 frames and 48 kHz:
the packet itself (0.67 ms, its first frame waits for its last), the
network (tens of µs on the bench), and the receiving thread's wait. That
wait is now the largest part: the receiver takes packets only when it
wakes, and on the bench both devices wake at the same instants (their
own packets are due then), so a packet that arrives just after the
receiver looked waits a whole packet period (0.67 ms), plus the wake-up
lag; on Windows the timer's grain on both ends adds up to 0.5 ms each.
A sender not in step with the receiver (an AVIO) would see half that wait
on average, the same at worst. Two library changes would cut it: waking
when a packet arrives (all of the wait) and 16 frames per packet (half
the packet and half the wait).

### Step 2, second part: waking when a datagram arrives

The owner's call (2026-12-16): latency as low as it can go, CPU second.
The audio thread now also wakes when a receive flow's socket has a
datagram: on Linux it sleeps in `ppoll` on those sockets until its next
deadline; on Windows with RIO the receives complete into a completion
queue of their own, which signals an event once armed (`RIONotify`), and
the thread waits on that event and its timer (`WaitForMultipleObjects`).
Sends keep a polled queue of their own, so they wake nothing. Such a
wake-up receives and sends what is due and sleeps on to the same
deadline; one that found nothing to read stops listening until the next
timed wake-up, so a socket that is not drained cannot make the thread
spin. On Windows the timer may then hold a signal from a sleep the event
ended first: the sleeps check the clock and sleep again if woken early.
New in `Stats`: `arrivals`, the wake-ups for a datagram. Elsewhere (macOS,
Windows without RIO) the thread sleeps as before.

Linux, the netns bench, `pair 8 150`, before and after in turns, three
rounds each (ages of both devices; a stall is a second in which a device
woke more than 2 ms late):

| Round | Before: age median, 99 %, late | After: age median, 99 %, late | Stalls before / after | CPU a device before / after |
|---|---|---|---|---|
| 1 | 1.56, 4.96 ms, 14 | **0.98**, 2.92 ms, 16 | 10 / 4 | 6.2 / 8.0 % |
| 2 | 1.56, 2.27 ms, 0 | **1.00**, 10.31 ms, 46 | 2 / 7 | 6.5 / 8.1 % |
| 3 | 1.56, 2.48 ms, 21 | **1.00**, 3.88 ms, 1 | 2 / 4 | 6.1 / 8.0 % |

(Median and 99 % are of each second's worst age.) After, 27 of the 28
seconds with an age over 2 ms had a device waking over 1 ms late, the
other 2.92 ms; before, a second over 2 ms needed no stall (the receiving
thread's wait). The tails are the PC's stalls, about as many either way
(14 and 15 stall seconds): the PC was busier than in step 3 (6.0 % for
the same build then 5.2 %). No wrong samples.

Windows, this PC, `load 64 120`, in turns, two rounds each:

| | Before | After |
|---|---|---|
| Each second's worst age: median | 2.96, 2.96 ms | **2.10, 2.12 ms** |
| 99 % | 4.29, 3.79 ms | **2.73, 2.88 ms** |
| Worst | 24.04 (a 22 ms stall), 3.83 ms | **3.00, 2.98 ms** |
| Wake-ups for a datagram, both threads | 0 | 3,686, 3,599 a second |
| CPU a device | 16.1, 16.1 % | 17.3, 17.2 % |

What is left on Windows is mostly the sender's timer grain: a packet
goes up to 0.5 ms after it is due.

### Steadier timing on Windows (2026-12-16)

At the shop (M13 below) Elite1 woke the threads up to 3.4 ms late now and
then, which the lowest settings did not always cover. Windows wakes a
thread on its high-resolution timer about 0.36 ms late on average (this
PC), whatever the system's timer resolution: asking for its finest, 0.5
ms, changed nothing. `wakeups` now prints the mean lag and the process's
CPU time and takes `--spin US` and `--cpu N`; `audio::Stats` sums the
wake-up lag (`wakeup_lag_ns`).

`audio::Config::spin_ns` (Windows): the thread sleeps until that long
before each wake-up and waits the rest busy, still watching the RIO
event, so packets go closer to when they are due. The thread alone, due
every 0.333 ms (16 frames), 15 s, this PC:

| Spin | Mean lag | Worst | Over 1 ms | CPU |
|---|---|---|---|---|
| none | 0.365 ms | 1.40 to 1.44 ms | 117 to 169 | 1.2 % |
| 0.25 ms | 0.170 ms | 1.12 to 1.17 ms | 45 to 63 | 16 % |
| 0.5 ms | 0.001 ms | 0.79 ms | 0 | 98 % |

Elite1 (i5-6500, 4 cores, Windows' Balanced power plan, Hyper-V's switch
on), 30 s each: any CPU 0.52 ms mean, 595 over 1 ms, worst 1.58 ms; kept
on one CPU (each of the four) 0.54 to 0.57 ms, 542 to 2,438 over 1 ms and
stalls of 12.6 to 15.9 ms, so no CPU is free of them and pinning only
traps the thread; with 0.25 ms of spin 0.26 ms mean, 70 over 1 ms, worst
2.17 ms, 15.5 % of a core.

`load 64 90 --fpp 16`, this PC, in turns:

| Spin | Send lag (mean) | Each second's worst age: median, 99 % | Seconds over 2 ms of 90 | CPU a device |
|---|---|---|---|---|
| none | 0.273, 0.276 ms | 1.90, 1.88 ms; 2.44, 2.50 ms | 17, 18 | 24.9, 24.5 % |
| 0.1 ms | 0.227 ms | 1.81 ms; 2.65 ms | 8 | 27.6 % |
| 0.25 ms | 0.060, 0.059 ms | 1.52, 1.52 ms; 1.90, 2.40 ms | 1, 2 | 62.5, 62.9 % |

So 0.25 ms of spin takes about 0.37 ms off the packets' age and most of
the seconds over 2 ms, for about 38 points of a core; 0.1 ms does little.
The C interface spins 0.25 ms only where it counts: when Virgil's
transmit latency leaves the sending thread less than 2 ms after its send
delay (4 ms or less at a 1 ms tick; not at Windows' default 6 ms);
`VIRGIL_DANTE_SPIN_US` (0 to 1000) sets it otherwise. Elite1's Balanced
power plan and Hyper-V are the owner's to change; High Performance may
take more of its stalls away.

The shop again with it (Elite1, as below, 2 minutes a setting,
`captures/owner-shop/elite1-2026-12-16-m13-spin.txt`), against the first
run:

| Tick, receive, transmit | Gaps | Sends too late | Packets in too late | Older than the receive latency | Worst age | Late ticks | Send wake-ups over 1 ms, worst |
|---|---|---|---|---|---|---|---|
| 1 ms, 1 ms, 3.5 ms: before | 2 | 2 | 2 | 794 | 3.8 ms | 6 | 14, 3.4 ms |
| with the spin | 1 | 1 | 1 | 2,004 | 3.1 ms | 7 | 4, 2.3 ms |
| 0.5 ms, 1 ms, 2.5 ms: before | 0 | 1 | 1 | 312 | 3.7 ms | 12 | 5, 2.6 ms |
| with the spin | 3 | 1 | 4 | 861 | 3.1 ms | 7 | 7, 2.5 ms |

The sending thread's lag shrank where it was a matter of the timer, but
the stalls of 2 to 3 ms that lose audio are still there, in Virgil's
engine (late ticks; its own `spin_us` is 50 us) as in ours, and more of
the AVIO's packets were read over 1 ms old on Elite1's four cores. Two
minutes are too few to tell 0 gaps from 3: no setting below Windows'
defaults is clean on Elite1 yet. Its power plan is the next thing to try.

Then on Windows' High performance plan, with the owner's leave, and back
to Balanced right after (`captures/owner-shop/elite1-2026-12-16-m13-highperf.txt`):

| Tick, receive, transmit | Gaps | Packets in too late | Older than the receive latency | Late ticks | Send wake-ups over 1 ms, worst | AVIO's packets over 1 ms apart in 5 s |
|---|---|---|---|---|---|---|
| 1 ms, 1 ms, 3.5 ms: Balanced, with the spin | 1 | 1 | 2,004 | 7 | 4, 2.3 ms | 22 |
| High performance | 4 | 4 | 25,964 | 12 | 10, 1.7 ms | 411 |
| 0.5 ms, 1 ms, 2.5 ms: Balanced, with the spin | 3 | 4 | 861 | 7 | 7, 2.5 ms | 13 |
| High performance | 44 | 17 | 14,194 | 19 | 72, 1.3 ms | 175 |

(The last column: the time between the AVIO's packets as Elite1 captured
them, every 0.333 ms when steady; the first run had 7 and 8.) High
performance took the threads' long stalls away (none over 2 ms) but made
them late more often, and Elite1 took the AVIO's packets in bunches, so
ten times as many were read past the receive latency, and more audio was
lost. Balanced stays. What holds Elite1 back is not ours to tune from
here: its network adapter's interrupt handling, Hyper-V's switch, and the
other programs on it are the owner's. A dedicated audio computer, or
Elite1 without Hyper-V, would tell more.

### Step 2, third part: 16 frames a packet

Our chan TXT advertised `fpp=32,2` at every rate, as released Virgil, and
receivers ask a transmitter for the frames per packet it advertises (the
AVIOs asked us for 32). It now advertises `16,2` at 44.1 and 48 kHz and
`32,2` at 88.2 and 96 kHz, the AVIO's packet lengths (about a third of a
millisecond, `docs/protocol-facts.md` section 4), and our receiver asks
the same of transmitters that advertise none. `AudioSettings::
frames_per_packet` (now 16) is the number at 44.1 and 48 kHz, twice that
above. Our multicast flows already sent 16. `discovery::Device::fpp` is
now an `Fpp`, written as it is read. `load --fpp N` sets the packet.

Linux, the netns bench, `pair 8 150` (one 8-channel flow each way), in
turns, three rounds each:

| Round | 32 frames: age median, 99 %, late | 16 frames: age median, 99 %, late | Stalls 32 / 16 | CPU a device 32 / 16 |
|---|---|---|---|---|
| 1 | 0.94, 2.98 ms, 3 | **0.62**, 6.67 ms, 221 (a 50 ms stall) | 6 / 8 | 7.4 / 12.2 % |
| 2 | 0.96, 2.10 ms, 38 | **0.60**, 1.33 ms, 61 | 4 / 2 | 7.5 / 12.3 % |
| 3 | 0.94, 1.33 ms, 0 | **0.62**, 2.62 ms, 2 | 0 / 3 | 7.3 / 12.3 % |

Packets 1,467 a second a flow, then 2,935. Windows, this PC, `load 64 120`
(8 flows each way), in turns, two rounds each:

| | 32 frames | 16 frames |
|---|---|---|
| Each second's worst age: median | 2.12, 2.10 ms | **1.94, 1.94 ms** |
| 99 % | 14.98 (a 22 ms stall), 2.88 ms | 2.69, 2.71 ms |
| CPU a device | 17.1, 17.2 % | 25.4, 25.7 % |

A third of a millisecond off every packet on Linux, a sixth on Windows,
where the timer's grain (about 0.5 ms) sends two packets a wake-up; the
CPU of the audio path about half again, the owner's call being latency
first. Whether the AVIOs and Dante Controller's receivers ask for 16 when
we advertise it is for the shop (step 4).

### Step 4, first part: Elite1 at 2 ms for 30 minutes (2026-12-17 morning)

Virgil's lowest transmit latency is two ticks and 1.5 ms
(`include/virgil/config.h`): 2.5 ms at its 0.5 ms tick, so the 2 ms
target needs its 0.25 ms tick, which it allows (125 us to 4 ms). The M13
loop on Elite1 over SSH, the a2e2d71 build (the library unchanged since),
first 2 minutes at two settings, then 30 minutes
(`captures/owner-shop/elite1-2026-12-17-m11-2ms.txt`):

| Tick, receive, transmit | Run | Click | Gaps | Received late | Sent late | Engine-late reports | Sending thread's worst wake-up |
|---|---|---|---|---|---|---|---|
| 0.25, 1.5, 2 ms | 2 min | 5.08 ms | 1 | 1 | 0 | 25 | 1.5 ms |
| 0.5, 1.5, 2.5 ms | 2 min | 5.58 ms | 0 | 0 | 0 | 17 | 1.2 ms |
| 0.25, 1.5, 2 ms | 30 min | 5.08 ms | 15 | 4 | 2 | 265 (1,495 ticks) | 2.8 ms |

* **Not met on Elite1.** Both late sends came in the run's two long
  stalls of Elite1 (2.6 ms at 07:25, 2.5 ms at 07:27; the sending thread
  woke 3.1 and 2.6 ms late), which no transmit latency under about 3 ms
  covers. Outside them it woke more than 1 ms late 43 times in 30 minutes
  and never more than 2 ms.
* The other gaps: 15 in the loop against 6 counted on the network (4 in,
  2 out). At a 0.25 ms tick Virgil's playback lead and capture hand-over
  are two ticks each, 0.5 ms, and Elite1 held the engine up 1,495 times by
  0.9 to 1.4 ms, so the rest were most likely the apps' side (inferred:
  vd_tone counts gaps, not where they came from).
* The click is no shorter than at 0.5 / 1 / 2.5 the night before (5.08 ms
  both: the 0.5 ms off the transmit latency went back on the receive
  latency). So on Elite1 the 0.25 ms tick buys nothing over 0.5 ms but
  gaps; its 30-minute floor stays 0.5 / 1.5 / 2.5 ms (5.58 ms, nothing
  lost, M13 above; 24 hours there had 130 gaps, and both stalls above
  came with an error of Elite1's SSD, M12). 2 ms wants a computer whose stalls stay under about
  1.5 ms: Elite1 without Hyper-V or another PC (the owner's call); this PC
  stalls longer (step 3).

The Pi at 3 ms is ready but not run: vd-virgil built on the Pi from this
library and Virgil 22edf1e with `tools/build-virgil/build-gxx.sh` (56 s,
`capi_smoke` passes), and `tools/pi-loop.sh` (new) runs the same loop under
the Pi's `virgild` service, putting it back after.

### Elite1's stalls, traced (2026-12-17)

Hyper-V, the suspect since 2026-12-02, is not running on Elite1 (no
hypervisor, no Hyper-V feature, virtualization-based security off), so
nothing was changed there. Running instead: Dante Via (its helpers about
12 % of a core all week) and an idle Intel Wi-Fi 6E adapter. Two kernel
traces (Windows' own `wpr`, then `logman` with DPCs, interrupts and
context switches, no stacks), each over a 2-minute loop at 0.25 / 1.5 /
2 ms, read with xperf here:

* **DPCs and interrupts are not it**: the longest in 2 minutes 0.26 to
  0.51 ms (ndis), almost all under 64 us.
* **Our threads run at priority 15**, the top of the normal range: the
  library's audio thread and Virgil's engine both, in all of their about
  700,000 runs. `Realtime::start` asks MMCSS for "Pro Audio" at critical
  priority, then sets time-critical (15) itself; MMCSS's lift into the
  real-time range (16 and up) never shows. Dante Via's helpers run at 31.
  Ready to running took at most 0.34 ms, those times behind Dante Via.
* **The 1 to 1.5 ms stalls were Windows' timer firing late for every
  program at once**: timer expirations come every 0.5 ms (222,091 times
  in 2 minutes), but 152 times 1 ms or more apart, at most 1.51 ms, with
  the CPUs idle and the network card's interrupts still served; then
  Dante Via's, Chrome's, vd_tone's and our threads were all woken in the
  same 30 us. No priority helps there. The 2.5 ms stalls of the 30-minute
  run did not come in these 2 minutes.

### The audio threads at priority 26 (2026-12-17)

A thread setting its priority after MMCSS undoes MMCSS's lift
(`docs/protocol-facts.md` section 5, "Virgil's audio threads on Windows"):
a small test program reading its own priority, in a high-priority-class
process as Virgil's daemon, ran at 15 with MMCSS then time-critical (our
order and Virgil's), at 26 with MMCSS alone or time-critical first, on this
PC and on Elite1 alike. `Realtime::start` now sets time-critical first, and
a new test reads the thread's priority (`NtQueryInformationThread`) and
wants 16 or more where MMCSS answered (not on CI, whose Windows Server may
answer without lifting); with the old order it read 8 to 15 and failed.
Virgil's `set_realtime_priority` the same on the local branch (time-critical
first, and not again on a thread already registered); its 62 unit tests
pass on Windows and in WSL.

`load 64 60 --fpp 16` on this PC, before and after in turns (each
second's worst age: median, 99 %; send lag; CPU a device):

| Round | Before | After |
|---|---|---|
| 1 | 1.92, 2.42 ms; 0.276 ms; 24.6 % | 1.92, 2.58 ms; 0.277 ms; 24.5 % |
| 2 | 1.90, 2.54 ms; 0.274 ms; 24.8 % | 1.85, 2.56 ms; 0.263 ms; 25.4 % |

No difference there: only our two threads compete in that bench. On
Elite1, a 2-minute loop at 0.25 / 1.5 / 2 under the same kernel trace:
Virgil's engine and our audio thread at 26 in all of about 708,000 runs
(15 before). The engine no longer waits behind Dante Via; what is left of
ready to running (at most 0.35 ms, as before) is a CPU leaving idle or a
system thread the kernel would not interrupt; our audio thread still waits
behind Dante Via's 31 now and then (at most 0.29 ms).

Then 30 minutes at 0.25 / 1.5 / 2 against the morning's run of the old
build (`captures/owner-shop/elite1-2026-12-17-m11-priority.txt`):

| 30 minutes, 0.25 / 1.5 / 2 ms | Priority 15 (07:19) | Priority 26 (09:38) |
|---|---|---|
| Gaps in the loop | 15 | **9** |
| Received late, sent late | 4, 2 | 4, 1 |
| Engine ticks held up (reports) | 1,495 (265) | **964** (266) |
| Sending thread late over 0.5, 1, 2 ms | 18,528, 43, 2 | **13,531, 30, 1** |
| Longest stall of the computer | 2.6 ms | 2.9 ms |

The small hold-ups went down by about a third, the gaps from 15 to 9
(one run each, at different hours). The one late send came in a 2.9 ms
stall of the whole computer at 10:03, so 2 ms still does not hold 30
minutes on Elite1: what is left is Windows' timer, not who gets the CPU.

### Elite1's processor idle states (2026-12-17)

Elite1's power plan, read only: Balanced, processor idle allowed with no
limit on its depth ("Processor idle state maximum" 0), minimum processor
state 5 %, the processor choosing its own speed, core parking and PCIe
link power saving off; Windows' default boot timer options (dynamic tick
on); the timer at 1 ms, asked for by Virgil, Virgil Control and Dante Via's
helpers (`powercfg /energy`). An HP EliteDesk 800 G3 Mini, Core i5-6500.

With the owner's OK, "Processor idle state maximum" set to 1 (plugged in)
for one 2-minute loop at 0.25 / 1.5 / 2 under the kernel trace, then back
to 0 for another. While Virgil ran:

| | Idle limit 1 | No limit (default) |
|---|---|---|
| CPUs leaving idle state 2, 1, 0 | 2,118,670; 6,214; 20,607 | 2,132,807; 13,212; 19,739 |
| Timer gaps 1 to 1.5 ms, longer | 166, 2 (longest 3.4 ms) | 206, 1 (longest 1.5 ms) |
| Late sends, gaps in the loop | 2, 1 | 1, 1 |

The CPUs kept going to the same idle state, so Windows did not apply the
limit on this machine, and the late timer stayed. No 30-minute run; the
setting is back at 0. Left to try: processor idle off altogether, then
dynamic tick off (a restart each way), both the owner's call.

Dynamic tick off, tried 2026-12-22 with the owner's OK (`bcdedit /set
{current} disabledynamictick yes`, a restart, then deleted and another
restart; now as it was). `wakeups 50 0 --tick 500` on Elite1, no other
load of ours, the owner's Chrome open afterwards (not checked before):

| Dynamic tick | Late over 0.5 ms | Over 1 ms | Worst |
|---|---|---|---|
| On (default), before | 22,255 | 574 | 1.77 ms |
| Off, 6 minutes after the restart | 26,926; 25,813 | 2,867; 2,949 | 1.98 ms |
| On again, 6 minutes after the restart | 19,887; 18,379 | 702; 899 | 1.96, 1.58 ms |

Off is three to five times worse over 1 ms: leave it on.
 It needs one `sudo`
typed by the owner at the Pi, so it waits for the next visit; the Pi's
wake-ups (step 1's last part) come from Virgil's report in the same run.

## M10: Gaps with Dante Controller and devices (started 2026-12-15)

### Step 1: the survey (2026-12-15)

`tools/capture-inventory.py` over our 103 recordings (`captures/` and the
gitignored `results/`, media files left out): every control message by
protocol id and opcode, who sent it and who answered. The devices in them:
AVIO-DAI2, AVIO-DAO2, an AVIO USB-C, the Tesira FORTÉ DAN (at the shop
since check 8r), released Virgil on PCs and Pis, Dante Virtual Soundcard
at home, and ours. What Dante Controller does with an Audinate device and
not with ours, or where ours differs:

| What | The AVIOs, the Tesira, DVS | Our device | Where it goes |
|---|---|---|---|
| ARC 0x2002, 0x2032, 0x2400, 0x2438, 0x3400, 0x3410, 0x3600, 0x4100 (protocol ids 0x2809, 0x280F) | asked and answered | not asked: their capability word picks these, ours picks the 0x27FF/0x2729 set, which we answer in full | nothing to do |
| ARC 0x3300 | port ranges | 0x0030 (unknown opcode) | recorded (step 2); written off unless step 3 shows a difference |
| Status queries 0x0075, 0x0077, 0x1006, 0x1008, 0x100A (AVIOs), 0x0085 (DVS) | answered on 8702 | not asked | step 3 |
| The clock answer past offset 44 | port records with PTP port states | nothing | step 2 decoded it; build it if step 3 shows it is what makes Dante Controller show "N/A" for us |
| Notices 0x0104 and 0x0105 (a flow made or stopped) | sent within 15 to 40 ms (AVIOs) or 1 s (DVS) | not sent | build in step 7: Dante Controller's views of our flows would update at once |
| Preferred Leader | set from Dante Controller | not taken | step 4 |
| Notices to 8703, 0x010C, 0x010D | AVIOs send them | not sent | recorded, not decoded |

Seen on the way: with the `device` example (`vd-rate48`) running beside
the kit on this PC, Dante Controller named `vd-rate48` "Primary Leader
Clock" while vd-virgil led. Both take their PTP uuid from this PC's MAC,
so it likely matched the leader's uuid to the first of the two. Only two
devices on one computer can meet this.

### Step 2: what the recordings settle (2026-12-15)

All in `docs/protocol-facts.md`, cited to the recordings:

* **0x2010 from real devices**: the AVIOs and DVS, with no channel renamed,
  answer count 0 (the AVIOs' table is not cleared); the Tesira answers its
  32 names (`DanteOutput1_1` ...), the records at a 6-byte stride with the
  channel number at 0, the names from 12 + 8 × capacity, unaligned.
  Nobody uses the older form.
* **Dante Controller's 0x3010**: one record, names right after a table of
  c 20-byte slots, c = 2 or 8. A new test parses two of its requests.
* **0x0100**: AVIO-DAO2's and DVS's requests annotated; every endpoint has
  `08 02`; the block is 10, 14 or 18 words by device.
* **0x3300**: the first pair is the range of UDP ports their receive flows
  use.
* **The clock answer past 44**: port records whose states are IEEE
  1588-2008's (6 leading, 9 following, 4 listening, 3 disabled).
* **Notices**: DVS's 0x0102 for its 32 receive channels has the same form
  as Virgil's; 0x0104 and 0x0105 carry a bitmap of flow ids for transmit
  and receive flows.
* **44.1 kHz** (left from M9): AVIO-DAI2's sub-second count runs to 44099,
  16 a packet; its TXT says `rate=44100`, `fpp=16,16`.

Still open for steps 3 to 6: a muted device's media; an AVIO's
frequency-offset sign and its answer before lock; how early released
Virgil on the Pi sends; a receive channel above 8 in the 0x0102 bitmap;
88.2 kHz from a Dante device; names in an AVIO's 0x2010.

### Step 3: Dante Controller's views, ours next to DVS (2026-12-15, home)

Dante Controller on this PC, driven by computer use; our `device` example
(4 x 4, 96 kHz, receiving DVS's channels 1 and 2, status 0x0009) next to
the household PC's DVS (looked at only, nothing changed). Traces and captures in
`results/home-2026-12-15-m10-step-3/` (gitignored); what they show is in
`docs/protocol-facts.md` (section 3, renames; section 7, "Clock
settings, identify and capability words").

| View | DVS | Ours |
|---|---|---|
| Clock Status | Sync green, Primary v1 Multicast "Follower", Preferred Leader "Follower Only", Enable Sync To External N/A | Sync green, every Multicast column N/A, Preferred Leader and Enable Sync To External as boxes that clear again after a tick |
| Device Info | model, product and Dante versions, Device Lock box, 1Gbps | model and Dante version, no product version, Device Lock N/A, 1Gbps once `--speed 1000` (else "Unavailable") |
| Network Status | 1Gbps, latency 6 msec | 1Gbps, latency 4 msec |
| Status tab | Sync Status Locked, Frequency Offset 1 ppm, Tx and Rx utilization in Kbps | Sync Status Disabled (our answer says 2 and 6), 0 ppm, 0 Kbps |
| Device Config | rename greyed, 96k and pull-up NONE settable, PCM 24 settable, Unicast Delay Requests Disabled settable, latency greyed | rename greyed, 96k fixed ("does not support sample rate configuration") without `--rate-menu`, encoding and Unicast Delay Requests not supported, latency menu (4.0 msec custom) |
| Network Config | redundancy and static addresses "not supported" | the same, plus Reboot greyed |
| Identify (eye icon) | not checked | greyed; enabled by capability bit 0x0000_0001 |

What Dante Controller sends that we do not yet take:

* **Preferred Leader** and **Enable Sync To External**: an 0x0021 with a
  mask at 32 and the values at 34 and 36. Our device answers it as a clock
  query, so the box clears again. Step 4 takes it.
* **Identify**: 0x0063, repeated three times when not answered; netaudio
  expects an 0x0062 publication back. Step 7: answer it, pass it to Virgil,
  set the capability bit.
* **Renames**: our device takes Dante Controller's table form for both. A
  cleared name comes as the default name; our tx side keeps it as a
  friendly name, where an AVIO may clear it (shop check 11).
* **Device rename** stays greyed for us with the AVIO's whole capability
  word too, as for DVS: its enabler is still unknown.

Bench notes: on this PC, virgild holds UDP 319 and 320, and our PTP
follower, bound beside it without an error, heard no Sync in 20 s (its
answer: 2 and 6, stratum 255, no master). For this check the example got
`--leader` (report the PC's leader, as Virgil does through
`set_clock_leader`), `--rate` (run at 44.1 to 96 kHz) and `--caps` (try
another capability word), and now prints a PTP error if it has one. Its
trace no longer calls clock queries "not answered": the monitor answers
them once it has a clock. Dante Controller asks a device for its clock
once, at discovery, and our device sends no clock notice when its state
changes. So a device that locks later shows its first answer until it is
found again.

### Step 4: Preferred Leader (2026-12-15, home)

`dante-proto` reads Dante Controller's 0x0021 with a mask
(`Setting::Clock`); a plain query (mask 0, as in all 380 recorded ones)
stays a query. The monitor keeps the setting, reports it at body offset 14
of the clock answer and answers a change with a clock answer; the device
then raises `Event::PreferredLeader`, sets grandmasterPreferred in our
PTPv1 leader's Syncs (offset 77, which the best-leader choice already
compares first) and makes the follower drop leaders that are now worse.
Enable Sync To External is read but not taken. The C interface keeps the
tick in the routes file (a `preferred-leader` line), restores it at start,
and tells Virgil through `vg_dante_set_preferred_leader_callback`;
`vg_dante_preferred_leader` reads it.

In Dante Controller on this PC (vd-m14): the tick now stays, and unticking
sends the same 0x0021 with 0 at 36; both logged as events
(`results/home-2026-12-15-m10-step-3/vd-m14.log`). Tests: settings from
Dante Controller's own bytes, the answer's byte 14, a preferred leader
winning before stratum, the routes line, the C interface keeping it; the
fuzz targets cover the setting and the line. Not audio path: no bench
numbers.

### Step 6: shop check 11, over SSH (2026-12-15)

All from Elite1 over SSH, no Remote Desktop and no Dante Controller: two
probe scripts sending Dante Controller's own messages, our `route` tool,
and the kit (`-Unattended -ReceiveOnly`, 48 kHz, this build). The record is
`captures/owner-shop/elite1-2026-12-15-check-11-probe.txt`; the facts are
in `docs/protocol-facts.md` sections 3, 4 and 7.

| Asked | Seen | Ours |
|---|---|---|
| Identify (0x0063) to AVIO-DAO2 | a 32-byte 0x0062 on 8702 after 6 ms | the same form, at once |
| Preferred Leader tick to AVIO-DAI2 | its clock answer on 8702 after 28 to 33 ms | the same, after 100 ms |
| A tx rename on the AVIO USB-C, then Dante Controller's clear (the default name) | 0x2010 lists the name, then nothing: a reset; its 0x2000 shows the new name | ends at the default name too; 0x2000 keeps the default (left so) |
| The Pi's released Virgil into vd-virgil | its packets 8.9 ms earlier than AVIO-DAI2's against their media time | (confirms the 8.4 ms read from Dante Controller) |
| The Tesira both ways | refused our flow request (0x0314) and failed to receive ours (0x0013); the same with the AVIO USB-C | nothing to change on our side |
| An AVIO's clock answer while it locks (check 9's recording) | 1/6, then 3/2, with 0x08 at 81; locked 3/3 | now the same (was 2/6 and 2/2) |

vd-virgil received AVIO-DAI2 and the Pi with no gaps for the 3 minutes;
its TX 1 came back on RX 1 through the AVIO loop at 11.6 ms. All routes
the check made on the Tesira and the AVIO USB-C were cleared again.
Then, with the owner's OK, AVIO-DAI2 (the shop's clock leader) at 88.2
kHz for the kit's run at 88200: vd-virgil received its flow (27,613
packets in 10 s, 32 frames each, connected), the sample index counting to
88,197 and carrying across each second, the media time where the 48 kHz
flow's had been. Its channels were silent: AVIO-DAO2 stayed at 48 kHz, so
our tone had no way back. AVIO-DAI2 was set back to 48 kHz straight after,
and AVIO-DAO2 was locked again. The Tesira needs its owner to look at its
setup. The sign of an AVIO's frequency offset needs a leader change at the
shop.

### Step 5, first part: DVS's notices past channel 8 (2026-12-15, home)

With the owner's OK, our `route` tool on this PC routed DVS's receive
channels 9, 20, and 31 with 32 to vd-virgil's TX 1 to 4 (vd-virgil not
running), one change every 4.6 s, then cleared them. DVS sent each notice
1.05 s after the change: 36, 37 and 38 bytes, the word at 32 being the
bitmap's length in bytes (2, 3, 4) and the bitmap reaching just the
changed channel's byte. Our notices sent one zero byte for channel 9 and
above; they now carry the same bitmap (a test with DVS's bytes). Only
DVS's receive channels 1 and 2 were routed before, and still are.

From checks 9 and 10's recordings: DVS's packets come about 3 ms after
their media time.

**DVS with no leader.** This PC's Virgil service leads DVS. With the
owner approving one administrator prompt, a script stopped the service at
22:51:38.9, waited 60 s and started it again, while our `device` example
received DVS's 01 and 02 at 96 kHz (routed with our `route` tool, which
now takes IP:PORT) and this PC captured DVS's packets and PTP:

| | Seen |
|---|---|
| DVS's media | went on at 2,000 packets a second; media time steady, one +1.72 ms step at 2.2 s; +71.6 and +2.47 ms when the restarted leader came back about 70 ms away from the old one |
| Its clock answer, 3.2 s in (unasked) | 1/6, stratum 255, its own id as master and grandmaster, port state 4 |
| Its 0x8001 offset | held its last value, −75 ppb, all minute |
| On the leader's return | an 8703 0x0010, then 3/1 with port state 9, then 3/3 1.2 s later |

Ours wrote zeros as master and grandmaster without a leader; it now names
itself, as DVS and AVIO-DAI2 do. Every sample was zero all along (nothing
played there), and the capture's jitter hides which way the offset's sign
runs. Afterwards the service ran, DVS followed it again, its flow to our
receiver stopped with the example, and DVS's own routes were as before.
Left for the owner: the sign of DVS's frequency offset (the kit leading,
from an administrator PowerShell, with the clock run fast), DVS playing
real audio.

**DVS playing real audio** (2026-12-16). The owner played audio on the
household PC into DVS. Our `device` example at 96 kHz took DVS's 01 and 02
(routed with `route`) and this PC recorded 30 s of them
(`results/home-2026-12-16-dvs-audio/`, gitignored, with a WAV made from
the packets):

| | Seen |
|---|---|
| Packets | 59,994 of 48 frames, 2,000 a second, no break in media time |
| Signal | the same on both channels, sample for sample: steady wide-band noise, -19.4 dBFS RMS (each second within 0.4 dB), peaks -5.5 dBFS, 5 zero samples of 2.9 million, no single tone |
| Packet seams | the step between samples across seams as inside packets (mean 410,522 against 410,611 24-bit units) |

So DVS sends its player's audio as section 5 describes it, and the bytes
read as 24-bit big-endian, interleaved and in order. Our `sine` example
(given `--ports`, as `device` has, to run beside this PC's Virgil
service) received the same flow for 37 s with no gaps and no missing
packets, but without PTP (the service holds ports 319 and 320) its clock
is this PC's system clock, which stood about 0.33 s off the network's PTP
time, so it counted every packet late and dropped its audio. Hearing
DVS's audio through our receive path needs our device on the network's
clock: the service stopped while `sine` leads, as for the no-leader run.

**DVS's audio through our receive path** (2026-12-16). With the owner
approving one administrator prompt, a script stopped this PC's Virgil
service at 12:54:51 and started it again at 12:57:22. Meanwhile `sine`
(96 kHz, `--ptp-lead`, and the new `--record FILE`, which writes what the
receive ring holds) led PTP after 3 s; DVS followed it; `route` sent DVS's
01 and 02 to it 12 s in, and this PC recorded the packets:

| | Seen |
|---|---|
| Our receiver, 108 s | 215,189 packets, 2 late (each dropped: 96 frames), 2 gaps, no receive errors; oldest packet 3.3 to 4.1 ms after its media time when read |
| The ring against the packets | 10,328,625 of 10,328,721 frames the same bit for bit; the other 96 are the two late packets' frames, silent |
| DVS's packets on arrival (capture clock) | median 0.92 ms after their media time, 99 % within 1.90 ms, the latest 3.30 ms |
| The two late packets | 2.89 and 2.11 ms after their media time on the wire |

So DVS's audio comes through our receive path unchanged. The two drops
are ours: the receive thread reads every 1 ms and drops a packet whose
first frame is older than our receive latency, 4 ms, while DVS publishes
`latency_ns=6000000`. AVIO-DAO2 took our 4 ms over its own 1 ms (section 7
of `docs/protocol-facts.md`); our receiver keeps its own setting whatever
the transmitter publishes. Afterwards the service ran again and DVS sent
its delay requests to it as before; its flow to `sine` ended with the run.

**Late packets are now written** (2026-12-16). Taking DVS's 6 ms would
have added 2 ms to what Virgil hears; the owner chose the lowest latency
instead. Virgil's engine takes a frame from our receive ring two to three
of its ticks after the frame's place there, and counts and clears what is
written after that itself (`docs/protocol-facts.md` section 5). So our
receive thread no longer drops a packet that comes after the receive
latency: it counts it late (as before) and writes it, and only a packet
more than half a ring late is dropped, as it would land on frames already
cleared for later. The latency is unchanged; DVS's two late packets (read
4.1 ms after their stamp) would have been written 0.1 ms after their place
in Virgil's ring, about 2 ms before Virgil takes them. Tests: late packets
are counted and still written, with no gap; packets 200 ms late in a 341 ms
ring are dropped. The C header's `late_packets` comment says so.

Receive CPU on the netns bench, 64 channels one way at 48 kHz,
`--no-sine --no-check` (`ONEWAY=1 tools/audio-bench.sh pair 64 40`), two
rounds each:

| | vd-b (receiver) | vd-a (sender) |
|---|---|---|
| before | 5.0 %, 5.0 % | 9.4 %, 8.9 % |
| after | 4.9 %, 4.9 % | 9.1 %, 9.2 % |

The same DVS run again with the fix (ed1d198), the owner approving one
more administrator prompt (service stopped 14:03:25 to 14:05:55), the
owner's audio playing (the same noise, -19.5 dBFS):

| | Seen |
|---|---|
| Our receiver, 108 s | 215,328 packets, 1 late (read 4.02 ms after its stamp, written), 0 gaps, 0 missing |
| The ring against the packets | all 10,335,239 frames the same bit for bit |
| DVS's packets on arrival | median 0.96 ms after their media time, 99 % within 1.87 ms, the latest 2.99 ms |

Afterwards the service ran and DVS sent it its delay requests again.

### Step 7, second part: flow notices (2026-12-16, home)

The AVIOs and DVS send 0x0104 when one of their transmit flows is made,
remapped or ended, and 0x0105 when one of their receive flows changes,
laid out as 0x0102 with a bitmap of flow ids; Dante Controller asks them
for their flow lists within 1 ms of each (`docs/protocol-facts.md`, "Flow
notices"). Ours now sends both: 0x0104 from the transmitter's changes
(unicast and multicast flows), 0x0105 from the receive flows 0x3200
lists, numbered as it lists them (`Control::set_received_flows` returns
the numbers that changed). Tests: the AVIO's and DVS's bytes from 26 on,
several flows in one notice, nothing for no change, and the numbers that
change as flows come, move and end.

On this PC, our `device` example with `--trace` beside Dante Controller,
the same steps with the build before and after (DVS's 01 routed to RX 1
and cleared with `route`, a multicast flow of TX 1 made and deleted with
`tools/arc-client.py`); `results/home-2026-12-16-flow-notices/`
(gitignored):

| Change | Before | After |
|---|---|---|
| DVS's flow to RX 1 runs | Dante Controller asked 0x3000 only | 0x0105 (flow 1); Dante Controller asked 0x3000 and 0x3200 (the flow listed) |
| Multicast flow 64 made | nothing from Dante Controller | 0x0104 (bit 64, an 8-byte bitmap); Dante Controller asked 0x2200 (the flow listed) |
| Flow 64 deleted | nothing | 0x0104; 0x2200, empty |
| Route cleared | 0x3000 only | 0x0105; 0x3000 and 0x3200, empty |

Before, Dante Controller read 0x2200 and 0x3200 only when it found the
device.

### Step 7, first part: Identify, clock port records, unasked clock answers (2026-12-15, home)

* **Identify.** Capability bit 0x1 is now in our word (0x00001019), so
  Device View's eye is enabled. An 0x0063 is answered at once with an
  0x0062 on 8702 (header and operation only, our choice until an AVIO's
  is recorded) and raises `Event::Identify`; Virgil hears it through
  `vg_dante_set_identify_callback`. Dante Controller then sent one 0x0063
  per click where it had sent three (vd-m15).
* **Clock port records.** Our clock answer is now DVS's 224 bytes, its
  bytes from offset 44 with our port state (4, 9 or 6) and EUI-64s. A test
  builds DVS's own answer from its status and matches it byte for byte
  from 44. Dante Controller's Clock Status then showed our Primary v1
  Multicast as "Leader" (vd-m16, leading) and "Follower" (vd-m17), where
  it showed N/A; v2 and Secondary stay N/A, as for DVS.
* **Unasked clock answers.** Shop check 9's recording shows the AVIOs
  multicasting their clock answer whenever their PTP state changes, with
  no query. Our monitor now does the same when the clock's state, uuid,
  master or grandmaster changes (not the offset alone), at most once a
  second, so Dante Controller sees a later lock without finding the
  device again.

The facts are in `docs/protocol-facts.md` section 7 ("Clock settings,
identify and capability words", "Past offset 44"). Still open: what an
AVIO answers to Identify and to a Preferred Leader tick (shop check 11),
and the 0x0104 and 0x0105 notices.

## M9: Sample rates (done, 2026-12-15)

### Where M9 stood

The sample rate was already a parameter from the C interface (44.1, 48,
88.2 or 96 kHz) to the media timestamps, ring offsets and flow records,
but nothing had run at any rate but 48 kHz, and the bench's `sine` was
fixed at 48 kHz.

### The bench at every rate (2026-12-15)

`sine --rate HZ`; `RATE=HZ tools/audio-bench.sh` runs every device,
released Virgil and its ALSA player at that rate. WSL2 netns bench, 8
channels each way, 30 s, 1 ms tick, 4 ms receive latency.

Two of our devices (`pair 8 30`), both ways:

| Rate | Samples checked (one side) | Late, gaps, wrong, silent | CPU per device | Oldest packet (median of seconds) |
|---|---|---|---|---|
| 44.1 kHz | 9.2 M | 0, 0, 0, 0 | 4.6 % | 2.8 ms |
| 48 kHz | 10.0 M | 0, 0, 0, 0 | 5.4 % | 2.4 ms |
| 88.2 kHz | 18.4 M | 0, 0, 0, 0 | 5.6 % | 2.4 ms |
| 96 kHz | 20.1 M | 0, 0, 0, 0 | 6.0 % | 2.2 ms |

A first 96 kHz run had 3 gaps each way where one device woke over 2 ms
late three times (the oldest packet 7.7 ms against the 4 ms latency); the
rerun and the 48 kHz control right after were clean.

Released Virgil 0.8.7 at the same rate as us (`virgil 8 30`): it played
our sines exactly on 8 of 8 channels at 44.1, 48, 88.2 and 96 kHz. Its
sines to us were right in every second its ALSA player played (seconds 5
to 18): no wrong or silent samples, about a quarter one 24-bit step off
(its dither), the same at all four rates; after the player stops it sends
only dither, which the totals count as wrong and silent alike at every
rate.

Found and fixed: at 96 kHz our chan and bund TXT still said `rate=48000`
and the channel pages Dante Controller reads said 48 kHz. Both now carry
the device's rate, and a rate other than 44.1, 48, 88.2 or 96 kHz is
refused at start. Released Virgil had taken the flow regardless; its own
records and packets at 96 kHz are in `docs/protocol-facts.md` section 5.

### Home check 9: Dante Virtual Soundcard at 96 kHz (2026-12-15)

The kit (`-PtpLeader -Rate 96000`, run unattended while Claude drove
Dante Controller on this PC) against DVS on the household PC, set to
96 kHz by its owner. Three bugs of ours came out, each fixed, rebuilt and
run again:

1. Our dbc SRV record said 4455 while vd-virgil listened on 24442: this PC
   runs Dante Controller, so Virgil moves to its other ports, and the
   record never followed (the shop's Elite1 kept 4455). DVS's requests
   went unanswered ("Flow creation in progress").
2. DVS asks for 60 frames per packet at 96 kHz; we allowed at most 48
   and refused (0x03F0). Now up to 96 at 88.2 and 96 kHz.
3. DVS's keepalive is `KEEPALIVE` without the NUL; we ended each flow
   after its 5 s grace ("No audio data").

Then, all at 96 kHz:

- vd-virgil TX 1 and TX 2 to DVS: "Connected (unicast)", 1,600 packets
  a second of 60 frames for 20 s without a break, 250 and 500 Hz at
  -23 dBFS on the wire.
- DVS TX 01 and 02 to vd-virgil RX 1 and RX 2: "Connected (unicast)",
  48-frame packets. Something on the household PC passes DVS's inputs to
  its outputs, so the kit heard its own TX 1 and TX 2 come back: steady,
  0 gaps, 28.67 ms round trip.
- A multicast flow of TX 3 and TX 4 to DVS 03 and 04: "Connected
  (multicast)", 750 and 1000 Hz right on the wire (16 frames per
  packet).
- Dante Controller's Device Config shows no sample rate for vd-virgil
  ("does not support sample rate configuration"): step 5.

The recordings and the kit's results are in the gitignored
`results/home-2026-12-15-check-9/`; the facts are in
`docs/protocol-facts.md` sections 4 and 5.

### Shop check 9: the AVIOs at 96 and 44.1 kHz (2026-12-15)

The kit on Elite1 (`-Rate 96000`, then `-Rate 44100`, unattended), Claude
driving Dante Controller there over Remote Desktop and route.exe over SSH.
The AVIOs (AVIO-DAI2 and AVIO-DAO2, firmware 4.2.4.1) were set to each
rate in Device Config and back to 48 kHz at the end. The loop is
vd-virgil TX 1 → AVIOAO2 CH1 → cable → AVIOAI2 CH1 → vd-virgil RX 1;
AVIOAI2 led the clock.

| Rate | vd-virgil → AVIOAO2 | AVIOAI2 → vd-virgil | Heard back |
|---|---|---|---|
| 96 kHz | unicast, then multicast | unicast, then multicast | 251 Hz, 11.18 ms, steady, 0 gaps |
| 44.1 kHz | unicast, then multicast | multicast, then unicast | 251 Hz, 11.63 ms, steady, 0 gaps |

- Every route said Subscribed (0x0009 unicast, 0x000A multicast), and
  the clock held within about 100 µs at both rates.
- Deleting AVIOAI2's multicast flow under vd-virgil moved vd-virgil back
  to unicast by itself, without a gap the kit could see. Dante Controller
  did not warn that vd-virgil was receiving from that flow, as it did for
  AVIOAO2 on vd-virgil's (our receive side does not tell it).
- The packet sizes the AVIOs chose and the three packets that set their
  rate are in `docs/protocol-facts.md` (sections 4 and 7); the second is
  what step 5 needs.

Two things that are not ours, found on the way:

1. **AVIO-DAI2 at 96 kHz restarts when a multicast flow is created on it
   while one of its channels has a unicast subscriber.** Five times: with
   vd-virgil as that subscriber (three), with AVIOAO2 as it (twice), with
   and without vd-virgil's own multicast going. With no subscriber, the
   flow was created three times without trouble. Each restart took the
   clock leader away for 2 to 20 s. So: make AVIO multicast flows before
   routing.
2. **Virgil's clock servo did not recover when the leader changed rate
   under it.** Started at 44.1 kHz while the AVIOs were still at 96 kHz,
   then the AVIOs set to 44.1 kHz: Virgil stepped its clock by 12 ms and
   then by about −7 ms every 20 s (370 ppm) for 6 minutes, muted most of
   the time. AVIOAO2 and AVIOUSBC followed the same leader within 6 ppm.
   Restarted with the AVIOs already at 44.1 kHz, it locked in 6 s (drift
   21.5 ppm in a 90 s debug run) and held. The same change at 96 kHz
   (48 → 96 under a running vd-virgil) gave one 12 ms step and a lock.
   That servo is Virgil's own (`src/common/ptp.cpp`), not this library's.

Also seen: vd-virgil's multicast at 96 kHz is 16 frames a packet, 6,000
packets a second; it reached every AVIO as flooded multicast (8 Mbps in
on AVIOAI2) and did them no harm in 2 minutes. AVIOAI2's own multicast
uses 16 frames at 44.1 kHz, so 16 is not out of line; step 4 decides.

The kit's results (3 runs, with recordings) are in the gitignored
`results/elite1-2026-12-15-check-9/`.

Next in M9: step 4 (frames per packet by rate), step 5 (answer 0x0081
so Dante Controller can set vd-virgil's rate), step 6.

### Step 5: Dante Controller's sample-rate menu (2026-12-15)

What Dante Controller reads and sends came from the shop recording
(`captures/owner-shop/elite1-2026-12-15-set-rate.pcapng`) and netaudio's
builders and parsers (`docs/protocol-facts.md` section 7, "Setting the
sample rate"). The device now:

- sets the sample-rate and encoding bits (0x08, 0x10) in its Dante model
  answer, so Dante software asks 0x0081 and 0x0083;
- answers both with 0x0080 and 0x0082 in the AVIOs' layout, byte for byte
  from the record version on: the four rates and update mode 2 when the
  rate can be set (AVIO-DAI2's answer), else the current rate alone and
  mode 0 (the AVIO USB-C's); the encoding is its bits alone, fixed;
- takes a 0x0081 set (u32 1 at 32, the rate at 36) as a request: the next
  0x0080 shows it as the configured rate, and the device raises
  `Event::SampleRate(rate)` once per change (the same rate again, or a rate
  it does not offer, raises nothing; going back to the current rate
  cancels). The device keeps running at its rate.
- C interface: `vg_dante_set_rate_callback(void (*)(uint32_t))`. Set
  before `vg_dante_start`, it makes Device Config offer the four rates and
  is called with the one chosen; without it the menu shows the current
  rate, fixed. Virgil's side (restart at the new rate) is M13.

On the owner's PC with our bench device (`device --rate-menu`, trace in
`captures/owner-pc/owner-pc-2026-12-15-rate-menu.txt`):

| Check | Result |
|---|---|
| Dante software reads 0x0081 and 0x0083 at once | yes, revision 0x073A from its port 8700 |
| Device Config, Sample Rate | enabled, 48k, menu 44.1k / 48k / 88.2k / 96k |
| Device Config, Encoding | PCM 24, greyed, "does not support encoding configuration" |
| Sets in Dante Controller's layout (our packets) | 96000 raises the event once; 48000 cancels; 12345 and encoding 16 change nothing; each answered on 224.0.0.231:8702 |
| Choosing 96k in Device Config, then Yes | the set arrived (from the Dante service, port 8700, revision 0x073A, the shop's layout) and raised the event once; the menu kept showing 48k, the rate still running |
| Without `--rate-menu` (no callback) | Sample Rate 48k greyed, "This device does not support sample rate configuration" |

Unit tests compare our answers with the captured AVIO bytes; the conmon
fuzz target now also checks that a setting is never a query and only
changes to an offered rate: 22,110,465 runs in 10 minutes on Windows, no
failure.

Step 5 is done on our side; Virgil restarting at the rate it is given is
M13.

### Step 4: frames per packet at each rate (2026-12-15)

What the devices use, from the check 9 recordings (`docs/protocol-facts.md`
section 4, "What they advertise at each rate"):

| | 44.1 kHz | 48 kHz | 96 kHz |
|---|---|---|---|
| AVIO-DAI2, advertised and multicast | 16 | 16 | 32 |
| AVIOs asking us (we advertise 32) | 32 | 32 | 32 |
| Dante Virtual Soundcard | | | advertises 48, sends 48, asks 60 |
| Released Virgil, advertised | 32 | 32 | 32 |
| Ours before: advertised / multicast | 32 / 16 | 32 / 16 | 32 / 16 |

Unicast already matched: we advertise 32 at every rate as released Virgil
does (the AVIO's own number at 96 kHz), ask a transmitter for what it
advertises, and accept up to 48 frames at 44.1 and 48 kHz and 96 at 88.2
and 96 kHz (DVS's 60). Latency is Virgil's setting at every rate (the AVIO
says 1 ms at all of them, DVS 6 ms). Our multicast flows did not match:
16 frames at every rate, 6,000 packets a second at 96 kHz where the AVIO
sends 3,000. Now `multicast_frames_per_packet(rate)` gives 16 at 44.1 and
48 kHz and 32 at 88.2 and 96 kHz, for flows Dante Controller leaves to the
device and for flows restored from the routes file; the bund TXT follows.

The netns bench at 96 kHz (WSL2, one run each, same session): two `sine`
devices, vd-a's 32 transmit channels in four 8-channel multicast flows
made over ARC as Dante Controller makes them, vd-b receiving all 32 and
checking every sample; CPU over 20 s once vd-b had moved to the flows
(script: the session's scratchpad `mc96-bench.sh`, from the M7 bench's).

| | Before (16 frames) | After (32 frames) |
|---|---|---|
| vd-a CPU (sending) | 15.2 % | 9.7 % |
| vd-b CPU (receiving) | 8.0 % | 6.9 % |
| Packets on port 4321 | about 23,700 a second, 393 bytes | about 11,900 a second, 777 bytes |
| vd-b's check | 0 wrong | 0 wrong |

The late packets and gaps vd-b counted came while it moved from unicast to
the multicast flows (489 late before, with a stall over 2 ms; 4 after).
44.1 and 48 kHz are unchanged.

### Step 6: flows at another rate (2026-12-15)

netaudio refuses them at both ends (`docs/protocol-facts.md` section 4, "A
flow at another sample rate"): its transmitter answers 0x03F0 to a request
at another rate, and its receiver compares the channel's chan TXT `rate`
with its own and does not ask. Our transmitter already answered 0x03F0.
Our receiver asked anyway, was refused, showed 0x0015 (Transmitter setup
failed) and asked again later. Now it does not ask for a channel whose chan
TXT says another rate, shows 0x0010 (Channel format mismatch), and stops a
running flow whose transmitter changes rate. A channel that advertises no
rate is still asked for.

On the netns bench, our `sine` at 96 kHz in vd-a and a device at 48 kHz in
vd-b, two channels routed each way, statuses read over ARC after 12 s:

| Device in vd-b | Receiving | Before | After |
|---|---|---|---|
| our `sine` | vd-b | asks at 48000, refused 0x03F0, 0x0015 | not asked, 0x0010 |
| | vd-a | asks at 96000, refused 0x03F0, 0x0015 | not asked, 0x0010 |
| released Virgil 0.8.7 | Virgil | asks at 48000 every 10 s, refused 0x03F0, 0x0015 | the same, refused 0x0301 since check 10 |
| | vd-a | asks at 96000, Virgil answers 0x0301, 0x0015 | not asked, 0x0010 |

Released Virgil does not check the rate before it asks, and refuses with
0x0301 rather than netaudio's 0x03F0 (it logs "sample rate mismatch"). The
receiver fuzz target now also checks that a channel at another rate is in
no flow and shows 0x0010 (1,423,908 runs in 10 minutes, clean). Not on the
audio path: no CPU numbers needed.

### Shop check 10: vd-virgil at 96 kHz among AVIOs at 48 kHz (2026-12-15)

The kit on Elite1 (`-Unattended -MulticastOnly -Rate 96000`), all over SSH,
no Remote Desktop; the AVIOs stayed at their own 48 kHz. vd-virgil locked
to AVIOAI2's clock 8 s after its start, as at matching rates. What each
side did (`captures/owner-shop/elite1-2026-12-15-check-10-flow-ask.txt`):

| | Seen |
|---|---|
| AVIOAO2 CH1 routed to vd-virgil TX 1 | status 0x0010, no 0x0100 sent in 3 minutes |
| AVIOAO2 CH2 routed to TX 2, in vd-virgil's multicast flow at 96 kHz | 0x0010 (not 0x0011) |
| vd-virgil RX 1 routed to AVIOAI2 CH1 (this build) | 0x0010, nothing sent |
| vd-virgil's own 0x0100 at 96000 sent to AVIOAI2 | refused 0x0301, header only |
| the same at 48000 (24, 16 or 32 bits) | accepted, 3,000 packets a second, stopped |

So the AVIO's receiver behaves as netaudio's and now ours: it does not ask
and shows "Channel format mismatch". Its transmitter refuses with 0x0301,
as released Virgil does, not netaudio's 0x03F0; ours now answers 0x0301
too. It also accepts 16 and 32 bits where we refuse anything but our own
(0x03F0); taking other encodings would mean converting on the audio path,
left for later. The flow-ask probe (a Python script from the facts, kept
with the session) sent vd-virgil's own check 9 request with the rate,
bits and endpoint changed. AVIOAO2's routes were put back afterwards.

### Home check 10: Dante Virtual Soundcard after steps 4 to 6 (2026-12-15)

The kit at 96 kHz leading the clock on this PC (`-PtpLeader -Rate 96000`,
unattended), DVS on the household PC at 96 kHz (its owner set it up;
Claude did not touch that PC), Claude driving Dante Controller on this PC.
For the other rate a second device, the `device` example as `vd-rate48`,
ran at 48 kHz on this PC beside the kit, so DVS did not have to change
rate. Notes in the gitignored `results/home-2026-12-15-check-10/`.

| | Seen |
|---|---|
| vd-virgil TX 1, 2 → DVS 01, 02 | 0x0009; DVS asks 4 slots of 60 frames, 1,600 packets a second |
| vd-virgil's multicast flow of TX 3, 4 → DVS 03, 04 | 0x000A, "Connected (multicast)"; 32 frames, 3,001 packets a second (step 4) |
| DVS 01, 02 → vd-virgil RX 1, 2 | 0x0009 |
| Dante Controller: vd-rate48 → DVS 05 | refused in the grid: "Cannot subscribe: Sample rate mismatch" |
| the same route sent straight to DVS (route.exe) | DVS shows 0x0010 and asks for nothing; Dante Controller: "Incorrect channel format" |
| DVS 01 → vd-rate48 RX 1 (our receiver) | 0x0010, the same text |
| a flow request to DVS at 48000 / 96000 | 0x0301 / made (48 frames, 2,000 a second), then stopped |

So DVS refuses another rate exactly as the AVIOs do and as we now do, and
Dante Controller itself keeps such routes from being made. Afterwards the
routes added for the check were cleared; DVS 01 and 02 stayed routed to
vd-virgil as before. M9 is done.

## M8: Raspberry Pi 4 and Windows/macOS (done, 2026-12-15)

### Where M8 stood

- Windows: vd-virgil has run at the shop since check 5 on the portable path:
  plain sockets with one `send_to` or `recv_from` per packet (`sys.rs`),
  multicast joins and sends through socket2 (checks 7m, 7r, 7w), ICMP errors
  skipped, and Virgil's own scheduling for the audio thread (M6). Linux-only
  are the batched calls (`sendmmsg`, `recvmmsg`), `CLOCK_TAI`,
  `clock_nanosleep` and `SCHED_FIFO`. PTP is timestamped in user space on
  every system.
- macOS: never built. The portable fallbacks cover it, but there the audio
  thread gets no real-time scheduling, sleeps relative to now, and the
  routes file would go under `~/.local/state`.
- Pi 4: `tools/measure-pi.sh` is ready (tested on the netns bench); no
  aarch64 build and no numbers yet.

### Compile checks for the Pi and macOS (2026-12-14)

With the Rust targets `aarch64-unknown-linux-gnu` and `aarch64-apple-darwin`
installed on the Windows PC, `cargo clippy --workspace --all-targets --target
T -- -D warnings` is clean for both. These are type checks: nothing is linked.

### What the audio path costs on Windows (2026-12-14)

The `load` example (`crates/dante-net/examples/load.rs`) runs two audio
threads in one process that send each other CH channels each way on
127.0.0.1, shaped as the device's unicast flows: 8 channels a flow, a socket
per flow each way, 32 frames a packet (1500 packets a second a flow), a 1 ms
tick, real-time scheduling. It counts the process's CPU time exactly: cycles
on Windows (the tick-sampled process times agree within 3 points),
`CLOCK_PROCESS_CPUTIME_ID` on Linux. Same PC, back to back, Windows 11 and
then WSL2 (Ubuntu 24.04, the netns bench's VM), 20 to 30 s a run. Percent of
one core for one device (half the process):

| | 64 ch each way | 128 ch each way | 64 ch, nothing sent | 128 ch, nothing sent |
|---|---|---|---|---|
| Windows: one call per packet | 17.2, 17.8 % | 32.7 % | 2.3 % | 3.6 % |
| Linux (WSL2): `sendmmsg`, `recvmmsg` | 9.1, 9.3 % | 14.7 % | | 3.8 % |

Every run carried its packets (24,000 or 48,000 a second each way, at most
5 late in a run).

- Waiting on empty sockets each tick costs the same on both systems (the
  "nothing sent" columns). The difference is the work per packet: at 128 ch,
  about 6 µs per packet sent or received on Windows against 2.3 µs on Linux,
  loopback delivery included.
- USO and URO (Windows' segmentation offloads) would not help: each flow
  sends one or two packets a tick, each flow on its own socket.
- Only RIO could cut the cost per packet on Windows. Whether it is worth its
  size needs a prototype measured with `load`.
- On loopback the process pays for both ends' kernel work. On a network
  adapter part of the receive work runs outside the process, so these are
  upper bounds for a device.

### macOS: clock, sleep, real-time thread, state folder (2026-12-14)

What Virgil does on macOS (`protocol-facts.md` section 5, "Virgil's audio
threads on macOS"), now in `sys.rs` too, declared by hand as the Windows calls
are (the `libc` crate marks its Mach clock calls deprecated and lacks
`mach_wait_until`):

- `mono_ns` is `mach_absolute_time` in ns, Virgil's own timebase (it was the
  standard library's `Instant` from the first call).
- The audio thread sleeps with `mach_wait_until` to the deadline (it slept a
  relative `thread::sleep`).
- `make_realtime` takes the tick period and asks for the time-constraint
  policy as Virgil does: computation a quarter of the period (at least
  100 µs), constraint half (not below the computation), preemptible. It was
  "unsupported" before. Linux and Windows ignore the period.
- The routes file goes to `/Library/Application Support/virgil-dante`,
  beside Virgil's `/Library/Application Support/Virgil` (it would have gone
  to `~/.local/state`). `VIRGIL_DANTE_STATE_DIR` still overrides it.

Compile-only: clippy is clean for `aarch64-apple-darwin` (and Windows and the
Pi); nothing has run on a Mac. Linux and Windows run as before: `load` at
64 ch on Windows 17.6 % a device after the change (17.2 and 17.8 % before). The test `real_time_threads_sleep_to_the_deadline`
expects the policy granted on macOS, as MMCSS is on Windows.

### vd-virgil built for the Pi 4 (2026-12-14)

The shop's Pi is on Tailscale (the user, 2026-12-14): a Raspberry Pi 4 Model B
(4 GB), Raspberry Pi OS on Debian 13 (arm64, kernel 6.18 PREEMPT), running
released Virgil 0.8.7 from its package as a service (user `virgil`,
`LimitRTPRIO=95`, 8 x 8 channels, latency 2 ms). It has g++ but neither
cmake nor Rust, and `sudo` asks for a password. Its desktop was in use.

- The C interface is built on Windows as a static library for
  `aarch64-unknown-linux-gnu` (`cargo rustc --release -p virgil-dante-capi
  --lib --crate-type staticlib --target aarch64-unknown-linux-gnu`): an
  archive needs no linker, so nothing had to be installed.
- `tools/build-virgil/build-gxx.sh` (new) compiles Virgil's daemon,
  `vd_tone` and `capi_smoke` with g++ alone, as `CMakeLists.txt` does, and
  links the archive. On the Pi under `nice -n 19` with 2 compiles at once:
  58 s. `capi_smoke` passes there and `virgild --help` runs. The same script
  in WSL: 10 s, `capi_smoke` passes.
- Virgil's source is the sparse checkout (64beaeb, 0.8.8). Its changes since
  v0.8.7 in `src/` and `include/` are error reporting and diagnostics only
  (a bind-denied flag, the PTP start error, diagnostics), nothing on the audio
  path, so it compares fairly with the Pi's 0.8.7.

Nothing Dante has run on the Pi yet: no vd-virgil device, no measurement.

### Pi 4: released Virgil against vd-virgil, 64 ch each way (2026-12-14 18:48, shop)

`tools/measure-pi-ab.sh` (new), started by the user with one `sudo` on the
Pi: the Pi's own `virgild` service ran released Virgil 0.8.7
(`/usr/bin/virgild`) and then vd-virgil (built above), each with a copy of the
Pi's config at 64 x 64 channels, so both under the service's user,
capabilities and limits, through a temporary override in `/run`. The peer
was our `sine` example on Elite1 (64 x 64, Elite1's Virgil service stopped),
routed both ways with `route`. Each phase was measured for 60 s with
`tools/measure-pi.sh` once all 128 channels showed 0x0009 and packets flowed
both ways. Back to back, same conditions: governor `performance`, never
throttled, the Pi's desktop in use (Claude Desktop, Chromium) throughout.

| Pi 4, 64 ch each way, latency 2 ms | released Virgil 0.8.7 | vd-virgil |
|---|---|---|
| process CPU (schedstat) | 62.7 % of one core | **37.5 %** |
| its Dante threads | 48.7 % (`flows_TX` 24.1, `flows_RX` 16.9, `virgil-dante` 7.7) | **23.6 %** (`dante-audio` 23.1, control 0.5) |
| Virgil's engine thread (`virgild`) | 13.5 % | 13.2 % |
| context switches of the Dante threads | about 4,050/s | about 1,070/s |
| UDP in / out | 12,209 / 12,202 per s | 12,153 / 12,133 per s |
| system busy (4 cores) | 40.6 % | 20.8 % |

No receive or send buffer errors on the Pi in either phase. What the peer
received from the Pi had no late packets, gaps or missing samples in its
whole 300 s.

- The Dante side, which is what this library replaces, costs 48 % of
  released Virgil's: the plan's "half of today" for the Pi. The whole process
  costs 60 %, as Virgil's engine thread (about 13 %) is the same in both.
- Afterwards the service was back on its own config (8 x 8) and Elite1's
  Virgil service running.

Seen on the way:

- Released Virgil keeps its receive subscriptions across a restart, even to a
  smaller channel count: back at 8 x 8 it had RX 1-8 subscribed to `vd-peer`
  again. They were cleared with the new `route clear` (0x3010 with no
  source), leaving the Pi as found, with no receive routes.
- Our receiver (the `sine` peer) did not notice that its transmitter
  restarted under the same name (released Virgil replaced by vd-virgil,
  same name and address): its subscriptions stayed at 0x0009 and no
  packets came until they were cleared and made again. Fixed in the next
  section.
- Over SSH, Elite1's `sc stop Virgil` takes about 10 s (stop pending); the
  peer must wait for it, or it cannot bind ARC port 4440.

### A receiver asks again when a flow's media stops (2026-12-14)

The Pi run above showed it: a transmitter that restarts under the same
name and address forgets the flows it had, and nothing told our receiver,
which kept showing 0x0009 with no media. An AVIO receiver asks again: with
no media coming, AVIO-DAO2 sent a new 0x0100 for the same channels about
every 5 s (`docs/protocol-facts.md` section 7, Virgil check 3).

Now ours does the same. The audio thread counts each receive socket's
packets (one store per socket and tick), and the control thread hands the
counts to `Receiver::note_media` four times a second. A running unicast flow
whose count has not moved for 5 s (`MEDIA_TIMEOUT`) is asked for again on
the same port; the audio thread keeps receiving there meanwhile. The old
flow is not stopped: a restarted transmitter may have given its handle to
another flow since, and one that did not restart ends it once our
keepalives stop, which go only where media comes from. Multicast flows are
not asked for.

Tests: `a_flow_that_brings_no_media_is_asked_for_again`,
`multicast_flows_are_not_asked_for_again`; the `flow_receive` fuzz target
now reports media counts that move or stand still (478,450 runs in 3
minutes on Windows, no failure). On the netns pair, vd-b
receiving 8 channels from vd-a, vd-a killed (`kill -9`, no goodbyes) 10 s
in and started again at once with the same name: before, vd-b got nothing
for the remaining 35 s and sent no second request; after, media came again
5 s after it stopped (from 10.5 s to 15.5 s), with one more request and
reply.

Audio path, before (HEAD) and after, in turns, WSL, library only, 64
channels one way (`ONEWAY=1 tools/audio-bench.sh pair 64 40 --no-sine
--no-check`), four runs each:

| | before | after |
|---|---|---|
| receiver (vd-b) CPU | 4.3, 4.0, 4.0, 4.0 % | 4.0, 4.1, 4.0, 4.1 % |
| sender (vd-a) CPU | 8.2, 7.9, 7.6, 7.6 % | 8.2, 7.8, 7.9, 8.0 % |
| late packets at the receiver | 25, 0, 112, 0 | 0, 2240, 0, 0 |

No change. The late packets came in single runs on both sides, with the
receiver's thread waking more than 2 ms late at those moments (7 times in
the 2240 run, between 14 and 26 s): WSL's scheduling, not the change.

### RIO prototype on Windows (2026-12-14)

The `rio` example (`crates/dante-net/examples/rio.rs`, new) runs only the
socket work of `load`'s shape: two threads in one process send each other
FLOWS flows on 127.0.0.1, a socket per flow each way, 777-byte packets,
1500 a second a flow, a 1 ms tick, real-time scheduling, and counts CPU as
`load` does (its counter now in `examples/common/cpu.rs`). Three ways:

- plain: the audio thread's `Outbox` and `Inbox` as they are (on Windows a
  call per packet, and a `recv_from` per socket a tick that finds nothing);
- poll: plain with one `WSAPoll` over the receive sockets a tick, reading
  only those with something waiting;
- RIO: one registered buffer and one polled completion queue a thread, a
  request queue per socket, each socket's sends committed with one call a
  tick, used receive buffers posted again in batches and committed once
  fewer than half of 16 are waiting. Reading the completion queue needs no
  system call.

The RIO declarations follow the Windows SDK headers. Its request queues
reserve room in the completion queue for their receives and sends, so the
completion queue is sized for both (`RIOCreateRequestQueue` refused with
WSAENOBUFS otherwise), and RIO sockets refuse the non-blocking switch, which
they do not need. Every run carried every packet with no errors.

Same PC, Windows 11, then WSL2, runs in turns, 15 to 20 s each. Whole
process (both ends, both ends' kernel work on loopback), % of one core, and
CPU per packet sent or received:

| | 64 ch each way | 128 ch each way | 64 ch, nothing sent | 128 ch, nothing sent |
|---|---|---|---|---|
| Windows, plain | 26.6, 26.7, 27.1 % (5.5 to 5.6 µs) | 48.8, 48.9, 48.9 % (5.1 µs) | 3.3, 3.5 % | 4.9, 5.0 % |
| Windows, poll | 27.1 % (5.6 µs) | 50.9 % (5.3 µs) | 3.2 % | 3.7 % |
| Windows, RIO | **21.1, 22.3, 22.5 %** (4.4 to 4.7 µs) | **40.1, 40.2, 40.4 %** (4.2 µs) | **1.2, 1.3 %** | **1.2, 1.2 %** |
| Linux (WSL2), plain: `sendmmsg`, `recvmmsg` | 11.6 % (2.4 µs) | 19.1 % (2.0 µs) | 3.5 % | 4.8 % |

- RIO cuts the socket work by 17 to 21 %: about 2.5 points of a core per
  device at 64 channels each way, 4.3 at 128.
- About 40 % of that is waiting on empty sockets, which RIO makes free (1.2 %
  is the tick's wake-ups alone). The rest is the work per packet: net of
  waiting, 4.9 µs plain against 4.3 µs with RIO, and 1.7 µs on Linux.
- `WSAPoll` does not help: the poll costs about what the empty reads did.
- What is left is the Windows stack's own work per packet, which neither
  way changes. On loopback the process pays for both ends; on a network
  adapter part of the receive work runs elsewhere.
- In the audio path RIO would take every socket the audio thread uses
  (unicast receive and send, the multicast send socket with an address per
  packet, the group sockets), and the control thread sends keepalives on
  the receive sockets, which was not tried on a RIO socket. Not done: the
  user's call.

Latency, the same runs with `--latency`: only A sends; B takes packets as
fast as it can instead of ticking and notes when each appears. Each packet
carries the time just before its send call, so this is the one-way time
through the stack and the receive call. A's sends a tick: from before its
first send call to after its last. Two rounds of 20 s each way, Windows,
median / 99 % / 99.9 %:

| | 1 flow, through the stack | 8 flows (64 ch), through the stack | 8 flows, A's sends a tick |
|---|---|---|---|
| plain | 22 / 72 / 230 and 1188 µs | 14 / 48 / 167 and 565 µs | 116 / 172 / 469 µs; 117 / 176 / 446 µs |
| RIO | 19 and 20 / 50 and 54 / 194 and 170 µs | **8** / 40 and 42 / 155 and 226 µs | 109 / 176 / 438 µs; 110 / 175 / 432 µs |

- RIO adds no latency: through the stack it is a few µs faster (8 against
  14 µs median at 64 channels), and sending a tick's packets takes the same.
- The 99.9 % figures change places between rounds, and every run of either
  had a worst case of 2.0 to 2.3 ms: Windows scheduling, not the sockets.
- In the device a packet waits for the receiver's next 1 ms tick anyway, so
  a few µs either way do not change what latency it can run at.

### RIO in the audio path (2026-12-14)

On Windows the device's media now goes through RIO where the system has it
(`crates/dante-net/src/rio.rs`, new; `AudioSettings::registered_io`, on by
default; `VIRGIL_DANTE_NO_RIO` in the environment turns it off in the C
interface). The audio thread owns one registered buffer and one completion
queue over every unicast receive socket and every transmit socket, the
multicast sender included (an address with each packet). The group sockets
stay ordinary.

Two things the prototype did not show, found by the module's tests:

- A RIO socket cannot be cloned (`WSAENOTSOCK`), and `send_to` on it fails.
  So the control thread no longer sends the receive flows' keepalives or
  reads what comes back to the transmit sockets: the audio thread sends the
  keepalives every 250 ms through RIO, takes those that come back, and
  publishes, per transmit socket, where the last came from and how many
  came; the control thread hands them to the transmitter as before.
  Without RIO nothing changes.
- A datagram that comes while none of a socket's receive buffers is posted
  is lost, where an ordinary socket would hold it. Each receive socket has
  48 buffers, posted again every tick once a sixth wait, so at least 40 are
  posted: 26 ms of one flow for a thread that wakes late.

The receive path's per-packet work is one function now (`take`) for both
ways; the send path writes into an `Out` that is the old batch or a RIO
queue.

Before and after with `load` (now with RIO sockets on Windows where the
system has them; `--no-rio` for ordinary ones), same PC, Windows 11, 20 s
runs in turns: the build before this change, this one, and this one with
`--no-rio`. Whole process (both ends), % of one core:

| | 64 ch each way | 128 ch each way | 64 ch, nothing sent |
|---|---|---|---|
| before | 33.0, 32.6, 32.9, 32.0, 31.8 % | 59.6, 60.0 % | 3.8 % |
| after, RIO | **27.9, 26.9, 27.1, 27.0, 27.1 %** | **50.7, 49.8 %** | **1.8 %** |
| after, `--no-rio` | 33.2, 31.6 % | 59.2, 59.1 % | 3.9 % |

- RIO takes 16 % off the audio thread's whole cost: per device 16.2 to
  13.6 % of a core at 64 channels each way, 29.9 to 25.1 % at 128, and
  half of what waiting on empty sockets cost.
- Without RIO the reworked thread costs what it did.
- Every run carried every packet. Some runs of both builds had a few late
  packets a second (and as many gaps), with wake-ups up to 2 ms late: this
  PC's scheduling.

### Shop check 8r: vd-virgil on RIO (Elite1, 2026-12-14 20:31, run remotely)

Kit 8r (the Virgil check, `-ReceiveOnly -Unattended`, built from dbc7fcd
with a log line that says when media goes through RIO) over SSH; RX 1
routed with the `route` example run on Elite1 (`CH1@AVIOAI2-61b6ac`).
AVIOAO2 CH1 was still routed to vd-virgil TX 1 and cabled into AVIOAI2's
input CH1.

- Virgil's log: `media through registered I/O (RIO)`.
- RX 1 heard vd-virgil's own TX 1 back through AVIOAO2, the cable and
  AVIOAI2 (unicast both ways): -42.7 dBFS, steady, 0 gaps, 11.58 ms round
  trip, in every report from 42 to 47 minutes after the start; as in 7r
  and 7w with ordinary sockets.
- Keepalives both ways, over the 10 s recording: vd-virgil's receive
  socket sent AVIOAI2 `13 37` every 250 ms (40) while taking its 3,000
  packets a second (30,068 in 10.0 s, none missing); AVIOAO2 sent its
  empty keepalives to our transmit socket (34) and got our 1,500 packets a
  second (15,035). Both flows held for 47 minutes, which neither AVIO does
  without keepalives.
- Virgil's diagnostics over 47 minutes: 5 gaps of one or two packets
  (0.3 to 0.7 ms), 8 packets older than the 4 ms receive latency (up to
  4.7 ms), the sending thread's worst wake-up 3.25 ms late. Earlier checks
  on ordinary sockets had the same on Elite1 (2 gaps in 15 minutes in
  Virgil check 2, 1 in 12 in 7r, packets up to 4.6 and 5.0 ms old). RIO
  would lose a packet only with its 40 posted receive buffers full: 13 ms
  of this flow with no tick.

A RIO socket's multicast send (the address with each packet) has not met a
device yet: it needs a multicast flow made in Dante Controller. The results
are in the gitignored `results/elite1-2026-12-14-check-8r`.

### Home check 8m: a multicast flow through RIO meets DVS (2026-12-15)

At home: vd-virgil on the owner's PC (kit 8r's binaries, the kit run by the
owner in an administrator PowerShell with `-MulticastOnly -Unattended
-PtpLeader`, `-Interface` its wired address), Dante Virtual Soundcard on
a second PC on the same switch, Dante Controller on the owner's PC.

- Dante Controller made multicast flow 64 of TX 1 and TX 2 on vd-virgil
  (Virgil logged `multicast flow 64 sends transmit channel(s) [1, 2] to
  239.255.217.24:4321`); vd-virgil TX 1 and TX 2 routed to DVS's RX 1 and
  RX 2 showed "Connected (multicast)" and DVS's inputs a level. DVS joined
  the group (IGMPv3) and sent vd-virgil no flow request.
- 5 s of the group recorded in full on the owner's PC: 15,031 packets,
  3,000 a second, each 16 samples after the one before, at most 2.55 ms
  apart, IP TTL 32, DSCP 46, 113-byte datagrams, as with ordinary sockets
  in check 7m. TX 1 holds 250 Hz and TX 2 500 Hz at -23.0 dBFS RMS: the
  kit's signal. The kit's own 10 s recording held 30,068 packets, all 16
  samples apart. (Its packets are cut to 128 bytes by pktmon, so only 13 of
  each packet's 16 frames are in it: decoded, the tones read 16/13 too
  high. Decode tones from a full-length recording.)
- DVS received for 4 minutes (11:24 to 11:28); vd-virgil sent the flow for
  10. Virgil's diagnostics over the 11 minutes: the sending thread's worst
  wake-up 2.0 ms late, 0 late sends, no warnings in the log. vd_tone, the
  kit's tone player, fell behind 14 times on this busy PC (Virgil sent
  silence in its place, up to 157 ms): the test app, not the network side.

Two things stood in the way first, neither in the library:

- No clock leader. DVS is "Follower Only" (Dante Controller's Clock
  Status) and the network had no other Dante hardware, so nothing sent PTP
  (none in 20 s recorded), vd-virgil's clock ran free and its audio stayed
  muted. The kit's new `-PtpLeader` sets Virgil's `[ptp] master_capable`:
  vd-virgil then leads 4 s after the start, counts as locked and unmutes,
  and DVS follows it.
- Released Virgil on the DVS PC. While it ran there, DVS's routes stayed
  "Unresolved: cannot find this channel on the network": the PC asked for
  TX 1, TX 2 and the bund record every 10 s, vd-virgil answered each within
  0.5 ms, and nothing joined the group. Once the owner stopped Virgil there,
  DVS joined the group and from then on only refreshed the records it had
  (every 98 s). Why is not known.

M8 has no step left. Facts in `docs/protocol-facts.md` sections 2 and 6.
The recordings and the kit's results are in the gitignored
`results/home-2026-12-15-check-8m` (they hold the DVS PC's packets, a
household PC's).

## M7: Multicast, 128+ channels (started 2026-12-14)

### Shop check 7w: Dante Controller and our 0x3200 (Elite1, 2026-12-14 17:26, run remotely)

Kit 7w (the 7r kit, `-ReceiveOnly`, built from 40e75dc) over SSH, Dante
Controller through Remote Desktop.

- vd-virgil received AVIOAI2's multicast flow (CH1 -> RX 1, CH2 -> RX 2,
  "Connected (multicast)"); RX 1 heard TX 1 back through the cable at
  -42.7 dBFS, steady, 0 gaps, 11.58 ms round trip, as in 7r.
- Dante Controller read our 0x3200: vd-virgil's Latency tab showed
  "AVIOAI2-61b6ac @ 4 msec" (in 7r, with an empty list, it had nothing to
  show).
- Deleting the flow: no warning. vd-virgil asked AVIOAI2 for unicast
  0.29 ms after AVIOAI2's goodbye for the group and left the group 0.37 ms
  after it; AVIOAI2's chan records changed 1.07 s later, which is when 7r
  moved. RX 1 kept the tone, 0 gaps, the same 11.58 ms
  (`captures/owner-shop/elite1-2026-12-14-vd-virgil-group-goodbye-to-unicast.pcapng`).
- Controls, with the flow made again: routed to AVIOAO2 CH2, the delete
  warned "AVIOAO2-2fc3a0 is receiving from this multicast flow" (answered
  No). Moved to released Virgil on the Pi (RX 1, multicast), the warning
  still named only AVIOAO2, whose route was gone by then, and not the Pi.
  So Dante Controller counts neither released Virgil nor vd-virgil as
  receivers of a flow; it asks AVIOAO2 with other requests (protocol
  0x2809, 0x3400 and 0x3600, `captures/owner-shop/elite1-2026-12-14-dc-arc-avioao2-receives-multicast.pcapng`).
- Put back: no multicast flow on AVIOAI2, no routes to the Pi or AVIOAO2
  CH2, AVIOAO2 CH1 <- vd-virgil TX 1 as before; Virgil's service running.

So vd-virgil matches released Virgil here. Getting the warning would mean
answering 0x2809 0x3400 and 0x3600 as the AVIO does: more than Virgil does,
and their records are not decoded.

### 0x3200: the flows a device receives (2026-12-14)

Recorded at the shop: Dante Controller routing AVIOAI2's multicast flow to
released Virgil on a Pi (`captures/owner-shop/elite1-2026-12-14-dc-virgil-pi4-receives-multicast.pcapng`,
facts in "0x3200 with a receive flow"). Our 0x3200 answer listed no flows;
it now lists each running receive flow, unicast or multicast, numbered from
1, with what released Virgil's record holds: its own address and port, the
receive channel each slot feeds, status 0x0009 and the receive latency. The
layout is netaudio's (the record first, then its blocks), so netaudio can
read it too, and pages stop at what fits in a packet. The unit test checks
the Pi's answer and ours give the same fields.

Bench: vd-b answered nothing before a route; one flow at its unicast port
with RX 1 and 2 once routed; the same flow at port 4321 once vd-a made
multicast flow 64; unicast again after the delete.

Dante Controller asks 0x3200 only after a subscription change, and flows
are listed only once they run, so it may learn of a unicast flow only at
the next change, as with released Virgil. Check 7w (above) showed it reads
the list, and that it gives the delete warning for neither Virgil.

The `flow_receive` fuzz target had not been built since the receiver
learned multicast (step 5): it lacked the new fields and its checks
allowed neither status 0x000a nor flows beyond one per port. Fixed, with
multicast locations in its input; 423 k runs in 3 minutes, no failure.

### After step 6: the group goodbye and 64 transmit flows (2026-12-14)

- **Unicast a second sooner when a multicast flow goes.** At the delete in
  check 7r, AVIOAI2 gave up the flow's group (TTL 0 on its `in-addr.local`
  claim) 1.08 s before its chan records lost `b.2`, and vd-virgil waited
  for the chan records. A device now takes such a goodbye, from port 5353
  and from the address of a transmitter whose flow it receives on that
  group, as the end of the flow: those channels go unicast at once, and
  stay unicast while the transmitter's chan records still point at the
  group (the claim announced again ends that). `discovery::group_claims`
  reads the claims out of a response; its unit test uses the 7r goodbye
  (frame 206), and the `dns_message` fuzz target runs it (2.38 M runs in 5 minutes, no failure).
  Bench: vd-b received vd-a's multicast flow 64, then a goodbye for its
  group came from vd-a's address while the flow went on. vd-b asked vd-a
  for unicast 0.16 ms after the goodbye and left the group 11 ms later
  (status 0x0009); the build before stayed on multicast (0x000a). A real
  delete still moves vd-b to unicast 1 ms after the last group packet.
- **64 transmit flows.** A device took at most 32 (`max_tx_flows`) while
  its 0x1000 answer reports 64, as released Virgil's does, and Dante
  Controller numbers a new multicast flow from the top of those 64 (flow
  64 on vd-virgil and on the Pi). The default is now 64, shared by unicast
  and multicast flows as their numbers are, and the audio thread keeps
  state for 128 flows each way: 64 transmit, and 64 unicast receive flows
  plus 16 groups, which its old 64 did not cover.
  Bench: `sine --slots 2` (new: the channels per flow it asks of
  transmitters) on vd-b, 128 channels one way for a minute, so that vd-a
  sends 64 two-channel flows, 96,000 packets a second: 348 M samples
  checked on all 128 channels, 0 wrong; 1,179 packets late (0.03 %) in
  10 of 50 seconds, the sender at 40 % of a core and the receiver never
  waking late. CPU at 128 × 128 in eight-channel flows is unchanged:
  18.1 to 18.5 % per process (17.5 to 19.7 before).

### Step 6: 128 channels each way (bench, 2026-12-14)

The netns pair in WSL2 Ubuntu 24.04 (vd-a 10.77.0.1, vd-b 10.77.0.2), two
`sine` devices on TAI (`--no-ptp`), 48 kHz, 24 bits, 32 frames per packet,
8 channels per flow, receive latency 4 ms, 1 ms tick. Nothing in the code
changed: 128 channels already worked. The PC was about 45 % busy with
other work throughout, so every figure below was taken in the same hour.

| Test | Result |
|---|---|
| 128 × 128 both ways, 2 minutes, every sample checked | **pass.** 16 flows each way, 2.80 M packets each way. 1.43 billion samples checked, all 128 channels each way: 0 wrong. The VM stalled four times (worst at 26 s, both devices waking 7 ms late), and each stall dropped 16 to 128 packets as late; otherwise the oldest packet was 2.4 to 2.6 ms old. The first run checked channels 1 to 64 only (714 M samples, 0 wrong): `sine` had sines for 64 channels and counted the rest as "other". It has them for 512 now. |
| CPU, 128 × 128, library only | **pass:** 17.8 and 17.5 %, 17.9 and 19.7 % per process (two runs), where released Virgil 0.8.7 measured **28.0 and 29.9 %** at 64 × 64 in the same hour (`tools/baseline.sh 40 64`; 25.8 and 26.2 % in M0). With the test signal and the checker running: 23.3 and 23.1 %. |
| 256 × 256, library only (samples not checked) | flows up: 32 each way, 1.7 M packets each way in 40 s, 33.1 and 32.8 % per process. |

The plan's acceptance, "at or below the 64 ch CPU of today", reads against
its targets table, where "today" is released Virgil 0.8.x.

CPU, library only (`--no-sine --no-check`), 40 s runs, % of one core:

| | 64 ch | 128 ch | 256 ch |
|---|---|---|---|
| Both ways, each process | 10.7, 10.7 | 17.5 to 19.7 | 32.8, 33.1 |
| One way, sender | 9.0, 8.9 | 14.3, 14.0 | |
| One way, receiver | 4.8, 4.8 | 6.9, 6.9 | |

M4 recorded 7.7 % and 3.9 % for 64 channels one way. Its code (8bae094),
built and run in the same hour alternately with today's, measured 8.9 and
8.6 % (sender) and 4.7 and 4.5 % (receiver); today's 8.9 and 8.8 %, 4.7 and
4.7 %. The rise is the busy PC, not the code.

Where the audio thread's time goes at 128 × 128 (timed inside the thread,
a change not kept), in points of one core: `sendmmsg` 10.1, `recvmmsg` 3.2,
our own work 5.0 (clearing the receive ring ahead 0.65, decoding into the
ring 2.1, reading the ring and encoding 2.2, publishing the counters
0.01). On veth the sender's call also runs the receiving side's network
stack, so on real Ethernet the sender pays less. Packets set the cost, not
our code; fewer system calls (plan lever 3, one receive socket for every
flow) would save some of the 3.2.

Limits found: a device took at most 32 transmit flows (`max_tx_flows`, a
socket each), so a two-channel AVIO, which takes at most 2 channels per
flow, would have found the limit at 64 channels; 64 since (above).
Receiving takes at most 64 flows (`MAX_RX_FLOWS`): 128 channels from
two-channel flows, 512 from eight-channel ones.

To run it:

    sudo tools/audio-bench.sh pair 128 120 --no-ptp                        # checked, both ways
    sudo tools/audio-bench.sh pair 128 40 --no-ptp --no-sine --no-check    # CPU
    sudo ONEWAY=1 tools/audio-bench.sh pair 128 40 --no-ptp --no-sine --no-check
    sudo tools/baseline.sh 40 64                                           # released Virgil

### Shop check 7r: vd-virgil receives AVIOAI2's multicast flow (Elite1, 2026-12-14 15:37, run remotely)

Kit 7r (step 6 and `-ReceiveOnly`; unattended it waits for a go-receive
file) over SSH, Dante Controller through Remote Desktop. AVIOAO2 CH1 was
still routed to vd-virgil TX 1 by unicast, and AVIOAO2's output CH1 is
cabled into AVIOAI2's input CH1.

- Dante Controller made "Multicast Flow 2: CH1,CH2" on AVIOAI2 ("supports
  up to 2 channels per flow"); its bund: 239.255.109.137:4321, fpp 16.
- Routing AVIOAI2 CH1 -> vd-virgil RX 1 and CH2 -> RX 2: vd-virgil joined
  the group (IGMPv3) 0.33 s after looking up CH1 and sent AVIOAI2 no flow
  request; Dante Controller showed "Connected (multicast)" for both.
- RX 1 heard vd-virgil's own TX 1 (250 Hz) back through AVIOAO2, the cable
  and AVIOAI2's multicast flow: -42.7 dBFS, steady, 0 gaps, 11.58 ms round
  trip. RX 2 silent (nothing on AVIOAI2's input CH2).
- The group's packets at Elite1 over 10 s: 30,065 (3001/s) from port
  61440, TTL 32, DSCP 46, 113-byte UDP, at most 2.2 ms apart.
- Deleting the flow while routed: AVIOAI2 sent its chan TXTs without `b.2`
  1.08 s after the TTL-0 for its group claim; in that millisecond vd-virgil
  asked AVIOAI2 for a unicast flow (0x0100, answered) and left the group;
  Dante Controller showed "Connected (unicast)" and RX 1 kept the tone with
  the same 11.58 ms round trip. Dante Controller gave no warning at the
  delete (it did for AVIOAO2): our 0x3200 receive flow list is empty.
- Routes and flows put back: vd-virgil unrouted, AVIOAI2 has no multicast
  flow, AVIOAO2 CH1 <- vd-virgil TX 1 as before.
- Virgil's diagnostics over the 12 minutes: one 1.3 ms network gap at
  15:40:48, with a 2.7 ms stall of the computer in the same millisecond
  (unicast by then), and 4 packets up to 5.0 ms old (receive latency 4 ms).

To do from it: fall back when the group claim's TTL-0 comes (1 s sooner
than the chan TXT); 0x3200 receive flow records, so Dante Controller knows
what vd-virgil receives (needs a recording of a receiver's 0x3200 answer
with flows, from released Virgil). The capture is
`captures/owner-shop/elite1-2026-12-14-vd-virgil-receives-avio-multicast.pcapng`.

Everything this check needed was done 4 minutes in; the 8 minutes after
added one more of Elite1's known stalls. Since then the kit keeps
listening 3 minutes after its last step (`-Minutes`, which counted the
whole run, 20 by default) and over SSH a file `stop` in the results
folder ends it as Q does.

### Receive (step 5, bench done 2026-12-14)

- Discovery reads a chan TXT's `b.<flow>=<slot>` (`ChanInfo::bundle`) and
  the bund TXT (`BundInfo`: id, nchan, latency, fpp, rate, enc, `a.0`,
  `p.0`), leniently; unit test on AVIOAI2's recorded records, and the
  `dns_message` fuzz target runs it (2.4 M runs, clean).
- The receiver puts a routed channel that is in a multicast flow it can
  take (port 4321, our rate and width, the slot within nchan, a packet
  that fits) into that flow, slot by slot, with no request: state
  `Joined`, status 0x000A. Anything else, a second receive channel on the
  same slot, or more groups than the device has sockets for, gets a
  unicast flow as before. A unicast flow moves to a multicast flow when
  one appears and back at once when it goes (no 250 ms settle then).
- The device has 16 sockets on port 4321 (SO_REUSEADDR; on Linux
  IP_MULTICAST_ALL off, so each takes only its own group) after the
  unicast ones in the audio thread's pool, joins and leaves groups as the
  flows change, and sends no keepalives to multicast flows. It browses
  `_netaudio-bund`, so a flow's bund is cached when announced and a
  channel's `b.<flow>` key finds it at once.
- Found on the bench: the mDNS browser kept only records it was looking
  up, so a resolved channel's TXT never took the `b.64` update. It now
  keeps updates and goodbyes of the records it holds (test
  `a_resolved_instance_takes_updates`).

Bench (WSL netns, two `sine` devices on TAI, 40 s): vd-b received vd-a TX 1
and 2 by unicast; vd-a then made multicast flow 64 of them (0x2201 from the
bench client); 1.1 s later vd-b stopped its unicast flow (0x0101), joined
239.255.85.52 (IGMPv3) and showed 0x000A; when the flow was deleted vd-b
asked for unicast 1 ms after the last group packet and left the group. The
whole run was sample-exact: 0 late, 0 gaps, 0 missing, 0 wrong, 219 silent
frames over both switches (about 2 ms a channel).

Not done: the 0x3200 receive flow list is still always empty (as for
unicast flows; its record layout is not recorded). Next: at the shop,
vd-virgil receives AVIOAI2's multicast flow.

### Transmit (steps 1 to 4, bench done 2026-12-14)

- `dante_proto::arc::flows` reads and writes Dante Controller's 0x2201
  (make a multicast transmit flow), 0x2202 (delete it) and the transmit flow
  list 0x2200 with flows in it, protocol 0x2729, the family Dante Controller
  sends a device whose capability word lacks bit 0x1000 (ours). Tests use
  the recordings of Dante Controller with released Virgil on the shop's Pi
  and with our bench device at home; fuzz target `arc_tx_flows` (12.5
  million runs in 10 minutes on Windows, no crash).
- `Control` keeps the multicast flows: number 1 to 64 from the request, 1
  to 8 transmit channels, a group in 239.255.0.0/16 from a hash of the
  device id and the flow number (a later attempt gives another one), port
  4321, 16 frames per packet. It refuses what it cannot send (another
  rate, encoding or media class, a taken number) with 0x0030, which Dante
  Controller takes quietly, as it did from our device before. 0x2200 lists
  them in pages of 16.
- The transmitter holds them next to the unicast flows: no keepalives, no
  expiry, not stoppable by a receiver's 0x0101. They share one more
  transmit socket (IP TTL 32, DSCP 46, the device's interface).
- mDNS: a `_netaudio-bund` instance per flow (`<flow>@<device>`, the TXT
  keys and order the AVIO publishes), `b.<flow>=<slot>` in the channels'
  chan TXT (updated in place), and the group claimed as
  `<group reversed>.in-addr.local`, an A record of our own address, as
  released Virgil does. When another device answers for that name, the
  flow moves to another group and is published again.
- The C interface keeps the flows in the routes file (`multicast`, the
  number, the channels) and makes them again at the next start.
- `tools/arc-client.py --multicast 1,2 [--flow N]` and
  `--delete-multicast N` send what Dante Controller sends.

Bench (WSL2 netns, `sine` device in vd-a, the client in vd-b, 30 s run):
flow 64 of TX 1 and 2 made, listed as 239.255.85.52:4321 with 16 frames per
packet; 3000 packets/s to the group, all 105 bytes, TTL 32, DSCP 46; every
TX 1 sample equals the one 48 frames later and every TX 2 sample the one 49
later (their sines' periods); sending stopped at the delete, and the flow
list was empty again. mDNS: the claim probed at 0.07, 0.32 and 0.57 s and
announced at 0.82 and 1.82 s, the bund 0.1 s behind it, `b.64=1` and
`b.64=2` at once, and goodbyes for the bund and the claim at the delete.

### Shop check 7m: a multicast flow on vd-virgil (Elite1, 2026-12-14 14:39, run remotely)

Kit 7m (the Virgil check with a step 5 and `-MulticastOnly`) ran over SSH
(`-Unattended`; step 5 waits for a file made over SSH), Dante Controller on
Elite1 through Remote Desktop. AVIOAO2 CH1 was already routed to vd-virgil
TX 1 (unicast) from check 6e.

- Dante Controller's multicast button on vd-virgil's Transmit tab offered
  "up to 8 channels per flow"; TX 1 and TX 2 made "Multicast Flow 64: TX 1,
  TX 2". Virgil logged `multicast flow 64 sends transmit channel(s) [1, 2]
  to 239.255.19.68:4321`, and the routes file gained `multicast 64 1,2`.
- AVIOAO2 moved CH1 to the flow by itself, and CH2 routed to TX 2 joined
  it: both "Connected (multicast)". AVIOAO2's Latency tab for the flow:
  setting 1 ms, average 2.8 ms, peak 3.1 ms, 0 late in 2 minutes (as for
  unicast at Virgil's 1 ms in the earlier checks).
- 10 s of the group (30,133 packets, 3001/s): all from Elite1 to
  239.255.19.68:4321, IP TTL 32, DSCP 46 (Windows kept it), 113-byte
  datagrams, every packet 16 frames after the one before, largest gap
  2.7 ms. Placed by their timestamps, TX 1 holds 250 Hz and TX 2 500 Hz at
  -20.0 dBFS with everything else below -103 dBFS, a click every 48,000
  frames: the kit's signal, unchanged.
- mDNS: `b.64=1` and `b.64=2` in the chan TXT at once; the claim of
  `68.19.255.239.in-addr.local` and the bund probed three times and
  announced at 0.9 s; TTL-0 records for both at the delete.
- Deleting the flow in Dante Controller warned that AVIOAO2 was receiving
  it; after Yes, AVIOAO2 asked for unicast flows 5 ms after the goodbyes
  and showed "Connected (unicast)"; the routes file lost the line. CH2's
  route was removed again afterwards.

Found: the `b.<flow>` keys go out about a second before the bund is
announced, and in that second AVIOAO2 sets up a unicast flow for the
channel, which it stops when the bund comes. The AVIO announces its chan
TXT and bund together; we should hold the keys until the bund is announced.
Done the same day: a new flow's keys wait for its bund's first
announcement (`Responder::is_announced`); on the bench `b.64` now goes out
in the bund's two announcements (0.99 s and 1.99 s after the first media
packet) and not before.

The capture is `captures/owner-shop/elite1-2026-12-14-dc-multicast-flow-on-vd-virgil.pcapng`.
Dante Controller and vd-virgil share Elite1, so their ARC exchange went
over loopback and is not in it.

## M6: C interface and the Virgil swap (bench done, 2026-12-09)

### What works

- `crates/virgil-dante-capi` (library name `virgil_dante`; staticlib, cdylib
  and rlib) implements all 16 functions of `include/virgil_dante.h`: start
  and stop, version, last error, the clock (`vg_dante_set_clock`,
  `vg_dante_set_clock_master`), renames (callback and `channel_name`),
  receive and transmit counters, health, `alt_port` and the network scan.
- Virgil runs its own PTP servo; the device does not (`Config::ptp` off). The
  estimate Virgil publishes is on its own monotonic clock, so the crate
  measures the difference to ours when the device starts (the closest of 7
  readings) and moves every estimate by it. The leader Virgil names is
  reported in the clock answer: locking to it until `ExternalLock`
  (`dante_proto::external_clock`) judges Virgil's clock locked, then locked
  to it; leading when it is our own uuid. Virgil keeps its own lock test to
  itself, so the clock counts as locked once, following a leader, two of
  its estimates in a row have each moved it by less than 1 ms (Virgil's step
  threshold): those come after the step to the leader. A new or lost
  leader, or a jump of 1 s or more, starts over.
- Audio stays muted until then, as a Dante device's does
  (`Config::mute_until_locked`; `docs/protocol-facts.md` section 6,
  "Muting until locked"): nothing is sent, received media is dropped
  (counted only as muted, not as late), keepalives go on, and flows start
  afresh from the media time when unmuted. Virgil's log says when audio
  mutes and unmutes, and warns after 30 s muted. The check costs nothing
  measurable: 64 channels one way, library only, two runs each on the WSL
  bench, sender 7.5 and 7.7 % before, 7.3 and 7.4 % after; receiver 4.0
  and 3.9 % before, 3.8 and 3.8 % after.
- Virgil's rings are used in place (`Ring::from_raw`), with the offsets its
  engine expects: transmit frame f is stamped f + the transmit latency and
  sent at f + the send delay; a received stamp w goes to frame w + the
  receive latency (`docs/protocol-facts.md` section 5, "Virgil's rings").
- Channel names: Virgil's, else `TX n` / `RX n` as released Virgil names
  them; a reset to the Dante default comes back as `RX n` too, since Virgil
  saves only names that differ from its defaults.
- `alt_port` P: ARC on P, the monitoring port on P+1, flow control on P+2,
  the info (control) port on P+3.
- The scan browses arc and cmc for 2.5 s, then reads each device's counts
  and receive channels over ARC, and describes each subscription as
  netaudio does (`receive::subscription::describe`), which is what Virgil's
  control panel colours.
- `tools/build-virgil/CMakeLists.txt` builds Virgil's daemon, its unit and
  loopback tests, its tone tool and our C smoke test (`capi_smoke.c`) from a
  sparse checkout of Virgil (64beaeb5, 0.8.8) against the crate. It stands
  in for Virgil's own build, whose `cmake/` brings its bridge in.
- `tools/virgil-e2e.sh`: two such daemons on the netns bench, a tone from A
  to B, a restart of B, a controller's checks with renames, the scan,
  Virgil's diagnostics. A must stay muted until its clock has stepped to
  B's, and unmute again after B's restart; B, leading, unmutes at once.
  On the bench A unmuted 2 s after its step, and after B's restart it
  muted and unmuted again both ways: when it lost B for a moment (no
  leader), and when B came back before it noticed (a 29 s jump while
  locked); 3 s after the second step each time.
- Receive routes are kept across restarts, as a Dante receiver keeps its
  subscriptions (section 7 of `docs/protocol-facts.md`, Virgil check 4).
  Virgil's interface has no place for them, so the crate keeps a file per
  device name (`saved.rs`; the format, ours, is `dante_proto::routes`, with
  a fuzz target): in `VIRGIL_DANTE_STATE_DIR` (empty: not kept), else
  `%ProgramData%\virgil-dante` on Windows and systemd's
  `$STATE_DIRECTORY`, `$XDG_STATE_HOME/virgil-dante` or
  `~/.local/state/virgil-dante` elsewhere. Written whole (a new file
  renamed over the old) after each route change; at start each saved route
  is routed again (`Device::set_route`) and the device asks for its flow.
  Names the format does not take (outside printable ASCII) are not kept,
  with a warning.

### Acceptance

| Check | Result |
|---|---|
| Virgil's `virgil_unit_tests`, `virgil_loopback_test`, our `capi_smoke` | **pass on Windows (MSVC, VS 18 cmake) and Linux (WSL, g++)** |
| Two Virgil 0.8.8 daemons on virgil-dante, bench, tone A → B 10 s | **10 of 10 s carried the tone** (1 kHz, RMS 0.354 as sent), no dropouts either side; a second run 9 of 10 (one 6 ms gap: A's sending thread woke 6.5 ms late once, a WSL stall Virgil's own diagnostics named) |
| Click offset A → B | **384 frames = 8 ms**, the transmit latency plus the receive latency, as Virgil's model has it |
| Virgil's PTP through the interface | A followed B within 4 s; B led ("Virgil is now the clock leader") |
| Routing with our `route`, status B rx 1-2 | 0x0009 (subscribed, unicast) |
| `tools/arc-client.py --write` against Virgil A | **20 PASS, 0 FAIL**; Virgil logged each rename ("transmit channel 1 renamed to "arc-client-tx" from the network") and the way back |
| Virgil's control panel network scan (bench) | both daemons, their channels, B's two subscriptions "ok" |
| `capi_smoke 192.168.1.65 6 24440` on the owner's home network | device up on 24440-24443; the scan found the household PC (Audinate DvsWin, 8 × 8), Virgil-household-PC (released Virgil) and itself |

The first two-daemon run indexed Virgil's rings by the stamps: B got the
packets but Virgil found them all late or missing (every frame read about the
receive latency too early); our `sine` as the receiver showed A's packets
5.2 ms old against a 4 ms latency. Virgil's own comments give the two offsets
above; with them every check passed.

### Before and after (audio path)

The rings now index through a pointer, owned or lent (`Ring::from_raw`), with
the same bounds check as before. `tools/audio-bench.sh pair 8 45`, HEAD
against the working tree, WSL:

| | Before | After |
|---|---|---|
| CPU per device | 4.4 % | 4.3 % |
| Wrong samples | 0 | 0 |
| Late / gaps (vd-a, vd-b) | 27 / 8, 1 / 8 | 3 / 4, 2 / 2 |

The late packets in both runs come with the VM's wake-ups over 1 ms late (10
of them in vd-a before, 9 in vd-b after), not with the ring.

### The shop kit

`tools/virgil-check.ps1` (with `virgil-check-README.txt`) runs Virgil's
daemon, built on the crate with the runtimes linked in
(`-DVIRGIL_STATIC_RUNTIME=ON`: only Windows' own DLLs), as `vd-virgil` with
its own settings, shared memory and control panel port. It stops the
installed Virgil service for the run and starts it again. `vd_tone` (ours,
on Virgil's client interface) sends 250 x n Hz on transmit channel n with a
click each second, and reports for every receive channel its level, which
transmit channel it carries, the click's delay and gaps. On the bench
(A -> B, two channels): 250 and 500 Hz back at -23.0 dBFS, click +384
frames (8 ms), 0 gaps. Dry runs on the soak server (no Dante devices):
Virgil up on the crate, free-running, every page saved, the engine stopped
through the panel, results zipped.

### Virgil check 1 (Elite1, 2026-12-09 evening)

vd-virgil came up on Elite1, locked to AVIO-DAI2's clock within 50 s (PTP
offset within ±100 µs after) and left the network cleanly (every record
withdrawn). AVIO-DAO2 took its TX 1 and 2 (status 0x0009, nothing counted
late) but played nothing. Our channels advertised Virgil's 6 ms Windows
transmit latency, and the AVIO plays a flow at the latency its transmitter
advertises, while Virgil's stamps already carry that 6 ms: it held each
packet about 7.3 ms (`docs/protocol-facts.md` section 7). Our own flows at
4 ms played.

So the C interface now advertises 1 ms (receivers need only the network's
margin on top of Virgil's stamps), and the send path lets a frame go out
for the advertised latency *less the send delay*: frames Virgil sends
ahead stay useful that much longer, so a wake-up on Elite1 over 1 ms
(8,101 of them in check 1) drops nothing. For our own devices the send
delay is 0 and nothing changes. Two Virgils on the bench, before and
after: the tone 10 of 10 s, vd_tone 250 / 500 Hz at -23.0 dBFS, +384
frames, 0 gaps, both. `VIRGIL_DANTE_ADVERTISE_US` overrides the 1 ms for
tests: Virgil check 2 plays the same route with 1 ms, then 6 ms, and asks
whether the AVIO is heard each time, recording 10 s of our audio packets
in each.

The check also showed AVIO-DAO2 still subscribed to the old kits'
`vd-test`, asking for it every 10 s: what Dante Controller still showed.

### Virgil check 2 (Elite1, 2026-12-09 evening)

Silent at 1 ms and at 6 ms. Decoding our packets to the AVIO answered why:
every sample was 0. Virgil steps its clock by decades when it locks to a
Dante leader (the PC's time to the leader's time since power-on), and
`vd_tone play` kept writing at the frames it chose before the step, so
Virgil mixed silence into our ring. The library read the right place, and
the AVIO counted no late packets at 1 ms. Check 1 had the same fault, so
its 6 ms conclusion above does not stand. The step had not happened on the
bench (both Virgils started on the PC's time) or on the soak server (no
leader).

Fixed in the test, not the library: vd_tone play and listen realign on
Virgil's `clock_steps`, as Virgil's drivers do. `tools/virgil-e2e.sh` now
starts Virgil B on a Dante-like time base and vd_tone before A's step;
before the fix it heard nothing ("rx 1 silent"), after it 250 / 500 Hz at
-23.0 dBFS, +384 frames, 4 of 4 s steady, 0 gaps. Virgil's own
`virgil_tone` does not realign either, so the bench starts it after the
step. The shop kit waits for the clock lock before asking anyone to
listen. Check 3 is the same three steps with sound.

### Virgil check 3 (Elite1, 2026-12-09 evening)

Heard with 1 ms and with 6 ms. Our packets carried vd_tone's tone bit for
bit, its click 6 ms into each second as Virgil's rings put it, and the AVIO
held them 2.1 to 2.6 ms (1 ms) and 7.0 to 7.5 ms (6 ms) with no late
packets. Cabled back through AVIO-DAI2, the tone returned to vd-virgil RX 1
11.58 ms after it was written, steadily. The kit stopped Elite1's Virgil
service for the run and started it again at the end.

Step 3 went silent both ways three seconds after vd-virgil started, for
the remaining 17 minutes: Virgil counted 3 s of sending, and the AVIO
asked for the flow again every 5 s. The audio thread slept for `deadline -
now` in media time, and Virgil's clock step (decades, to AVIO-DAI2's time)
landed between a tick and that sleep, so the thread slept for 57 years.
Steps landing during the sleep were already caught, which is why steps 1
and 2 and every earlier run went through. Now the thread checks for a jump
right before sleeping and never sleeps more than two ticks.
`audio_keeps_running_through_clock_steps` steps the clock by decades 600
times while audio runs: 3 of 3 failures before, 5 of 5 passes after.
`sleeps_follow_the_clock` tests the calculation.

Before and after, `tools/audio-bench.sh pair 8 45`, HEAD against the
working tree, WSL:

| | Before | After |
|---|---|---|
| CPU per device | 5.2 % | 4.4 % |
| Wrong samples | 0 | 0 |
| Late / gaps (vd-a, vd-b) | 11 / 5, 4 / 6 | 3 / 4, 7 / 3 |

The late packets come with the VM's wake-ups over 1 ms late (9 in vd-a
before, 5 in vd-b after). Check 4 asks again in step 3.

### Virgil check 4 (Elite1, 2026-12-10 morning)

Heard in all three steps: 1 ms, 6 ms, and 1 ms again after the restart
that went silent in check 3. Renames from Dante Controller reached Virgil
both ways and Virgil saved them. Dante Controller shows Virgil's version
(0.8.8) as vd-virgil's Firmware Version, and Sync Locked.

Found:

- The analog loop came back only in step 1. vd-virgil released its receive
  flow from AVIO-DAI2 when it stopped, and the restarted vd-virgil never
  asked for it again: our receive subscriptions live in memory only, while
  AVIO-DAO2 kept its route to vd-virgil through both restarts and asked
  again by itself.
- AVIO-DAO2 asks as soon as vd-virgil is back, 4 to 11 s before Virgil steps
  its clock to the leader, and counts the packets of that time in its
  late-packet entry (3535, 13365, 3320). Nothing is heard then; the count
  stays.
- Dante Controller showed a warning triangle on AVIOAO2 CH1's route from
  vd-virgil, while the AVIO itself reported the route as subscribed
  (0x0009). Not explained yet; the late-packet count is one candidate.
- The kit's listener called the returning tone "255 Hz, not vd_tone": at
  -42.7 dBFS, noise adds zero crossings.

### Virgil check 5 (Elite1, 2026-12-10 midday)

Heard in all three steps, and this time the tone cabled back through
AVIO-DAI2 reached vd-virgil RX 1 in all three: after each restart
vd-virgil restored its route from the routes file and asked AVIO-DAI2 for
the flow 3.5 s later, with no one touching Dante Controller. The click came
back 6 ms later with the channels advertising 6 ms, as the AVIO plays at
the advertised latency. The listener now names the returning tone (254
Hz, within its tolerance; the click ringing through the converters may
add the rest).

The window before Virgil's clock step now shows both ways: AVIO-DAO2
counted 13389 late packets in the 10 s before the step, and vd-virgil
dropped 5612 packets from AVIO-DAI2 as late (57 years old by its clock),
which Virgil's diagnostics report as "older than the receive latency" with
a worst age of 1796921187598 ms. One 8.3 ms gap in step 3 came with a
sending-thread wake-up 11 ms late, Elite1's stalls.

### Dante Controller's latency (2026-12-11, bench)

A latency set from Dante Controller (0x1101) changed what our channels
advertise and when a received packet counts as late, but Virgil's receive
ring kept the offset of the latency Virgil started with, so received audio
still played that latency after its stamps. Now:

- Received frames go to their stamp + the latency set, rounded as Virgil
  rounds (`AudioSettings::rx_ring_follows_latency`; the audio thread reads
  the offset once a tick, as it reads the send delay:
  `Audio::set_rx_ring_offset`). Virgil's log says so.
- The latency set is kept with the routes (a `latency` line in the routes
  file, which the earlier reader skips), together with Virgil's own
  setting it replaced, and comes back at the next start while Virgil's
  own setting is still that one; a later change in Virgil's own settings
  wins.
- On a latency change the channels' TXT records are updated in place and
  announced twice with the cache-flush bit (`Responder::update_txt`, RFC
  6762 section 8.4), where they used to be withdrawn and probed again,
  gone from controllers for about a second.
- A received packet stamped more than half the receive ring ahead of the
  media time is dropped (`Stats::early_packets`; the C interface counts it
  in `recv_errors`): it would have been written round the ring onto frames
  still to be played. Seen in the code after check 5, never on the wire.
- `tools/arc-client.py --latency US` sets a device's latency as Dante
  Controller does and reads it back; `tools/virgil-e2e.sh` uses it on B
  and checks that B's click moves by the difference.

Bench: B's latency from 4 to 10 ms moved vd_tone's click from +384 to +672
frames (288 = 6 ms), 4 of 4 s steady, 0 gaps, and B's routes file gained
`latency 10000000 4000000`. The bridge's mDNS in that run: at the change B
sent its 16 chan TXT records with `latency_ns=10000000` (33 in all, two
announcements and one answer), and no goodbye or probe; its only goodbyes
were at its restart, 18 s earlier. Before and after (HEAD against the working
tree, WSL):

| | Before | After |
|---|---|---|
| 64 channels one way, library only (two runs) | sender 7.8, 8.3 %; receiver 3.9, 4.2 % | sender 7.7, 8.3 %; receiver 4.0, 4.3 % |
| `pair 8 45`, CPU per device | 4.7 %, 4.7 % | 4.7 %, 4.7 % |
| Wrong samples | 0 | 0 |
| Late / gaps (vd-a, vd-b) | 0 / 0, 0 / 0 | 0 / 0, 0 / 0 |

Dante Controller's latency menu on vd-virgil works since 2026-12-14 (the
0x1102 directory, below).

### Windows: the audio thread's scheduling (2026-12-11)

In vd-virgil our audio thread sends what Inferno's sending thread used to,
and at the shop Virgil's diagnostics blamed it for late wake-ups (11 ms in
check 5). On Windows it ran at normal priority: `sys::make_realtime` did
nothing there. It now asks for what Virgil asks for its own audio threads
(`docs/protocol-facts.md` section 5, "Virgil's audio threads on Windows"):
MMCSS "Pro Audio" at critical priority, time-critical thread priority, no
power throttling and a 1 ms timer period, undone when the thread ends; and
it sleeps on a high-resolution waitable timer. Virgil's log says whether
the thread got it (`Audio::realtime`).

`cargo run --release -p dante-net --example wakeups -- 30 BUSY` (new: the
audio thread alone, no network, with BUSY threads spinning at normal
priority), this PC (6 logical CPUs), 30 s each, before and after:

| Busy threads | | Wake-ups (of 30,000) | Late > 1 ms | Late > 2 ms | Late > 4 ms | Worst |
|---|---|---|---|---|---|---|
| 0 | before | 29,116 | 751 | 87 | 12 | 6.75 ms |
| 0 | after | 29,819 | 189 | 0 | 0 | 1.90 ms |
| 6 | before | 6,604 | 5,469 | 3,741 | 1,696 | 132 ms |
| 6 | after | 29,988 | 4 | 0 | 0 | 1.65 ms |
| 12 | before | 3,251 | 3,153 | 3,139 | 2,761 | 82 ms |
| 12 | after | 30,004 | 3 | 0 | 0 | 1.69 ms |

The PC was in use meanwhile (a game was running, about half its CPU, at
least by the end), the same for before and after, which ran in turns.
virgild runs in the high priority class, so inside it the old thread was
less starved than in this test; Elite1's stalls (which hit Virgil's own
threads too) may have another cause, and the shop will tell: kit 6d
(`target/virgil-dante-virgil-check-6d.zip`, check 6 on this build and the
device id fix below) carries it. The C library now needs avrt and winmm, which
`tools/build-virgil/CMakeLists.txt` links; virgild still loads only
Windows' own DLLs. Built with Visual Studio: Virgil's unit and loopback
tests and `capi_smoke` pass.

On Linux only the shape of `make_realtime` changed. The WSL bench ran
under the same load, so the previous build and this one in turns, `pair 8
45`, twice each:

| | Previous (a2f61d1) | This |
|---|---|---|
| CPU per device | 6.8, 6.7 %; 6.5, 6.6 % | 6.8, 6.9 %; 6.5, 6.5 % |
| Late / gaps (vd-a, vd-b) | 5 / 5, 14 / 4; 5 / 1, 0 / 1 | 2 / 1, 1 / 1; 3 / 3, 0 / 1 |
| Wrong samples | 0 | 0 |

(4.7 % per device and nothing late on a quiet machine earlier today.) One
earlier run of this build under the load counted 2,152 wrong samples on
vd-a, with 10 gaps; none of the four above did. `sine`'s checker runs
at normal priority and reads the ring behind the audio thread, so a long
stall of it can read frames already reused.

### Dante Controller on the same PC (2026-12-11, owner's PC)

vd-virgil (this build of virgild, its own settings) on the owner's PC,
with Dante Controller 4.16 open there and WSL's adapter disabled:

- **Dante Controller never read it.** Device Info listed the name only;
  Device Config said "Retrieving model information" and "Cannot retrieve
  Device Latency"; in 12 minutes no ARC request came. The cause: our id was
  the adapter's MAC + `0000`, which is also the id Dante's own monitoring
  service on that PC uses (`docs/protocol-facts.md`, "Identity"). The
  service kept asking the first status query every 2 to 3 s and never went
  on. The same with the `device` example, so it is not Virgil's doing; with
  only the last two bytes changed Dante Controller read the device 1.5 s
  after it started. Elite1's own Dante software uses Elite1's MAC + `0000`
  too, so every shop check since check 1 had the same clash there; it did
  not show because the shop's Dante Controller runs on another PC.
  **Fixed:** `Config::with_mac` makes MAC + `0001`. Dante Controller then
  read vd-virgil at once: model, firmware 0.8.8, address, MAC, "Latency
  4.0 msec" (disabled).
- **Its latency menu does not reach us yet.** Telling it vd-virgil's range
  (0x8306 0.5 ms, 0x8302 200 ms) enabled the menu (0.5, 1, 2, 5 ms and the
  current 4.0); choosing 5.0 and confirming showed 5.0, but nothing went to
  vd-virgil, and a reload showed 4.0 again. So the range stays out of the
  answers (a menu that silently does nothing is worse than a disabled one),
  and the C interface only refuses a 0x1101 outside Virgil's 0.5 to 200 ms,
  which its receive ring holds. (Solved 2026-12-14: Dante Controller also
  needs the latencies marked settable in the 0x1102 directory; the range is
  shown again.)
- Mute Status showed "Unmuted" while vd-virgil was muted waiting for a
  clock (no PTP leader at home), as at the shop.

### Virgil check 6e (Elite1, 2026-12-14 afternoon, run remotely)

Kit 6e (44d7d86) is check 6d plus a step 4: Dante Controller's latency
menu on vd-virgil. Run from the owner's PC: the kit over SSH (Tailscale,
`-Unattended`), Dante Controller on Elite1 through Remote Desktop.

- Dante Controller on Elite1 showed vd-virgil's Device Latency enabled
  (4.0 msec, choices 0.5, 1, 2, 4, 5); 2.0 msec and Yes changed it, the
  custom-latency warning went, and Virgil logged "a controller set the
  latency to 2000 us"; the routes file kept `latency 2000000 4000000`.
  The 0x1101 itself is not in the recording: Dante Controller ran on the
  same PC, so it went over loopback, which pktmon's NIC capture misses.
- AVIOAO2-2fc3a0 had no routes (since the multicast test that morning), so
  steps 1 to 3 had nothing to play and the unattended run answered no
  questions. Routed afterwards (AVIOAO2 CH1 <- vd-virgil TX 1): green, and
  its Latency tab showed "vd-virgil @ 2 msec", average 3.3 ms, peak 3.7 ms,
  late 0 over 30 s (early packets count as setting plus earliness, as in
  run 7).
- Run over SSH, the sending thread woke late more often than in 6d at the
  console: over 0.5 ms 188,336 times (6d: 34,308), over 2 ms 7 (6d: 0),
  worst 2.9 ms (6d: 1.9 ms), all within the 6 ms transmit latency, 0 late
  sends. Whether the SSH session or the Remote Desktop session (or the
  owner's Chrome Remote Desktop running on Elite1) made it worse is not
  known.

### Virgil check 6d (Elite1, 2026-12-14 morning)

Kit 6d: check 6 on the build with the Windows scheduling and the id
MAC + `0001` (results-virgil-ELITE1-20261214-101453, kept outside the
repository). The owner ran it at the shop with the loop cable in.

- **Heard in all three steps**, and the tone came back to vd-virgil RX 1
  in all three with 0 gaps in every listener report: the click 556 frames
  (11.58 ms) round trip with the channels advertising 1 ms, 796 (16.58 ms)
  with 6 ms, so the AVIO plays at the advertised latency as before.
- **Muted until the lock:** each start unmuted 7 s after it began (the
  clock step 4 s in, the lock 2 s later). AVIO-DAO2 kept its subscription
  through the muted seconds and played again without anyone touching
  Dante Controller.
- **The sending thread's wake-ups on Elite1** (Virgil's diagnostics, step
  3, 252 s of sending): worst 1.92 ms late; over 1 ms 350 times, over 2 ms
  never; 0 late sends. Check 5 had an 11 ms wake-up and an 8.3 ms gap, and
  the M4 runs up to 121 ms. Longest computer stall 2.6 ms. So the real-time
  scheduling (above) was what Elite1 lacked.
- Three late deliveries by vd_tone itself (9.5, 6.3 and 0.9 ms, 10:20:22
  to 10:20:48, while screenshots were taken): the test app's own thread,
  not ours.
- Dante Controller on the shop PC now read vd-virgil fully: Status shows
  Sync Status "Locked", Frequency Offset 23 ppm, Mute Status "Unmuted",
  address, MAC and utilization (5 Mbps out, 4 in); Device Config shows the
  latency 4.0 msec, disabled. Renaming TX 1 and RX 1 from Dante Controller
  reached Virgil (its log, 10:19:00 and 10:19:07). After the rename the
  routing view showed a warning on AVIO-DAO2 CH1, which is subscribed to
  the name "TX 1"; the tone kept playing.
- **Packets older than the receive latency:** in step 3 the owner also
  routed AVIOUSBC-559db3 Left to RX 5 and TX 1 of Virgil-cslyoga3-ThinkPad
  (released Virgil on a laptop) to RX 6. Virgil's diagnostics then counted
  274,887 packets older than the 4 ms receive latency, the worst 21.6 ms,
  reported as "still played (close to the limit)". Not RX 1's flow (no
  gaps there); RX 5 showed a level and RX 6 none, so most likely the
  laptop's. Our library drops such packets (`age > latency`), as the C
  header says ("too late to play"), but Virgil's diagnostics read the
  counter as Inferno's, whose second copy still played most of them
  (`src/daemon/diagnostics.cpp`): with virgil-dante that audio is lost and
  Virgil does not say so. Which flow it was needs a capture of those two
  flows.
- Dante Controller's "Primary Leader Clocks" listed AVIOAI2-61b6ac and an
  "Unknown Device*"; in the capture only AVIOAI2 sends Sync (vd-virgil
  sends only Delay_Req), so the second is not vd-virgil.

### Not done yet

- Virgil's diagnostics under virgil-dante: packets dropped as too late
  should show as lost (check 6d above); either Virgil's diagnostics change
  or the C interface reports them as missing samples.
- Whether a muted Dante device sends no media packets or silent ones, and
  which message carries Mute Status: Dante Controller showed our device
  "Unmuted" (needs a capture of an AVIO starting up).
- The Tesira FORTÉ DAN when it is available; a RedNet elsewhere.
- Dante Controller's latency change: recorded at the shop on 2026-12-14
  (it sends 0x1101 to the device, `docs/protocol-facts.md`). vd-virgil
  now reads the entries of 0x1101, so it takes Dante Controller's form as
  well as netaudio's, and answers as the AVIO does. Dante Controller sends
  it only to a device whose 0x1102 property directory marks the latencies
  as settable (recorded from an AVIO at the shop, 2026-12-14); vd-virgil's
  directory now does, and shows Virgil's range (0.5 to 200 ms), so Dante
  Controller's latency menu works on it (tried on the owner's PC with the
  bench device: 4 to 2 ms).

### Recordings for M7 (2026-12-14, Elite1)

The owner recorded, with `tools/dc-capture.ps1` and `tools/mc-capture.ps1`,
Dante Controller creating a multicast flow of CH1 on AVIOAI2-61b6ac
(0x2601), reading it (0x2600) and deleting it (0x2602); the flow's mDNS
records (`_netaudio-bund`, the `b.N` key on the channel, the address
claim); AVIOAO2-2fc3a0 receiving it (0x3410, its mDNS lookups, its flow
list with the group); and the multicast audio itself, with Elite1 joined
to the group. All in `docs/protocol-facts.md`; the Dante packets in
`captures/owner-shop/elite1-2026-12-14-*.pcapng`. M7 has the recordings it
needs to start.

## M5: PTP (follower and leader built, 2026-12-09)

### What works

- `dante_proto::ptp`: parses PTPv1 Sync, Follow_Up, Delay_Req and Delay_Resp
  (IEEE 1588-2002, checked against the shop's AVIOs and released Virgil),
  writes the Delay_Req released Virgil sends (byte for byte, both
  captures), and follows the best leader (preferred, then stratum,
  variance, uuid). Sans-IO: times are the caller's monotonic ns.
- The estimate is the model `vg_dante_set_clock` uses, `ptp = t + shift +
  (t - at) * rate`. Per second it keeps the largest `t1 - t2` (a late
  receive time only makes it smaller), fits a line through the last 32,
  drops seconds more than 200 µs below it, fits again, and raises the line
  to the mean of the top quarter of the points. Path delay: half the
  smallest of the last 16 `(t4 - t3) - (t1 - t2)`. Three seconds in a row
  more than 0.5 ms off the line are a step; a better leader or a silent
  one (3 s) starts over. Delay_Req once a second, as released Virgil.
- `dante_net::clock::MediaClock`: the audio thread's media time, PTP once
  an estimate is published, TAI before; lock-free (a sequence counter).
  The device's follower publishes into it; a caller that runs its own
  servo (Virgil, through `vg_dante_set_clock`) can publish instead with
  `Config::ptp` off. **Decision:** the library can do either; Virgil keeps
  its servo until M6 shows which is better on the Pi.
- The device binds 319 and 320 shared with other PTP programs, joins
  224.0.1.129 on its interface, takes the monotonic time as each receive
  returns (software timestamps), and sends its Delay_Req from 319. If it
  cannot bind, it runs on TAI and says why (`Device::ptp_error`).
- `sine` shows the follower each second (leader, delay, offset, rate,
  steps, and on the bench its distance from TAI); `--no-ptp` turns it off.
- `dante_proto::ptp::Lead` leads as released Virgil 0.8.7 does, byte for
  byte against its capture (39 Syncs, 39 Follow_Ups, 10 Delay_Resps): a
  Sync four times a second with the assist flag, stratum 254, variance 0,
  not preferred; a Follow_Up with the precise time; a Delay_Resp to each
  Delay_Req addressed to it. A follower told about our own leader
  (`Follower::set_own`) takes only better leaders.
- `Config::ptp_lead` (off by default; `sine --ptp-lead`): the device
  listens 3 s, then leads while it hears no better leader, from the
  estimate it already has or else TAI, and steps down at a better
  leader's first Sync. Its clock answer then says so (2 and 6, stratum
  254, itself as master and grandmaster).

### Acceptance

| Test | Result |
|---|---|
| Follower locks to released Virgil 0.8.7 as leader within 10 s (netns) | **locked at 5 s** |
| Offset jitter below 50 µs | **media clock − TAI over 61 s after lock: mean +10.7 µs, sd 3.5 µs, 2.9 to 16.9 µs (14 µs peak to peak)**. Released Virgil leads with TAI on the bench, so TAI is the truth there. |
| Audio both ways with Virgil while following | 2 × 2, 70 s: 0 late, 0 gaps both ways |
| Simulated leader, no receive lag | worst error 1 ns after 10 s; a 10 ms step re-locked in 3 s |
| Simulated receive lag up to 20 / 100 / 300 µs, plus one Sync in 50 2-7 ms late | worst error after 40 s: 5 / 16 / 60 µs |

The +10.7 µs mean is the leader's: released Virgil stamps its Follow_Up in
user space.

### Hardware check at the owner's shop (run 5, kit 5)

Elite1 (Windows 11), AVIO-DAI2 leading PTP over its 10 Mbps link, 15 min
(`captures/owner-shop/elite1-2026-12-09-notes.txt`, run 5):

| What | Result |
|---|---|
| Locks to the AVIO | **within 5 s**, locked for 900 s, no step; path delay 150-190 µs, the leader +20 to +25 ppm against Elite1's counter |
| AVIO-DAI2 → vd-test, 2 channels | 2.61 M packets, **0.73 % late** (run 4, before PTP: all late). Every late second had the audio thread wake over 3 ms late (up to 137 ms): Elite1's scheduling |
| vd-test → AVIO-DAO2, 2 channels | route up, but the AVIO's Latency Status red: our packets left 0.57-3.61 ms **after** their media time, past its 1 ms latency |
| Dante Controller's Clock Status | vd-test's Sync still red (the clock query is not answered yet) |

### Sending ahead of the media time

Our transmitter sent a packet once its last frame's media time had come,
so its first frame was at least 0.67 ms old when it left; released Virgil
sends each packet about 1.4 ms *before* its first frame's time
(`docs/protocol-facts.md` section 5). `AudioSettings::send_delay_ns` now
defaults to -3 ms: frames go out up to 3 ms ahead, so a packet's first
frame leaves 1.3 to 2.3 ms ahead (32 frames, 1 ms tick). Whoever fills the
transmit ring must stay that far ahead of the media clock (`sine` writes
20 ms ahead). Bench, released Virgil 0.8.7 receiving 2 channels from us at
4 ms latency, 4000 packets captured on the bridge each time:

| | Before (`--delay 0`) | After (default) |
|---|---|---|
| First frame's media time minus send time | -1.59 to -0.69 ms (median -1.04) | **+1.53 to +2.30 ms (median +1.96)** |
| What Virgil received (ALSA, 10 s) | every sample right | every sample right |
| Our late / gaps (45 s) | 0 / 0 | 0 / 0 |

Kit 6 (run 6) at the shop: our packets left 0.97-2.27 ms before their
media time, the AVIO counted 31 late packets in 15 min (229 in run 5, all
in Elite1's stalls), but Dante Controller's Latency Status for AVIO-DAO2
stayed red. The AVIO's heartbeat reports a flow latency (0x8003) that
*rose* from about 2.7 ms to 5.8 ms when our packets came earlier
(`docs/protocol-facts.md` section 7). Kit 7 steps our send timing from -3
to +3 ms a minute at a time (`sine --sweep`, `Device::set_send_delay_ns`)
while a released Virgil, then an AVIO, feed the same receiver, to learn
what the figure measures and what Dante Controller wants.
The send delay now lives in an atomic the audio thread reads each tick;
the bench run above, repeated with it: packets 1.39 to 2.30 ms ahead (median
1.96), Virgil got every sample right, 0 late, 0 gaps.

### Back to sending on time (run 7)

Kit 7 stepped the send delay from -3 to +3 ms. AVIO-DAO2 played our flow
4 ms after its media time (our advertised latency, not its own 1 ms) and
dropped packets later than that. Its flow latency figure was lowest with
no send delay and grew about 1 ms per ms either way. Dante Controller's
Latency tab for it, with our packets 1.0 to 2.3 ms early: setting 4 ms,
peak 6.1 ms, average 5.5 ms. So an AVIO counts a packet that comes early
as its setting plus how early it came, which is over the setting, red
(`docs/protocol-facts.md` section 7). `send_delay_ns` defaults to 0 again:
a packet leaves once its last frame's time has come, so none comes early,
whatever the packet size. Bench, as above:

| | Before (-3 ms) | After (default, 0) |
|---|---|---|
| First frame's media time minus send time | +1.42 to +2.31 ms (median +1.96) | **-1.61 to -0.69 ms (median -1.04)** |
| What Virgil received (ALSA, 10 s) | every sample right | every sample right |
| Our late / gaps (45 s) | 0 / 0 | 0 / 0 |

### The clock answer (Dante Controller's Clock Status)

Dante Controller showed our Sync red because we did not answer the clock
query 0x0021. The device now answers it 100 ms later with a 0x0020 clock
message, in released Virgil's form (144 bytes, record version 0x072A), with
the fields an AVIO following the same leader sends: clock and servo state
3 and 3 (disciplined, synchronized) and stratum 159 once locked (2 and 2,
stratum 255, while locking; 2 and 6 without a leader, as netaudio's
endpoint), the frequency offset in ppb, our uuid, and the leader's and its
grandmaster's uuids, 6 bytes each (`docs/protocol-facts.md` section 7).
The heartbeat's 0x8001 record carries the same frequency offset (it was
always 0). Bench, released Virgil 0.8.7 leading, a script in `vd-b` asking
once a second: 2 and 2 for the first 2 s, then 3 and 3, stratum 159,
master and grandmaster Virgil's uuid, -1850 to +434 ppb (both on one
host).

Kit 9 at the shop (run 9): Dante Controller's Clock Status showed our
Sync **green** for the first time, the Status tab "Sync Status: Locked"
and "Frequency Offset: 23 ppm", and Device Config's Clocking box loaded
(it had stayed on "Retrieving model information").

### Leading (netns bench)

| Test | Result |
|---|---|
| Released Virgil 0.8.7 follows ours | its log: "following master fe:4e:78:5f:f0:25 (stratum 254)", our uuid; its Delay_Req answered (42 in 45 s) |
| Audio both ways with Virgil following, 2 × 2 | what Virgil received (ALSA, 10 s): every sample right; ours from Virgil: 16 late and one gap of 512 frames, all in the one second our audio thread woke 14.9 ms late (a WSL stall; no other second had any) |
| Our follower behind our leader | locked at 6 s; media clock − TAI (our leader runs on TAI) from 5 s after lock: mean −17.1 µs, sd 2.4 µs (−20.3 to −12.6); a second run −29.5 µs, sd 5.2 µs; path delay 69–91 µs |
| Two of ours, the worse (higher uuid) leading first | the better one's first Sync came 0.25 s after the worse one's last; the worse one locked to it, no step |
| Released Virgil leading, ours (lower uuid) starts | Virgil "leaving master role" at our first Sync; ours led alone from then on |
| Ours leading, released Virgil (lower uuid, may lead) starts | Virgil followed ours and never sent a Sync (it compares leaders only while it leads; `docs/protocol-facts.md` section 6) |

Behind released Virgil the follower was +10.7 µs from TAI; behind ours it
is −17 to −30 µs, under one sample at 48 kHz. Most of the difference is
the leader's time stamps: ours stamps a Sync just before sending it and a
Delay_Req when the receiving thread wakes, both in user space, while
released Virgil takes receive times from the kernel. Kernel timestamps
(below) would remove most of it.

### Traffic and errors (Dante Controller's Tx and Rx Utilization)

Dante Controller's Status tab showed our Tx and Rx utilization and errors
as N/A. The device first answered the statistics query 0x0041 with a
0x0040 message in netaudio's endpoint's form (88 bytes,
`docs/protocol-facts.md` section 7). Kit 10 (run 10) still showed N/A:
in 15 minutes Dante Controller never sent us 0x0041. It reads the
figures from the heartbeat: an AVIO's heartbeat has a fifth record,
0x8000, with bytes per second each way and error counts, and an AVIO's
Status tab showed exactly those rates × 8. Released Virgil's heartbeat
has no 0x8000, as ours had none.

The heartbeat now carries 0x8000 where an AVIO does (after 0x8001), byte
for byte as AVIO-DAO2's for the same values (test). The rates are the
media packets as whole Ethernet frames (payload + 42 bytes), which is how
the AVIO's own figures add up; control traffic (a few kB/s on an AVIO)
is left out. The 0x0040 answer stays for clients that ask (netaudio).
Bench, released Virgil leading, 2 × 2 both ways: our heartbeat said
364,378 to 364,864 bytes a second each way; our flow to Virgil was 1500
packets a second of 201-byte payloads, 364,494 bytes a second as frames.

Kit 11 at the shop (run 11): Dante Controller's Status tab for vd-test
showed **Tx Utilization 2 Mbps, Rx Utilization 3 Mbps, Errors 0 and 0**
(it had shown N/A in every kit before), for 2.88 and 3.50 Mbit/s.

The audio thread now counts the bytes it sends and takes. Before and
after, released Virgil leading, 2 × 2, 45 s:

| | Before | After |
|---|---|---|
| First frame's media time minus send time | −1.61 to −0.69 ms (median −1.04) | −1.57 to −0.70 ms (median −1.03) |
| What Virgil received (ALSA, 10 s) | every sample right | every sample right |
| Our late / gaps | 0 / 0 | 0 / 0 |
| Worst wake-up lag | 0.02 ms | 0.02 ms |

### Fuzzing

`fuzz/fuzz_targets/ptp.rs`: the parser, and a follower fed any messages at
any times: 5,149,986 runs in 301 s on Windows, no crash. With the leader
added (any packets to `Lead::on_packet`, Syncs, Follow_Ups and Delay_Resps
checked for length and uuid, and `set_own` on the follower): 1,652,666 runs
in 301 s on Windows, no crash.

### Not done yet

- **The shop**: with our packets on time (kit 8), AVIO-DAO2's Latency tab
  for our flow averages 2.7 ms against its 4 ms setting, mostly green; the
  values over 4 ms (about 12 in 2 minutes, peak 6.9 ms) and 14 late
  packets come from Elite1's wake-up stalls (up to 137 ms), which also
  make some received packets late. Released Virgil on a Pi shows 10.4 ms
  against 2 ms there, all red. Sending once a packet's first frame is due
  (about 0.5 ms sooner) would move our values down; not done.
- **Leading and the statistics answer at the shop** (kit 10): with an AVIO
  leading at stratum 157 we should keep following it; Dante Controller's
  Status tab should show our utilization and errors.
- `vg_dante_set_clock_master`, which gives the library the leader Virgil's
  own servo follows, for the clock answer: part of the ABI work in M6.
- Kernel receive timestamps (`SO_TIMESTAMPNS` on Linux,
  `SIO_TIMESTAMPING` on Windows), and send timestamps for our Syncs.

### How to run it

Leading: `sine --ptp-lead` in one namespace and released Virgil
(`tools/virgil-peer.sh run b 2 2`, not `leader`) or a second `sine` in the
other; the two-leader runs start one side 8-10 s after the other.

The follower's bench script: released Virgil leads in `vd-b`, `sine` follows in
`vd-a`, routed both ways (`ptp-bench.sh` in the session's scratch folder;
the same steps as `tools/audio-bench.sh` with Virgil started as `leader`).

## M4: audio, unicast (bench done, 2026-12-09)

### What works

| Module | What it does |
|---|---|
| `dante_proto::transmit` | The transmitter's side of flow control (UDP 4455). It answers 0x0100 allocate, 0x0101 stop and 0x0102 remap within netaudio's limits: 8 flows by default, one interface, matching rate and bits, and frames per packet from ceil(rate × 62.5 µs) up to 48 or what fits in 1472 bytes. A slot naming an unknown channel becomes empty. Keepalives keep a flow alive (2 s, then 5 s grace), counted only from the flow's destination. |
| `dante_proto::receive` | The receiver's side. It turns routes into flows of up to 8 channels per transmitting device, using what mDNS found. It asks 3 times, 1 s apart, then every 15 s. It waits 250 ms for routes to settle, keeps flows that did not change and stops the rest; an ask that was given up gets a stop when its answer comes. Each flow gets its own media port, taken in turn from a pool. It reports subscription status (0x0009 while receiving), which the rx pages show. |
| `dante_net::audio` | One audio thread with one wake-up per tick (1 ms) on the media clock (`CLOCK_TAI` on Linux), at SCHED_FIFO 60. Each tick it sends every transmit flow's due packets, one `sendmmsg` per flow from that flow's own socket (connected on Linux), and drains every receive flow's socket with `recvmmsg`. Samples move through two rings indexed by media frame, as in `include/virgil_dante.h`. A packet that comes later than the receive latency is dropped. The ring is cleared half a ring ahead of now. Plans come in over a channel and old ones go back to be freed, so the thread neither allocates nor locks. |
| `dante_net::device` | Flow control on 4455 both ways, a socket per flow each way, keepalives every 250 ms (`13 37`, as Virgil sends), and subscription status in the rx pages. |
| `sine` example | A device that sends a sine on every transmit channel and checks every received sample against it. |
| `tools/audio-bench.sh`, `tools/alsa_sine.py` | The acceptance runs: two `sine` devices, or one and released Virgil, with Virgil's side played and recorded through its ALSA device. |

### Acceptance

The runs use `tools/audio-bench.sh` on WSL2 Ubuntu 24.04 (the netns pair
vd-a 10.77.0.1 and vd-b 10.77.0.2), at 48 kHz, 24 bits, 32 frames per
packet, 8 channels per flow, receive latency 4 ms and a 1 ms tick.

| Test | Result |
|---|---|
| Our device ↔ our device, 64 × 64 both ways, 10 minutes (`pair 64 600`) | **pass.** 7.16 M packets each way. 0 late, 0 gaps, 0 missing. 1.83 billion samples checked on each side: 0 wrong, 0 silent. No second of the run had any of these, and no wake-up was more than 1 ms late. About 19,000 keepalives each way. CPU was 13.0 % per process with the sine generator and checker running. |
| Correct latency, same run | **pass.** Every checked channel locked at phase 0, so each sample arrived on the media frame it was sent from (`sine` writes its sine as a function of the media frame). The oldest packet arrived 2.4 ms after its first frame, within the 4 ms receive latency. |
| Us → released Virgil 0.8.7, 64 channels (`virgil 64 30`) | **pass.** In Virgil's ALSA recording (10 s), every sample of all 64 channels was exact, in 10 runs in a row after the mDNS fix below. Virgil's log reports every channel receiving data. |
| Released Virgil → us, 64 channels, same runs | **pass.** 0 late, 0 gaps. While Virgil's ALSA player runs: 0 wrong and 0 silent samples, and about 25 % of samples one 24-bit step off (Virgil's dither). Each of our receive routes shows 0x0009. |
| Virgil both ways at 8 and 16 channels | pass: 8 of 8 and 16 of 16 channels exact in Virgil's recording, our side as above. |
| Keepalives while dropping late packets (`ONEWAY=1 pair 8 30 --delay 6000`: the sender is 6 ms late, past the 4 ms receive latency) | **pass.** The receiver dropped all 40,131 packets as late and still sent 107 keepalives, 4 a second. The sender kept the flow for all 30 s; without keepalives it expires a flow after 2 s plus 5 s grace. |
| CPU at 64 channels, library only | **pass:** sender 7.7 % (target ≤ 8 %), receiver 3.9 % (target ≤ 7 %); see below. |
| Unit tests | 87 in dante-proto (12 new: transmit 7, receive 5) and 5 in dante-net (audio 3, sys 2). They pass on Windows and Linux. |
| `cargo fuzz`, 10 min per target | see below |

### Fuzzing

`cargo +nightly fuzz run <target> -- -max_total_time=600`, the three
targets at once on the Windows host.

| Target | What it runs | Runs in 10 min | Result |
|---|---|---|---|
| `flow_transmit` | any datagrams on 4455 into a transmitter, with keepalives and expiry: no answer or a well-formed reply to the same request, and the table stays within its limits | 7.9 M | no panic |
| `flow_receive` | routes set and located from the first bytes, then any datagrams as replies: every request it sends parses, and statuses stay known codes | 1.6 M | no panic |
| `mdns_handle` | the responder (now holding repeated answers) and browser fed any datagram: everything sent parses and fits | 0.31 M | no panic |

Seeds: released Virgil's 4455 requests from the 64-channel capture, and our
own route set-ups and replies.

### CPU

Library only (`--no-sine --no-check`), 64 channels, CPU of each process
over the middle of a 40 s run (user + system time from /proc). Targets:
sender ≤ 8 %, receiver ≤ 7 %. Released Virgil 0.8.7 measured 25.8 % on the
same bench in M0.

| Version of the transmit path | Sender | Receiver |
|---|---|---|
| One socket for every flow, one `sendmmsg` a tick | 7.5 % | 3.6 % |
| A socket per flow, unconnected (three runs) | 8.0–8.1 % | 3.7–3.9 % |
| A socket per flow, connected on Linux (two runs) | **7.7 %** | **3.9 %** |

Both directions at once, 64 channels each way, library only: **9.7 % and
9.8 %** per process, where each process sends 64 channels and receives 64.
That is a third of released Virgil's 25.8 %. With released Virgil and both
ALSA programs running, our process used 16.9 % and Virgil's 20.0 %.

A socket per flow costs one `sendmmsg` per flow each tick instead of one in
all. Connecting each socket to its flow's destination saves the route
lookup per datagram and wins most of that back.

### Found on the bench

- **Released Virgil looks up every subscribed channel twice** over mDNS, the
  second time about half a second after the first, and does not use the
  first answers. Our responder followed RFC 6762's one-second rule by leaving
  the repeated answers out, so in about half the runs Virgil gave up on most
  of its flows from us 3.5 s later ("removing no longer needed flow"),
  stopped them and asked again 10 s later. Our responder now holds such an
  answer until the second has passed. After that, 9 runs in a row came up
  with all 64 channels. Capture: `virgil-0.8.7-m4-mdns-twice-64ch.pcap`.
- **Each flow from its own source port:** released Virgil and netaudio both
  send each flow from its own socket, and we now do the same. Virgil also
  accepted eight flows from one port, so this was not the fault above,
  although it first looked like it.
- **Virgil dithers what it sends:** about a quarter of its samples come one
  24-bit step off the signal played into its ALSA device, and it sends
  0 and ±1 when nothing plays. The `sine` checker counts those as "near".
- **The WSL VM stalls** now and then for 4–5 ms, so a run can drop a few
  packets that are not ours to fix. A real Linux machine is needed to judge
  drops properly.

### Hardware check at the owner's shop (2026-12-09)

`tools/hardware-check.ps1` ran the `sine` example as vd-test on the PC Elite1,
with released Virgil's service stopped, on a network of AVIOs and released
Virgil on Raspberry Pis; routes made in Dante Controller and Sidecar.
Captures and counters are in `captures/owner-shop/`.

| What | Result |
|---|---|
| A released Virgil (Raspberry Pi) receiving from vd-test | **flow up for 5.5 minutes**: it asked for vd-test 01–02, vd-test sent about 1490 packets a second, its keepalives arrived 4 a second throughout. |
| vd-test receiving from released Virgil (Pi) | flow up, every packet late: media time on that network is the AVIO's PTP time (about 43.6 h), vd-test's is UTC + 37 s. Needs M5. |
| vd-test receiving from an AVIO | run 1: **flow lost**: the AVIO accepted the request for 32 frames per packet but sends 16 (it advertises `fpp=16,16`); vd-test dropped every packet, so it learned no source port, sent no keepalives, and the AVIO dropped the flow. **Fixed** (the receiver asks for the advertised frames per packet); run 2: the flow stayed up 2.5 minutes, about 2950 packets a second parsed (all late, no PTP yet), keepalives 4 a second. |
| An AVIO receiving from vd-test | run 2: AVIO-DAO2 asked for a flow and remapped it to two channels; vd-test sent 1499 packets a second and the AVIO's keepalives (empty datagrams) kept it up. |
| PTP | an AVIO leads: PTPv1, `_DFLT`, 4 Syncs a second; recorded for M5. |
| Dante Controller | run 1: sees vd-test; its Device Config tab stays on "Retrieving model information" and says it cannot read the device latency. Run 2 (`sine --trace`): the Dante software on Elite1 asks status queries with revisions 0x0734 and 0x0735, which vd-test ignored (it took only 0x0731, 0x073A, 0x073E), so Device Info showed no model or address (the routing view did not list vd-test either, nor Dante Via on the same PC; cause not known). **Fixed:** status queries of any revision are answered; run 3: vd-test in the routing grid both ways and in Device Info with model, version and address. Link speed showed "Unavailable" and the MAC zeros: `sine` now reports the adapter's MAC, netmask and `--speed`, which the kit passes; run 4: Device Info and Network Status show 1Gbps. Clock status (Sync red, Device Config's Clocking box) waits for M5 (0x0021 is still unanswered). |
| Windows timing on Elite1 | the audio thread woke more than 1 ms late about 30 times a second and more than 2 ms late about 10 times a second, worst 121 ms. Elite1 is known to stall; Windows audio timing is not an M4 target. |

### Not done yet

- **Multicast flows**, and receiving more than one flow's worth from a
  device in one multicast group: not part of M4.
- **Real hardware:** the runs are against released Virgil on the bench. A
  route from Dante Controller to and from a real Dante device (an AVIO,
  Dante Virtual Soundcard) needs the owner's network.
- **PTP:** both sides use the bench's `CLOCK_TAI`; there is no clock
  following until M5.
- **Windows:** the audio thread builds and its tests pass, with `send_to`
  and `recv_from` per datagram instead of the batched calls; it has not
  been timed there. (Its wake-ups were timed in M6, 2026-12-11, and it now
  gets real-time scheduling there.)

### How to run it

    sudo tools/audio-bench.sh pair 64 600              # 64 x 64 both ways, 10 minutes
    sudo ONEWAY=1 tools/audio-bench.sh pair 64 40 --no-sine --no-check   # CPU, one way
    sudo tools/audio-bench.sh virgil 64 30             # against released Virgil
    cargo run --release -p dante-net --example sine -- IFACE_IP NAME TX RX SECS

## M3: answering a controller (bench done, 2026-12-08; hardware check pending)

### What works

| Module | What it does |
|---|---|
| `dante_proto::arc` | The device-side messages, besides M1's pages: 0x1000 in Virgil's 44-byte form, 0x1001 set device name (or reset), 0x1003 device info, 0x1100 property read with rows for unknown ids, 0x1101 latency, 0x1102, 0x2013 / 0x3001 channel renames (or reset), 0x3014 clear, empty 0x2200 / 0x3200 flow lists. Each request has a parser and an encoder. 0x2010 records now carry the channel number at offset 0 too, as Virgil's do. |
| `dante_proto::control` | A sans-IO ARC server. `Control::answer` takes a request datagram and writes the answer from the device's own state: name, channels, routes, latency. What a request changed comes out as events that say what happened (renamed, name reset, routed, unrouted, status, latency), so they can be handled at any time after. |
| `dante_proto::conmon` | The cmc 0x1001 answer (control address = our IP and port 8700). The heartbeat every second, with records 0x8001 clock offset, 0x8002 signal presence and 0x8003 flow latency. The two start-up messages, 0x0060 Dante model and 0x00C0 make and model. Change notices carrying the receive-channel bitmap. |
| `dante_net::device` | Binds ARC (4440), cmc (8800), the control port (8700) and mDNS on one interface. Each socket gets a small receive thread feeding one control thread. It publishes the device. A tx rename replaces only that channel's renamed chan instance; a device rename republishes everything under the new name; a latency change republishes the chan records. The `device` example runs it. |
| `tools/arc-client.py` | A controller's checks, written from `docs/protocol-facts.md` alone, in Python, apart from the Rust codecs. It reads name, counts, info, tx pages, tx names, rx pages, properties, the cmc control address and the heartbeat. With `--write` it subscribes rx 1, renames tx 1 and rx 1, resets both, clears, and checks every step in the pages and the notices. |

### Acceptance

The bench run is `tools/control-bench.sh` on WSL2 Ubuntu 24.04. Released
Virgil 0.8.7 runs in vd-b (4 × 4, clock leader) and our `device` in vd-a.
The client runs from the other namespace against each, with `--write`. Our
device's rx 1 is routed to Virgil's tx 1, and Virgil's rx 1 to our tx 1. The
capture is `captures/virgil-0.8.7/virgil-0.8.7-m3-bench-4ch.pcap`.

| Test | Result |
|---|---|
| The client against our device, 4 × 4 | **pass, 0 failed** (20 checks). Every page complete, the route and both renames show in the pages, resets restore `01`, the clear empties the route. Notices: 0 then 0x01 after the subscribe, 0x01 after the rx rename, the reset and the clear; none after the tx rename. |
| The client against our device, 64 × 64 | **pass, 0 failed.** 64 of 64 in 0x2000 (2 pages), 0x2010 (2 pages) and 0x3000 (4 pages). |
| The client against released Virgil 0.8.7 | **pass, 0 failed** (22 checks: the same 20, and two renames back). Its reset form gets 0xFFFF, so the client renames back explicitly, as the facts say. |
| Virgil routes to our channel | Virgil's rx 1 on `01@vd-a` resolves through our mDNS and shows **0x0015** (flow refused; flow control is M4), as in M2. |
| Byte for byte against Virgil's capture | Every heartbeat in the capture, the 35-byte notices, the cmc answer, our 4 × 4 0x1000 answer, and both start-up messages when given Virgil's identity. |
| Unit tests | 72 pass, 12 of them new: `control` 7, `conmon` 5. |
| `cargo fuzz`, 10 min per target | see below |

Measured on the bench (4 × 4 run):

- **Answer time**, request to reply on the bridge: ours median 103 µs, max
  166 µs over 20 requests; Virgil's median 97 µs, max 10 ms.
- **Traffic in 40 s:** 41 heartbeats of 360 bytes (480 at 64 × 64), 7
  notices, the two start-up messages; 0 send errors, 0 mDNS conflicts.
- **mDNS after a tx rename:** the renamed instance is probed 3 times and
  announced. The reset 0.5 s later sends its goodbye (TTL 0), before the
  second announcement.

The bench found two things in Virgil's behaviour, now in the facts:

- **Notices:** the last byte of a change notice is a bitmap of receive
  channels (bit n − 1 for channel n), not a kind of change. Renaming rx 2
  sent 0x02, rx 1 sent 0x01, clearing rx 4 sent 0x08.
- **Start-up messages:** at start-up Virgil sends 0x0060 and 0x00C0 records,
  the platform and product identity Dante Controller shows. netaudio's
  parsers give their layout; we send the same, with our own names.

Fuzzing:

| Target | What it runs | Runs in 10 min | Result |
|---|---|---|---|
| `arc_device_requests` | every new request and response parser; what parses is re-encoded and read back the same | 12.5 M | no panic |
| `control_answer` | up to four datagrams into one of four devices (4 × 4, 64 × 64, routed, 0 tx); every answer must echo the request and fit in a packet, and the pages must still read back | 0.60 M (each run clones a device and answers up to five datagrams) | no panic |
| `conmon` | the cmc answer and the heartbeat parser | 39.1 M | no panic |

Seeds: every ARC, cmc and conmon packet in the M3 captures, and our own
requests for each opcode.

### Where we differ from Virgil on purpose

- **Name resets:** we reset the name to its default and answer 0x0001, as
  netaudio's responder does. Virgil answers 0xFFFF and keeps the name.
- **0x1001 and 0x1101:** we rename the device (and republish it) and set the
  latency. Virgil does not answer either.
- **0x1100:** we answer with real values (frames per packet, latencies).
  Virgil sends 110 zero bytes.
- **Unknown opcodes:** we answer 0x0030, as netaudio does. Virgil stays
  silent.
- **Pages:** rx pages hold up to 16 records (netaudio's limit; Virgil fills
  7), and the 0x2010 table reserves 8 bytes per slot.
- **Identity:** 0x1003 and the start-up messages carry `virgil-dante` names.
  The platform versions and capability words are Virgil's. The device id is
  the interface's MAC and two zero bytes, as Virgil's. The `device` example
  finds the MAC; a caller of `dante_net::device` passes it with
  `Config::with_mac`.
- **Dante Controller on the owner's PC** (4.16.1.5) showed "Invalid Address
  Configuration. A local non Dante interface has an ip address in same
  subnet as a Dante interface." at every start and listed 0 devices, with or
  without our device. The cause was the `vEthernet (WSL (Hyper-V firewall))`
  adapter (172.25.208.1/20) that WSL2, our Linux bench, added that day: with
  it disabled the dialog is gone, the primary interface shows green and
  the household PC's two devices appear. (Ruled out first: FlowPatch, the three
  disconnected adapters with 169.254 addresses, IPv6, routes.)
- **Device Info complete, 2026-12-09:** the device now answers the
  monitoring service's status queries on its control port: Dante model
  (0x0061) and make and model (0x00C1) at once, interface (0x0013) 100 ms
  later, all to 224.0.0.231:8702, in netaudio's layouts. Dante Controller's
  Device Info then shows vd-id's primary address and link speed
  (192.168.1.65, 1Gbps), like released Virgil's row. The clock query
  (0x0021) is still unanswered; Clock Status shows the device anyway. The
  `device` example takes `--speed` (read from /sys/class/net on Linux).
- **M3 hardware check passed, 2026-12-09:** Dante Controller 4.16.1.5 on the
  owner's PC (WSL adapter disabled, Virgil stopped) shows our device vd-id in
  the routing grid with its four transmit and four receive channels, in
  Device Info (virgil-dante, Dante version 4.1.6.2) and in Clock Status (as
  for released Virgil). Gaps: Device Info's primary address and link speed
  are blank, because we answer none of the monitoring service's status
  queries on the control port (it repeats them every 15 s); and a new id is
  read only at Dante Controller's next mDNS re-resolve, about 3 minutes in.
  The device now traces what reaches its control port.
- **Dante Controller read it once, then gave up** (before the fix below): a
  controller on that PC, most likely Dante Controller, read vd-test with
  protocol 0x2729 and ended with a bare 0x1100, which we refused as too short
  (0x0022, netaudio's rule); it retried once and stopped. We now answer a
  bare 0x1100 as released Virgil does (success, 110 zero bytes).
- **FlowPatch holds Dante's 8702** (and the PTP ports 319/320) while it
  runs, so Dante Controller's monitoring service cannot bind 8702 until
  FlowPatch closes. Ruled out as the cause of the dialog: it stays after a
  restart of that service with FlowPatch closed.
- **FlowPatch sees it.** FlowPatch (the owner's controller) on the same PC
  lists vd-test online as 4x4, model virgil-dante, beside the household PC (Dante
  Virtual Soundcard) and Virgil-household-PC, and its routing check finds no
  problems (2026-12-08). Our trace shows it reading 0x1000, 0x2000, 0x2010
  and 0x3000, then polling 0x3000 every 4 s; every answer was 0x0001.
- **On that PC our device is discovered:** DanteDiscovery lists vd-test and
  resolves it (host `vd-test.local.`, port 4440, the TXT records). Dante
  Controller's monitoring service holds 8800 and 8700 there, so the device
  moves its cmc and control ports to 24440 and 24441, as released Virgil
  logs that it does (24440-24443). It runs as the user; no administrator
  rights are needed.

### Not done yet

- **Subscription status:** a route shows 0x0001 (unresolved) until M4 sets
  up flows.
- **Clock status:** no PTP until M5, so Dante Controller should show our
  clock as not synced.
- **Status queries and cmc subscriptions:** version, interface, clock and
  statistics queries, and cmc 0x3010 / 0x3011. Virgil answers none of them;
  the netaudio facts are written down. A capture of Dante Controller will
  show whether it needs them.
- **Latency change:** it withdraws and re-probes every chan record, so the
  channels drop out of a controller for about a second. Updating the TXT in
  place would avoid that. (Done in M6, 2026-12-11.)
- **Notices for rx channels above 8** carry 0 until a capture shows the
  layout.
- **Ctrl-C:** the `device` example has no handler, so killing it sends no
  goodbyes; give it a run time instead.
- **Windows:** it runs there, next to Dante Controller's services, on ports
  24440 and 24441 for cmc and control (see above).

### How to run it

    sudo tools/control-bench.sh [TX] [RX]        # the acceptance run, 4 x 4 by default
    cargo run --release -p dante-net --example device -- IFACE_IP [NAME] [TX] [RX] [SECS]
    python3 tools/arc-client.py LOCAL_IP DEVICE_IP [--write] [--source CH@DEV | --source-from IP]

## M2: discovery (done, 2026-12-08)

### What works

Our own mDNS and DNS-SD, written from the RFCs (no mDNS library). It has
three layers:

| Module | What it does |
|---|---|
| `dante_proto::dns` | DNS message reader and writer (RFC 1035, 2782). Compression pointers must point backwards, so a hostile packet cannot loop. The writer compresses names, rolls back an item that does not fit, and keeps sections in order. TXT is read as strings and as key/value pairs, keys case-insensitive. |
| `dante_proto::mdns` | Sans-IO `Responder` and `Browser` (RFC 6762, 6763). The caller passes time in ms and packets in, and takes packets and timeouts out. |
| `dante_proto::discovery` | The Dante services (arc, cmc, dbc, chan), their TXT records in the values released Virgil uses, a lenient reader for chan TXT (`fpp` in all four forms, `dbcp1` optional), and `Device::publish`. |
| `dante_net::mdns` | The socket (port 5353 shared, group joined on one interface, TTL 255) and a `Discovery` loop. The `discover` example publishes a device and lists what it finds. |

What the `Responder` does:

- **Probing and announcing:** it probes 3 times, 250 ms apart, then announces twice, 1 s apart.
- **Answering:**
  - unique records go out at once; shared ones wait 20–120 ms;
  - known answers are respected;
  - a record is not multicast twice within 1 s;
  - legacy unicast and QU questions get a unicast reply.
- **Conflicts:** they are reported, and published names are probed again.
- **Goodbyes:** they go out with TTL 0.
- **Packing:** answers fill messages of up to 1440 bytes. An instance's PTR, SRV and TXT stay in one message.
- **What it publishes:**
  - the host's A record; SRV targets are the lower-case host;
  - the `_services._dns-sd._udp` listing;
  - every transmit channel under its default name, and under its friendly name when that differs, like Virgil.

What the `Browser` does:

- **Browsing:** it browses at 1, 2, 4 s and so on, up to 1 h, and lists the known answers that fit.
- **Refreshing:** it refreshes records at 80/85/90/95 % of their TTL.
- **Cache:** it honours cache flush and goodbyes.
- **Lookups:** it asks for a missing SRV, TXT or A after 100 ms and gives up after 4 tries (2, 4, 8, 16 s).

### Acceptance

The bench run is `tools/discovery-bench.sh`, on WSL2 Ubuntu 24.04. Released
Virgil 0.8.7 runs in vd-b with 4 tx and 4 rx channels. Our `discover` runs in
vd-a, publishing vd-a with 64 channels. The capture is
`captures/virgil-0.8.7/virgil-0.8.7-m2-discovery.pcap`.

| Test | Result |
|---|---|
| We list Virgil's device and channels | **pass.** virgil-b at 10.77.0.2:4440 and its 8 chan instances (01–04 by default name, TX 1–TX 4), all resolved, 0.5 s after start. We also find our own 64 channels by 1.0 s. |
| Virgil lists our device and channels | **pass.** We routed Virgil's rx 1 and 2 to `01@vd-a` and `64@vd-a`. Virgil asked SRV+TXT for each, and we answered within the same millisecond with SRV, TXT and the A record. Both channels show **0x0015** from the first read: resolved, but the flow request to 10.77.0.1:4455 was refused ("Connection refused" in Virgil's log; flow control comes in M4). The control, rx 3 on `01@nobody`, shows 0x0001 (unresolved) throughout. |
| Unit tests | 60 pass, 28 of them new: `dns` 8, `mdns` 14, `discovery` 6. They include Virgil's captured packets, parsed, rewritten by our writer and read back the same; our responder resolving a channel from Virgil's own query; and two hosts finding each other on a simulated link. |
| `cargo fuzz`, 10 min per target | see the table below |

On the wire, for 64 channels:

- **Probes:** three rounds, 256 ms apart, of 9 messages each, at most 1429 bytes.
- **Announcements:** two, 1.02 s apart, of 10 messages each (12 to 26 records).
- **Goodbyes:** 10 messages, every record with TTL 0.
- **Virgil's lookups:** each was answered with one message of SRV, TXT and A.

The bench found one bug, now fixed. A service's 64 pointers went into one
group, which was too big for a message and was dropped. Virgil still found
our channels through its own SRV/TXT questions, but our browser had to look
each one up. Groups that are too big are now split, and an instance's PTR,
SRV and TXT travel together. In the final run our browser sent no lookups at
all for our 64 channels. Known-answer lists are also cut to what fits, with
the TTL each record has left. 61 of the 72 known pointers fit, so our
responder answers the other 11 again on each browse; the RFC's truncated
(TC) form would avoid that.

Fuzzing, as for M1:

| Target | What it runs | Runs in 10 min | Result |
|---|---|---|---|
| `dns_message` | message reader; names (Display, wire form); TXT and the Dante TXT readers; every message rewritten by our writer and read back the same | 4.6 M | no panic |
| `mdns_handle` | a published two-channel `Responder` and a `Browser` fed any datagram, from port 5353 or a legacy port, then polled; all they send must parse and fit in 1440 bytes | 0.36 M (each run clones, feeds and polls both machines) | no panic |

Seeds: Virgil's captured mDNS packets, and what our own responder and
browser send.

The first run found one bug, in both targets within minutes. The writer
compressed a name that repeats itself (`x.y.x.y`) into a pointer to its own
unfinished first half, which loops; our reader refused the message. Only
finished names count for compression now, and a unit test covers it. The
numbers above are from the run after the fix.

### Not done yet

- **Simultaneous probes:** the RFC 6762 §8.2 tie-break between two hosts
  probing for the same name at the same moment. Today both sides back off.
- **Rarely used parts of the RFC:** NSEC negative answers,
  truncated (TC) multi-packet known-answer lists, and duplicate-answer
  suppression.
- **IPv6:** none. One interface per socket.
- **`_netaudio-bund`:** waits for a capture of a device that has a multicast
  flow.

### What Virgil does differently

These are noted in `docs/protocol-facts.md` [vcap].

- It sends no probes or announcements.
- It answers PTR questions at once and ignores known answers.
- It asks again about 100 ms after the first question, then about every 13 s
  while a subscription is not running.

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

## M0: test bench (done, 2026-12-08)

The bench runs in WSL2 on this PC: Ubuntu 24.04, kernel
6.18.58.1-microsoft-standard-WSL2 (250 Hz tick), on an Intel i5-9600K (6
cores) under Windows 11. The plan expected an x86 cloud VM; this is a Hyper-V
VM instead.

### What works

- **CI** (`.github/workflows/ci.yml`): `cargo fmt --check`, `clippy -D
  warnings` and `cargo test` on ubuntu-latest. Pushes that change only docs are
  skipped, and a new push cancels a running one.
- **`tools/netns-pair.sh`**: namespaces `vd-a` (10.77.0.1) and `vd-b`
  (10.77.0.2) on bridge `vd-br`, with multicast routed and not snooped, and
  `capture FILE` for tcpdump on the bridge. Multicast works: `vd-b` follows
  `vd-a`'s PTP leader about 4 s after it starts.
- **`tools/virgil-peer.sh`**: downloads the Virgil Linux release (0.8.7 by
  default), checks it against the release's SHA256SUMS, and runs `virgild` in a
  namespace with a generated config (PTP leader on one side, its own
  shared-memory name and folder per side).
- **The route tool** (`crates/dante-net/examples/route.rs`) and
  `arc::encode_subscribe`, the ARC 0x3010 request (its facts are in
  `protocol-facts.md`). The tool reads the transmitting device's name (0x1002)
  and channel names (0x2000, paged), subscribes the receive channels two per
  request, and reads 0x3000 back. Released Virgil accepted every request, and
  every channel reached status 0x0009 (dynamic, connected) in both directions.
  This was the first test of dante-proto against a real peer: our parsers read
  Virgil's 0x1002, 0x2000 and 0x3000 answers, paged, up to 64 channels.
- **`tools/baseline.sh`**: the baseline below, in one command.
- **`tools/measure-pi.sh`** now also works inside a namespace (`IFACE=`) and
  on threads with spaces in their names, and reports the run time from
  `schedstat` next to utime + stime.
- **Five script bugs found on the bench, fixed.** `measure-pi.sh` stopped when
  there was no default route, and when ethtool reported no link speed; its
  thread table shifted columns when a thread name had a space. In
  `netns-pair.sh`, the socket buffer limits were set inside the namespaces,
  where the kernel refuses them. In `baseline.sh`, a bare `wait` also waited
  for the two peers.

Also added in this round: `SubscribeRequest::parse`, 3 unit tests (32 in all)
and the fuzz target `arc_subscribe` (25.6 M runs in 10 min, no panic).
`arc_rx_channels` ran another 10 min after the rx-page change: 12.8 M runs,
no panic.

### Baseline: Virgil 0.8.7 ↔ Virgil 0.8.7

`sudo tools/baseline.sh 60 8 32 64`. Each side sends N channels to the other
and receives N from it: 48 kHz, 24-bit, 4 ms latency, `vd-a` the PTP leader.
The flows settle for 10 s, then both processes are measured at once for 60 s.

| Channels each way | Packets/s each way | virgil-a CPU | virgil-b CPU | UDP buffer errors | Dropouts in 60 s (a / b) |
|---|---|---|---|---|---|
| 8 | 1,517 | 11.4 % | 12.1 % | 0 | 0 / 1 |
| 32 | 6,036 | 16.4 % | 16.9 % | 0 | 1 / 0 |
| 64 | 12,040 | 25.8 % | 26.2 % | 0 | 15 / 19 |

CPU is % of one core, from `schedstat` run time; utime + stime agree to within
0.2 points.

Where the time goes at 64 channels (virgil-a; virgil-b is within 0.5 points):

| Thread | Scheduling | CPU | Wakeups/s |
|---|---|---|---|
| flows TX | FIFO 81 | 13.2 % | 1,498 |
| flows RX | FIFO 80 | 7.3 % | 1,740 |
| virgild, the 1 ms tick | FIFO 80 | 3.7 % | 1,000 |
| virgil-dante (control) | normal | 1.4 % | 32 |
| the other four | | 0.1 % | |

At 8 channels: flows TX 6.2 %, flows RX 2.3 %, the tick 2.7 %.

Notes:

- Virgil puts 8 channels in a flow at 32 frames per packet (its log shows the
  flow requests), so each direction carries 1,500 × N / 8 packets a second.
- The cost grows with the channel count on this bench: about 12 % at 8
  channels, 26 % at 64. Most of the growth is in flows TX.
- **The dropouts come from the VM, not from Virgil's load.** Virgil logs
  "tx lag … dropout" when its transmit thread falls behind. cyclictest, run
  alongside each measurement, saw worst-case scheduling delays of 22–24 ms at
  64 channels (0.4–0.5 ms at 8). So M4's "10 minutes with no drops" cannot be
  judged on this VM; CPU can.
- "system busy" from `/proc/stat` reads far too low here (1.4 % of 6 cores at
  64 channels, when the two processes alone use 8.7 %): it is sampled at the
  tick and misses Virgil's short periodic work. Use the per-process numbers.
- The raw results are in `results/baseline-20261208-172125/` of the WSL clone
  (`results/` is not committed).

### Found on the bench

- **Virgil's wider rx pages.** For 32 or more receive channels, Virgil answers
  0x3000 with pages of capacity 32 that hold 7 records each. netaudio's parser
  allows at most 16 per rx page, and so did ours, so the baseline stopped at 32
  channels. Our parser now accepts any capacity whose table fits in the packet;
  the writer keeps 16. Audbol then allowed captures of released Virgil as a
  source (PROVENANCE.md, source 6), so the layout is now in
  `protocol-facts.md`, tagged [vcap], with the captures in
  `captures/virgil-0.8.7/` (ARC and flow control at 8 and 64 channels).
- **For M4:** Virgil answers a flow allocate (0x0100) with 16 bytes, where
  netaudio's reply is 24. Noted in `protocol-facts.md`.

## How to run the checks

```
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo bench -p dante-proto --bench convert
cargo run -p dante-proto --example fuzz_seeds -- fuzz/corpus
cargo +nightly fuzz run arc_tx_channels -- -max_total_time=600
```

The bench, as root on Linux (WSL2 works):

```
tools/baseline.sh 60 8 32 64                       # the whole baseline
tools/netns-pair.sh up                             # or step by step
tools/virgil-peer.sh run a 64 64 leader &
tools/virgil-peer.sh run b 64 64 &
ip netns exec vd-a target/release/examples/route 10.77.0.1 10.77.0.2   # a -> b
ip netns exec vd-a target/release/examples/route 10.77.0.2 10.77.0.1 0 # show b -> a
tools/discovery-bench.sh 64 45                     # M2: our mDNS against Virgil
ip netns exec vd-a target/release/examples/discover 10.77.0.1 vd-a 8 30  # publish and list
```

On Windows, `cargo fuzz` needs the MSVC AddressSanitizer runtime on `PATH`
(`clang_rt.asan_dynamic-x86_64.dll`, in Visual Studio's
`VC\Tools\MSVC\<version>\bin\Hostx64\x64`).
