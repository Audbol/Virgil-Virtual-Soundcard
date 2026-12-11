# Provenance

This library must stay free of the Inferno project's copyright (Inferno is
GPL/AGPL-licensed). Interoperability facts such as port numbers, field offsets
and opcode values are not copyrightable. Code, structure and comments are. We
keep a clean record anyway, so that nobody has to take our word for it.

## Allowed sources

1. **netaudio** (chris-ritsen/network-audio-controller), released under the
   Unlicense (public domain). Its code may be read and reused. When you copy
   code from it, note that in the origin log.
2. **Packet captures** of real Dante devices (Dante Controller, RedNet, AVIO,
   Tio, Dante Virtual Soundcard). Store them under `captures/`, or reference
   them by name if they are too large or private.
3. **Logs** from Virgil running against real devices (virgil.log, diagnostic
   reports).
4. **Virgil's own C++ code** (`src/`, `include/`, `tools/`, `tests/`, `docs/`
   in Virgil-Virtual-Soundcard). It was written for Audbol and is not
   Inferno-derived. In that repo it is GPL-3.0, because it ships with Inferno;
   Audbol is the copyright holder and may relicense it here. Read it through a
   sparse checkout of those folders only. **`third_party/` and `bridge/` are
   off limits**: the bridge is Rust code built around Inferno's API.
5. Public standards: IEEE 1588 (PTP), RFC 6762/6763 (mDNS/DNS-SD) and the
   DNS RFCs they build on (1035, 2782), and AES67 where it applies.
6. **Packet captures of released Virgil** running as a black box on the netns
   bench (`tools/virgil-peer.sh`: the Linux release asset, never its source).
   Store them under `captures/virgil-<version>/`. Allowed by Audbol on
   2026-12-08.

## Forbidden sources

* Anything in `third_party/` or `bridge/` of the Virgil repo, or the upstream Inferno
  repositories (teodly/inferno and forks). Do not open them while working here.
* Decompiled or disassembled Audinate software.

## Who writes the code

Code here should be written by people or sessions that have **not** studied
Inferno's source. The person who set up this repository (including the AI
session that maintained Virgil's Inferno fork) wrote only this skeleton,
`docs/protocol-facts.md` (facts only, each with a non-Inferno source),
`tools/measure-pi.sh`, the plan and the session rules. Implementation starts in fresh sessions.

## Origin log

One line per file: path, author, sources used.

| File | Author | Sources |
|---|---|---|
| LICENSE-MIT, LICENSE-APACHE | standard texts | opensource.org, apache.org |
| README.md, PROVENANCE.md | setup | none |
| docs/protocol-facts.md | setup | netaudio, Virgil logs, RedNet/Tio captures |
| tools/measure-pi.sh | setup | none (Linux /proc and standard tools) |
| Cargo.toml, crates/*/Cargo.toml, crates/*/src/lib.rs | setup | none (empty stubs) |
| CLAUDE.md, docs/plan.md, docs/KICKOFF.md | setup | none |
| include/virgil_dante.h | copied from Virgil `include/virgil/dante_bridge.h` (Audbol's own C interface; contains no Inferno code), relicensed MIT OR Apache-2.0 by Audbol | Virgil |
| crates/dante-proto/src/{lib,wire,arc,flow,media}.rs and their tests | M0/M1 session (fresh; never read Inferno, or Virgil's `third_party/` or `bridge/`) | layouts from `docs/protocol-facts.md` (netaudio 3e802dca). No code copied; the writer's reserve-and-align heap follows the idea of netaudio's `endpoint_control::Writer` |
| crates/dante-proto/benches/convert.rs, fuzz/** | M0/M1 session | none |
| tools/netns-pair.sh, .github/workflows/ci.yml, .gitattributes | M0/M1 session | none (iproute2, tcpdump, GitHub Actions docs) |
| tools/virgil-peer.sh | M0/M1 session | `START-HERE.txt` and `virgil.conf.example` from the Virgil 0.8.7 Linux release asset |
| tools/measure-pi.sh (PID override) | M0/M1 session | none |
| arc.rs subscribe (0x3010) and its tests, fuzz/fuzz_targets/arc_subscribe.rs | M0/M1 session | layout from `docs/protocol-facts.md` (netaudio `build_add_subscriptions`, `endpoint_control::route`); no code copied |
| crates/dante-net/examples/route.rs, tools/baseline.sh | M0/M1 session | none (dante-proto, the bench scripts) |
| tools/measure-pi.sh (IFACE, schedstat, thread names, best-effort system description) | M0/M1 session | none (Linux /proc) |
| arc.rs: rx pages wider than 16 records accepted | M0/M1 session | an interop failure against released Virgil 0.8.7 on the bench, later written up as [vcap] facts |
| captures/virgil-0.8.7/*.pcap | M0/M1 session | tcpdump on the bench bridge (source 6) |
| docs/progress.md | M0/M1 session | none |
| docs/protocol-facts.md section 2 (discovery rewrite) | M2 session | RFC 1035, 2782, 6762, 6763; netaudio 3e802dca (`advertisement.rs`, `selection.rs`, `resolution/cache.rs`); captures/virgil-0.8.7/*mdns*.pcap |
| crates/dante-proto/src/{dns,mdns}.rs and their tests | M2 session (fresh; never read Inferno, or Virgil's `third_party/` or `bridge/`) | RFC 1035, 2782, 6762, 6763 as written up in `docs/protocol-facts.md` section 2; no mDNS library's code read or copied. Tests check against captures/virgil-0.8.7/*mdns*.pcap |
| crates/dante-proto/src/discovery.rs and its tests | M2 session | Dante service names and TXT keys from `docs/protocol-facts.md` section 2 (netaudio `advertisement.rs`, [vcap] values from the Virgil captures); no code copied |
| crates/dante-net/src/mdns.rs, crates/dante-net/examples/discover.rs | M2 session | none (std, socket2 docs, RFC 6762 §11 for TTL 255) |
| crates/dante-net/examples/route.rs (several routes, explicit receive IP) | M2 session | none (dante-proto) |
| crates/dante-net/Cargo.toml: `socket2` 0.5 | M2 session | crates.io, MIT OR Apache-2.0 |
| fuzz/fuzz_targets/{dns_message,mdns_handle}.rs, crates/dante-proto/examples/fuzz_seeds.rs (mDNS seeds) | M2 session | none |
| tools/discovery-bench.sh | M2 session | none (the bench scripts) |
| captures/virgil-0.8.7/virgil-0.8.7-m2-discovery.pcap | M2 session | tcpdump on the bench bridge (source 6) |
| docs/protocol-facts.md sections 3 and 7 (controller requests, monitoring, heartbeat, notices) | M3 session | netaudio 3e802dca (`endpoint_control/{mod,monitoring}.rs`, `commands/{mod,device,settings}.rs`, `responses/device.rs`, `heartbeat*.rs`, `signal_presence.rs`, `conmon_identity.rs`, `properties.rs`); captures/virgil-0.8.7/virgil-0.8.7-m3-control-*.pcap |
| captures/virgil-0.8.7/virgil-0.8.7-m3-control-{4,64}ch.pcap | M3 session | tcpdump on the bench bridge while a probe script sent netaudio's request layouts to released Virgil (source 6) |
| docs/protocol-facts.md section 7 (start-up 0x0060 / 0x00C0 messages, notice bitmap), section 3 (name rules, unknown property ids) | M3 session | netaudio 3e802dca (`responses/{device,mod,conmon_common}.rs`, `spec/managed.rs`, `protocol.rs`, `endpoint_control/mod.rs`); captures/virgil-0.8.7/virgil-0.8.7-m3-*.pcap |
| crates/dante-proto/src/arc.rs (0x1000 in Virgil's form, 0x1001, 0x1003, 0x1100-0x1102, 0x2013 / 0x3001, 0x3014, empty flow lists) and its tests | M3 session (fresh; never read Inferno, or Virgil's `third_party/` or `bridge/`) | layouts from `docs/protocol-facts.md` section 3; no code copied |
| crates/dante-proto/src/{control,conmon}.rs and their tests | M3 session | `docs/protocol-facts.md` sections 3 and 7; tests compare with captures/virgil-0.8.7/virgil-0.8.7-m3-control-4ch.pcap; no code copied |
| crates/dante-net/src/device.rs, crates/dante-net/examples/device.rs, `MdnsSocket::try_clone` | M3 session | none (std, socket2 docs, dante-proto) |
| tools/arc-client.py | M3 session | `docs/protocol-facts.md` sections 3 and 7 only, written apart from the Rust codecs; Python standard library |
| tools/control-bench.sh | M3 session | none (the bench scripts) |
| captures/owner-pc/dante-controller-requests-2026-12-08.txt: requests a controller on the owner's PC sent our device | M3 hardware check, `device --trace` | the owner's network |
| captures/owner-pc/dante-controller-reads-2026-12-09.txt: what Dante Controller and its monitoring service sent our device | M3 hardware check, `device --trace` | the owner's network |
| captures/owner-shop/elite1-2026-12-09-avio.pcapng: flow control, an AVIO's mDNS and PTP on the owner's shop network; elite1-2026-12-09-notes.txt: our device's counters there | M4 hardware check, tools/hardware-check.ps1 (pktmon), cut down with a scratch script | the owner's network |
| crates/dante-proto/src/receive.rs: ask for the transmitter's advertised frames per packet (`Location::frames_per_packet`, `Flow::frames_per_packet`), its two tests; docs/protocol-facts.md sections 4 to 6: the AVIO, media time and PTP on the owner's network | M4 hardware follow-up | captures/owner-shop (above); IEEE 1588-2002 for the PTP layouts. No code copied |
| crates/dante-net/examples/sine.rs `--trace` | M4 hardware follow-up | none (writes the library's request traces) |
| captures/owner-shop/elite1-2026-12-09-run2.pcapng, elite1-2026-12-09-run2-keepalives.pcapng (run 2's flow control, status queries and answers, an AVIO's keepalives) and run 2 in elite1-2026-12-09-notes.txt | M4 hardware check, run 2 | the owner's network |
| crates/dante-proto/src/conmon.rs `parse_query` takes any revision, its test cases; docs/protocol-facts.md: status-query revisions, the AVIO's flow request and keepalive | M4 hardware follow-up | captures/owner-shop (run 2). No code copied |
| crates/dante-net/examples/sine.rs `--speed` and adapter MAC/netmask (lookup as in the `device` example); tools/hardware-check.ps1 passes the link speed; run 3 in elite1-2026-12-09-notes.txt; docs/protocol-facts.md section 7, interface answers and what Dante Controller showed | M4 hardware follow-up | captures/owner-shop (runs 2 and 3), the owner's screenshots |
| crates/dante-proto/src/conmon.rs status queries and answers (`parse_query`, `Link`, `Monitor::on_query`, `Monitor::interface`), their tests and fuzz/fuzz_targets/conmon.rs; docs/protocol-facts.md section 7 "Status queries and their answers" | M3 follow-up session | netaudio 3e802dca (`endpoint_control/monitoring.rs`, `responses/network.rs`, `responses/conmon_common.rs`, `commands/settings.rs`, `spec/managed.rs`, `netaudio-endpoint/src/virtual_endpoint/runtime.rs`); captures/owner-pc/dante-controller-reads-2026-12-09.txt. No code copied |
| crates/dante-net/Cargo.toml: dev-dependency `network-interface` 2.0 (for the `device` example's MAC lookup) | M3 session | crates.io, MIT OR Apache-2.0 |
| fuzz/fuzz_targets/{arc_device_requests,control_answer,conmon}.rs, crates/dante-proto/examples/fuzz_seeds.rs (control seeds) | M3 session | none |
| captures/virgil-0.8.7/virgil-0.8.7-m3-bench-4ch.pcap | M3 session | tcpdump on the bench bridge during `tools/control-bench.sh 4 4`: our device and released Virgil, mDNS from Virgil only (source 6) |
| captures/virgil-0.8.7/virgil-0.8.7-m4-media-2ch.pcap | M4 session | tcpdump (all UDP) on the bench bridge: two released Virgils, 2 × 2, vd-a the PTP leader, vd-b's rx routed to vd-a's tx with our `route` tool, 4 s of media; cut to the first 200 media packets (source 6) |
| docs/protocol-facts.md sections 4 and 5 (Virgil's allocate reply, Virgil as receiver, Virgil's media timing) | M4 session | captures/virgil-0.8.7/virgil-0.8.7-control-64ch.pcap and -m4-media-2ch.pcap; the bench VM's `CLOCK_TAI` offset |
| docs/protocol-facts.md section 4 (netaudio's transmitter limits and refusals, the fpp range, keepalive deadlines) and section 5 (keepalives count only from the destination; subscription status 0x0009 with bytes 12 and 13 set) | M4 session | netaudio 3e802dca (`native_audio/endpoint_control/{mod,source}.rs`, `native_audio/source_control.rs`, `subscription_status.rs`); captures/virgil-0.8.7/virgil-0.8.7-m4-media-2ch.pcap |
| docs/protocol-facts.md section 5 (each flow from its own source port; Virgil accepts flows from one port) | M4 session | captures/virgil-0.8.7/virgil-0.8.7-m4-media-16ch.pcap; netaudio 3e802dca (`netaudio-endpoint/src/virtual_endpoint/source.rs`); bench runs, 2026-12-09 |
| docs/protocol-facts.md section 2 (RFC 6762's one-second rule and unicast cases; Virgil asks twice) | M4 session | RFC 6762 §6; captures/virgil-0.8.7/virgil-0.8.7-m4-mdns-twice-64ch.pcap; bench runs, 2026-12-09 |
| captures/virgil-0.8.7/virgil-0.8.7-m4-media-16ch.pcap | M4 session | tcpdump (all UDP) on the bench bridge: two released Virgils, 16 × 16, vd-b's rx routed to vd-a's tx; cut to the first 200 media packets (source 6) |
| captures/virgil-0.8.7/virgil-0.8.7-m4-mdns-twice-64ch.pcap | M4 session | tcpdump on the bench bridge: released Virgil (vd-b) and our `sine` example (vd-a), 64 × 64, routed both ways, before our responder held repeated answers; kept: mDNS and flow control (UDP 5353 and 4455) for 15 s from the route (source 6) |
| crates/dante-proto/src/transmit.rs and its tests, fuzz/fuzz_targets/flow_transmit.rs | M4 session (fresh; never read Inferno, or Virgil's `third_party/` or `bridge/`) | `docs/protocol-facts.md` sections 4 and 5; tests replay captures/virgil-0.8.7/virgil-0.8.7-control-64ch.pcap and -m4-media-2ch.pcap. No code copied |
| crates/dante-proto/src/receive.rs and its tests, fuzz/fuzz_targets/flow_receive.rs | M4 session | `docs/protocol-facts.md` sections 4 and 5, and netaudio's subscription status codes as written there; no code copied |
| crates/dante-proto/src/{media,control}.rs: Virgil's keepalive, the rx page's receiving state | M4 session | `docs/protocol-facts.md` section 5 ([vcap] values) |
| crates/dante-proto/src/mdns.rs: answers asked for again within a second are held, not left out | M4 session | RFC 6762 §6 as written up in `docs/protocol-facts.md` section 2 |
| crates/dante-proto/examples/fuzz_seeds.rs (flow seeds) | M4 session | captures/virgil-0.8.7/virgil-0.8.7-control-64ch.pcap and our own requests |
| crates/dante-net/src/{sys,audio}.rs and audio's tests | M4 session | none (std, the libc crate's bindings for `sendmmsg`, `recvmmsg`, `clock_nanosleep` and `sched_setscheduler`; Linux man pages); the ring layout follows `include/virgil_dante.h` |
| crates/dante-net/src/device.rs: flow control, the audio thread, keepalives, one socket per flow | M4 session | none (dante-proto, std) |
| crates/dante-net/Cargo.toml: `libc` 0.2 on Linux | M4 session | crates.io, MIT OR Apache-2.0 |
| crates/dante-net/examples/sine.rs | M4 session | none |
| tools/audio-bench.sh, tools/alsa_sine.py | M4 session | none (the bench scripts; Python's ctypes on libasound, documented ALSA calls); Virgil's `setup-alsa.sh` from its Linux release asset is run, not read |
| tools/hardware-check.ps1 | M4 session | none (the hardware-check kit's script: runs the `sine` and `discover` examples, records with Windows' pktmon, documented cmdlets only) |
| crates/dante-proto/src/ptp.rs and its tests, fuzz/fuzz_targets/ptp.rs | M5 session (fresh; never read Inferno, or Virgil's `third_party/` or `bridge/`) | `docs/protocol-facts.md` section 6 (IEEE 1588-2002 layouts and the captures); test bytes from captures/owner-shop/elite1-2026-12-09-ptp-10s.pcapng and captures/virgil-0.8.7/virgil-0.8.7-m4-media-2ch.pcap. The servo is our own |
| crates/dante-net/src/clock.rs; crates/dante-net/src/{audio,device}.rs: the media clock and the PTP sockets and follower; crates/dante-net/examples/sine.rs: `--no-ptp`, the follower's status, the device's clock | M5 session | none (std, socket2) |
| captures/owner-shop/elite1-2026-12-09-ptp-10s.pcapng | M5 session | 10 s of PTP (UDP 319 and 320) from run 4's pktmon recording on the owner's shop PC, duplicates removed |
| docs/protocol-facts.md section 6: PTPv1 messages, leaders and followers seen | M5 session | IEEE 1588-2002; captures/owner-shop/elite1-2026-12-09-ptp-10s.pcapng; captures/virgil-0.8.7/virgil-0.8.7-m4-media-2ch.pcap |
| captures/owner-shop/elite1-2026-12-09-run5-media.pcapng, elite1-2026-12-09-run5-ptp.pcapng; run 5 in elite1-2026-12-09-notes.txt | M5 session | the last 2 s of run 5's 20 s audio sample (pktmon on the owner's shop PC, duplicates removed) and the PTP recorded after it; the owner's screenshots and the kit's logs |
| docs/protocol-facts.md section 5: our late packets and the AVIO's red Latency Status; Virgil's send timing moved back into the bench list | M5 session | captures/owner-shop/elite1-2026-12-09-run5-{media,ptp}.pcapng, the run 5 notes; captures/virgil-0.8.7/virgil-0.8.7-m4-media-2ch.pcap |
| crates/dante-net/src/device.rs: `send_delay_ns` defaults to -3 ms; crates/dante-net/src/audio/tests.rs: packets sent ahead; crates/dante-net/examples/sine.rs: `--delay` only when given; tools/hardware-check.ps1: the audio sample records all UDP and PTP | M5 session | none (`docs/protocol-facts.md` section 5 for Virgil's timing) |
| captures/owner-shop/elite1-2026-12-09-run6-media.pcapng, elite1-2026-12-09-run{4,5,6}-dao2-heartbeats.pcapng; run 6 in elite1-2026-12-09-notes.txt | M5 session | the last 1 s of run 6's 20 s pktmon sample with its PTP, and AVIO-DAO2's heartbeats from runs 4-6, on the owner's shop PC; the owner's screenshots and the kit's logs |
| docs/protocol-facts.md: the AVIO's media timing (section 5), our run 6 timing, heartbeat 0x8004 and the AVIO's 0x8003/0x8004 values (section 7) | M5 session | the captures above; netaudio 3e802dca `heartbeat_connection_health.rs`, `netaudio-daemon/src/monitoring/issues/receivers.rs`, `monitoring/journal/model.rs` |
| crates/dante-net/src/{audio,device}.rs: the send delay can change while running; crates/dante-net/examples/sine.rs `--sweep`, the start time; tools/hardware-check.ps1 `-Sweep` with its routing prompts | M5 session | none |
| captures/owner-shop/elite1-2026-12-09-run7-dao2-heartbeats.pcapng; run 7 in elite1-2026-12-09-notes.txt; docs/protocol-facts.md section 7: the AVIO's figures against our send timing | M5 session | AVIO-DAO2's heartbeats from run 7's pktmon recording on the owner's shop PC; the kit's sine.log; the owner's screenshots |
| run 8 in captures/owner-shop/elite1-2026-12-09-notes.txt; docs/protocol-facts.md section 7: Dante Controller's Latency tab for our flow on time and for released Virgil, AVIO-DAO2's Status tab | M5 session | the owner's Dante Controller screenshots from the shop |
| docs/protocol-facts.md section 7, "The clock answer (0x0020)" and the 0x8001 heartbeat record; the clock answer in crates/dante-proto/src/conmon.rs and its tests | M5 session | netaudio `responses/clock.rs`, `native_audio/endpoint_control/monitoring.rs`, `heartbeat_clock.rs` (field names); the shop's answers in `captures/owner-shop/elite1-2026-12-09-run2.pcapng`; run 7's counts in the notes |
| run 9 in captures/owner-shop/elite1-2026-12-09-notes.txt; docs/protocol-facts.md section 7: what Dante Controller showed with our clock answer | M5 session | the owner's Dante Controller screenshots from the shop |
| crates/dante-proto/src/ptp/lead.rs (the PTPv1 leader), its tests in ptp/tests.rs, the follower's `set_own`, the leader in dante-net's device and `sine --ptp-lead`; docs/protocol-facts.md section 6, the leaders' fields and choosing a leader | M5 session | IEEE 1588-2002 (message layouts, best master clock); released Virgil 0.8.7 leading in `captures/virgil-0.8.7/virgil-0.8.7-m4-media-2ch.pcap`; the AVIO leading in `captures/owner-shop/elite1-2026-12-09-ptp-10s.pcapng` |
| the statistics answer (0x0040) in crates/dante-proto/src/conmon.rs and its test, the media byte counters in crates/dante-net/src/audio.rs; docs/protocol-facts.md section 7, "The statistics answer" | M5 session | netaudio `native_audio/endpoint_control/monitoring.rs` (`answer_status_query`), `responses/conmon.rs` (`parse_interface_statistics_status`) |
| captures/virgil-0.8.7/virgil-0.8.7-m5-two-leaders.pcap, virgil-0.8.7-m5-follows-ours.pcap, virgil-0.8.7-m5-leaders-log.txt; docs/protocol-facts.md section 6, "Released Virgil 0.8.7 choosing a leader" | M5 session | released Virgil 0.8.7 (binary release) run as a black box on the netns bench against our `sine --ptp-lead`, recorded with tcpdump, and its own log lines |
| run 10 in captures/owner-shop/elite1-2026-12-09-notes.txt and captures/owner-shop/elite1-2026-12-09-run10-requests.txt; docs/protocol-facts.md section 7, the heartbeat's 0x8000 record and what an AVIO counts there; the 0x8000 record in crates/dante-proto/src/conmon.rs and its test, the frame counting in crates/dante-net/src/device.rs; QuickEdit off in tools/hardware-check.ps1 | M5 session | the owner's kit 10 results and screenshots; netaudio `heartbeat_interface_traffic.rs`; AVIO-DAO2's heartbeats and our media in `captures/owner-shop/elite1-2026-12-09-run6-*.pcapng` and `…-run7-dao2-heartbeats.pcapng`; released Virgil's in `captures/virgil-0.8.7/virgil-0.8.7-m3-bench-4ch.pcap`; Windows' console API (`SetConsoleMode`, documented) |
| run 11 in captures/owner-shop/elite1-2026-12-09-notes.txt; docs/protocol-facts.md section 7, how Dante Controller shows the 0x8000 rates; the pktmon start in tools/hardware-check.ps1 | M5 session | the owner's kit 11 results and screenshot; pktmon's behaviour tried on the soak server |
| crates/virgil-dante-capi (lib.rs, scan.rs, tests.rs): the C interface of `include/virgil_dante.h`; the lent rings (`Ring::from_raw`), start-up names, latencies, identity, `Device::set_clock_leader`, `healthy` and the late-lag counter in crates/dante-net | M6 session | the vendored header `include/virgil_dante.h`; how Virgil calls it, read in a sparse checkout of Virgil's `src/` and `include/` at 64beaeb5 (`src/daemon/engine.cpp`, `main.cpp`, `control.cpp`), never `third_party/` or `bridge/`; Inferno not read |
| `receive::subscription::describe` and its test; docs/protocol-facts.md section 3, the subscription status table; section 7, which alternative port is which | M6 session | netaudio 3e802dca `packages/netaudio-core/src/subscription_status.rs` (Unlicense, `decode` and `presentation`); Virgil's `include/virgil/dante_bridge.h` and `src/daemon/engine.cpp` (ports), `src/daemon/ui/index.html` (how its panel colours a channel) |
| tools/build-virgil/CMakeLists.txt, embed.cmake, capi_smoke.c; tools/virgil-e2e.sh | M6 session | written here; the source lists and options follow Virgil's top CMakeLists.txt and tests/CMakeLists.txt (Virgil's `cmake/` folder not read) |
| docs/protocol-facts.md section 5, "Virgil's rings"; the ring offsets (`tx_ring_offset`, `rx_ring_offset`) in crates/dante-net/src/audio.rs and their test; Virgil's default channel names in the C interface | M6 session | Virgil's comments in `include/virgil/config.h` (`tx_send_delay_for`) and `src/daemon/engine.cpp` (`tick_loop`), `default_channel_name` in `src/common/config.cpp` and the rename handling in `src/daemon/main.cpp` (sparse checkout, 64beaeb5); released Virgil's send timing and channel names already in the facts [vcap]; the two-daemon bench runs of 2026-12-09 |
| tools/build-virgil/vd_tone.cpp; tools/virgil-check.ps1, tools/virgil-check-README.txt (the shop kit); VIRGIL_STATIC_RUNTIME in tools/build-virgil/CMakeLists.txt | M6 session | Virgil's client interface (`include/virgil/client.h`) and its `tests/tone_tool.cpp` for how a client plays and reads; `src/daemon/main.cpp` (options, `--status`), `src/common/config.cpp` (the settings file), `src/daemon/control.cpp` (the panel's pages and POST rule) and `tools/control_win/main.cpp` (the tray app starts the service only when asked), sparse checkout 64beaeb5; the helpers of tools/hardware-check.ps1 (ours); Elite1's service list from kit 7 |
| captures/owner-shop/elite1-2026-12-09-virgil-check-1-dao2.pcapng; docs/protocol-facts.md section 7 (Virgil check 1); the advertised latency of the C interface (`ADVERTISED_LATENCY_NS`, `VIRGIL_DANTE_ADVERTISE_US`) and `late_limit` in crates/dante-net/src/audio.rs; Virgil check 2 (tools/virgil-check.ps1) | M6 session | the owner's Virgil check 1 results from Elite1 (pktmon recording, Virgil's pages and log) and their report that nothing was heard; the facts of section 5 (Virgil's rings) and section 7 (how AVIO-DAO2 times a flow) |
| captures/owner-shop/elite1-2026-12-09-virgil-check-2-dao2-1ms.pcapng, captures/owner-shop/elite1-2026-12-09-virgil-check-2-media-1ms.pcapng; docs/protocol-facts.md section 7 (Virgil check 2); vd_tone following clock steps; the clock step in tools/virgil-e2e.sh; the clock-lock wait and check 3 text in the shop kit | M6 session | the owner's Virgil check 2 results from Elite1 (pktmon recordings, Virgil's pages and log) and their report that nothing was heard; `clock_steps` in Virgil's `include/virgil/client.h` and `VIRGIL_TEST_PTP_EPOCH_S` in its `src/common/ptp.cpp`, sparse checkout 64beaeb5 |
| captures/owner-shop/elite1-2026-12-09-virgil-check-3-media-1ms.pcapng, captures/owner-shop/elite1-2026-12-09-virgil-check-3-dao2-steps-1-2.pcapng, captures/owner-shop/elite1-2026-12-09-virgil-check-3-dao2-step-3.pcapng; docs/protocol-facts.md section 7 (Virgil check 3); `next_sleep` and its tests in crates/dante-net/src/audio.rs; the step 3 question and recording names of the shop kit (check 4) | M6 session | the owner's Virgil check 3 results from Elite1 (pktmon recordings, answers, Virgil's pages and log); our own audio thread's code |
| captures/owner-shop/elite1-2026-12-10-virgil-check-4-avio-step-1.pcapng, captures/owner-shop/elite1-2026-12-10-virgil-check-4-avio-step-2.pcapng, captures/owner-shop/elite1-2026-12-10-virgil-check-4-avio-step-3.pcapng; docs/protocol-facts.md section 7 (Virgil check 4); docs/progress.md (Virgil check 4) | M6 session | the owner's Virgil check 4 results from Elite1 (pktmon recordings filtered to the AVIOs' traffic, answers, Virgil's log, configuration and pages) and two Dante Controller screenshots |
| crates/dante-proto/src/routes.rs, fuzz/fuzz_targets/routes.rs, crates/virgil-dante-capi/src/saved.rs; `Control::set_route`, `Device::set_route`; the restart of B in tools/virgil-e2e.sh; the hysteresis of vd_tone's frequency count; the check 5 text of the shop kit | M6 session | our own design (the routes file format is ours); that a Dante receiver keeps its subscriptions, from the owner's Virgil check 4 captures (docs/protocol-facts.md section 7) |
| captures/owner-shop/elite1-2026-12-10-virgil-check-5-avio-step-1.pcapng, captures/owner-shop/elite1-2026-12-10-virgil-check-5-avio-step-2.pcapng, captures/owner-shop/elite1-2026-12-10-virgil-check-5-avio-step-3.pcapng; docs/protocol-facts.md section 7 (Virgil check 5); docs/progress.md (Virgil check 5) | M6 session | the owner's Virgil check 5 results from Elite1 (pktmon recordings filtered to the AVIOs' traffic, answers, routes file, Virgil's log and pages) |
| crates/dante-proto/src/external_clock.rs; `Config::mute_until_locked`, `Device::muted` and the locking state of `Device::set_clock_leader`; `Audio::set_muted` and `Stats::muted_packets`; the lock tracking and mute log lines in crates/virgil-dante-capi/src/lib.rs; the mute checks in tools/virgil-e2e.sh; docs/protocol-facts.md section 6 (Muting until locked) | M6 session | that a Dante device mutes until it is locked, from Audinate's public Dante Controller User Guide (Status Tab, Clock Status Monitor and Clock Status pages); how Virgil publishes its clock and leader, from Virgil's own src/ and include/ (64beaeb5, sparse checkout); the lock rule (two estimates in a row within 1 ms) is our own design |
| tools/virgil-check-run.cmd (the shop kit's run.cmd, now kept in the repository); the trap and `Stop-Check` in tools/virgil-check.ps1 | M6 session | our own design, after the owner's check 6 window closed on an error before it could be read |
| `Audio::set_rx_ring_offset`, `Stats::early_packets` and their tests in crates/dante-net/src/audio.rs; `AudioSettings::rx_ring_follows_latency` in crates/dante-net/src/device.rs; the latency line of crates/dante-proto/src/routes.rs (and fuzz/fuzz_targets/routes.rs); the kept latency in crates/virgil-dante-capi (lib.rs, saved.rs, tests.rs); `--latency` in tools/arc-client.py; the latency step in tools/virgil-e2e.sh; `Responder::update_txt` and its test in crates/dante-proto/src/mdns.rs, `update_channel_txt` in crates/dante-net/src/device.rs; docs/protocol-facts.md section 2 (a record's data changing) and section 5 (Virgil's rings, the receive latency) | M6 session | RFC 6762 §8.4 and §10.2 for updating a record in place; how Virgil sizes and reads its receive ring and where its receive latency comes from, from Virgil's own src/ and include/ (64beaeb5, sparse checkout: `include/virgil/config.h`, `include/virgil/shm_layout.h`, `src/common/config.cpp`, `src/daemon/engine.cpp`); 0x1101's layout already in the facts [na]; keeping the latency, and the rule that Virgil's own later setting wins, are our own design |
| the Windows scheduling and high-resolution sleep in crates/dante-net/src/sys.rs (`make_realtime`, `Realtime`, `win`) and its test; `Audio::realtime`, `Shared::realtime`; crates/dante-net/examples/wakeups.rs; the scheduling log line in crates/virgil-dante-capi/src/lib.rs; docs/protocol-facts.md section 5 (Virgil's audio threads on Windows) | M6 session | what Virgil asks for its own audio threads, from Virgil's own `src/common/platform.cpp`, `src/daemon/main.cpp` and `include/virgil/config.h` (64beaeb5, sparse checkout); the Windows calls from Microsoft's public documentation of kernel32, avrt and winmm |
