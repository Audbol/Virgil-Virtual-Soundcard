# Plan

The end goal is a drop-in replacement for the Dante side of Virgil. It must:

- implement `include/virgil_dante.h`, so that Virgil links against this library
  instead of its Inferno-based bridge;
- interoperate with real Dante gear (Dante Controller, Focusrite RedNet, Audinate
  AVIO and Tio, Dante Virtual Soundcard) at least as well as Virgil 0.8.x does
  today;
- be faster in every respect.

## Targets

| Measure | Virgil 0.8.x today | Target |
|---|---|---|
| CPU, 64 ch each way, x86 VM (netns pair) | sender 16 %, receiver 14 % of one core | ≤ 8 % / ≤ 7 % |
| CPU, 64 ch each way, Raspberry Pi 4 | 62.7 % of one core, its Dante threads 48.7 % (0.8.7, `tools/measure-pi.sh`, 2026-12-14) | half of today |
| Minimum transmit latency | 3.5 ms (1 ms tick), 2.5 ms (0.5 ms tick) | 2 ms on x86, 3 ms on the Pi |
| Channels per direction | 64, unicast only | 128+, unicast and multicast |
| Wake-ups per tick (both directions together) | several | 1 |

Today's CPU cost barely grows with channel count: 8 ch already costs 11 % / 8 %.
It is mostly per-packet syscalls and wake-ups, so the main levers are:

1. **One audio thread, one wake-up per tick**, using `clock_nanosleep`
   (`TIMER_ABSTIME`) on the media clock. That thread sends and receives everything.
2. **Batched syscalls.** Use `recvmmsg` to drain all received packets, and
   `sendmmsg` to send one packet per flow per tick in a single call. Use `UDP_GRO`
   or `UDP_SEGMENT` where they apply.
3. **One receive socket for all inbound flows.** The receiver chooses the port in
   the flow request, so every flow can point at the same port. Demultiplex by
   source address.
4. **Zero allocation and no locks on the audio path.** Use preallocated packet
   buffers and lock-free rings shared with the caller (the ABI already hands over
   `tx_ring` and `rx_ring`).
5. **Fast sample conversion.** Convert between i32 and big-endian 24-bit in tight
   loops that the compiler can vectorise. Benchmark them with criterion.

Control traffic (mDNS, ARC, flow setup, conmon, PTP) runs on a separate,
ordinary thread and is never on the audio path.

## Milestones

Each milestone ends with its acceptance tests passing and a short entry in
`docs/progress.md`: what was done, numbers measured, and anything that needs
hardware testing by the user.

### M0: Test bench

- `tools/netns-pair.sh`: two network namespaces on a bridge. Each namespace runs
  one endpoint, and the script captures with `tcpdump`. The cloud container
  allows `ip netns` as root.
- A black-box reference peer:
  1. Download the latest Linux portable release of Virgil from
     https://github.com/Audbol/Virgil-Virtual-Soundcard/releases (the release
     asset, not the source).
  2. Run it inside a namespace. Its `START-HERE.txt` explains how.
- Record the baseline CPU numbers on this bench: Virgil ↔ Virgil at 8/32/64
  channels.
- CI: `cargo fmt`, `clippy` and `test` on Linux only. Keep it short: the repo is
  private and Actions minutes are limited.

### M1: dante-proto codecs

Build encode and decode for:

- the ARC header and opcodes 0x1000, 0x1002, 0x2000, 0x2010 and 0x3000,
  including paging;
- the flow-control header and 0x0100/0x0101/0x0102, including the block pointer;
- media packets, including `KEEPALIVE\0`.

Acceptance:

- Round-trip unit tests pass.
- A `cargo fuzz` target per parser runs 10 minutes each with no panic.
- Byte-for-byte tests against the RedNet capture in `captures/`, if present.
- The criterion benchmark for sample conversion reports at least 1 GB/s on the
  x86 VM.

### M2: Discovery

Write a small mDNS responder and browser of our own. It goes in `dante-proto` as
a sans-IO state machine, with sockets in `dante-net`. It must:

- publish arc, cmc, dbc and chan records, plus bund records later;
- answer A queries for our own host name;
- make the SRV target the lower-case device host;
- parse TXT records leniently (`fpp` as a single number or a range, `dbcp1`
  optional);
- browse for other devices.

Acceptance:

- Virgil in the other namespace lists our device and channels.
- We list Virgil's device and channels.

### M3: Answering a controller

Answer the ARC requests Dante Controller makes: names, counts, tx/rx channel
pages, subscribe (0x3010), clear (0x3014), set device and channel names, and
anything else it needs to show the device. Find out how in netaudio:

- `packages/netaudio-endpoint/src/simulated.rs`
- `packages/netaudio-core/src/native_audio/endpoint_control/`
- `packages/netaudio-core/src/device_controls/`

That includes the cmc and conmon identity fields that Dante Controller checks
before it shows a device's details. Write each fact into `protocol-facts.md`
first.

Acceptance:

- A test client in `tools/`, built from the facts, can read our device's names
  and pages and subscribe a channel. Released Virgil can do the same.
- Hardware check by the user: Dante Controller shows the device, its channels and
  the clock status.

### M4: Audio, unicast

Build the flow request in both directions and the media path, with one audio
thread and batched I/O.

Acceptance:

- Audio flows both ways between virgil-dante and released Virgil, and between two
  virgil-dante endpoints. This is checked with a sine test that compares samples
  on arrival: no gaps and the correct latency.
- 64 ch each way runs for 10 minutes with no drops.
- On the netns bench, CPU is at or below the targets above.
- The receiver keeps sending keepalives while it drops late packets.

### M5: PTP

Build a PTPv1 follower first (servo, then publish the clock through the
`vg_dante_set_clock` model), and later a leader. Virgil today runs its own
follower in C++ (`src/common/ptp.cpp`, which is allowed). Decide whether the
library takes over the clock or keeps using Virgil's servo.

Acceptance:

- In netns, the follower locks to Virgil as leader within 10 s.
- Offset jitter is below 50 µs.

### M6: C ABI and the Virgil swap

- A `virgil-dante-capi` crate (staticlib and cdylib) implements every function in
  `include/virgil_dante.h`, including stats, rename callbacks, `alt_port` and
  `network_scan`.
- In a sparse checkout of Virgil (`src/`, `include/`, `tools/`, `tests/` only),
  build Virgil against it and run its `tests/loopback_test`.
- Hand the user a test build to try against the RedNet and AVIO.

### M7: Multicast, 128+ channels

Build transmit multicast flows (0x2200 family, bund records) and multicast
reception. The captures are in (2026-12-14): the AVIO making, receiving and
deleting a flow (0x2600 family, bund, in-addr claims, the audio), and
released Virgil answering Dante Controller's 0x2201/0x2200/0x2202, the
family our device gets (`docs/protocol-facts.md`).

Steps, transmit first (everything it needs is recorded). Steps 1 to 4 are
built, passed the bench and passed at the shop on 2026-12-14 (AVIOAO2
received vd-virgil's flow; `docs/progress.md`, check 7m). The `b.<flow>`
keys now wait for the bund's first announcement, as from the AVIO. Step 5
(receive) is built, passed the bench and passed at the shop the same day
(vd-virgil received AVIOAI2's flow and fell back to unicast at its delete;
check 7r). Step 6 passed on the bench the same day: 128 channels each way
at 18 to 20 % of a core, where released Virgil takes 28 to 30 % for 64 in
the same hour (`docs/progress.md`). Since then a group claim's goodbye
moves receivers to unicast at once, and a device takes 64 transmit flows.
0x3200 now lists the flows a device receives, as released Virgil's does,
and Dante Controller reads it (check 7w, which also passed the goodbye
fallback at the shop). Its delete warning counts neither released Virgil
nor vd-virgil as receivers: it comes from 0x2809 0x3400/0x3600, which
devices such as the AVIO answer. Answering those would go past released
Virgil; not planned unless wanted.

1. dante-proto `arc`: parse 0x2201 and 0x2202, write their answers and a
   transmit flow record in 0x2200. Unit tests against the recordings, fuzz
   targets.
2. dante-proto `transmit` and `control`: multicast flows on the transmitter
   (flow number from the request, a group in 239.255.0.0/16, port 4321,
   frames per packet 16), kept in the routes file across restarts.
3. mDNS: the chan TXT `b.<flow>=<slot>`, the `_netaudio-bund` service as the
   AVIO publishes it, and the `in-addr.local` claim for the group (probe;
   pick another group when someone else has it).
4. dante-net: send each flow's packets to its group (IP TTL 32, DSCP 46, the
   chosen interface). Then on the bench and at the shop: Dante Controller
   makes a flow on vd-virgil and AVIOAO2 plays it.
5. Receive: read `b.N` and the bund TXT, join the group on port 4321, no
   0x0100; status 0x000A; the flow in 0x3200. Test with AVIOAI2's flow.
6. 128 channels each way on the netns bench.

Acceptance:

- 128 ch each way on the netns bench, at or below the 64 ch CPU of today.

### M8: Raspberry Pi 4 and Windows/macOS

- The user runs `tools/measure-pi.sh` with Virgil and with virgil-dante, for the
  before/after numbers.
- Write the Windows socket path (plain sockets first; RIO later if it helps) and
  the macOS path.

Where it stood at the start (2026-12-14): vd-virgil already ran on Windows at
the shop on plain sockets (one call per packet; multicast; Virgil's scheduling
since M6), so what is left there is speed. macOS had never been built.
Nothing had been built or measured on the Pi.

1. Compile checks for the Pi (`aarch64-unknown-linux-gnu`) and macOS
   (`aarch64-apple-darwin`) on the Windows PC. Done: clippy clean.
2. What the audio path costs on Windows, against Linux on the same PC (the
   `load` example). Done: about twice Linux's CPU, all of it per packet
   (progress.md).
3. Windows: RIO, only if a prototype measured with `load` cuts the cost per
   packet. USO/URO cannot help: each flow sends one or two packets a tick on
   its own socket. Prototype measured 2026-12-14 (the `rio` example): RIO
   cuts the socket work by 17 to 21 %, still about twice Linux's; most of
   Windows' cost is its stack's work per packet. It does not change
   latency (a few µs less). In the audio path since 2026-12-14, on by
   default: 16 % less CPU with `load` at 64 and 128 channels (progress.md,
   "RIO in the audio path"); shop check 8r: unicast both ways with the
   AVIOs for 47 minutes, keepalives both ways. Home check 8m (2026-12-15):
   Dante Virtual Soundcard received vd-virgil's multicast flow sent through
   RIO ("Connected (multicast)", the kit's tones intact).
4. macOS: real-time scheduling for the audio thread, an absolute sleep and a
   state folder. Done, compile-only: there is no Mac to run it on.
5. A Pi build of vd-virgil. Done: the library built for the Pi on Windows,
   Virgil compiled on the Pi with `tools/build-virgil/build-gxx.sh`.
6. `tools/measure-pi.sh` on the shop's Pi 4 with released Virgil and with
   vd-virgil, 64 ch each way (the user's OK for each run). Done 2026-12-14
   with `tools/measure-pi-ab.sh`: the Dante side costs 48 % of released
   Virgil's (23.6 against 48.7 % of a core), the whole process 60 % (37.5
   against 62.7 %); Virgil's own engine thread is the same in both.
7. Found in step 6: our receiver did not ask a transmitter that restarted
   under the same name for its flows again. Done: a unicast flow that brings
   no media for 5 s is asked for again, as an AVIO does (progress.md).

M8 done 2026-12-15.

### The rest, roughly (drafted 2026-12-15)

A rough order for the rest of the project, agreed with the owner on
2026-12-15. Each milestone gets its steps written out when it starts.
Still open: whether a tester beta of the swap (M13) comes right after M9;
whether this project does the Virgil side of M13 or someone else does;
who can test a RedNet, a Tio and a Mac.

Out of scope, as Virgil has none of them: a secondary (redundant)
network, AES67, Dante Domain Manager and encryption.

### M9: Sample rates

Virgil offers 44.1, 48, 88.2 and 96 kHz (its `src/common/config.cpp`);
everything here has run at 48 kHz only.

- A recording of an AVIO set to 96 and to 44.1 kHz: its media timestamps
  and TXT records at those rates (section 5 marks the sub-second count
  **NEEDS CAPTURE**).
- Every rate through the library: packets, timestamps, the ring, flow
  setup and advertisements.
- Dante Controller's sample-rate menu on our device.

Where it stood at the start (2026-12-15): the rate is already a parameter
from the C interface (`sample_rate`: 44100, 48000, 88200 or 96000) to the
media timestamps, the ring offsets, the TXT `rate` and the flow records,
but nothing has run at any rate but 48 kHz; frames per packet are 32 at
every rate; the bench's `sine` example is fixed at 48 kHz.

1. The bench at every rate: `sine --rate`, two of our devices both ways at
   44.1, 88.2 and 96 kHz.
2. Released Virgil at each rate on the bench: what it sends and asks for
   at those rates [vcap].
3. Real Audinate devices at other rates: Dante Virtual Soundcard at home
   (the owner sets its rate and drives its PC; vd-virgil both ways with it)
   and an AVIO at the shop (Dante Controller sets 96 and 44.1 kHz): media
   timestamps, frames per packet, TXT records, flow requests, and what a
   receiver at another rate does with a flow. Done 2026-12-15 (home check
   9, shop check 9): both ways, unicast and multicast, at 96 kHz with both;
   44.1 kHz with the AVIOs. The AVIO's sub-second count and TXT records
   at 44.1 kHz were read from those recordings in M10 step 2.
4. Frames per packet and latency at each rate as those devices have them.
   DVS at 96 kHz asks for 60 frames and sends 48; the AVIOs ask for 32 at
   96 and 44.1 kHz and multicast 16 at 44.1 kHz; our multicast flows
   send 16 frames at every rate (6,000 packets a second at 96 kHz). Done
   2026-12-15: the AVIO advertises and multicasts 16 at 44.1 and 48 kHz
   and 32 at 96 kHz; our multicast flows now do the same (bench at 96 kHz:
   sender CPU 15.2 to 9.7 %); unicast and latency already matched.
5. Dante Controller's sample-rate menu on vd-virgil: what it reads and
   sends (recorded on the AVIOs: 0x0081 to port 8700, answered by 0x0080
   on 8702, `docs/protocol-facts.md` section 7), and a C-interface event
   that tells Virgil to change its rate (Virgil's side of it in M13). Built
   2026-12-15: answers in the AVIOs' layout, the set raises
   `Event::SampleRate`, `vg_dante_set_rate_callback`; Device Config shows
   the menu, and its 96k (after Yes) reached the bench device and raised
   the event (home, 2026-12-15).
6. A flow at a rate other than the device's: refused as Dante devices
   refuse it. Done 2026-12-15, checked against the AVIOs in shop check
   10: the receiver no longer asks for a channel whose chan TXT gives
   another rate and shows 0x0010 (Channel format mismatch), as AVIO-DAO2
   does; the transmitter refuses with 0x0301, as AVIO-DAI2 does.

Acceptance:

- Each rate both ways on the bench, against released Virgil, and with an
  AVIO at the shop; Dante Virtual Soundcard at home at one rate other than
  48 kHz.

Done 2026-12-15: the bench at every rate, shop checks 9 and 10 with the
AVIOs, home checks 9 and 10 with Dante Virtual Soundcard at 96 kHz
(`docs/progress.md`).

### M10: Gaps with Dante Controller and devices

- The facts still marked **NEEDS CAPTURE** in `docs/protocol-facts.md`
  (a channel rename, an AVIO as PTP leader, what a muted device sends, a
  full flow setup between Dante Controller, an AVIO and a RedNet, and the
  rest).
- Dante Virtual Soundcard sending to vd-virgil (it has only received).
- Dante Controller's Preferred Leader on vd-virgil, so that a network with
  only Dante Virtual Soundcard needs no setting to have a leader.
- The Tesira FORTÉ DAN, a RedNet and a Tio whenever one is available.

Where it stood at the start (2026-12-15): Dante Controller sees, routes,
clocks, sets the rate and latency of, and makes multicast flows on
vd-virgil; DVS and the AVIOs take its audio both ways. The survey (step 1)
found these gaps:

1. **Survey.** Every message Dante Controller, the AVIOs and DVS exchanged
   in our 103 recordings, by protocol id and opcode, against what our
   device answers (`docs/progress.md`, M10). Done 2026-12-15.
2. **From the recordings, no hardware.** Settle what they already hold:
   0x2010 answers of the AVIOs and DVS; Dante Controller's 0x3010 with
   several records (to the AVIOs, DVS and released Virgil); byte 1 of the
   endpoint in every 0x0100 from an AVIO or DVS; who uses the older
   0x2000/0x2010 form; the 0x3300 answers (we answer 0x0030); the AVIO's
   clock answer past offset 44 (Dante Controller shows "Leader" or
   "Follower" for an AVIO, N/A for us); the notices the AVIOs and DVS send
   to 8702 and 8703 that we do not (0x0100, 0x0104 to 0x010D, 0x0010,
   0x0022, 0x0026) and when each is sent. Done 2026-12-15
   (`docs/progress.md`).
3. **Dante Controller's views, ours against DVS's** (home, Dante Controller
   on the owner's PC, our `device` example): every tab and menu of Device
   View, Clock Status, Network Status and Events, noting each place ours
   is blank, N/A, greyed or different; what it sends when it renames a
   channel or the device, identifies the device, and ticks Preferred
   Leader on ours. Done 2026-12-15 (`docs/progress.md`): Preferred Leader
   and Enable Sync To External come as an 0x0021 with a mask; Identify as
   0x0063 (greyed without capability bit 0x1); renames in Dante
   Controller's table form, a cleared name as the default name; device
   rename stays greyed, cause unknown.
4. **Preferred Leader.** Take Dante Controller's setting as an AVIO does,
   show it in our clock answer, pass it to Virgil (a callback, as for the
   rate) and use it in our own leader's choice; keep it across restarts.
   So a network of DVS and Virgils gets a leader by a tick in Dante
   Controller instead of a line in Virgil's settings file. Done 2026-12-15
   (`docs/progress.md`): ticked and unticked in Dante Controller on this
   PC; `vg_dante_set_preferred_leader_callback` and
   `vg_dante_preferred_leader`, kept in the routes file.
5. **DVS at home** (the owner drives its PC): DVS playing into vd-virgil;
   a change to its receive channel 9 or above (the notice's word at 32);
   DVS with no leader (does it send media or silence, what it answers and
   sends while unlocked); the sign of its frequency offset against our
   leader run deliberately fast. Partly done 2026-12-15 (`docs/progress.md`):
   channels 9 and above (the word at 32 is the bitmap's length; ours now
   matches), DVS's packet timing from checks 9 and 10; DVS with no leader
   (this PC's Virgil service stopped for a minute with the owner's
   approval: DVS's media went on, its clock answer named itself; ours now
   does too); DVS playing real audio (2026-12-16: the owner's player,
   recorded here, 24-bit big-endian in order), and through our receive
   path with `sine` leading (the service stopped with the owner's
   approval): the ring matched the packets bit for bit but for two late
   packets, as our receive latency stays 4 ms where DVS publishes 6 ms.
   The owner chose the lowest latency over taking DVS's 6 ms: late packets
   are now written (Virgil takes a frame two to three ticks after its
   place and clears what comes later itself); only half a ring late is
   dropped; the same DVS run again then matched bit for bit, its one late
   packet written. Left: the frequency-offset sign (the owner: the kit
   leading from an administrator PowerShell, its clock run fast).
6. **Shop check 11** (Elite1): the Tesira FORTÉ DAN both ways with
   vd-virgil; released Virgil on the Pi into vd-virgil (how early its
   packets come, section 7's open question); an AVIO transmit channel
   renamed and back (0x2010 with names); an AVIO's frequency-offset sign
   and its clock answer before it locks; an AVIO at 88.2 kHz (its media
   timestamps); an AVIO's answers to Identify (0x0062) and to a Preferred
   Leader tick. (Whether it publishes its clock answer unasked: yes, check
   9's recording shows it, M10 step 7.) Mostly done 2026-12-15 over SSH
   (`docs/progress.md`): Identify, Preferred Leader, the rename and its
   clear, the Pi's packets (8.5 to 8.9 ms early, confirmed), an AVIO's
   clock answer before it locks (from check 9's recording; ours now
   matches); AVIO-DAI2 at 88.2 kHz with the owner's OK (its sample index
   counts at the flow's rate from the same PTP second). Left: the Tesira
   refused every flow, an AVIO's too (its owner's setup to check first);
   the sign of an AVIO's frequency offset (a leader change).
7. **The gaps found in 2 to 6**, each built with tests, or written off with
   the reason in `docs/protocol-facts.md`. Done 2026-12-15
   (`docs/progress.md`): Identify (the 0x0062 answer, capability bit 0x1,
   `vg_dante_set_identify_callback`), the clock port records (Dante
   Controller now shows our Primary v1 Multicast as Leader or Follower),
   the clock answer published when the clock changes, as the AVIOs do.
   The 0x0104 and 0x0105 flow notices done 2026-12-16 (Dante Controller
   now re-reads our flow lists on each). Left: what 5 and 6 find.
8. **RedNet and Tio**: whenever one is available; until then written off
   in `docs/protocol-facts.md`. Written off 2026-12-16 (section
   "Devices not checked in M10").

Acceptance:

- Each item recorded or written off in `docs/protocol-facts.md`; a check
  with every device that was available.

**Closed 2026-12-16.** Every gap found is built, recorded or written off.
Three facts stay marked **NEEDS CAPTURE**, each needing hardware or the
owner: the Tesira FORTÉ DAN passing audio (its own configuration), the
sign of an AVIO's frequency offset and what a muted device sends (both go
to M12, whose leader change and pulled cable show them), and DVS's sign
(the kit leading from an administrator PowerShell, its clock run fast).

### M11: Latency

- The targets above: 2 ms minimum transmit latency on x86, 3 ms on the Pi.
- Send each packet when its first frame is due (about 0.5 ms sooner than
  now).
- Measured with the AVIO loop and with Dante Virtual Soundcard, on
  Windows, Linux and the Pi.

Steps (started 2026-12-16):

1. **The budget.** Where the time goes today, part by part, from the
   moment Virgil mixes a frame to the moment a receiver plays it: Virgil's
   engine tick and send delay, how far ahead its frames are stamped, our
   send rule (a packet leaves once its last frame is due), the audio
   thread's tick and wake-up lag on Windows, Linux and the Pi, frames per
   packet, the network, and when the receiver reads. From Virgil's own
   `src/` and `include/`, our code and the benches (`wakeups`, `sine`).
   It ends with what each change would save and whose it is: the
   library's (M11) or Virgil's (M13). First part done 2026-12-16
   (`docs/progress.md`): Virgil's send delay counts a packet that our
   send rule waits for too (0.67 ms; Virgil's to change, as its engine is
   timed by when frames are read); the 1 ms grid adds up to 1 ms of
   waiting; Windows wakes no finer than about 0.5 ms (worst 1.4 ms late on
   this PC), Linux holds a 0.5 ms tick. Left: the Pi's wake-ups.
2. **The library's part**, as step 1 finds it (sending as soon as the
   frames allow, finer wake-ups where the system has them, smaller packets
   at low latency, as the AVIOs send 16 frames at 48 kHz), each with
   before and after numbers from the bench. Each packet sent when due
   done 2026-12-16: mean send lag 0.37 to 0.03 ms on Linux, 0.49 to 0.33
   ms on Windows, about one point of CPU a device. Waking when a datagram
   arrives done 2026-12-16 (Linux `ppoll`, Windows RIO's notification):
   each second's worst age 1.56 to 1.00 ms on the netns bench, 2.96 to
   2.1 ms on Windows; about 2 points of CPU a device on Linux, 1 on
   Windows. 16 frames a packet at 44.1 and 48 kHz (32 above) advertised
   and asked, as the AVIO, done 2026-12-16: a third of a millisecond off
   each packet's age on Linux, a sixth on Windows, about half again the
   audio path's CPU. A busy wait of 0.25 ms before each wake-up on
   Windows at low transmit latencies, done 2026-12-16: a third of a
   millisecond off the packets' age for about 40 % of a core; only at a
   1 ms tick since, as at 0.5 ms it held Virgil's engine up (M13 shop
   runs, `docs/progress.md`).
3. **The floor on the bench**: the lowest latency two `sine` devices hold
   with no late packet for 10 minutes, on the netns bench and on this PC,
   before and after step 2. Done 2026-12-16 (`docs/progress.md`): on the
   netns bench 3.25 ms before, 3 ms after (2.5 ms held once); on this
   PC the audio threads met 15 to 17 ms stalls of the PC in two of four
   runs, so nothing up to 4.5 ms held 10 minutes. What is left is mostly
   the receiving thread's wait for its next wake-up (up to a packet
   period): waking when a packet arrives would take it away.
4. **The receivers**: Dante Virtual Soundcard at home; at the shop the
   AVIO loop at 2 ms for 30 minutes from Windows and Linux, and from the
   Pi at 3 ms. Elite1 done 2026-12-17 (`docs/progress.md`): 2 ms (Virgil's
   0.25 ms tick) lost to two stalls of Elite1 (2.5 and 2.6 ms) in 30
   minutes; its floor stays 2.5 ms (2026-12-18: not over 24 hours, and
   those two stalls came with errors of Elite1's SSD, M12). The Pi's run (`tools/pi-loop.sh`)
   needs the owner's `sudo` there.

Acceptance:

- An AVIO receives vd-virgil at 2 ms (x86) and 3 ms (Pi) with 0 late
  packets for 30 minutes.

### M12: Long runs and failures

- 24 hours at the shop, unicast and multicast both ways.
- A cable pulled, the clock leader changed, an AVIO rebooted, Dante
  Controller restarted, the computer's address changed. Recorded as they
  happen, for two facts M10 left open: the sign of an AVIO's frequency
  offset (the leader change) and what a muted device sends (losing the
  leader).
- Memory and handles flat over the run; the fuzz targets in a short CI run.

Started 2026-12-17: 24 hours of the AVIO loop at 0.5 / 1.5 / 2.5 ms, both
flows unicast, from 11:57 on Elite1 (`tools/shop-soak.ps1`: gaps and
Virgil's diagnostics every hour, the daemon's memory, handles and threads
every minute); multicast in a run of its own after. The fuzz targets in
`.github/workflows/fuzz.yml`, started by hand.

Done 2026-12-18 (`docs/progress.md`): memory and handles flat, but 130 gaps.
Most came with corrected PCI Express errors of Elite1's SSD, about five an
hour, each beside a stall of the whole PC of 2 to 4 ms. Next: the SSD seen to at
the shop, or the run again at 4 ms each way; then multicast.

Acceptance:

- No unexplained gaps in 24 hours; after each failure vd-virgil recovers
  as an AVIO does, within the same time.

### M13: The swap in Virgil

In the Virgil repository, and only when the owner asks. Started
2026-12-16 for latency on branch `m13-latency` (local): the capture
hand-over one tick shorter, as this library writes packets as they
arrive (`docs/progress.md`).

- Virgil built against the library on Windows, Linux and the Pi, and on
  macOS with a tester's Mac.
- Virgil's diagnostics count the packets the library drops as too late as
  lost (open since check 6d). Done 2026-12-17: late packets are written
  and counted by Virgil's engine, and one half a ring late shows as a gap
  (`docs/progress.md`, M13); its receive latency hint follows the M13
  engine (Virgil c7c996d, local).
- A beta for testers next to released Virgil, then the default. Tester
  builds started 2026-12-17: Virgil's build takes this library in place of
  the bridge when `VIRGIL_DANTE_SOURCE_DIR` is set (Virgil `m13-latency`
  6b2e91e), and `.github/workflows/tester-build.yml` runs Virgil's own
  packaging that way for Windows, Linux, the Pi and macOS, unpublished.
  A tester build installs over released Virgil; going back is installing
  the release again.
- Then `bridge/` and `third_party/` deleted, and this repository merged
  into Virgil's with its history.

Acceptance:

- The beta in testers' use with no interop problem released Virgil does
  not also have.

### M14: Release

- The C interface's version frozen.
- A provenance review of the whole tree against `PROVENANCE.md`.
- Licence notices and documentation.
- Public or not: the owner's call.

## Things only the user can do

- Test with real hardware (RedNet, AVIO, Tio, Dante Controller). They have it;
  this container does not.
- Captures:
  - a multicast flow (recorded 2026-12-14: an AVIO making, receiving and deleting one);
  - Dante Controller changing latency (recorded 2026-12-14) and renaming a channel (not yet recorded);
  - an AVIO as PTP leader;
  - a full flow setup between Dante Controller, an AVIO and a RedNet.

  Ask for them when a milestone needs them, and say exactly what to record.
- Measurements on the Pi 4.
