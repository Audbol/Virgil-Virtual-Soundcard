# Dante protocol facts

These are the facts a clean implementation needs. Each one names its source:

| Tag | Source |
|---|---|
| **[na]** | netaudio (Unlicense, chris-ritsen/network-audio-controller). The path is relative to its repo root. |
| **[cap]** | a packet capture from a real device. |
| **[log]** | a Virgil log or diagnostic report from a real setup. |
| **[std]** | a public standard. |
| **[vcap]** | a packet capture of released Virgil on the netns bench (PROVENANCE.md source 6). The file is in `captures/`. |
| **[hw]** | our own device's counters or request trace, run on the owner's network. The file is in `captures/`. |
| **[doc]** | Audinate's public Dante Controller User Guide (dev.audinate.com/GA/dante-controller/userguide/webhelp/), the page named. |
| **[vsrc]** | Virgil's own code (Audbol/Virgil-Virtual-Soundcard at `64beaeb5`), from a sparse checkout of `src/`, `include/`, `tools/`, `tests/` and `docs/` only: how Virgil calls this library. Never `third_party/` or `bridge/`. |

**NEEDS CAPTURE** marks a fact we still have to confirm on the wire.

All multi-byte fields are big-endian unless noted.

Sections 3 to 5 were checked against netaudio commit `3e802dca` (2026-12-03). In
them, `core/` is short for `packages/netaudio-core/src/`.

## 1. Ports and groups

| What | Value | Source |
|---|---|---|
| ARC (routing control, request/response) | UDP 4440 | [na] `packages/netaudio-core/src/protocol.rs` |
| Flow control ("ArcSecondary") | UDP 4455 | [na] `packages/netaudio-core/src/protocol.rs` |
| Settings | UDP 8700 | [na] `packages/netaudio-core/src/protocol.rs` |
| Info | UDP 8702 | [na] `packages/netaudio-core/src/protocol.rs` |
| Heartbeat | UDP 8708 | [na] `packages/netaudio-core/src/protocol.rs` |
| Control / CMC | UDP 8800 | [na] `packages/netaudio-core/src/protocol.rs`; [cap] Tio sends 0x3010 here |
| Controller metering / multicast metering | UDP 8751 / 8752 | [na] `packages/netaudio-core/src/protocol.rs` |
| Heartbeat multicast group | 224.0.0.233:8708 | [na] `packages/netaudio-core/src/protocol.rs` |
| Control-monitoring multicast group | 224.0.0.231:8702 | [na] `packages/netaudio-core/src/protocol.rs` |
| PTPv1 event / general | UDP 319 / 320 | [std] IEEE 1588-2002 |
| mDNS | 224.0.0.251:5353 | [std] RFC 6762 |

On Linux, ports 319 and 320 need root or `CAP_NET_BIND_SERVICE` [log]. Without
either, the device shows "Sync Status: Disabled" in Dante Controller [log, markw].

## 2. Discovery (mDNS / DNS-SD)

`[vcap]` below means `captures/virgil-0.8.7/virgil-0.8.7-mdns-browse.pcap`
(a probe on port 5353 asking Virgil every question below) and
`virgil-0.8.7-mdns-4ch.pcap` (one Virgil subscribing to another).

### Wire format [std]

* Message: a 12-byte header (id, flags, then the counts of questions,
  answers, authority and additional records), then the four sections. Names
  are length-prefixed labels (at most 63 bytes each, 255 in all) ending in a
  zero byte, or ending in a 2-byte pointer (top two bits set, 14-bit offset
  from the start of the message) to a name written earlier. Record: name, type,
  class, TTL (u32), data length (u16), data. Types: A 1, PTR 12, TXT 16,
  AAAA 28, SRV 33, NSEC 47, ANY 255. [std] RFC 1035 §3.1, §4.1.
* SRV data: priority, weight, port (u16 each), then the target name.
  [std] RFC 2782.
* mDNS runs on 224.0.0.251, UDP 5353. A response has flags 0x8400 (QR and AA),
  id 0 and an empty question section; receivers ignore its questions. The top
  bit of a question's class asks for a unicast reply (QU); the top bit of a
  record's class is "cache flush", set on records only this host owns
  ("unique": SRV, TXT, A) and never on shared ones (PTR). Names compare
  case-insensitively (ASCII). [std] RFC 6762 §5.4, §6, §10.2, §16, §18.
* A query whose source port is not 5353 is a "legacy unicast" query: answer it
  by unicast to its source, with its id and its questions repeated, TTLs at
  most 10 s and no cache-flush bits. [std] RFC 6762 §6.7.
* Responses are sent from UDP port 5353; a receiver silently ignores a
  multicast response from any other port. [std] RFC 6762 §6.
* Answer a question for a unique record at once; delay an answer that has
  only shared records by a random 20–120 ms. Leave out a record the query
  already lists as a known answer with at least half our TTL. [std] RFC 6762
  §6, §7.1.
* Startup: probe each unique name three times, 250 ms apart (the first after
  a random 0–250 ms), with a question of type ANY and the proposed records in
  the authority section; then announce every record in an unsolicited
  response at least twice, one second apart. A response from someone else for
  one of our unique names during probing is a conflict. On shutdown, send
  every record again with TTL 0 ("goodbye"). [std] RFC 6762 §8.1, §8.3,
  §10.1.
* When a record's data changes, announce it again (twice, as above); with
  the cache-flush bit set, other hosts' caches replace the old data, so a
  unique record such as a TXT is updated without a goodbye or a new probe.
  [std] RFC 6762 §8.4, §10.2.
* TTLs: 120 s for records that carry a host name (A, SRV), 4500 s for the
  others. A querier refreshes a record at 80, 85, 90 and 95 % of its TTL
  (plus up to 2 %), and repeats a browse question at intervals that at least
  double, from 1 s up to 60 min. [std] RFC 6762 §5.2, §10.
* A message must not exceed 9000 bytes with its IP and UDP headers; staying
  within the link MTU avoids fragments. [std] RFC 6762 §17.
* mDNS packets, multicast or unicast, are sent with IP TTL 255. [std] RFC 6762
  §11.
* A responder must not multicast a record again less than a second after it
  last did, except to defend a name against a probe. The RFC expects a
  querier that missed the earlier answer to ask again. An answer may go by
  unicast only to a QU question, a legacy query or a query sent straight to
  the responder. [std] RFC 6762 §6.
* **Released Virgil 0.8.7 asks for every subscribed channel twice**, the
  second round about half a second after the first (right after its flow
  requests), and does not use the answers to the first round. Left without
  an answer, it gave up on those channels about 3.5 s later: "removing no
  longer needed flow" for most of the flows it had just asked for, stopped
  them, and asked again about 10 s later, playing silence meanwhile. It did
  not ask again in between [vcap] `virgil-0.8.7-m4-mdns-twice-64ch.pcap`
  (our device as the transmitter of 64 channels, before the change below;
  mDNS and flow control only). Two Virgils do not show this: Virgil answers
  every question. So virgil-dante holds such an answer until the second has
  passed instead of leaving it out; with that, six runs in a row came up
  with all 64 channels [bench, 2026-12-09].
* DNS-SD: browsing is a PTR question for `<service>.<proto>.local.`, whose
  answers name instances `<instance>.<service>.<proto>.local.`; each instance
  has an SRV (port, host) and a TXT. An instance label is any UTF-8 text,
  spaces and dots included. TXT data is a series of length-prefixed strings
  `key=value`; a string without `=` is a boolean key; an empty TXT is a single
  zero byte. A responder answering a PTR question should add the SRV, TXT and
  the host's address records as additional records. [std] RFC 6763 §4.1, §6,
  §12.

### Dante services

All `._udp.local.`: `_netaudio-arc`, `_netaudio-cmc`, `_netaudio-dbc`,
`_netaudio-chan`, `_netaudio-bund` [na] `packages/netaudio-core/src/protocol.rs`.

| Service | Instance | SRV port | TXT keys | Source |
|---|---|---|---|---|
| arc | device name | ARC (4440) | `arcp_vers`, `arcp_min`, `router_vers` (netaudio: 2.7.255 / 2.7.255 / 4.0.0) | [na] `packages/netaudio-endpoint/src/advertisement.rs` |
| cmc | device name | control/monitoring (8800) | `cmcp_vers`, `cmcp_min` (1.2.0), `id` (hex), `process`, `channels`, `mf`, `model`, `server_vers` | [na] same |
| dbc | device name | flow control (4455) | `dbcp1`, `dbcp` = `0x1102` | [na] same |
| chan | `<channel>@<device>`, one per transmit channel | flow control (4455) | `txtvers=2`, `id` (1-based), `nchan`, `dbcp1`, `dbcp`, `rate`, `en`, `enc` (bits), `pcm` = "<bytes> <hex mask>", `fpp` = "<default>,<min>-<max>", `latency_ns`, flag `at2`, optional `subdomain` | [na] same |

netaudio's endpoint publishes the SRV ports of the sockets it bound: routing
for arc, monitoring for cmc, and its flow-control ("source") socket for dbc and
chan [na] `packages/netaudio-endpoint/src/virtual_endpoint/runtime.rs`
(`Advertisement { .. }`), `advertisement.rs`.

To resolve a subscription source, netaudio's receiver asks for SRV and TXT of
`<device>._netaudio-arc._udp.local.` and of
`<channel>@<device>._netaudio-chan._udp.local.`, then for the A record of the
SRV target; it accepts one current record of each, and a unicast address only
[na] `packages/netaudio-endpoint/src/virtual_endpoint/selection.rs`
(`from_request`), `resolution/cache.rs` (`interests`, `resolve`).

What released Virgil 0.8.7 does [vcap]:

* It sends no probes, announcements or goodbyes; it only answers questions.
* To resolve `01@virgil-a`, it asks SRV and TXT (QM) of
  `01@virgil-a._netaudio-chan._udp.local.` and nothing else: the answer's
  additional A record is enough.
* Its answer to any question about an instance (PTR of the service, or ANY of
  the instance) is one message per instance: PTR, SRV and TXT as answers and
  the host's A as an additional record. Cache flush is set on TXT and A, not
  on SRV. TTLs: 4500 s for every arc record and the A record in an arc answer;
  120 s for cmc and chan, and their A. A question for the host's A record gets
  the A alone (TTL 4500).
* It publishes arc (port 4440), cmc (8800) and chan (4455), and no dbc, bund
  or `_services._dns-sd._udp` enumeration. AAAA and unknown names get no
  answer.
* arc TXT: `arcp_vers=2.7.41`, `arcp_min=0.2.4`, `router_vers=4.0.2`,
  `router_info=Inferno-AoIP`, `mf=Inferno-AoIP`, `model=_000000000000000b`.
* cmc TXT: `id` (16 hex digits), `process=0`, `cmcp_vers=1.2.0`,
  `cmcp_min=1.0.0`, `server_vers=4.0.2`, `channels=0x6000004d`, `mf`, `model`,
  then two empty strings.
* chan: each transmit channel twice, under its default name (`01`) and its
  friendly name (`TX 1`). Keys: `txtvers=2`, `dbcp1=0x1102`, `dbcp=0x1004`,
  `id`, `rate=48000`, `pcm=3 e`, `enc=24`, `en=24`, `latency_ns=4000000`,
  `fpp=32,2`, `nchan` (its channel count), and on the default-name instance
  only, the boolean key `default`.
* When a receive channel is routed to a source it does not know, it asks SRV
  and TXT of the chan instance at once, again about 100 ms later, then about
  every 13 s for as long as the subscription is not running [vcap]
  `virgil-0.8.7-m2-discovery.pcap`.
* Its chan `latency_ns` is its **receive** latency (`latency_us`), not its
  transmit latency: the installed release on Elite1 (built 2026-12-02) run
  as vd-virgil with `latency_us = 2000` and `tx_latency_us = 6000`
  advertised `latency_ns=2000000` on every channel; the installed service
  (Virgil-Elite1, `latency_us = 4000`, `tx_latency_us = 3500`) advertised
  `4000000` [cap] our `discover` on Elite1, 2026-12-16,
  `captures/owner-shop/elite1-2026-12-16-side-by-side.txt`. As an AVIO plays
  a flow at the latency its transmitter advertises (section 7), released
  Virgil's receive latency is added again to the audio it sends: vd_tone's
  click through AVIO-DAO2 and back through AVIO-DAI2 (section 7) came back
  at transmit + receive + receive + 0.58 ms, 14.58 ms at 1 ms / 4 ms / 6 ms
  (tick, receive, transmit) and 10.60 ms at 1 / 2 / 6, where ours, which
  advertises 1 ms, came back at 11.58 ms at 1 / 4 / 6 [cap] (same file).
* It answers PTR questions at once, without the 20–120 ms delay RFC 6762 asks
  for shared records, and it ignores known answers: a browse question that
  listed its 8 chan pointers as known answers (TTL 119 of 120) still got all
  8 instances back [vcap] `virgil-0.8.7-m2-discovery.pcap`.
* It sends nothing in reply to another device's probes, announcements or
  goodbyes. It asks about a routed channel even when that channel was
  announced seconds before, and takes the answer's SRV, TXT and additional A
  [vcap] `virgil-0.8.7-m2-discovery.pcap`.

Facts from the field:

* **The SRV target must be the device's own host name**, lower case
  (`<device>.local.`), and the responder **must answer A queries** for it.
  The RedNet resolves the host through its own A query. Without an answer it
  never subscribes [cap, log: RedNet, Virgil 0.8.4/0.8.5].
* **A RedNet's chan TXT may have no `dbcp1` key, and `fpp` may be a single
  number or a range.** Parse both leniently [cap: RedNet]. Virgil's `fpp` is
  `<default>,<min>` with no range [vcap].
* `_netaudio-bund` advertises multicast bundles [cap] `captures/owner-shop/elite1-2026-12-14-avio-multicast-flow.pcapng`. When Dante
  Controller made flow 2 with CH1 on AVIOAI2-61b6ac, the AVIO announced
  `2@AVIOAI2-61b6ac._netaudio-bund._udp.local` (the flow number, `@`, the
  device name): SRV port 4455, target `AVIOAI2-61b6ac.local`, TTL 120; TXT
  TTL 3600, strings `txtvers=1`, `id=2`, `nchan=1`, `latency_ns=1000000`,
  `fpp=16`, `rate=48000`, `enc=24`, `a.0=239.255.178.144`, `p.0=4321`. It
  sent them with CH1's chan SRV and TXT and its A record, three times (1 s,
  then 2 s apart). CH1's chan TXT gained `b.2=1` while the flow existed and
  lost it after the delete. No TTL-0 record for the bund came in the 3 s
  recorded after the delete.
* At each flow's creation the AVIO also probed (a query with the record in
  the authority section, three times) and then announced an A record named
  after a multicast address, reversed, under `in-addr.local`, with address
  169.254.173.182, cache flush, TTL 4500, repeated 1, 2, 4 and 8 s later.
  At the delete it sent TTL 0 for the record of the address the flow used.
  In both recordings the flow used the address the AVIO had announced at the
  creation before, and announced a new one: at 11:01 it announced
  `207.34.255.239.in-addr.local` while the flow used 239.255.178.144 (TTL 0
  for `144.178.255.239` at the delete) [cap] `captures/owner-shop/elite1-2026-12-14-avio-multicast-flow.pcapng`; at 11:48 it announced
  `137.109.255.239.in-addr.local` while the flow used 239.255.34.207 (TTL 0
  for `207.34.255.239` at the delete) [cap] `captures/owner-shop/elite1-2026-12-14-avio-multicast-audio.pcapng`. What 169.254.173.182
  stands for is not known.
* A receiver finds a multicast flow through these records. 0.1 s after
  Dante Controller asked AVIOAO2-2fc3a0 to receive CH1 of AVIOAI2-61b6ac
  (0x3410, below), AVIOAO2 queried `CH1@AVIOAI2-61b6ac._netaudio-chan`,
  then `2@AVIOAI2-61b6ac._netaudio-bund` (the flow named by CH1's `b.2=1`),
  which AVIOAI2 answered 0.1 s later; AVIOAO2's flow list then held the
  bund's address and port [cap] `captures/owner-shop/elite1-2026-12-14-avio-multicast-audio.pcapng`.
* A receiver moves an existing subscription to a multicast flow by itself,
  and back. AVIOAO2 received vd-virgil TX 1 by unicast (flow 1) when
  Dante Controller made multicast flow 64 of TX 1 and TX 2 on vd-virgil.
  When TX 1's chan TXT gained `b.64=1`, AVIOAO2 asked for
  `64@vd-virgil._netaudio-bund` within 2 ms and sent a 0x0100 for TX 1
  (a second unicast flow); when the bund was announced 0.93 s later it
  stopped that flow (0x0101) the same millisecond and received the
  multicast flow; Dante Controller then showed "Connected (multicast)" for
  it and for TX 2, routed afterwards. When the flow was deleted, AVIOAO2
  sent a 0x0100 for both channels 5 ms after the bund's and the claim's
  TTL-0 records (from a new source port), and Dante Controller showed
  "Connected (unicast)". Before deleting, Dante Controller warned that
  AVIOAO2 was receiving from the flow [cap] `captures/owner-shop/elite1-2026-12-14-dc-multicast-flow-on-vd-virgil.pcapng`.
* A receiver asks a transmitter nothing for a multicast flow. In the same
  recording, made on vd-virgil's computer, the flow-control requests
  between AVIOAO2 and vd-virgil were the unicast flows before the move and
  after the delete and the one 0x0101; routing AVIOAO2 CH2 to TX 2 while
  it was in the flow sent vd-virgil none, only a query for TX 2's chan
  record [cap] `captures/owner-shop/elite1-2026-12-14-dc-multicast-flow-on-vd-virgil.pcapng`. The packets reach a host once it has joined the
  group (section 5) with IGMP [std] RFC 3376.
* A two-channel AVIO flow: Dante Controller made flow 2 of CH1 and CH2 on
  AVIOAI2-61b6ac (15:38). CH1's chan TXT gained `b.2=1` and CH2's `b.2=2`;
  the bund TXT had `nchan=2`, `fpp=16`, `a.0=239.255.109.137`, `p.0=4321`
  (the group whose claim it had announced at the creation before, as
  above; it announced `91.112.255.239.in-addr.local` now). At the delete
  (15:40:01.97) it sent TTL 0 for `137.109.255.239.in-addr.local`, and its
  chan TXTs without the `b.2` keys followed 1.08 s later; no TTL-0 record
  for the bund came, and the cached bund was asked for again from 96 s
  after its last answer, as RFC 6762 section 5.2 has a cache do. Dante
  Controller deleted the flow without a warning while vd-virgil, whose
  0x3200 receive flow list is empty, received it; it had warned when
  AVIOAO2 received vd-virgil's flow [cap] `captures/owner-shop/elite1-2026-12-14-vd-virgil-receives-avio-multicast.pcapng`.
* Dante Virtual Soundcard takes a multicast flow the same way. With
  vd-virgil's flow 64 of TX 1 and TX 2 in place and DVS's RX 1 and RX 2
  routed to them, the DVS PC reported membership of 239.255.217.24
  (IGMPv3) and sent vd-virgil no flow-control request; Dante Controller
  showed "Connected (multicast)". From then on it asked only for the SRV
  records (of TX 1, TX 2 and `64@vd-virgil._netaudio-bund`, several in one
  message, QM) every 98 to 99 s, about 80 % of their 120 s TTL, as RFC 6762
  section 5.2 has a cache refresh. The recording started after its first
  question [cap] `results/home-2026-12-15-check-8m/dvs-receives-vd-virgil-multicast.pcapng` (gitignored: it holds a household PC's packets).
* While released Virgil ran on the same PC as DVS, DVS's routes stayed
  "Unresolved" ("cannot find this channel on the network"): that PC asked
  for TX 1, TX 2 and the bund, each in its own message (SRV and TXT, QM),
  every 10 s, vd-virgil answered each within 0.5 ms, and no host joined the
  group. They resolved once the owner stopped Virgil there [hw] the owner's
  screenshots and report, 2026-12-15, [cap] the same recording. Which
  program asked, and why the answers did not count, is not known.

## 3. ARC request/response header (UDP 4440)

The header is 10 bytes [na] `packages/netaudio-core/src/protocol.rs` (`RESPONSE_HEADER_SIZE`):

| Offset | Size | Field |
|---|---|---|
| 0 | 2 | protocol id: 0x27FF default. Also seen: 0x2729, 0x2801, 0x2809, 0x280C, 0x280F. 0x1200 = CMC, 0xFFFF = settings |
| 2 | 2 | total length, including the header |
| 4 | 2 | sequence (echoed in the response) |
| 6 | 2 | opcode |
| 8 | 2 | request: 0; response: result code |

Framing:

* The declared length must equal the datagram length [na] `core/protocol.rs`
  (`response_envelope`). netaudio's responder reads only the first `length` bytes
  of a longer datagram and rejects a shorter one [na]
  `core/native_audio/endpoint_control/mod.rs` (`Endpoint::answer`).
* A request has 0 in the result field. Requests without parameters (0x1000,
  0x1002) are just the 10-byte header [na] `core/commands/device.rs`
  (`build_common_device_query` with payload `00 00`). netaudio's responder answers
  them only when the request is exactly 10 bytes [na] `endpoint_control/mod.rs`.
* A response echoes the request's protocol id, sequence and opcode [na]
  `endpoint_control/mod.rs` (`Writer::response`).
* netaudio caps every control response at 1400 bytes, the same budget as flow
  control [na] `endpoint_control/mod.rs` (`Writer` uses `MAXIMUM_CONTROL_BYTES`).

Result codes [na] `core/protocol.rs`, `core/native_audio/endpoint_control/mod.rs`:

| Value | Meaning |
|---|---|
| 0x0001 | success |
| 0x8112 | success, more pages follow |
| 0x8101 | success with a warning: a route named an unknown receiver |
| 0x0010 | unsupported protocol revision |
| 0x0022 | request too short (`protocol.rs` calls it "error") |
| 0x0023 | request too long |
| 0x0030 | frontend unavailable (netaudio's answer to an opcode it does not know) |

A result with bit 0x8000 set means success with a qualifier [na]
`core/native_audio/source_control.rs` (`allocation_reply` accepts `result &
0x8000`); netaudio's responder masks the status part with 0x0FFF.

Requests with protocol 0x2809/0x280C/0x280F must be answered with the same id
[na] (`common_arc_protocol_opcodes`).

### Opcodes

| Opcode | Meaning | Source |
|---|---|---|
| 0x1000 | channel counts (layout below) | [na] `core/parser.rs`, `endpoint_control/mod.rs` |
| 0x1001 | set device name | [na] `protocol.rs` |
| 0x1002 | device name | [na] `native_audio/endpoint_control/mod.rs` |
| 0x1003 | device info (layout below) | [na] `commands/mod.rs`, `responses/device.rs` (`parse_device_info`) |
| 0x1100 | device settings / property read | [na] `commands/mod.rs`, `endpoint_control/mod.rs` (`properties`) |
| 0x1101 | set device settings (latency) | [na] `commands/settings.rs` (`build_set_latency_for_protocol`) |
| 0x1102 | property directory | [na] same |
| 0x2000 | tx channels, paged (layout below) | [na] `core/parser.rs`, `core/parser/audio.rs` |
| 0x2010 | tx friendly names, paged (layout below) | [na] `core/parser.rs` |
| 0x2013 | set tx channel name | [na] `commands/mod.rs`, `commands/device.rs` |
| 0x2200 | transmit flow list; 0x2201 create and 0x2202 delete a multicast transmit flow, protocol 0x2729 (below) | [na] `endpoint_control/mod.rs`, [vcap] `captures/owner-shop/elite1-2026-12-14-dc-multicast-flow-virgil-pi4.pcapng` |
| 0x2600 | transmit (multicast) flow list, protocol 0x2809 (below) | [cap] `captures/owner-shop/elite1-2026-12-14-avio-multicast-flow.pcapng` |
| 0x2601 | create a multicast transmit flow, protocol 0x2809 (below) | [cap] same |
| 0x2602 | delete a multicast transmit flow, protocol 0x2809 (below) | [cap] same |
| 0x2204 | tx flow labels | [na] `commands/mod.rs` |
| 0x3000 | rx channels, paged (layout below) | [na] `core/parser.rs` |
| 0x3001 | set rx channel name | [na] `commands/mod.rs`, `commands/device.rs` |
| 0x3010 | subscribe (route) | [na] `endpoint_control/mod.rs`; [cap] Tio |
| 0x3014 | clear receiver | [na] same |
| 0x3200 | receive flows, paged | [na] `endpoint_control/mod.rs` (`flows`) |
| 0x3300 | receiver port ranges | [na] `commands/mod.rs` |

netaudio's request builders write the 8-byte header (protocol, length,
sequence, opcode) and then a payload whose first two bytes are the result
field, 0 [na] `protocol.rs` (`build_control_packet_for_protocol`). So in the
layouts below, offsets count from the start of the packet as usual.

What released Virgil 0.8.7 answers [vcap]
`captures/virgil-0.8.7/virgil-0.8.7-m3-control-{4,64}ch.pcap`:

* Every opcode in the table except 0x1001, 0x1101 and 0x2204. Those three, and
  an unknown opcode (0x1234), get no answer at all.
* It answers protocol ids 0x27FF, 0x2729 and 0x2809 alike and echoes the id.

### 0x1000 channel counts

The response offsets are **from the start of the packet**, not the body [na]
`core/parser.rs` (`parse_channel_count` reads the whole response). netaudio's
responder sends 56 bytes [na] `endpoint_control/mod.rs` (`capabilities`).

| Offset | Field |
|---|---|
| 10 | capability word. Bit 0x1000 = the device uses the newer ("segmented") transmit-flow requests |
| 12 | tx channel count |
| 14 | rx channel count |
| 18 | channel slots per transmit flow |
| 20 | channel slots per receive flow |
| 22 | transmit flows (read only when protocol id ≥ 0x2600) |
| 24 | receive flows (same) |
| 30 | network interface count (protocol id ≥ 0x2600; netaudio sends 1) |

Released Virgil 0.8.7 answers 44 bytes [vcap] `virgil-0.8.7-m3-control-{4,64}ch.pcap`:

| Offset | 4 tx × 4 rx | 64 × 64 | So |
|---|---|---|---|
| 10 | 0x0030 | 0x0030 | constant |
| 12, 14 | 4, 4 | 64, 64 | tx and rx channel counts |
| 16 | 4 | 4 | constant |
| 18 | 4 | 8 | `min(tx count, 8)` |
| 20 | 8 | 8 | constant |
| 22, 24 | 64, 64 | 64, 64 | constant |
| 26 | 8 | 128 | tx + rx count |
| 28, 30 | 1, 1 | 1, 1 | constant |
| 32–43 | zero | zero | |

AVIOAI2-61b6ac (2 tx, 0 rx) answers 48 bytes to Dante Controller's Network
View (protocol 0x27FF) [cap]
`captures/owner-shop/elite1-2026-12-14-dc-sets-avio-latency.pcapng`: 10 =
0x0DF9, 12 = 2, 14 = 0, 16 = 0, 18 = 2, 20 = 0, 22 = 2, 24 = 0, 26 = 2, 28 =
1, 30 = 1, zero from 32 to 47. Bit 0x0100 of 0x0DF9 changes how Dante
Controller reads a device (section 2, 0x1100, the latency notes).

### 0x1002 device name

The response carries the name at offset 10, NUL-terminated. netaudio's parser
rejects bytes after the NUL [na] `core/responses/device.rs`
(`parse_device_name`), and its responder sends exactly `11 + name length` bytes
[na] `endpoint_control/mod.rs`.

### 0x1001 set device name

The request carries the new name, NUL-terminated, at offset 10; a request of
just the header (name absent) resets it [na] `protocol.rs`
(`build_set_device_name`), `commands/device.rs` (`build_reset_name`). Released
Virgil 0.8.7 sends no answer and keeps its name [vcap].

### Names

* netaudio's client accepts a device name of 1 to 31 ASCII letters, digits
  and hyphens, not starting or ending with a hyphen; a channel name it sends
  may also hold `:` and `_` (not at the ends). A channel name it reads back
  from a device may be any printable ASCII or space, up to 31 characters [na]
  `protocol.rs` (`DANTE_NAME_MAX_LENGTH`, `validate_dante_name`,
  `validate_dante_channel_name`, `validate_dante_channel_reference`).
* Virgil's own channel names contain spaces (`TX 1`, `RX 1`) [vcap].

### 0x1003 device info

A request is the 10-byte header. In the response, these words are pointers to
NUL-terminated strings, from the start of the packet [na] `responses/device.rs`
(`parse_device_info`):

| Offset | Field |
|---|---|
| 16 | model code (required) |
| 18 | port (0 = none) |
| 22 | model name |
| 24 | display name |

Released Virgil 0.8.7 answers 99 bytes [vcap]: offsets 10–15 zero; 16 →
`Inferno-AoIP`; 18 → `:705`; 20 zero; 22 → the device name; 24 →
`Virgil-<device id as 16 hex digits>`; 26 → the device name again; then zeros,
0x2729 at 40, 0x1102 at 44, and the strings from offset 48.

### 0x1100 property read, 0x1102 property directory, 0x1101 latency

* 0x1100 request: byte 10 = 0, byte 11 = count n, then n 16-bit property ids;
  length exactly `12 + 2n` (0x0022 if shorter, 0x0023 if longer). The reply
  has n at bytes 10 and 11 and a 4-byte row per id at 12: the id, then a
  16-bit value, or for a 32-bit value or a clock domain a pointer to it in the
  heap. An id it does not know gets a row of 0 followed by the id [na]
  `endpoint_control/mod.rs` (`properties`).
* Property ids [na] `native_audio/properties.rs`: 0x0210 default frames per
  packet, 0x0211 unicast frames per packet, 0x0213 / 0x0214 minimum / maximum
  frames per packet, 0x0310 receive frames per packet, 0x8205 unicast
  latency (ns, u32), 0x8301 receive latency (ns, u32), 0x8021 clock domain.
* More 32-bit settings, by netaudio's names [na]
  `packages/netaudio-core/src/responses/mod.rs`: 0x8204 default latency,
  0x8205 configured latency, 0x8301 active latency, 0x8302 maximum latency,
  0x8306 minimum latency (all ns), 0x8020 sample rate. netaudio offers the
  latencies 0.15, 0.25, 0.5, 1, 2 and 5 ms that lie within a device's
  reported minimum and maximum [na] `latency_configuration.rs`.
* Dante Controller 4.16 on the owner's PC asks a device for 23 properties in
  one 0x1100: 0x0201, 0x8204, 0x8205, 0x0210, 0x0211, 0x8218, 0x8219,
  0x8301, 0x8302, 0x8306, 0x0310, 0x0311, 0x0303, 0x8021, 0x00F0, 0x8060,
  0x0022, 0x0063, 0x0064, 0x0065, 0x0222, 0x0212, 0x8321 [cap]
  `captures/owner-pc/dc-reads-vd-virgil-2026-12-11.pcapng`. Answered with only
  0x8205 (1 ms) and 0x8301 (4 ms) known, its Device Config showed "Latency:
  4.0 msec" with the menu disabled (as Rename and Reboot, which it also
  disables for Dante Virtual Soundcard, whose latency it shows as a disabled
  "0.0 msec") [hw] (its screen, 2026-12-11).
* Answered also with 0x8306 = 0.5 ms, 0x8302 = 200 ms and 0x8204 = 4 ms, it
  enabled the menu, offering 0.5, 1.0, 2.0, 4.0 and 5.0 msec, with "Warning:
  This device is using a custom latency. Selecting another option will clear
  the custom value." Choosing 5.0 asked "Changing device latency will
  interrupt existing audio routes to and from this device. Are you sure you
  want to change the latency of vd-virgil from 4 msec to 5 msec?"; after Yes
  it showed 5.0, but sent nothing to the device (no datagram to its address,
  which on the same PC goes over loopback; no packet on loopback carrying
  5,000,000; Ethernet was captured for ports 5353, 8702 and 24440 to 24443
  only), and
  showed 4.0 again after "Reload device information" [hw] (its screen and a
  capture, 2026-12-11). Our 0x1102 answer was then empty; with the
  latencies listed there as settable it does send 0x1101 (0x1102, below).
* Virgil takes a receive latency from 500 us to `kMaxLatencyUs` (200 ms)
  [vsrc] `src/common/config.cpp`, `include/virgil/config.h`.
* 0x1102 request is the 10-byte header; netaudio's responder answers the
  header and 2 zero bytes [na].
* AVIOAI2-61b6ac's 0x1102 answer, 136 bytes [cap] `captures/owner-shop/elite1-2026-12-14-dc-reads-avio-from-start.pcapng`: result 0x0001,
  byte 10 = 0, byte 11 = 31, then 31 entries of 4 bytes from 12, each a
  property id and a word: 0x8020 1, 0x8021 3, 0x0022 3, 0x0023 3, 0x0024 1,
  0x8060 3, 0x0062 3, 0x0063 1, 0x0201 3, 0x8204 3, 0x8205 3, 0x020A 1,
  0x020B 1, 0x0210 3, 0x0211 3, 0x0212 3, 0x0213 1, 0x0214 1, 0x0222 3,
  0x8301 3, 0x8306 1, 0x8302 1, 0x8321 1, 0x0310 1, 0x0311 1, 0x0312 1,
  0x0303 3, 0x83F0 1, 0x0601 1, 0x0309 1, 0x0209 1. The latencies Dante
  Controller writes with 0x1101 (0x8205, 0x8301) and the 0x0211 it writes
  with them have 3; the smallest and largest latency (0x8306, 0x8302) have
  1. So 3 reads as "can be set" and 1 as "read only"; nothing else says so.
* Dante Controller's Device View read the AVIO on opening with 0x1000,
  0x1102, 0x1003, 0x2400, 0x2010, 0x2600, 0x1100 and 0x3300, protocol id
  0x2809 [cap] same. The AVIO's 0x1000 answer to it was 88 bytes with
  capability word 0x1DF9; to the Network View (0x27FF) it was 48 bytes with
  0x0DF9 [cap] same.
* Given that directory, with 0x8205 and 0x8301 at 3, our device (capability
  word 0x0030, 0x1003 unchanged) got Dante Controller's 0x1101 at once: on
  the owner's PC, choosing 2.0 msec in its Device Config sent `27 29 00 28 ..
  11 01 00 00 05 03 82 05 00 20 02 11 00 20 83 01 00 24`, 8 zero bytes, and
  2,000,000 twice (40 bytes), the same form it sends the AVIO; the "custom
  latency" warning then went [hw] (bench device trace and its screen,
  2026-12-14 12:3x, test build answering the AVIO's whole directory).
* With our own directory instead (0x8205 and 0x8301 at 3; 0x0210, 0x0211,
  0x0213, 0x0214, 0x0310, 0x8306 and 0x8302 at 1) and only our own
  properties plus 0x8306 = 0.5 ms and 0x8302 = 200 ms, the menu offered 0.5,
  1.0, 2.0, 4.0 and 5.0 msec, and choosing 2.0 sent a 0x1101 with byte 11 =
  2 and only the entries 0x8205 → 0x20 and 0x8301 → 0x24 (then 12 zero bytes
  and 2,000,000 at 0x20 and 0x24): it writes the entries the directory marks
  3, and left out 0x0211, marked 1 here [hw] (bench device trace,
  2026-12-14, `crates/dante-net/examples/device.rs`).
* Dante Controller (on Elite1, 2026-12-14) changed AVIOAI2-61b6ac's latency
  from 1 to 2 ms and back with 0x1101 from its Device View's socket
  (protocol id 0x2809) [cap] `captures/owner-shop/elite1-2026-12-14-dc-sets-avio-latency.pcapng`. Its form: byte 10 = 0x05, byte 11 = the
  number of entries (3), then 4-byte entries: id, then for an id with bit
  0x8000 the offset from the packet start of a u32, otherwise a u16 value.
  The entries: 0x8205 → offset 0x20, 0x0211 → 32 (2 ms) or 16 (1 ms),
  0x8301 → offset 0x24; bytes 24 to 31 are zeros in one request and leftover
  bytes of an earlier 0x1100 request (`82 19 83 01 83 02 83 06`) in the
  other; the latency in ns at 0x20 and again at 0x24; 40 bytes in all.
* The AVIO answered with result 0x0001, byte 10 = byte 11 = 3, the entries
  0x8205 → 0x18, a second one and 0x8301 → 0x1c, and the latency at 0x18 and
  0x1c (32 bytes); the second entry was `02 11 00 10` in one answer and `00 02
  02 11` in the other [cap] same. Dante Controller then read the 18 ids
  0x0201, 0x8204, 0x8205, 0x0210, 0x0211, 0x8218, 0x8219, 0x8301, 0x8302,
  0x8306, 0x0310, 0x0311, 0x0303, 0x8021, 0x00F0, 0x8060, 0x0022, 0x0063 with
  0x1100, and 0x3300.
* The AVIO's 0x1100 answer at both latencies [cap] same: 0x8204 1 ms, 0x8205
  and 0x8301 the latency set, 0x8302 20.3125 ms (20,312,500), 0x8306 1 ms;
  inline 0x0201 = 1, 0x0210 = 0x0211 = 0x0310 = 0x0311 = 16 (unchanged at 2
  ms), 0x0303 = 0, 0x0022 = 1, 0x0063 = 1; 0x8021 = 0; 0x8060 = 0xEF450000
  (as an IPv4 address, 239.69.0.0); 0x8218, 0x8219 and 0x00F0 as unknown
  rows (0, id). The answer's entries have the same form as
  the 0x1101 entries (the ids and inline values above, u32 values behind the
  offsets of ids with bit 0x8000).
* Dante Controller's Network View polls from another socket (UDP port 62169
  on Elite1) with protocol id 0x27FF [cap] same.
* Dante Controller 4.16 on the owner's PC, our device on the same PC
  (2026-12-14) [cap] `captures/owner-pc/owner-pc-2026-12-14-dc-latency-menu-vd-home.pcapng`: with 0x0201 = 1, 0x8204 = 1 ms, 0x8302 =
  20.3125 ms, 0x8306 = 1 ms, 0x0311 = 32, 0x0303 = 0, 0x8021 = 0, 0x0022 =
  0x0063 = 1 answered as well (the AVIO's values), its Device Config enabled
  the latency menu with 1.0, 2.0, 4.0 and 5.0 msec and the warning "This
  device is using a custom latency" at 4 ms. Choosing 2 ms, then 1 ms, asked
  "Are you sure you want to change the latency of vd-home from 4 msec to 2
  msec?" and, after Yes, showed the new value, but sent no 0x1101 and nothing
  else to the device: no request reached its ARC, cmc or control sockets
  (its trace), and a loopback recording of all traffic at the time held
  nothing else from Dante Controller [hw] (its screen; the full loopback
  recording is not kept, as it held other programs' traffic). The same with
  capability words (0x1000 offset 10) 0x00F9, 0x0430 and 0x0830 instead of
  our 0x0030 [hw] (same screen, device traces).
* With capability bit 0x0100 set (0x0D30 or 0x0DF9, the AVIO's word),
  Dante Controller asked our device 0x1000, 0x1102 and 0x1003 over and over,
  read no properties, and showed "Error: Cannot retrieve Device Latency."
  [cap] `captures/owner-pc/owner-pc-2026-12-14-capability-0df9-loop.pcapng`; our 0x1102 answer was the result and two zero bytes. What a
  device with that bit answers: its 0x1102 is above; its 0x1003 is 134 bytes
  with the device name at 60 [cap] `captures/owner-shop/elite1-2026-12-14-dc-reads-avio-from-start.pcapng`.
* 0x1101 sets the latency: the result word, a 22-byte preamble
  `05 04 82 05 00 20 02 11 00 04 83 01 00 24 03 10 00 04 83 02 83 06`, then the
  latency in ns (u32) twice [na] `commands/mod.rs` (`LATENCY_SET_PREAMBLE`),
  `commands/settings.rs`.
* Released Virgil 0.8.7 answers any 0x1100 with 120 bytes: result 0x0001 and
  110 zero bytes; 0x1102 with 104 bytes, result 0x0001 and zeros. It does not
  answer 0x1101 [vcap].
* A controller on the owner's PC with Dante Controller 4.16.1.5 running
  (FlowPatch closed; most likely Dante Controller) read a device with
  protocol id 0x2729, in this order: 0x1000, 0x1002, 0x1102, 0x2000 (from
  channel 1), 0x2010, 0x2200, 0x3000, 0x3200, then **0x1100 as the bare
  10-byte header**. Answered 0x0022 there, it ran the same sequence once more
  and then sent nothing further. Its monitoring (cmc) request 0x1001 came from
  process 0x2614 with id `e0d55ee2391b0000`, that PC's MAC + `0000` [cap]
  `captures/owner-pc/dante-controller-requests-2026-12-08.txt`. Answered
  instead as released Virgil answers (0x0001, 120 bytes), the same reader
  (now process 0x73cc) ended its sequence at 0x1100 and did not retry [cap]
  (same file).

### 0x2013 and 0x3001 set channel names

[na] `commands/device.rs` (`channel_name_payload`):

| Offset | 0x3001 rx | 0x2013 tx |
|---|---|---|
| 10 | 0x02 | 0x02 |
| 11 | 0x01 | 0x01 |
| 12 | rx channel (u16) | 0 (u16) |
| 14 | name pointer = 20 | tx channel (u16) |
| 16 | 4 zero bytes | name pointer = 24 |
| 18 | | 6 zero bytes |
| 20 / 24 | name, NUL-terminated | name |

To reset a name to its default, netaudio sends the same request without the
name (the pointer points to the end of the packet) [na]
`build_reset_channel_name`.

Released Virgil 0.8.7 [vcap]:

* Answers a tx rename with 12 bytes: result 0x0001 and two zero bytes; an rx
  rename with the 10-byte header, result 0x0001. The new names show in 0x2010
  and 0x3000 pages.
* Answers the reset form (no name) with result 0xFFFF, for both, and keeps the
  name.

Dante Controller's own renames (M10 step 3, Device View on the owner's home
PC, protocol 0x2729, to our 4 x 4 bench device) [cap] traces in
`results/home-2026-12-15-m10-step-3/` (gitignored), `vd-m11.log`:

* Its layout is a table of c records from 12 and the names after it, as in
  its 0x3010 (below), not netaudio's: 0x04 at 10 (c = 4, our device's 4
  channels), 0x01 at 11 (one record).
* 0x3001 "RxOne", 34 bytes: rx channel 1 at 12, name pointer 0x001C at 14,
  12 zero bytes, the name at 28 = 12 + 4 x 4 (4-byte records).
* 0x2013 "TxOne", 42 bytes: 0 at 12, tx channel 1 at 14, name pointer
  0x0024 at 16, zeros, the name at 36 = 12 + 6 x 4 (6-byte records).
* **Clearing the name** (an empty name, Enter) sent the default name, "01",
  in the same form (0x3001 31 bytes, 0x2013 39 bytes), not the form without
  a name. Dante Controller then showed "01". Our device took the rx one as a
  reset and kept the tx one as the friendly name "01" (equal to its
  default name, so its pages are as before the rename).
* **The AVIO USB-C** (shop check 11, M10 step 6; tx 1 of its 2, sent the
  same form with c = 2 and protocol 0x2729 from Elite1) [cap]
  `captures/owner-shop/elite1-2026-12-15-check-11-probe.txt`: default tx
  names "Left" and "Right"; each rename answered with 12 bytes, result
  0x0001 and two zero bytes (as released Virgil). Renamed to "vdTest", its
  0x2010 listed count 1, the record (1, 1, pointer) and the name, and its
  **0x2000 showed "vdTest" in place of "Left"**. Renamed to "Left" (Dante
  Controller's clear), it was as before: 0x2010 count 0, 0x2000 "Left";
  so a rename to the default name is a reset. The reset form (no name)
  was answered 0x0001 (released Virgil: 0xFFFF). Ours answers both
  forms 0x0001 and ends with the default name in both cases; its 0x2000
  keeps the default name after a rename, where the AVIO's shows the new
  one: left so, as Dante Controller showed our renamed channels in
  Routing and Device View (M10 step 3).
* With c = 2 to a 2-channel AVIO and 8 to DVS's 32 channels (0x3010,
  below), c looks like the device's channel count, at most 8.

### 0x3300 receiver port ranges

The request is a range request. Released Virgil 0.8.7 answers 18 bytes:
result 0x0001, then 0x3800, 0x38FD, 0x38FE, 0x38FF [vcap]. AVIO-DAO2
answers the same; AVIO-DAI2 0x3800, 0x38FF, 0x3900, 0x38FF; DVS 22 bytes:
0x3800, 0x38EF, 0x38F0, 0x38FF and 4 zero bytes [cap] (M10 step 2, the
files under 0x2010 above). AVIO-DAO2 took our flows on port 14341 (0x3805)
and DVS on 14347 (0x380B), both inside the first pair, so the first pair
reads as the first and last UDP port of their receive flows; the second
pair is not decoded. We answer 0x0030 (unknown opcode), as for every
opcode we do not know, and Dante Controller showed nothing missing for it.

### Range requests (0x2000, 0x2010, 0x3000)

The request body after the 10-byte header [na] `core/commands/mod.rs`
(`channel_query_payload`, `channel_range_query_payload`),
`endpoint_control/mod.rs` (`bounded_ranges`):

| Offset | Size | Field |
|---|---|---|
| 10 | 1 | capacity: 0 in a request |
| 11 | 1 | number of ranges, n |
| 12 | 4 × n | ranges: first channel (u16), last channel (u16) |

* netaudio's clients send one range: `(start, 0)` for 0x2000 and 0x3000, and
  `(1, tx count)` for 0x2010.
* A last channel of 0, or one beyond the device's count, means "up to the last
  channel". A first channel of 0 selects only the last channel [na]
  `bounded_ranges`.
* The request length must be exactly `12 + 4 × n` (0x0022 if shorter, 0x0023 if
  longer) [na] `bounded_ranges`.
* netaudio's responder requires byte 10 to be 0 in a 0x2010 request [na]
  `transmit_friendly_names`.

### Pages (responses to 0x2000, 0x2010, 0x3000)

[na] `core/parser.rs`, `core/parser/audio.rs`, `endpoint_control/mod.rs`
(`channels`):

| Offset | Size | Field |
|---|---|---|
| 10 | 1 | capacity: the number of record slots reserved in the table |
| 11 | 1 | count: the number of records filled in |
| 12 | capacity × record size | the record table; unused slots are zero |
| after the table | | "heap": format descriptors and NUL-terminated strings |

* A page holds at most 16 rx records or 32 tx records [na] `parser.rs`
  (`RX_CHANNELS_PER_PAGE`, `TX_CHANNELS_PER_PAGE`). netaudio's responder makes
  the capacity `min(channel count, 16 or 32)`. virgil-dante writes pages with
  these limits but parses an rx page of any capacity whose table fits in the
  packet (an implementation choice: a device may reserve more slots).
* Released Virgil 0.8.7 makes the rx capacity `min(rx channel count, 32)` and
  fills at most 7 records a page; every page is 812 bytes or less. With 64 rx
  channels it answers 10 pages (first channels 1, 8, 15, ... 64): nine of
  capacity 32 with 7 records and 0x8112, then one with 1 record and 0x0001.
  With 8 rx channels: one page, capacity 8, 8 records, 0x0001 [vcap]
  `captures/virgil-0.8.7/virgil-0.8.7-control-{8,64}ch.pcap`. So an rx page
  may hold fewer records than its capacity, and more than 16 slots.
* Records are in channel order, starting at the requested first channel [na]
  `parser.rs` (`expected_channel_number`).
* The result is 0x8112 when more channels were selected than the page holds, or
  when the heap ran out of room; otherwise 0x0001 [na] `channels`.
* **Pointers are byte offsets from the start of the packet**, not from the body
  [na] `core/bytes.rs` (`string_at_pointer` is applied to the whole response) and
  `endpoint_control/mod.rs` (`Writer::text` returns the packet offset). A pointer
  of 0 means "absent". Pointers must not point into the record table [na]
  `parser.rs` (`minimum_pointer`).
* netaudio's writer puts strings on 2-byte boundaries and format descriptors on
  4-byte boundaries [na] `Writer::text`, `format_descriptor`.

tx record, 8 bytes [na] `core/parser/audio.rs` (`ROW_*`):

| Offset | Field |
|---|---|
| 0 | channel number (1-based) |
| 2 | flags |
| 4 | format descriptor pointer |
| 6 | channel name pointer |

rx record, 20 bytes [na] `core/parser.rs` (`RX_RECORD_*`), `endpoint_control/mod.rs`:

| Offset | Field |
|---|---|
| 0 | channel number (1-based) |
| 2 | flags (0x0008 can subscribe to self; 0x0400 rename prohibited) |
| 4 | format descriptor pointer |
| 6 | subscribed tx channel name pointer (0 = not subscribed) |
| 8 | subscribed tx device name pointer (0 = not subscribed) |
| 10 | rx channel name pointer |
| 12 | rx status: byte 12 = available interfaces, byte 13 = asserted interfaces |
| 14 | subscription status |
| 16 | 4 bytes, written as zero by netaudio |

AVIO-DAO2 (firmware 4.2.4.1) shows 0x0101 at 12 for a channel receiving
unicast (0x0009) and for one receiving multicast (0x000A) alike [cap]
`results/elite1-2026-12-15-check-9/` (gitignored; 0x3000 answers in
`control-after-receive.pcapng` of runs 135622 and 141713).

tx friendly-name record, 6 bytes [na] `core/parser.rs` (`TX_FRIENDLY_RECORD_*`):

| Offset | Field |
|---|---|
| 0 | not used by netaudio; written as zero |
| 2 | channel number |
| 4 | friendly name pointer |

* netaudio's responder answers 0x2010 with no names: capacity `min(tx count,
  32)`, count 0, and `capacity × 8` zero bytes [na] `transmit_friendly_names`.
  Its parser accepts that, and with count > 0 takes the records at a 6-byte
  stride and the names anywhere after them [na] `parse_tx_friendly_page`.
* What real devices answered Dante Controller (M10 step 2) [cap] `results/elite1-2026-12-15-check-10/` and `results/elite1-2026-12-14-check-8r/` (gitignored),
  `results/home-2026-12-15-check-10/kit-results/` (gitignored: the household
  PC's packets):
  * AVIO-DAI2 and the AVIO USB-C, no channel renamed: capacity 2 (their tx
    count), count 0, then 16 bytes that are not zero (`0000 0000 001c 002c
    0002 0007 001c 0030`, the same in every answer, over both protocol ids):
    a table of capacity × 8 bytes, not cleared. Read nothing from it when
    count is 0.
  * DVS (32 tx channels, none renamed): capacity 32, count 0, then 256 zero
    bytes, as netaudio's responder.
  * **The Tesira FORTÉ DAN, with names** (`DanteOutput1_1` to
    `DanteOutput1_32`): 771 bytes, capacity = count = 32; each 6-byte record
    holds the channel number at 0 (as released Virgil writes it) and at 2,
    and the name pointer at 4; the records end at 204 and zero bytes follow
    up to 268 = 12 + 8 × capacity, where the names start, back to back with
    no alignment (pointers 268, 283, 298, ...).
* Released Virgil 0.8.7 answers 0x2010 with a record for every channel in the
  range, its names included: capacity = count = the channels on the page (at
  most 32, result 0x8112 when more follow), each record's offset 0 = its
  channel number too, then 4 zero bytes and the names back to back [vcap]
  `virgil-0.8.7-m3-control-{4,64}ch.pcap`.
* In Virgil's pages a tx record's flags are 0x0007 and an rx record's 0x0006
  [vcap] same.

Format descriptor, 4-byte aligned [na] `core/parser/audio.rs` (`availability`),
`endpoint_control/mod.rs` (`format_descriptor`):

| Offset | Size | Field |
|---|---|---|
| 0 | 4 | sample rate |
| 4 | 1 | encoding capacity, c |
| 5 | 1 | encoding count (≤ c) |
| 6 | 2 × c | encodings: bits per sample (16, 24, 32) |
| 6 + 2c | 8 | extension, present when c > 0: 2 bytes prefix, preferred encoding (u16), a scalar (u16), an encoding bitmap (u16) |

* With c = 0 the descriptor is 8 bytes; otherwise `6 + 2c + 8`.
* netaudio's responder writes a 16-byte descriptor: rate, c = 1, count = 1,
  encoding = sample bits, and the preferred encoding = sample bits; the rest is
  zero. All records of a page point at the same descriptor.

Older form [na] `core/parser.rs` (`parse_tx_info_page`, `parse_tx_friendly_page`):
some devices answer 0x2000 and 0x2010 with `00 00` at offset 10. Then the records
follow without a table size. A 0x2000 record with channel number 0 ends the list,
and the names start 4 bytes after that terminator. In 0x2010 the first name
pointer marks the end of the records. No device recorded answers in this form:
AVIO-DAI2, AVIO-DAO2, the AVIO USB-C, the Tesira FORTÉ DAN, DVS and released
Virgil all fill offset 10 [cap] (M10 step 2, the files above). We still parse
it and never send it.

### 0x3010 subscribe

Routes receive channels to transmit channels by name. netaudio describes the
request twice: its client, which sends it with protocol 0x27FF to devices that
do not speak a "modern" protocol id [na] `core/commands/subscriptions.rs`
(`build_add_subscriptions`), `core/protocol.rs` (`arc_protocol_for_identifier`),
and its responder [na] `core/native_audio/endpoint_control/mod.rs` (`route`,
`apply_routes`, `ROUTE_*`):

| Offset | Size | Field |
|---|---|---|
| 10 | 1 | the client writes 2; the responder reads it as the capacity, c |
| 11 | 1 | count of records, n (the client sends 1 to 16) |
| 12 | 6 × n | records: rx channel (u16), tx channel name pointer, tx device name pointer |
| heap | | NUL-terminated names |

* Where the names start: the client puts them at `8 + max(4 + 6n, 44)`, which is
  offset 52 for n ≤ 6; the responder reads names only from `12 + 20 × c` on and
  refuses n > c. Both agree when c = 2 and n ≤ 2: names from offset 52.
  virgil-dante sends c = 2 and at most 2 records per request.
* Dante Controller sends one record per request and puts the names right
  after a table of c 20-byte slots: c = 2 to AVIO-DAO2 (protocol 0x27FF,
  names from 52), c = 8 to released Virgil on the Pi (0x2729) and to DVS
  (0x280F), names from 172 [cap]
  `captures/owner-shop/elite1-2026-12-10-virgil-check-4-avio-step-1.pcapng`
  (frame 97), `captures/owner-shop/elite1-2026-12-14-dc-virgil-pi4-receives-multicast.pcapng`
  (frame 166), `results/home-2026-12-15-check-8m/kit-results/control-from-start.pcapng`
  (gitignored: the household PC's packets). So the
  responder's reading, names from `12 + 20 × c`, is the one that holds; a
  request with several records from Dante Controller was not seen (it
  sends one per click). A test parses the first two.
* The client writes the rx channel as `00` and a byte (1 to 255) and packs the
  names back to back with no alignment.
* Both pointers 0 clears the receive channel; one of them 0 is an error; empty
  names are refused [na] `route`.
* The reply is the 10-byte header alone. Its result is 0x0001, or 0x8101 when a
  record names a receive channel the device does not have (the other records are
  still applied); 0x0022 when the request is shorter than 12 bytes [na]
  `apply_routes`, `route`.
* After a route is set, the 0x3000 page shows the tx channel and device names in
  the rx record and the subscription status [na] `apply_routes`.
* Released Virgil 0.8.7, routed to a channel that resolves over mDNS but
  whose flow request to the SRV port is refused, shows subscription status
  0x0015 (netaudio: `TX_FAIL`, the transmitter could not set up the flow); it
  retries the flow request every 14–16 s. Routed to a name nobody answers, it
  shows 0x0001 with rx status 0 (netaudio: `UNRESOLVED`) [vcap]
  `virgil-0.8.7-m2-discovery.pcap` and Virgil's log; [na]
  `subscription_status.rs`.
* Devices with protocol 0x2809, 0x280C or 0x280F get a paged form instead [na]
  `build_subscription_page_2729`, `spec/subscription_plan.rs`. Not used yet.
* Released Virgil 0.8.7 accepts requests with c = 2 and n = 2 (protocol
  0x27FF) and answers each with the 10-byte header and result 0x0001 [vcap]
  `virgil-0.8.7-control-64ch.pcap`.

### 0x3014 clear receiver

Request, exactly 16 bytes: byte 10 = 0, byte 11 = 1, a zero word at 12, the rx
channel (nonzero) at 14. Shorter or longer gets 0x0022 or 0x0023. It clears
the channel's route like a 0x3010 record with both pointers 0 [na]
`endpoint_control/mod.rs` (`clear_receiver`). Released Virgil 0.8.7 answers
the 10-byte header with 0x0001, and the rx record loses its names and status
[vcap] `virgil-0.8.7-m3-control-4ch.pcap`.

### 0x2600, 0x2601, 0x2602 multicast transmit flows (AVIO)

From Dante Controller's Device View on Elite1 (its socket from UDP port
49823, protocol id 0x2809) to AVIOAI2-61b6ac's port 4440, creating a flow
with CH1 and deleting it 30 s later [cap] `captures/owner-shop/elite1-2026-12-14-avio-multicast-flow.pcapng`. Offsets are from the start
of the packet. Fields not named here are not known yet.

* 0x2601 request, 96 bytes: 12 = 0x0001, 14 = 0x0010, 16 = 0x01 0x01, 18 =
  0x0014, a record at 20 starting `14 26 00 00 00 00 00 03 00 02 00 00 00 00
  00 02`, then mostly zeros with 0x0812 at 60, 0x0001 at 68, 0x040A at 76,
  0x0406 at 84, 0x0001 at 86, 0x0001 at 88 and 0x0200 at 92.
* Its answer, 108 bytes, result 0x0001: 16 = 0x01 0x01, 18 = 0x0020, a record
  at 32 like the request's but with 0x0002 at 34 (the flow number the AVIO
  gave it, as in the bund name and `id=2`), 0x0014 0x0018 0x000F4240 at 52
  (1 ms at 56), 0x0812 at 72, 0x0001 at 80, 0x040A at 88, 0x0406 at 96,
  0x0001 at 98 and 100, 0x0200 at 104, 0x0010 at 106.
* 0x2600 request, 34 bytes: zeros but 0x0001 at 16, 18 and 20, and leftover
  bytes from earlier requests at 28 to 33 in one of them (as in 0x1101,
  below). Answer with the flow, 116 bytes, result 0x0001: 16 = 0x02 (the
  AVIO's two transmit flows, as its 0x1000 offset 22 says) and 0x01 (one
  flow), 18 = 0x0020 (pointer), 26 = 0xBB80 (48000), 30 = 0x0018 (24), the
  record from 32 as in the 0x2601 answer, and at 90 `01 01 00 6c`: one
  address, at 108 (0x6c): `08 02 10 e1 ef ff b2 90`, port 4321 and
  239.255.178.144, the address in the bund TXT. Answer without flows, 22
  bytes: 16 = 0x02 0x00, then zeros.
* 0x2602 request, 34 bytes: 0x0001 at 16, 0x0003 at 18, 0x0002 (the flow
  number) at 22, the rest zero. Answer: the 10-byte header, result 0x0001.
* Elite1 received no packets to 239.255.178.144 while the flow existed (no
  receiver had subscribed to it, and Elite1 had not joined the group).

Receiving it: Dante Controller's Device View to AVIOAO2-2fc3a0, routing
AVIOAI2-61b6ac CH1 to an AVIOAO2 channel while AVIOAI2 had flow 2 with CH1
[cap] `captures/owner-shop/elite1-2026-12-14-avio-multicast-audio.pcapng`:

* 0x3410 request, 55 bytes: zeros at 10 to 15, then `08 00 02 01 00 01 00
  03`, 0x0024 and 0x0028 at 24 and 26 (offsets of the strings), zeros to
  35, `CH1` NUL at 36, `AVIOAI2-61b6ac` NUL at 40. Answer: 20 bytes, result
  0x0001, `01 00 00 00` at 16. Removing the route: the same request with
  zeros for the two offsets and no strings (36 bytes); answer `01 00 00 34`
  at 16.
* Dante Controller then read 0x3400 (receive channels; the answer has `CH1`
  and `AVIOAI2-61b6ac` among its strings while routed) and 0x3600. The
  0x3600 answer while routed, 116 bytes: 16 = 0x02 0x01, 18 = 0x0020, 20 =
  0x007C, a record at 32 starting `14 22 00 01 00 00 00 03 00 01`, the
  latency 0x000F4240 at 56, 0x0A0E at 72, `00 01 00 6c` at 84, `04 00 01
  00 00 64` at 92, at 100 (0x64) `08 02 10 e1 ef ff 22 cf`: port 4321 and
  239.255.34.207, the group of AVIOAI2's flow; and at 108 (0x6c) `00 01 00
  02 00 00 01 00`. After the route was
  removed: 22 bytes, 16 = 0x02 0x00.

### 0x2201, 0x2202 and 0x2200 with a multicast flow (protocol 0x2729)

Dante Controller uses these for a device whose 0x1000 capability word lacks
bit 0x1000 (ours and released Virgil's, 0x0030); for the AVIO it uses 0x2601
(above). From Dante Controller on Elite1 to Virgil-CSL-PI4 (released Virgil
on a Raspberry Pi, 192.168.8.245, 0x1000 reporting 64 transmit flows),
making a flow of TX 1 and TX 2 and deleting it 26 s later [vcap] `captures/owner-shop/elite1-2026-12-14-dc-multicast-flow-virgil-pi4.pcapng`.
Offsets are from the start of the packet.

* 0x2201 request, 60 bytes, the layout netaudio builds [na]
  `commands/flows.rs` (`build_fixed_multicast_flow`): 10 = 0x0101, 12 =
  0x0010, 14 = 0x0080, 16 = 0x0040 (the flow number: 64, the last of the 64
  transmit flows the device reports), 18 = 0x0002 (netaudio's
  FLOW_FLAG_PERSISTENT), 20 to 27 zero (sample rate and encoding: the
  device's own), 28 = 0 (no addresses given), 30 = 2 (channels), 32 =
  0x0001 and 34 = 0x0002 (the channels), 36 = 0x0028 (pointer to a block),
  at 40 (0x28) the block: the byte 0x0A then a zero byte (`0a 00`), zeros
  (frames per packet 0 at 48, no label at 50), 0x0001 at 56 (media
  class).
* Dante Controller 4 on the owner's PC sent the same to vd-home (2
  channels, 64 transmit flows) with 0x0000 at 14 [cap] `captures/owner-pc/owner-pc-2026-12-14-dc-creates-flow-on-vd-home.pcapng`.
* Answer, 16 bytes, result 0x0001: 10 = 0x0001, 12 = 0x0000, 14 = 0x0040
  (the flow number).
* 0x2200 answer with the flow, 104 bytes: capacity 16 at 10, count 1 at 11,
  pointer 0x0050 at 12, the other 15 pointers zero; at 44 the flow's name
  `64_0` NUL (padded to 52); at 52 an address `80 02 10 e1 ef ff b8 e0`
  (port 4321, 239.255.184.224); at 60 a block: 0x0A, 0x0001 at 62, zeros at
  64 and 66, 0x0010 at 68 (16 frames per packet), 0x002C at 70 (pointer to
  the name), zeros to 79; at 80 the record: 0x0040 (flow), 0x0002 (the
  request's flags), 0x0000BB80 (48000), 0x0000, 0x0018 (24 bits), 0x0001,
  0x0002 (channels), 0x0034 (pointer to the address), 0x0001 0x0002 (the
  channels), 0x003C (pointer to the block). These are the fields netaudio's
  responder writes for a transmit flow [na] `endpoint_control/mod.rs`
  (`flows`), with the request's flags at record + 2 where netaudio writes 1,
  and zero (no receiver) for its receiver name pointers.
* 0x2202 request, 16 bytes: 10 = 0x0001, 12 = 0x0000, 14 = 0x0040 (the
  flow). Answer: the 10-byte header, result 0x0001. The 0x2200 that
  followed was the 44-byte answer without flows.
* At the creation the Pi asked four times, 0.4 s apart, for
  `224.184.255.239.in-addr.local` (the group, reversed), then answered it
  three times with an A record of its own address (TTL 120, with a TXT
  record of its own besides). Its channels' chan TXT gained `b.64=1` (TX 1)
  and `b.64=2` (TX 2): the flow number and the channel's slot in it. It sent
  no `_netaudio-bund` record in the 100 s recorded (nobody asked for one).

### 0x2200 and 0x3200 flow lists

A range request over flow numbers. The reply has capacity `min(flow count,
16)` at byte 10, the number of flows at 11, then a 2-byte pointer per slot to
each flow's record in the heap [na] `endpoint_control/mod.rs` (`flows`).
Released Virgil 0.8.7 with no flows answers 44 bytes: capacity 16, count 0,
16 zero pointers [vcap]. Records: "0x2201, 0x2202 and 0x2200 with a
multicast flow" above, "0x3200 with a receive flow" below.

Subscription status codes and their meanings are in [na] `packages/netaudio-core/src/subscription_status.rs`.
For example, 0x0101 = dynamic, connected. Use that table verbatim; it is public domain.

The table, from [na] `core/subscription_status.rs` (`decode`, `presentation`)
at `3e802dca`. "Code" is the rx record's subscription status (offset 14),
"severity" netaudio's word for how a controller should colour it, "label" the
text netaudio shows (its identifier where it has no text of its own):

| Code | Identifier | Severity | Label |
|---|---|---|---|
| 0x0000 | NONE | none | Not subscribed |
| 0x0001 | DYNAMIC when the rx status (offset 12) is 0x0101; UNRESOLVED when it is 0; otherwise unknown | ok / error / warning | Subscribed (unicast) / Unresolved / Unknown subscription status |
| 0x0002 | RESOLVED | progress | Resolved |
| 0x0003 | RESOLVE_FAIL | error | Resolve failed |
| 0x0004 | SUBSCRIBE_SELF | ok | Subscribed (self) |
| 0x0005 | RESOLVED_NONE | error | Source not present |
| 0x0007 | IDLE | none | Idle |
| 0x0008 | IN_PROGRESS | progress | Establishing flow |
| 0x0009 | DYNAMIC | ok | Subscribed (unicast) |
| 0x000A | STATIC | ok | Subscribed (multicast) |
| 0x000E | MANUAL | ok | Manually configured |
| 0x000F | NO_CONNECTION | error | No connection |
| 0x0010 | CHANNEL_FORMAT | error | Channel format mismatch |
| 0x0011 | BUNDLE_FORMAT | error | Multicast flow format mismatch |
| 0x0012 | NO_RX | error | No more flows (Rx) |
| 0x0013 | RX_FAIL | error | Receiver setup failed |
| 0x0014 | NO_TX | error | No more flows (Tx) |
| 0x0015 | TX_FAIL | error | Transmitter setup failed |
| 0x0016 | QOS_FAIL_RX | error | Rx bandwidth exceeded |
| 0x0017 | QOS_FAIL_TX | error | Tx bandwidth exceeded |
| 0x0018 | TX_REJECTED_ADDR | error | Address rejected by transmitter |
| 0x0019 | INVALID_MSG | error | Request rejected by transmitter |
| 0x001A | CHANNEL_LATENCY | error | Incorrect channel latencies |
| 0x001B | CLOCK_DOMAIN | error | Clock domain mismatch |
| 0x001C | UNSUPPORTED | error | Unsupported feature |
| 0x001D | RX_LINK_DOWN | error | Receiver link down |
| 0x001E | TX_LINK_DOWN | error | Transmitter link down |
| 0x001F | DYNAMIC_PROTOCOL | error | Dynamic protocol |
| 0x0020 | INVALID_CHANNEL | error | Invalid channel |
| 0x0021 | TX_SCHEDULER_FAILURE | error | Tx scheduler failure |
| 0x0022 | SUBSCRIBE_SELF_POLICY | error | Self-subscription not allowed |
| 0x0023 | TX_NOT_READY | warning | External transmitter not ready |
| 0x0024 | RX_NOT_READY | warning | External receiver not ready |
| 0x0025 | TX_FANOUT_LIMIT_REACHED | error | No more unicast flows (Tx) |
| 0x0026 | TX_CHANNEL_ENCRYPTED | error | Encryption unsupported (Rx) |
| 0x0027 | TX_RESPONSE_UNEXPECTED | error | (identifier) |
| 0x0040 to 0x0044 | TEMPLATE_MISMATCH_DEVICE, TEMPLATE_MISMATCH_FORMAT, TEMPLATE_MISSING_CHANNEL, TEMPLATE_MISMATCH_CONFIG, TEMPLATE_FULL | error | (identifier) |
| 0x0045, 0x0046 | RX_UNSUPPORTED_SUB_MODE, TX_UNSUPPORTED_SUB_MODE | error | (identifier) |
| 0x0060, 0x0061 | TX_ACCESS_CONTROL_DENIED, TX_ACCESS_CONTROL_PENDING | error | (identifier) |
| 0x0070 to 0x0072 | HDCP_NEGOTIATION_FAILED, RX_ENCRYPTION_UNSUPPORTED, RX_TRANSPORT_UNSUPPORTED | error | (identifier) |
| 0x00FF | SYSTEM_FAIL | error | (identifier) |
| any other | unknown | warning | Unknown subscription status |

Released Virgil's control panel colours a channel by its scan's `state`: "ok"
green, "error" red, "none" uncoloured, anything else as a warning; it shows
`label` when the state is not "ok" [vsrc] `src/daemon/ui/index.html`
(`netState`, `renderNet`).
Released Virgil 0.8.7 shows 0x0008 (netaudio: `IN_PROGRESS`) on an rx channel
routed to its own tx channel [vcap] `virgil-0.8.7-m3-control-4ch.pcap`.
Receiving from another Virgil, its rx records show subscription status 0x0009
(netaudio: `DYNAMIC`, subscribed unicast) with bytes 12 and 13 both 1; while
the flow is set up they show 0x0008 with both bytes 0 [vcap]
`virgil-0.8.7-m4-media-2ch.pcap`, `virgil-0.8.7-control-64ch.pcap`.

## 4. Flow control (UDP 4455)

The header has the same 10-byte shape. Its revision is **0x1102**, and datagrams
are at most 1400 bytes. The declared length must equal the datagram length
[na] `packages/netaudio-core/src/native_audio/source_control.rs`.

| Opcode | Meaning |
|---|---|
| 0x0100 | allocate (request a flow from a transmitter) |
| 0x0101 | stop |
| 0x0102 | remap / update ([na] `endpoint_control/source.rs`) |

### 0x3200 with a receive flow

`[cap]` in this section is `captures/owner-shop/elite1-2026-12-14-dc-virgil-pi4-receives-multicast.pcapng`:
Dante Controller on Elite1 routes AVIOAI2's multicast flow of CH1 and CH2
to RX 1 and RX 2 of released Virgil on a Raspberry Pi (Virgil-CSL-PI4),
then removes both routes.

* Dante Controller asks 0x3200 (protocol 0x2729, one range from flow 1)
  right after each 0x3010 subscribe or unsubscribe and the 0x3000 page that
  follows it: frames 170, 191, 457 and 470. It did not ask while its Device
  View showed the Pi's Receive, Status and Latency tabs, and its 0x3000
  polls every 4 s (protocol 0x27ff) come without it [cap].
* Released Virgil lists a flow once it runs: 8 ms after RX 1's subscribe,
  while RX 1's 0x3000 status was still 0x0001, the answer was empty (frame
  171, 52 bytes); after RX 2's subscribe, 2.2 s later, it listed the flow
  (frame 192) [cap].
* Frame 192, 98 bytes: capacity 16, count 1, a pointer (0x0048) to the
  record. The record: flow number 1 (bytes 0-1), flags 0x0001 (2-3),
  sample rate 48000 (4-7), 24 as a 4-byte field (8-11), interface count 1
  (12-13), slot count 2 (14-15), bitmap word count 1 (16-17), then
  pointers to the interface's address block (18), to one bitmap per slot
  (20, 22) and to a status block (24) [cap]; the field names are netaudio's
  [na] `packages/netaudio-core/src/responses/flows.rs`
  (`parse_receiver_flow_record`).
* The address block is 8 bytes: 0x80, 2, port 4321, address
  192.168.8.245, the Pi's own address and port, not the group's or
  AVIOAI2's [cap]. Released Virgil writes 0x80 first here as in its 0x2200
  records, where netaudio writes the length, 8 [na]
  `packages/netaudio-core/src/native_audio/endpoint_control/mod.rs`
  (`endpoint`). netaudio's own device puts the transmitter's address in this
  block [na] `endpoint_control/mod.rs` (`flows`),
  `packages/netaudio-endpoint/src/virtual_endpoint/receive_session.rs`.
* A slot's bitmap holds the receive channels it feeds: channel n is bit
  (n - 1) % 16 of big-endian word (n - 1) / 16 [na] `responses/flows.rs`
  (`receiver_channel_numbers`). Frame 192: 0x0001 and 0x0000 (RX 1 routed,
  RX 2 not yet running); frame 458, after RX 1's route was removed: 0x0000
  and 0x0002 [cap].
* The status block, 16 bytes: 0x0009, 0x0001, a byte 8 and a 0, 0x0000,
  the latency 2,000,000 ns (bytes 8-11), 0x0000 (12-13), 0x0000 (14-15)
  [cap]. netaudio reads these as subscription status, interface state,
  flags, an unknown word, latency, transport and an external identity
  pointer [na] `responses/flows.rs`. The first word was 0x0009 although the
  channels' 0x3000 status was 0x000a (multicast) [cap].
* Released Virgil puts the blocks before the record (address at 44, status
  at 52, bitmaps at 68 and 70, record at 72) [cap]. netaudio's reader takes
  them only after the record's pointer table, without overlaps, and
  netaudio's device writes the record first and the blocks after it, in
  the order address, bitmaps, status [na] `responses/flows.rs`
  (`parse_receiver_flow_record`), `endpoint_control/mod.rs` (`flows`).
* While the flow was listed, Dante Controller's Latency tab for the Pi
  showed "AVIOAI2-61b6ac @ 2 msec" with a 2 msec setting (seen during the
  recording) [cap].
* While vd-virgil received AVIOAI2's flow and its 0x3200 listed it,
  Dante Controller's Latency tab for vd-virgil showed "AVIOAI2-61b6ac @ 4
  msec", our receive latency, with no histogram (seen in check 7w).
* Deleting a multicast flow, Dante Controller warns "<device> is receiving
  from this multicast flow. Deleting this flow will cause glitches. Are you
  sure you want continue?" with Yes and No. Deleting AVIOAI2's flow it
  named AVIOAO2 when AVIOAO2 CH2 received the flow, and named neither
  released Virgil on the Pi nor vd-virgil while they received it (vd-virgil
  with this 0x3200 list, the Pi with its own). It still named AVIOAO2
  about 40 s after AVIOAO2's route was removed (seen in check 7w).
* Dante Controller asks AVIOAO2 with protocol 0x2809 and opcodes 0x3400
  (receive channels; its answer names the routed source, `TX 1` and
  `vd-virgil`) and 0x3600 (receive flows), not 0x3000 and 0x3200, 1 ms
  apart, after a route change [cap] `captures/owner-shop/elite1-2026-12-14-dc-arc-avioao2-receives-multicast.pcapng`, frames 57 to 62; the record
  layout of 0x3600 is not decoded here.

### 0x0100 allocate request

Sent by the receiver to the transmitter. Layout from netaudio's builder and
responder [na] `core/native_audio/source_control.rs` (`allocate`),
`core/native_audio/endpoint_control/source.rs` (`allocate`). With i interfaces
and n slots:

| Offset | Size | Field |
|---|---|---|
| 10 | 2 | pointer to the receiver's host name |
| 12 | 4 | sample rate |
| 16 | 4 | bits per sample (netaudio's responder reads the low word, offset 18) |
| 20 | 2 | interface count, i (netaudio uses 1) |
| 22 | 2 | slot count, n |
| 24 | 2 × i | pointers to endpoint descriptors, one per interface |
| 24 + 2i | 2 × n | slots: the tx channel number for each slot of the flow, 0 = empty |
| 24 + 2i + 2n | 2 | **block pointer**: pointer to the flow-parameter block |

* The fixed part ends at `26 + 2(i + n)`. Every pointer points past it [na]
  `checked_region`.
* Flow-parameter block, at least 20 bytes, 2-byte aligned in netaudio [na]
  `source_control.rs`, `source.rs`: byte 0 = its length in 2-byte words (netaudio
  writes 10); byte 2 = a word netaudio writes as 2; byte 4 = frames per packet;
  byte 6 = pointer to the receiver's flow name.
* netaudio's builder puts the block right after the block pointer, then the host
  name and the flow name, then the endpoint descriptor on an 8-byte boundary.
  Pointers, not positions, are what a parser must follow [cap, log: RedNet, Virgil
  0.8.5].
* Endpoint descriptor, 8 bytes, 4-byte aligned in netaudio [na]
  `endpoint_control/mod.rs` (`Writer::endpoint`), `source.rs`: byte 0 = 8 (its
  length), byte 1 = 2, then the UDP port (u16) and the IPv4 address. This is
  where the transmitter sends the media. netaudio writes and requires 2 in byte 1
  without naming it; we take it to be the address family (2 = IPv4, as in
  `AF_INET`). Every 0x0100 recorded has 8 and 2 there: from AVIO-DAO2, DVS
  and released Virgil (on the Pi and on the bench) [cap] [vcap] (M10 step
  2). No device seen uses IPv6, so the meaning stays a guess that changes
  nothing here.
* netaudio's responder refuses an endpoint whose port is 0 or whose address is
  unspecified, multicast or broadcast (0x0321) [na] `source.rs`.
* netaudio's responder answers 0x03F0 when it already has its maximum of
  transmit flows (8 by default), when the interface count is not 1, when the
  slot count is outside 1 to its flow-slot capacity, when the rate or the
  bits (the low word, offset 18) differ from its own, and when frames per
  packet are outside `ceil(rate × 62.5 µs)` (3 at 48 kHz) to
  `min(48, (1472 − 9) / (flow slots × bytes per sample))`; 0x0301 when every
  slot is 0 [na] `source.rs` (`allocate`), `endpoint_control/profile.rs`
  (`minimum_frames_per_packet`, `maximum_frames_per_packet`,
  `default_flow_capacity`, `maximum_media_payload_bytes` 1472),
  `endpoint_control/mod.rs` (`MAXIMUM_TRANSMIT_FRAMES_PER_PACKET` = 48).
* Dante Virtual Soundcard at 96 kHz, subscribing to two of vd-virgil's
  channels, sends its 0x0100 request to the port of vd-virgil's
  `_netaudio-dbc._udp` SRV record, not to 4455: while that record still
  said 4455 and vd-virgil listened on 24442 (Virgil's other ports), the
  requests went unanswered to 4455 and Dante Controller showed "Flow
  creation in progress". The request: rate 96000 at offset 12, 24 bits,
  one interface, 4 slots (TX 1, TX 2, 0, 0) and **60 frames per packet**
  (0.625 ms) in the parameter block; it repeats every 5 s while refused
  (0x03F0, when we allowed at most 48) or unanswered [cap] `results/home-2026-12-15-check-9/` (gitignored: it holds a household PC's packets).
* The AVIOs (firmware 4.2.4.1) asked vd-virgil for **32 frames per packet**
  at both 96 and 44.1 kHz (2 channels, 201-byte payloads: 3,000 and 1,378
  packets a second); vd-virgil's own unicast flow from AVIO-DAI2 at
  96 kHz carried 32 too (its request's choice). AVIO-DAI2's own
  multicast flow at 44.1 kHz carried **16 frames** (105-byte payloads,
  2,756 a second) [cap] `results/elite1-2026-12-15-check-9/` (gitignored:
  the shop PC's other traffic is in it; `media-*.pcapng` of runs 135622
  and 143044).
* **What they advertise at each rate.** AVIO-DAI2 (firmware 4.2.4.1)
  published `fpp=32,32` in its chan TXT and `fpp=32` in its bund TXT at
  96 kHz, `fpp=16,16` and `fpp=16` at 44.1 kHz (as at 48 kHz, above), with
  `latency_ns=1000000` at every rate [cap] `results/elite1-2026-12-15-check-9/`
  (`control-*.pcapng` of runs 135622 at 96 kHz and 141713, 143044 at
  44.1 kHz). So its packets last about a third of a millisecond at every
  rate: 16 frames at 44.1 and 48 kHz, 32 at 96 kHz. Dante Virtual
  Soundcard at 96 kHz published `fpp=48,48` and `latency_ns=6000000` [cap]
  `results/home-2026-12-15-check-9/` (gitignored, as above).
* **Ours, since M11 (2026-12-16):** `fpp=16,2` at 44.1 and 48 kHz and
  `fpp=32,2` at 88.2 and 96 kHz (Virgil's form, `<default>,<min>`, with
  the AVIO's default), so receivers that ask for what a transmitter
  advertises get packets of about a third of a millisecond, as from the
  AVIO; our receiver asks the same of transmitters that advertise none.
  Before, `32,2` at every rate, as released Virgil; the AVIOs then asked
  for 32 (above). With `16,2` advertised, AVIO-DAO2's flow from vd-virgil
  (2 channels, 24-bit) came 3,001 packets a second, 0.333 ms apart, of 105
  bytes of UDP payload (the 9-byte header and 16 frames of 2 slots of 3
  bytes) [cap] `captures/owner-shop/elite1-2026-12-16-m13-latency.txt`:
  it asked for 16. AVIO-DAI2's to vd-virgil, 1 channel: 57 bytes, 16
  frames, as always.

### Allocate reply

[na] `source.rs` (`allocation_committed`), `source_control.rs` (`allocation_reply`).
Failures are header-only (10 bytes). On success:

| Offset | Size | Field |
|---|---|---|
| 10 | 2 | flow id, chosen by the transmitter (1 ..= its transmit flow count) |
| 12 | 4 | generation: nonzero, changes when the flow is replaced |
| 16 | 2 | interface count, k |
| 18 | 2 × k | one outcome per interface (netaudio writes 1) |
| 18 + 2k | 2 | pointer to an extension, 0 if none |

netaudio's reply is 24 bytes for one interface. The flow id and generation
together (bytes 10 to 15) are the handle used by stop and remap.

Released Virgil 0.8.7 answers a 0x0100 with 16 bytes and result 0x0001: the
header and a 6-byte handle at 10 [vcap] `virgil-0.8.7-control-64ch.pcap`,
`virgil-0.8.7-m4-media-2ch.pcap`. Its eight replies to one receiver had
`00 00 00 0k` at 10 (k = 0 to 7, one per flow) and two varying bytes at 14
(`44 d8`, `e5 0a`, ...); the receiver's next request for that flow (0x0102)
carried the same 6 bytes at 10 [vcap] `virgil-0.8.7-control-64ch.pcap`. Read
as netaudio's fields, that is flow id 0 and a generation of `k << 16 |` the
two bytes. Virgil's reply to that 0x0102 was header-only (10 bytes, result
0x0001), where netaudio's is 22 bytes [vcap] (same file).

### Released Virgil as receiver

[vcap] `virgil-0.8.7-control-64ch.pcap` (64 channels),
`virgil-0.8.7-m4-media-2ch.pcap` (2 channels), both with the route made by
our `route` tool:

* It asks for 8 channels per flow (eight 0x0100 for 64 channels), all from
  ephemeral source ports, sent 1 ms apart. Each request has 48000 Hz, 24 bits,
  one interface, slots = the tx channel numbers in order, the block pointer
  right after the slots, the block `0x0A, 0x0002, 32 frames per packet, flow
  name pointer`, then its own device name (`virgil-b`), the flow name
  (`1_0`, `2_0`, ...) and the endpoint `08 02 <port> <its address>` on an
  8-byte boundary. Each flow gets its own media port.
* Slots it has no subscription for yet are 0: our route tool subscribes two
  channels per request, and Virgil's first request for 64 channels had slots
  1, 2 and six zeros. 0.49 s later it sent a 0x0102 for that flow with slots
  1 to 8, then the other seven requests, each full.
* It sends a 2-byte keepalive, `13 37`, from its media port to the source
  port of the media, every 250 ms, the first 250 ms after the allocate
  [vcap] `virgil-0.8.7-m4-media-2ch.pcap`.

### 0x0101 stop and 0x0102 remap

[na] `source.rs` (`admit`, `remap_committed`, `stop_committed`),
`source_control.rs` (`stop`, `stop_reply`):

| Offset | Size | Field |
|---|---|---|
| 10 | 2 | flow id |
| 12 | 4 | generation |
| 16 | 2 | remap only: slot count n, which must match the flow's |
| 18 | 2 × n | remap only: the new tx channel for each slot |

* A stop request is exactly 16 bytes; its reply is header-only.
* A remap request is exactly `18 + 2n` bytes. Its reply is 22 bytes: flow id at
  10, generation at 12.

Flow-control result codes [na] `source.rs`:

| Value | Meaning |
|---|---|
| 0x0001 | success |
| 0x0100 | unsupported revision |
| 0x0102 | unknown flow |
| 0x0103 | stale generation |
| 0x0301 | no slot names a channel; also what AVIO-DAI2 and released Virgil answer to a request at another sample rate (below) |
| 0x0312 | slot count does not match the flow |
| 0x0321 | invalid destination |
| 0x03F0 | resource unavailable (no free flow, wrong rate or bits, too many slots, frames per packet out of range) |
| 0x8301 | success with a warning: a slot named an unknown channel (that slot becomes empty) |
| 0x0314 | not in netaudio; the Tesira FORTÉ DAN answered every request with it, below |
| 0x0341 | not in netaudio; Dante Via answers it to a receiver its access control does not allow, and to 16 frames per packet, below |

**The Tesira FORTÉ DAN refused every flow** (shop check 11, M10 step 6)
[cap] `captures/owner-shop/elite1-2026-12-15-check-11-probe.txt`: routed
into vd-virgil, it answered vd-virgil's 0x0100 (48000, 24 bits, its tx 1
and 2, 32 frames per packet) with a header-only reply, result **0x0314**,
every 15 s; the same request at 32 bits, or with protocol id 0x1200 at 24
or 32 bits, got 0x0314 too. Routed from vd-virgil, its receive channels
showed 0x0013 (RX_FAIL) and it sent no 0x0100. With the AVIO USB-C instead
of vd-virgil the same: 0x0015 on the AVIO's receive channel, 0x0013 on the
Tesira's. Its chan TXT differs from the AVIOs' in `dbcp1=0x1200` (theirs
0x1102), `en=32` and `pcm=4 e` (theirs `en=24`, `pcm=3 e`), `enc=24`,
`fpp=32`, `latency_ns=2000000`. As an AVIO failed the same way, the
cause is the Tesira's own state (likely its configuration), not our
requests; **NEEDS CAPTURE**: the Tesira routed with an AVIO once its owner
has it passing audio.

**Dante Via's access control** [cap]
`captures/owner-shop/elite1-2026-12-20-via-access.txt` (Dante Via 1.4.1.2
on Elite1, 2026-12-19 and 20):

* With access control on (its `dante-via-remote-access.json`: `enabled`,
  and a `device_allowlist` of receiver names with the Via channels each may
  take), Via answers a 0x0100 from a receiver not on the list header-only
  with result **0x0341**, whatever its frames per packet, slots, bits,
  header revision (0x1102 or 0x1200), block length (10, 14 or 18 words),
  name or media address. Its log says
  `apec_txflow_action_check_access_control ... Policy failure`.
* An Audinate receiver refused so shows subscription status **0x0060**
  (TX_ACCESS_CONTROL_DENIED): AVIO-DAO2 routed from Via, same log lines.
  Our receiver showed 0x0015 (TX_FAIL), as it did for any refusal; that is
  what a tester's Dante Controller showed as "Transmitter setup failed".
* Once the name is allowed, Via accepts 32, 48 and 64 frames per packet
  (one or two slots, 24 or 32 bits) and still answers **0x0341 to 16**,
  while its chan TXT advertises `fpp=48,1`. Our receiver asks for the
  advertised 48 and got its flow (0x0009 on both channels). Via applied an
  allow-list change some minutes after it was saved, not at once.
* Where the owner allows a receiver: Preferences > Privacy, "Network devices
  require my permission ..."; ticked, Via shows an "Access Control Request"
  pop-up at a device's first connection, and "Clear Permissions" there
  revokes them all (Audinate's Dante Via 1.4 user guide, pages 27, 28 and
  44: https://dev.audinate.com/GA/via/userguide-1-4/pdf/latest). The guide
  says unticked lets every device in, but with `enabled` false Via still
  answered 0x0341 to us and to an AVIO [cap]
  `captures/owner-shop/elite1-2026-12-22-via-permission.txt`; cause unknown.
* Via's chan TXT: `dbcp1=0x1200` (the AVIOs' is 0x1102; a request with
  revision 0x1102 is answered with 0x1102), `id` 43265 and 43266 for its two
  channels where its ARC 0x2000 page numbers them 1 and 2 (the TXT `id` is
  what a 0x0100 must name; 1 gets 0x0301), `gid=3`, `latency_ns=10000000`,
  `nchan=2`, `at2`.
* Via joins the Dante network only on a chosen network interface; with none
  it runs on 127.0.0.1 (`--noadvert`), advertises no channels and answers
  every 0x0100 with 0x0301. Its `ptp.exe` binds UDP 319 and 320 without
  sharing them, so on one PC it and a virgild that binds them with
  SO_REUSEADDR take the ports from each other.

**A flow at another sample rate** is refused at both ends:

* **The transmitter.** netaudio's answers 0x03F0 to a 0x0100 whose rate
  (u32 at 12) or bits (u16 at 18) is not its own [na]
  `native_audio/endpoint_control/source.rs`. **AVIO-DAI2 (firmware
  4.2.4.1) answers 0x0301**, header only (10 bytes), to vd-virgil's own
  0x0100 at 96000 while it runs at 48 kHz, and accepts the same request at
  48000 (0x0001, then 3,000 packets a second until stopped) [cap]
  `captures/owner-shop/elite1-2026-12-15-check-10-flow-ask.txt`. It also
  accepts it at 48000 with 16 or 32 bits (0x0001 both), so another
  encoding is not refused there.
* **The receiver does not ask.** netaudio compares each routed channel's
  chan TXT `rate` (and `enc`) with its own before it asks and stops with an
  error when they differ [na] `native_audio/eligibility.rs`
  (`qualify_with_profile`). AVIO-DAO2 does the same: routed to vd-virgil at
  96 kHz (its chan TXT `rate=96000`) while it runs at 48 kHz, it sent no
  0x0100 in 3 minutes, and its rx record showed subscription status
  0x0010 CHANNEL_FORMAT ("Channel format mismatch", the table in section
  3), for a channel in vd-virgil's multicast flow at 96 kHz too (not 0x0011
  BUNDLE_FORMAT) [cap] the same file.
* **Dante Virtual Soundcard** at 96 kHz does the same at both ends: asked
  at 48000 it answers 0x0301 (header only), at 96000 it makes the flow;
  routed straight over ARC (0x3010) to a channel at 48 kHz it shows 0x0010
  and sent no flow-control packet in the 75 s recorded [cap]
  `results/home-2026-12-15-check-10/notes.txt` (gitignored: the household
  PC's data).
* **Dante Controller** (on the owner's PC, 2026-12-15) does not make such a
  route: the grid cell says "Cannot subscribe: Sample rate mismatch" and
  nothing is sent. So 0x0010 comes from a route made before a rate change,
  or made without Dante Controller. It shows 0x0010 with a red no-entry
  sign: "Subscription status is: Incorrect channel format", "source and
  destination channels do not match" [cap] the same file.
* **Released Virgil** (0.8.7, at 48 kHz, routed both ways with a device at
  96 kHz) asks anyway: a 0x0100 at 48000, and again 10 s later when it is
  refused; its receive channels then show 0x0015 (TX_FAIL). Asked at
  96000 itself, it answers 0x0301, not 0x03F0, and logs "sample rate
  mismatch" [vcap] `virgil-0.8.7-other-rate.pcap`.

From the field:

* A **RedNet sends 0x0100 with a block pointer** after the channel list. Reading
  channel slots from a fixed offset gets the wrong channels. Follow the pointer
  [cap, log: Virgil 0.8.5].
* **An AVIO's request, byte by byte** (M10 step 2): AVIO-DAO2 asking our
  device for TX 1, 88 bytes [cap]
  `captures/owner-shop/elite1-2026-12-09-run2.pcapng` (frame 195):
  host name pointer 60; rate 48000; bits 24; 1 interface; 2 slots;
  endpoint pointer 80; slots 1 and 0 (the second empty); block pointer 32;
  the block, 28 bytes: 0x0E (14 words) at 0, 0x0002 at 2, 32 frames per
  packet at 4, flow name pointer 75 at 6, 0x0003 at 24, the rest zero;
  `AVIOAO2-2fc3a0` at 60, flow name `1` at 75, 3 zero bytes, and the
  endpoint at 80: `08 02`, port 14341, 192.168.8.206. Our answer (frame
  196, 24 bytes): flow id 2 at 10, then as below.
* DVS's request (96 kHz, two channels) has the same parts with 4 slots
  (1, 2 and two empty), a 36-byte block (0x12 words, 60 frames per packet
  at 4, 0x0003 at 24), host name `the household PC`, flow name `1_0` and the
  endpoint last [cap] `results/home-2026-12-15-check-9/flow.pcapng`
  (gitignored: the household PC's packets). So the block length varies by
  device (10 words from netaudio, 14 from the AVIO, 18 from DVS): follow
  the pointers. A RedNet's, and Dante Controller's hand in it, are still
  to see (M10 step 8): Dante Controller sends only the 0x3010 to the
  receiver, which then asks the transmitter itself.
* **An Audinate AVIO sends its own frames per packet.** An AVIO (chan TXT
  `mf=Audinate`, `model=DAI2`) advertises `fpp=16,16`, `latency_ns=1000000`,
  `rate=48000`, `enc=24`, `nchan=2` and `pcm=3 e` [cap]
  `captures/owner-shop/elite1-2026-12-09-avio.pcapng`. Asked by our receiver
  for one, then two channels at 32 frames per packet, it answered each with
  24 bytes, result 0x0001: flow id 1 at 10, a generation at 12 (`05 fa c2 53`,
  then `05 fa c2 54`), one interface, outcome 1, extension pointer 0, then two
  more bytes, `70 05` [cap] (same file). Our receiver then counted about 3000
  datagrams a second from it that were not 32 frames of the flow's slots, the
  rate of 16-frame packets at 48 kHz, and none it could use [hw]
  `captures/owner-shop/elite1-2026-12-09-notes.txt`. So a receiver should ask
  for the frames per packet the transmitter advertises.
  On the wire (run 6), each packet's media time is the previous one's plus
  16 frames, 3000 packets a second, and each reached Elite1 0.51 to 2.88 ms
  (median 0.57 ms) after the media time of its first frame: 16 frames
  (0.33 ms) plus its 10 Mbps link, so the AVIO stamps a packet with the
  time of its first sample and sends it once the last is in [cap]
  `captures/owner-shop/elite1-2026-12-09-run6-media.pcapng` (1 s of the
  20 s sample: 0.52 to 1.88 ms, median 0.57 ms; capture times put on the
  leader's PTP time by its Sync and Follow_Up in the same file).
  Asked for 16, it sent about 2950 datagrams a second that our receiver
  parsed as 16 frames of the flow's slots, for 2.5 minutes, while our
  keepalives (`13 37`) kept the flow up [hw]
  `captures/owner-shop/elite1-2026-12-09-notes.txt` (run 2); it answered
  stops of its current flows header-only with 0x0001 [cap]
  `captures/owner-shop/elite1-2026-12-09-run2.pcapng`.
* **An AVIO asking for a flow** (AVIO-DAO2, as receiver of our transmitter)
  sent 88 bytes: one interface, two slots (tx channel 1 and an empty slot),
  the block pointer right after the slots, a block whose first byte is 14
  (words, where netaudio writes 10), then 0x0002, 32 frames per packet and
  the flow-name pointer, then more bytes (`00 03` among zeros) before its
  host name (`AVIOAO2-2fc3a0`), its flow name (`1`) and the endpoint
  `08 02 <its media port> <its address>` on an 8-byte boundary. It took our
  24-byte reply (flow id 2, generation 2) and 1.7 s later sent a 0x0102
  remap of that flow with slots 1 and 2 [cap]
  `captures/owner-shop/elite1-2026-12-09-run2.pcapng`.
* Asked to stop that first flow 4.2 s after its reply, with no keepalive sent
  to it meanwhile, the AVIO answered header-only, result 0x0103 (netaudio:
  stale generation) [cap] (same file).

## 5. Media packets

These are unicast UDP to the port given in the flow setup [na] `packages/netaudio-core/src/native_audio/mod.rs`:

| Offset | Size | Field |
|---|---|---|
| 0 | 1 | discriminator = 2 |
| 1 | 4 | seconds (PTP time) |
| 5 | 4 | sub-second: the sample index within that second, `0 ≤ value < sample rate` [na] `native_audio/mod.rs` (`SampleTime`); released Virgil's at 96 kHz too [vcap], and Dante Virtual Soundcard's at 96 kHz [cap] (below); AVIO-DAI2's at 44.1 kHz ran 3 to 44099 in steps of 16 over 27,621 multicast packets, its chan TXT saying `rate=44100`, `fpp=16,16`, `latency_ns=1000000`, `enc=24` [cap] `results/elite1-2026-12-15-check-9/results-virgil-ELITE1-20261215-141713/` (gitignored). AVIO-DAI2's at 88.2 kHz (set by Dante software's 0x0081, M10 step 6) ran to 88197 in steps of 32 over 27,613 unicast packets of 32 frames, carrying over each second (88181 + 32 became 13 in the next second), and its media time (seconds + index / 88200) stood against the receiver's clock within 0.3 ms of where its 48 kHz flow had stood 20 minutes before [cap] `captures/owner-shop/elite1-2026-12-15-check-11-probe.txt`. So the index counts samples at the flow's rate from the same PTP second at every rate seen |
| 9 | ... | interleaved PCM, big-endian, 16/24/32-bit, frames × channels |

* Released Virgil 0.8.7 at 96 kHz (`sample_rate = 96000`), on the bench
  with our device at 96 kHz [vcap] `captures/virgil-0.8.7/virgil-0.8.7-m9-96k.pcap`:
  its chan TXT says `rate=96000`, `fpp=32,2`, `latency_ns=4000000`,
  `enc=24`, `pcm=3 e`, as at 48 kHz but the rate; its 0x0100 flow
  request carries 96000 at offset 12 (section 4); its media packets hold
  32 frames (3,000 a second) and their sub-second count runs from 0 to
  95,999, each packet 32 after the one before across the second. It took
  our 96 kHz flow while our chan TXT still said `rate=48000` (since fixed),
  so it does not check the rate it is offered.
* Dante Virtual Soundcard at 96 kHz sending vd-virgil two channels: 48
  frames per packet (297-byte payload), 2,000 packets a second, the
  sub-second count running 0 to 95,999, each packet 48 after the one
  before; media time about 2 ms behind arrival [cap] `results/home-2026-12-15-check-9/` (gitignored: it holds a household PC's packets).
  Against vd-virgil's own packets in the same captures (vd-virgil leading
  the clock; its packets timed as they left this PC), DVS's arrived 2.28
  ms (check 9) and 2.41 ms (check 10) later against their media time
  (medians over 20,042 and 20,069 packets, `media-lead.py` in M10 step 5).
  As ours leave 0.67 ms or more after their media time (section 7), DVS's
  come about 3 ms after theirs, where an AVIO's come 0.33 ms after (its
  last frame) and released Virgil's on the Pi 8.5 to 8.9 ms before.
  With a player running on the household PC (2026-12-16), DVS's 01 and
  02 carried the same signal, steady wide-band noise at -19.4 dBFS RMS
  (peaks -5.5 dBFS), over 30 s: 59,994 packets of 48 frames, no break in
  media time, and the step between samples across packet seams the same
  as inside packets (mean 410,522 against 410,611 24-bit units), so the
  frames read as 24-bit big-endian, interleaved and in order [cap]
  `results/home-2026-12-16-dvs-audio/` (gitignored: a household PC's
  packets). The same day, with our `sine` example leading PTP from this
  PC's system clock and DVS following it, this PC's capture clock put
  DVS's 215,195 packets over 108 s at a median 0.92 ms after their first
  frame's media time, 99 % within 1.90 ms, 99.99 % within 2.70 ms, the
  latest 3.30 ms [cap] (same folder). This is a direct measure, against the
  indirect "about 3 ms" above (which rested on our own packets' timing).

* Multicast flows use the same packets. AVIOAI2-61b6ac's flow of CH1 to
  239.255.34.207 port 4321 (its bund TXT `p.0`): from UDP port 61440, IP TTL
  32, DSCP 46, 65-byte UDP datagrams (9 + 16 frames × 1 channel × 3 bytes),
  3000 a second, each media time 16 samples after the one before. They
  reached Elite1 once it had joined the group, and stopped with the 0x2602
  delete [cap] `captures/owner-shop/elite1-2026-12-14-avio-multicast-audio.pcapng`.
  Its flow of CH1 and CH2 to 239.255.109.137: 3001 packets a second from
  port 61440, IP TTL 32, DSCP 46, 113-byte UDP datagrams (9 + 16 frames × 2
  channels × 3 bytes), at most 2.2 ms apart in 10 s [cap] `captures/owner-shop/elite1-2026-12-14-vd-virgil-receives-avio-multicast.pcapng`.
* The packet is 9 bytes of header plus whole frames; a frame is one sample per
  slot of the flow. netaudio rejects an empty payload, a partial frame and
  datagrams over 65,507 bytes [na] `native_audio/mod.rs` (`Packet::decode`).
* 24-bit samples are the low three bytes of the big-endian two's-complement
  value; the receiver sign-extends from bit 23 [na] `native_audio/mod.rs`
  (`encode`, `Packet::samples`).

* **Reverse keepalive**: the receiver sends `KEEPALIVE\0` (10 bytes) back to the
  sender. An empty datagram is also accepted [na] `native_audio/mod.rs`.
* **Dante Virtual Soundcard sends `KEEPALIVE` without the NUL** (9 bytes),
  every 250 ms, from its media port to the flow's source port. Our
  transmitter, which took only the 10-byte form, ended each flow at its
  5 s grace and DVS showed "No audio data" [cap] `results/home-2026-12-15-check-9/` (gitignored: it holds a household PC's packets).
* An AVIO receiving a flow sends the empty form: a UDP datagram with no
  payload from its media port to the flow's source port, 69 in 20.02 s
  [cap] `captures/owner-shop/elite1-2026-12-09-run2-keepalives.pcapng`.
* netaudio's transmitter expects a keepalive within 2 s, with a 5 s grace period
  at start [na] `packages/netaudio-endpoint/src/virtual_endpoint/transmit.rs`.
  It counts only keepalives whose source address and port are the flow's
  destination [na] (same file, `keepalive`).
* A receiver must **keep sending keepalives even while it drops late
  packets**. Otherwise the sender tears the flow down and you get an outage loop
  [log: Virgil 0.8.6].

What released Virgil 0.8.7 sends on the bench, PTP leader, 48 kHz, 24-bit,
latency 4 ms, tick 1 ms [vcap] `virgil-0.8.7-m4-media-2ch.pcap` (5995 packets
in 4 s; the file keeps the first 200):

* Media starts 0.3 ms after its allocate reply, 32 frames per packet (as
  asked), 1500 packets a second. Each packet's media time is the previous
  one's plus 32 frames, with no gap.
* Each packet leaves 1.26 to 1.48 ms (median 1.44 ms) before the media time
  of its first frame.
* Its payload is not all zeros: samples of 0, 1 and −1 (`ff ff ff`), with no
  audio playing.
* **Each flow comes from its own source port.** With two flows (16
  channels) to one receiver, Virgil sent them from two ports (35856 and
  45940) to the two media ports the receiver asked for; the receiver's
  keepalives went from each media port to that flow's source port [vcap]
  `virgil-0.8.7-m4-media-16ch.pcap`. netaudio's transmitter does the same:
  each flow takes a socket of its own from a pool and sends from it [na]
  `packages/netaudio-endpoint/src/virtual_endpoint/source.rs` (`MediaPool`,
  `port_index`).
* As a receiver, released Virgil also accepted eight flows (64 channels)
  sent from one source port, in three runs out of three [bench,
  2026-12-09].
* On the bench, with released Virgil as PTP leader, the seconds field is the
  capture time plus 37 s: PTP time is TAI there. The bench's kernel has a TAI
  offset of 37 s (`CLOCK_TAI` − `CLOCK_REALTIME` in the bench VM,
  2026-12-09), so there `CLOCK_TAI` is Virgil's media clock. PTP time is not
  TAI everywhere (section 6).
* **Media time is PTP time.** On the owner's shop network, where an AVIO led
  PTP at about 156,969 s (section 6), our receiver, its clock at UTC + 37 s,
  found every packet from released Virgil (on a Raspberry Pi, following that
  leader) 1,796,676,320.5 s old: the capture's time minus the leader's PTP
  time (1,796,676,283.5 s), plus 37 s [cap]
  `captures/owner-shop/elite1-2026-12-09-avio.pcapng`, [hw]
  `captures/owner-shop/elite1-2026-12-09-notes.txt`.
* What an AVIO does with packets that come after their media time: on the
  owner's shop network (run 5), our transmitter sent 32-frame packets to an
  AVIO-DAO2 whose latency Dante Controller showed as 1 ms. Each left 0.57
  to 3.61 ms (median 1.13 ms) after the media time of its first frame (20 s,
  29,970 packets; the file keeps the last 2 s: 0.58 to 2.51 ms) [cap]
  `captures/owner-shop/elite1-2026-12-09-run5-media.pcapng`, with capture
  times put on the leader's PTP time by its Sync and Follow_Up in
  `elite1-2026-12-09-run5-ptp.pcapng`. Dante Controller's Network Status
  showed the AVIO-DAO2's Latency Status red, its Packet Errors green [hw]
  `captures/owner-shop/elite1-2026-12-09-notes.txt` (run 5). Released
  Virgil sends ahead of the media time (above).
* Sent 0.97 to 2.27 ms (median 1.71 ms) *before* their media time instead
  (run 6, 29,890 packets in 20 s; the file keeps 1 s: 1.06 to 2.26 ms),
  the AVIO-DAO2's Latency Status stayed red [cap]
  `captures/owner-shop/elite1-2026-12-09-run6-media.pcapng`, [hw] notes
  (run 6). What its heartbeat reported meanwhile is in section 7
  (0x8003, 0x8004).

### Virgil's rings (the C interface)

How the sample rings Virgil lends through `vg_dante_start` line up with the
stamps on the wire:

* Transmit: ring frame `f` goes on the wire stamped `f` + the transmit
  latency, and is sent at media time `f` + `tx_send_delay_ns`. Virgil's
  words: "The transmit latency (how far ahead packets are stamped) is split
  between two threads ... Packets are still stamped the transmit latency
  ahead" and "Inferno sends frame f at media time f + tx_send_delay"; its
  engine mixes frames [T-P, T) at tick T [vsrc] `include/virgil/config.h`
  (`tx_send_delay_for`), `src/daemon/engine.cpp` (`tick_loop`). The send
  delay is 2 ticks + 0.5 ms, or (transmit latency + tick) / 2 when that is
  more, at most tick + 5 ms: 2.5 ms at a 1 ms tick and 4 ms latency [vsrc]
  `include/virgil/config.h`. So a packet leaves the transmit latency minus
  the send delay before its stamp (1.5 ms there), which fits released
  Virgil sending each packet about 1.4 ms before its first frame's time
  (above) [vcap].
* Receive: "Inferno writes a packet at its timestamp + rx_latency (filling
  gaps with silence up to "now")", and Virgil copies frames [T-3P, T-P)
  out of the ring at tick T [vsrc] `src/daemon/engine.cpp` (`tick_loop`).
  A ring indexed by the packets' stamps instead (our first try) had every
  frame read about the receive latency too early: Virgil counted 0.72 s of
  10 s late and the rest missing (netns bench, two Virgils on
  virgil-dante, 2026-12-09).
* The receive latency there is Virgil's own setting (`latency_us`, 4 ms by
  default), passed as `rx_latency_ns` [vsrc] `include/virgil/config.h`,
  `src/daemon/engine.cpp`. Virgil's receive ring for the bridge holds at
  least 2 × (that latency + 200 ms + 8 ticks), so that a packet "lands
  within half a ring" [vsrc] `src/common/config.cpp`
  (`dante_rx_ring_frames`); 200 ms is its largest latency
  (`kMaxLatencyUs`, for Wi-Fi) [vsrc] `include/virgil/config.h`. Its
  clients read 3 ticks behind the media clock (`rx_latency_frames`) [vsrc]
  `include/virgil/config.h`, `include/virgil/shm_layout.h`.
* Virgil's engine reads the bridge's receive ring once a tick of P frames.
  The tick due at media frame T copies ring frames T - 3P to T - P into its
  capture ring; the first P of them for the last time, after which it
  clears them; the next P again on the following tick. It then looks at
  ring frames T - 4P to T - 3P, already copied for the last time: any
  frame written there since is counted as lost late and cleared [vsrc]
  `src/daemon/engine.cpp` (the receive part of the engine loop). So a
  frame placed at ring frame x is taken until x + 2P at the least, and a
  write after that cannot play a ring later.
* Released Virgil does not answer 0x1101 (section 3), so a latency set from
  Dante Controller changes nothing there [vcap]. Through the C interface
  it does: received frames then go to their stamp + the latency set, so a
  frame plays that much after its stamp (plus Virgil's 3 ticks), as a
  Dante receiver's latency means. Moving it later leaves that many frames
  silent once; sooner, skips that many once. On the bench, 4 ms to 10 ms
  moved Virgil B's received click 288 frames later (tools/virgil-e2e.sh).

### Virgil's audio threads on Windows

Not Dante, but what the thread that replaces Inferno's runs beside:

* Each of Virgil's audio threads asks for MMCSS "Pro Audio"
  (`AvSetMmThreadCharacteristicsW`) at `AVRT_PRIORITY_CRITICAL`,
  `THREAD_PRIORITY_TIME_CRITICAL`, never to be power-throttled
  (`SetThreadInformation`, `ThreadPowerThrottling`, execution speed: "EcoQoS
  / power throttling otherwise runs a background thread on efficiency cores
  at low clock speeds, which wakes the audio threads late") and a 1 ms timer
  period (`timeBeginPeriod(1)`), and undoes the MMCSS registration and the
  period when the thread ends [vsrc] `src/common/platform.cpp`
  (`set_realtime_priority`).
* The order matters: Virgil set time-critical after MMCSS, and a thread
  priority set after MMCSS undoes its lift. Measured on two Windows 11
  PCs (this PC and Elite1, a thread reading its own priority with
  `NtQueryInformationThread` in a high-priority-class process): MMCSS "Pro
  Audio" at critical alone, or after time-critical, runs the thread at 26;
  time-critical after MMCSS at 15. Elite1's kernel traces showed Virgil's
  engine and our audio thread at 15 in every run, Dante Via's helpers at
  31 (real-time priority class) [measured, `docs/progress.md` M11]. Ours
  sets time-critical first since, and so does Virgil's branch
  `m13-latency` (local).
* It sleeps on a high-resolution waitable timer
  (`CREATE_WAITABLE_TIMER_HIGH_RESOLUTION`, Windows 10 1803 and later), one
  per thread, then spins the last `spin_us` (50 µs by default) [vsrc]
  `src/common/platform.cpp` (`sleep_until_ns`), `include/virgil/config.h`.
* virgild runs in `HIGH_PRIORITY_CLASS` and opts the whole process out of
  power throttling and timer-resolution throttling [vsrc]
  `src/daemon/main.cpp`, `src/common/platform.cpp` (`tune_process_timers`).

### Virgil's audio threads on macOS

Not Dante either, but what the macOS build of the library runs beside:

* Virgil's monotonic clock on macOS is `mach_absolute_time()` scaled to ns
  with `mach_timebase_info`, so Core Audio's host time and Virgil's time
  share one timebase [vsrc] `include/virgil/platform.h`,
  `src/common/platform.cpp` (`mono_ns`).
* It sleeps with `mach_wait_until` to the deadline in Mach time units, then
  spins the last `spin_us` [vsrc] `src/common/platform.cpp`
  (`sleep_until_ns`).
* Each audio thread asks for `THREAD_TIME_CONSTRAINT_POLICY` on its own Mach
  thread (`thread_policy_set`, `pthread_mach_thread_np(pthread_self())`):
  period = the thread's wake-up period, computation = a quarter of the
  period but at least 100 µs (the kernel refuses one below its 50 µs
  real-time quantum or above the constraint), constraint = half the period
  but not below the computation, preemptible. The priority number is not
  used there [vsrc] `src/common/platform.cpp` (`set_realtime_priority`),
  `include/virgil/platform.h`.
* virgild's configuration on macOS is
  `/Library/Application Support/Virgil/virgil.conf` (on Windows
  `%ProgramData%\Virgil\virgil.conf`, on Linux `/etc/virgil/virgil.conf`)
  [vsrc] `src/daemon/control.cpp` (`default_config_path`).

## 6. Clock

* Dante uses PTPv1 (IEEE 1588-2002) for its clock domain [std]. The AVIOs and
  released Virgil on the owner's shop network, and released Virgil 0.8.7 on
  the bench, sent only Sync, Follow_Up, Delay_Req and Delay_Resp, all to
  224.0.1.129: event messages (Sync, Delay_Req) to UDP 319, general messages
  (Follow_Up, Delay_Resp) to UDP 320 [cap]
  `captures/owner-shop/elite1-2026-12-09-ptp-10s.pcapng`, [vcap]
  `captures/virgil-0.8.7/virgil-0.8.7-m4-media-2ch.pcap`.

### PTPv1 messages

Layouts from IEEE 1588-2002 [std], checked against every message kind in the
two captures above [cap] [vcap]: each Follow_Up's associated sequence is the
sequence of the Sync before it, and each Delay_Resp names the uuid, port and
sequence of a Delay_Req sent just before. All fields big-endian; offsets
from the start of the UDP payload; every byte not listed is reserved, and
was 0 in both captures except where the table says.

Header, 40 bytes:

| Offset | Size | Field |
|---|---|---|
| 0 | 2 | versionPTP, 1 |
| 2 | 2 | versionNetwork, 1 |
| 4 | 16 | subdomain, NUL-padded: `_DFLT` in both captures |
| 20 | 1 | messageType: 1 event (Sync, Delay_Req), 2 general (Follow_Up, Delay_Resp) |
| 21 | 1 | sourceCommunicationTechnology, 1 (Ethernet) |
| 22 | 6 | sourceUuid: the sender's MAC in both captures |
| 28 | 2 | sourcePortId, 1 |
| 30 | 2 | sequenceId |
| 32 | 1 | control: 0 Sync, 1 Delay_Req, 2 Follow_Up, 3 Delay_Resp, 4 Management |
| 34 | 2 | flags: 0x01 LI_61, 0x02 LI_59, 0x04 boundary clock, 0x08 assist (a Follow_Up carries the precise time), 0x10 external sync, 0x20 parent stats, 0x40 sync burst |

A timestamp is 8 bytes: seconds (u32), then nanoseconds (i32).

Sync and Delay_Req, 124 bytes:

| Offset | Size | Field |
|---|---|---|
| 40 | 8 | originTimestamp |
| 48 | 2 | epochNumber |
| 50 | 2 | currentUTCOffset (i16) |
| 53 | 1 | grandmasterCommunicationTechnology |
| 54 | 6 | grandmasterClockUuid |
| 60 | 2 | grandmasterPortId |
| 62 | 2 | grandmasterSequenceId |
| 67 | 1 | grandmasterClockStratum |
| 68 | 4 | grandmasterClockIdentifier (`DFLT` in both captures) |
| 74 | 2 | grandmasterClockVariance (i16) |
| 77 | 1 | grandmasterPreferred |
| 79 | 1 | grandmasterIsBoundaryClock |
| 83 | 1 | syncInterval (i8, log2 seconds); the AVIOs also wrote 0xFF at 82, as if it were an i16 at 82 [cap] |
| 86 | 2 | localClockVariance (i16) |
| 90 | 2 | localStepsRemoved |
| 95 | 1 | localClockStratum |
| 96 | 4 | localClockIdentifier |
| 101 | 1 | parentCommunicationTechnology |
| 102 | 6 | parentUuid |
| 110 | 2 | parentPortField |
| 114 | 2 | estimatedMasterVariance (i16) |
| 116 | 4 | estimatedMasterDrift (i32) |
| 123 | 1 | utcReasonable |

Follow_Up, 52 bytes: associatedSequenceId (u16) at 42, preciseOriginTimestamp
at 44. Delay_Resp, 60 bytes: delayReceiptTimestamp at 40,
requestingSourceCommunicationTechnology at 49, requestingSourceUuid (6) at
50, requestingSourcePortId at 56, requestingSourceSequenceId at 58.

### Leaders and followers seen

* **An AVIO leading** (AVIO-DAI2 on the shop network): Sync and Follow_Up
  4 a second (syncInterval −2), from ephemeral ports (one for event, one for
  general messages), flags 0x0C (boundary clock, assist); its Syncs carried
  an origin timestamp about 49 µs before the Follow_Up's precise one,
  grandmaster = itself with port 0, stratum 157, identifier `DFLT`,
  variance 28768, preferred 1 (Dante Controller showed it as preferred
  leader), boundary clock 1, epoch 0, UTC offset 0. It answered every
  Delay_Req with a Delay_Resp from its general port [cap]
  `captures/owner-shop/elite1-2026-12-09-ptp-10s.pcapng`.
* **AVIOs following** sent a Delay_Req every 3 to 4 s from an ephemeral port,
  flags 0x0C, with their own PTP time as origin, the leader's grandmaster
  fields, steps removed 1, local stratum 159, and parent = the leader's uuid
  and port 1 [cap] (same file).
* **Released Virgil following** (4.1.6.2 on Raspberry Pis there; 0.8.7 on the
  bench) sent a Delay_Req once a second from UDP 319, flags 0, origin 0,
  the grandmaster fields copied from the leader's Sync, stratum and local
  stratum 255, syncInterval 127, steps removed 0, parent = the leader's
  uuid and port [cap] (same file), [vcap]
  `virgil-0.8.7-m4-media-2ch.pcap`.
* **Released Virgil 0.8.7 leading** on the bench: Sync 4 a second from UDP
  319 with origin 0 and flags 0x08 (assist), the time only in the
  Follow_Up (from UDP 320); grandmaster = itself with port 1, stratum 254,
  variance 0, preferred 0; precise times about 1.7968 × 10⁹ s, so TAI
  (section 5). It answered each Delay_Req from UDP 320 [vcap] (same file).
* **Released Virgil 0.8.7 leading, every field** [vcap]
  `virgil-0.8.7-m4-media-2ch.pcap` (39 Syncs, 39 Follow_Ups, 10
  Delay_Resps from 10.77.0.1): Sync: header sequence = grandmaster
  sequence, flags 0x0008, origin 0, epoch 0, UTC offset 0, grandmaster
  technology 1, uuid its MAC, port 1, stratum 254, identifier `DFLT`,
  variance 0, preferred 0, boundary clock 0, syncInterval −2 (0xFE at 83,
  0 at 82), local variance 0, steps removed 0, local stratum 254, local
  identifier `DFLT`, parent technology 1, parent uuid its MAC, parent port
  1, estimated variance and drift 0, utcReasonable 0. Syncs 260.7 to 261.1
  ms apart. Follow_Up: the Sync's sequence in the header and at 42, flags
  0, the precise time at 44, sent 13 to 71 µs (median 38) after its Sync.
  Delay_Resp: header sequence = the requester's sequence, flags 0, then
  the receipt time and the requester's technology, uuid, port and
  sequence.
* **The AVIO leading**, the same fields [cap]
  `captures/owner-shop/elite1-2026-12-09-ptp-10s.pcapng`: header sequence =
  grandmaster sequence; flags 0x000C on Sync, Follow_Up and Delay_Resp;
  origin about 49 µs before the precise time; grandmaster and parent port
  0; syncInterval 0xFFFE at 82; local variance 28768 and local stratum 157
  (as its grandmaster fields); Delay_Resp header sequence from its own
  counter (0xB3E6 answering 0xA2D3).
* **Choosing a leader**: IEEE 1588-2002's best master clock algorithm
  compares two leaders' grandmaster data sets: grandmasterPreferred (true
  wins), then the lower grandmasterClockStratum, then
  grandmasterClockIdentifier, then the lower grandmasterClockVariance, then
  the lower uuid [std] IEEE 1588-2002 clause 7.6 (data set comparison).
  Every leader on both networks said identifier `DFLT` [cap] [vcap], so
  ours leaves the identifier out and breaks ties by uuid and then port.
  A master that hears a better master's Sync stops being master [std]
  (the same clause; state decision).
* **Released Virgil 0.8.7 choosing a leader**, two runs on the netns bench,
  each against our leader at the same stratum (254) [vcap]
  `captures/virgil-0.8.7/virgil-0.8.7-m5-two-leaders.pcap`,
  `virgil-0.8.7-m5-follows-ours.pcap` and Virgil's log lines in
  `virgil-0.8.7-m5-leaders-log.txt`:
  * Allowed to lead (`master_capable = true`), it listened 4 s ("no master
    found, acting as PTPv1 master (stratum 254)").
  * Leading, at the first Sync of a leader with a lower uuid it logged
    "better master … appeared, leaving master role" and followed it: its
    last Sync was 0.2 s after ours began, and its Delay_Req went to ours.
  * Starting while ours led, it followed ours at once ("following master",
    within the second it started) though its own uuid was the lower, and
    never sent a Sync. So a listening Virgil takes the leader it hears; it
    compares only while it leads.
* A follower computes, per Sync, t1 = the precise origin (the Follow_Up's
  when the assist flag is set, else the Sync's own), t2 = when the Sync
  arrived; per Delay_Req, t3 = when it left, t4 = the leader's receipt
  time from the Delay_Resp. Then path delay = ((t2 − t1) + (t4 − t3)) / 2
  and offset = (t2 − t1) − delay [std].
* Conmon heartbeat on 224.0.0.233:8708 carries clock status that Dante Controller
  shows as "Sync Status" [na] `packages/netaudio-core/src/heartbeat_clock.rs`.
* On the owner's shop network an AVIO was PTP leader, read with the IEEE
  1588-2002 message layouts [std]: PTPv1 (version 1 in the first word), subdomain `_DFLT`, a 124-byte Sync to 224.0.1.129:319 four
  times a second, each followed by a 52-byte Follow_Up to 224.0.1.129:320.
  The other devices (AVIOs and released Virgil) sent 124-byte Delay_Req to
  224.0.1.129:319, and the leader answered with 60-byte Delay_Resp to
  224.0.1.129:320 [cap] `captures/owner-shop/elite1-2026-12-09-avio.pcapng`
  (the first of each kind per sender).
* Its Follow_Up precise origin timestamps read about 156,969 s (43.6 h) when
  the capturing PC's clock read 2026-12-09 16:20:53 UTC, and its Sync's
  current UTC offset was 0 [cap] (same file). PTP time there is not TAI or
  UTC, so a device on that network has to take its media time from PTP.

### Muting until locked

* A Dante device that has not locked to the leader, or has lost the lock,
  mutes itself until it regains sync. Dante Controller shows this in two
  fields of the Device View's Status tab: Sync Status, "Locked" or "Not
  Locked" (not locked to the network PTP clock), and Mute Status, "Muted"
  when the device muted itself because of a clock problem or an invalid
  external word clock [doc] `content/status_tab.htm`. Its Clock Status
  Monitor logs "Clock Sync Unlocked" when a device loses sync with the
  leader, which mutes it until it regains sync [doc]
  `content/clock_status_monitor.htm`; the Clock Status view marks a muted
  device with a red mute icon [doc] `content/clock_status_view.htm`.
  **NEEDS CAPTURE**: whether a muted device sends no media packets or
  silent ones, and which message carries Mute Status (released Virgil and
  our device both showed "Unmuted", section 7).
* What the library learns of Virgil's clock [vsrc] `src/common/ptp.cpp`,
  `include/virgil/ptp.h`, `src/daemon/engine.cpp`:
  * Virgil starts its PTP clock on the PC's time (realtime plus the TAI
    offset; `VIRGIL_TEST_PTP_EPOCH_S` seconds instead, for tests) and
    publishes that estimate once, at start (`PtpClock::start`).
  * After that it publishes only from its servo: once per window of 4 Sync
    messages (`sync_window`, about 1 s at Dante's 4 Sync/s), after at least
    4 path delays. The first sample after a new leader whose error is over
    1 ms (`step_threshold_ns`; 10 ms on Wi-Fi) steps the clock at once and
    logs "ptp: stepped clock by ... ms" (`process_sync_pair`,
    `PiServo::sample`); while tracking, a step needs several windows that
    agree, and Virgil counts itself still locked after it.
  * Virgil's own lock test (error under 100 us and frequency settled, for
    5 s) is not passed to the library. `vg_dante_set_clock_master` is
    called from the once-a-second housekeeping as soon as Virgil follows
    or leads a leader, "like Dante devices that are still settling", and
    with NULL when it loses it or stops (`Engine::report_clock_master`,
    `Engine::housekeeping`).
  * With `master_capable = true` under `[ptp]` in its settings file,
    Virgil leads when it has heard no master for a while: it logs "ptp: no
    master found, acting as PTPv1 master" and names its own clock as the
    grandmaster, so the library counts it as locked (`PtpClock::run`,
    `src/common/config.cpp`). On the owner's PC it led 4 s after the start
    and Dante Virtual Soundcard followed it (Delay_Req to 224.0.1.129:319)
    [cap] `results/home-2026-12-15-check-8m/dvs-receives-vd-virgil-multicast.pcapng` (gitignored: it holds a household PC's packets).
* **Dante Virtual Soundcard never leads.** Dante Controller's Clock Status
  showed it "Follower Only" under Preferred Leader, muted, its Primary v1
  Multicast "Listening", and "Primary Leader Clock Unknown" with no other
  leader on the network; nothing sent PTP in 20 s recorded [hw] the owner's
  screenshot, 2026-12-15. A network of DVS and Virgils needs a Virgil that
  may lead.

## 7. What Dante Controller needs to show a device

Mostly what released Virgil does (a device Dante Controller is known to
show) and what netaudio's own endpoint does, plus what our device received
from Dante Controller 4.16.1.5 on the owner's PC [cap]
`captures/owner-pc/dante-controller-reads-2026-12-09.txt`. **NEEDS
CAPTURE**: Dante Controller renaming a channel and changing latency.

### Shown by Dante Controller

* Dante Controller 4.16.1.5 on the owner's PC showed our 4 × 4 device in its
  routing grid (channels 01-04 each way), in Device Info (model name from the
  TXT `model`, Dante version 4.1.6.2) and in Clock Status (Sync red, clock
  source Dante, as for released Virgil on another PC of that network), after
  reading it with protocol 0x2729: 0x1000, 0x1002, 0x1102, 0x2000, 0x2010,
  0x2200, 0x3000, 0x3200, 0x1100, sometimes 0x3300 and 0x2320 (answered
  0x0030). None of the status queries below were answered. Device Info's
  primary address and link speed stayed blank, while released Virgil's row
  showed its address and 1 Gbps [cap] (same file; window captures of
  2026-12-09, not kept).
* With the Dante model, make-and-model and interface queries answered (see
  "Status queries and their answers"), Device Info showed the device's
  primary address and link speed (192.168.1.65, 1Gbps). The monitoring
  service then sent each query twice, in this order: 0x0061, 0x00C1, 0x0013,
  0x0021, and repeated only the unanswered clock query, at +2 s and +5 s;
  then nothing came to the control port up to 138 s, where unanswered
  queries had come every 15 s [cap] (same file, the last run).
* A device id that the monitoring service already knew was read 0.25 s
  after start. A new id got the monitoring request 0x1001 at once but was
  read only at 176.7 s, 0.25 s after the PC's mDNS responder queried the SRV
  of every `_netaudio-arc._udp` instance (a browse for `_netaudio-web._tcp`
  began at 165.9 s). An earlier run with a new id and nothing reading the
  control port was not read in 413 s [cap] (same file;
  `dante-controller-requests-2026-12-08.txt` covers the earlier runs).

### Identity

* The device id is 8 bytes. Released Virgil 0.8.7 uses its interface's MAC
  address followed by two zero bytes (MAC `02:df:fb:4f:cd:49` → id
  `02dffb4fcd490000`). The same id appears as the cmc TXT `id` (16 hex
  digits), in heartbeats and notices at offset 8, in the monitoring reply at
  offset 12, and in the 0x1003 display name `Virgil-<id>` [vcap]
  `virgil-0.8.7-m3-control-4ch.pcap`.
* Released Virgil on Windows uses the id = its adapter's MAC + `0000`: its
  state directory is named `e0d55ee2391b0000` on a PC whose Ethernet MAC is
  e0:d5:5e:e2:39:1b, and it logs moving its saved state there from
  `0000c0a801410000` (two zero bytes, the IPv4 address 192.168.1.65, two zero
  bytes) [log] `C:/ProgramData/Virgil/virgild.log` on the owner's PC.
* netaudio identifies a device by the cmc TXT `id` (exactly 16 hex digits,
  compared in lower case) and `process` (decimal, up to 5 digits) [na]
  `conmon_identity.rs` (`source_identifier`, `from_properties`). Virgil's
  process is 0 [vcap].
* Dante's monitoring service on a Windows PC (conmon, which Dante Controller
  and Dante Via install) puts the PC's adapter MAC + `0000` in the id field
  (offset 8) of its status queries: `e0d55ee2391b0000` on the owner's PC
  [cap] `captures/owner-pc/dc-id-collision-2026-12-11.pcapng`,
  `ace2d31638240000` (queries 0x0734 and 0x0735 from 192.168.8.227) on
  Elite1 [cap] `captures/owner-shop/elite1-2026-12-09-run2.pcapng`; and at
  offset 12 of its cmc request 0x1001 [hw]
  `captures/owner-pc/device-id-mac0000-2026-12-11.txt`.
* A device on the same PC with that same id is never read there. The
  monitoring service sent it only the 0x0061 status query, every 2 to 3 s,
  and Dante Controller sent no ARC request: 12 minutes for vd-virgil (Virgil
  on this library) [cap] `dc-id-collision-2026-12-11.pcapng`, 4 minutes
  for `device --id e0d55ee2391b0000` (96 status queries) [hw]
  `device-id-mac0000-2026-12-11.txt`; Device Config showed "Retrieving model
  information - please wait.." and "Error: Cannot retrieve Device Latency."
  The same device with id `e0d55ee2391b0001` got the status queries 0x0061,
  0x00C1 and on (12 in 4 minutes) and Dante Controller's ARC requests 1.5 s
  after it started, 31 in all [hw] `device-id-mac0001-2026-12-11.txt`.
* AVIOs use their MAC with `fffe` between its halves (`001dc1fffe2fc3a0`)
  [cap] `elite1-2026-12-09-run2.pcapng`. Released Virgil on Raspberry Pis
  uses MAC + `0000` (`dca63251d97d0000`, `b827eb401d130000`) [cap]
  `elite1-2026-12-09-run2.pcapng`.

### Monitoring port (the cmc SRV port; 8800 on Virgil)

* On a Windows PC where Dante Controller's services run, its monitoring
  service (`conmon_cmm_service`, LocalSystem) holds 0.0.0.0:8800 exclusively
  and 0.0.0.0:8700 shared, and also 8702 and 8708 (`Get-NetUDPEndpoint` on
  the owner's PC, 2026-12-08). Released Virgil there logs "other Dante
  software on this computer uses UDP 8800, 8700; Virgil uses control ports
  24440-24443 instead (Dante Controller finds them by itself)" [log]
  `C:/ProgramData/Virgil/virgild.log` on the owner's PC (runs of 2026-12-04
  and later). The log does not say which of the four serves which purpose.
* Which serves which: Virgil's bridge header gives `alt_port` as the "First
  of four alternative control ports (ARC, CMC, flow control, info) ...
  Dante Controller finds them by mDNS" [vsrc] `include/virgil/dante_bridge.h`
  (`VgDanteConfig`). With `ports = auto` Virgil passes 24440 when any of
  4440, 8800, 4455 and 8700 is taken [vsrc] `src/daemon/engine.cpp`. So
  24440 is ARC (the arc SRV port), 24441 the monitoring port (the cmc SRV
  port), 24442 flow control (the chan SRV port) and 24443 the info port,
  the 8700 of the list (our control port, given out in the 0x1001 answer).

Requests and replies start with a 20-byte header: the 10-byte ARC-style header
with protocol 0x1200, then the sender's process (u16) at 10 and its 8-byte
device id at 12 [na] `endpoint_control/monitoring.rs` (`Manager::response`,
`answer`).

* 0x1001, control address. Request: the 20-byte header alone. netaudio's
  reply (32 bytes, result 0x0001): its own process and id at 10 and 12, the
  word 1 at 20, its control IPv4 address at 24 and port at 28 [na]
  `monitoring.rs`. Released Virgil 0.8.7 answers the same way with address
  = its own IP and port **8700**, and process 0 [vcap]
  `virgil-0.8.7-m3-control-4ch.pcap`. It answers to the sender's port: a
  request from an ephemeral port is answered there [vcap]
  `virgil-0.8.7-m3-bench-4ch.pcap`.
* 0x3010 / 0x3011 write and read status subscriptions (netaudio's endpoint
  keeps up to 8, 30 s when flag 1 is set) [na] `monitoring.rs` (`apply`,
  `heap_response`). Released Virgil 0.8.7 does not answer them, nor any other
  monitoring opcode [vcap].
* Status queries: packets that start `0xFFFF`, length, sequence, process (u16),
  device id (8), `Audinate`, then a revision (0x073E, 0x073A, or 0x0731 for
  version) and an operation: 0x0061 version, 0x0013 interface, 0x0021 clock,
  0x0041 statistics. netaudio's endpoint answers each with a status message
  (operation 0x0060, 0x0011, 0x0020, 0x0040) wrapped the same way, sent to
  224.0.0.231:8702 and to its subscribers, 100 ms later (version at once)
  [na] `monitoring.rs` (`StatusQuery`, `answer_status_query`, `publication`).
  The message layouts are in that file. Released Virgil 0.8.7 answers none of
  them on 8800 [vcap].
* Dante's monitoring service on the owner's PC sends status queries to the
  control address from the 0x1001 answer (from 192.168.1.65:8700, process
  0, its own id `e0d55ee2391b0000`, revision 0x073A). Operation 0x0061 to a
  new device, 0x00C1 to one it already knew. Unanswered, each query is sent
  again 2 s and 5 s later, and the three every 15 s, for as long as we
  watched (200 s). Once Dante Controller reads the device, more 0x0061
  queries come from the same port with process 0x2C6C, numbered in the same
  sequence as Dante Controller's ARC requests [cap]
  `captures/owner-pc/dante-controller-reads-2026-12-09.txt`.

### Status queries and their answers

A status query is the 24-byte 8702 header (0xFFFF, length = the whole
packet, sequence, process, id, `Audinate`) and a body from offset 24:
revision (u16), operation (u16), then [na] `monitoring.rs`
(`StatusQuery::decode`):

| Operation | Revisions | Body | Answer |
|---|---|---|---|
| 0x0061 Dante model | 0x073E, 0x073A, 0x0731; 0x0734, 0x0735 [cap] | 8 bytes: u32 0 at 4 | 0x0060 |
| 0x0013 interface | 0x073E, 0x073A; 0x0734 (16-byte body), 0x0735 (8-byte body) [cap] | 16 bytes: u32 100 at 4, then 8 zero bytes | 0x0011 |
| 0x0021 clock | 0x073E, 0x073A; 0x0734, 0x0735 (40-byte body) [cap] | 68 bytes: u32 100 at 4, zero words at 8 and 32, zeros from 40 | 0x0020 |
| 0x0041 statistics | 0x073E, 0x073A | 8 bytes: u32 100 at 4 | 0x0040 |

* 0x00C1 asks for make and model: netaudio's `MakeModel` command sends body
  `0x0731, 0x00C1, u32 0` and waits for opcode 0x00C0 [na]
  `commands/settings.rs` (`build_make_model`, beside `build_dante_model`
  with 0x0061), `spec/managed.rs` (response opcodes 0x0060 and 0x00C0).
  Dante's monitoring service sent `0x073A, 0x00C1, u32 0` [cap] (see above).
* **The revision varies with the asker; the answer does not.** Dante software
  on the owner's shop PC (Dante Controller and Dante Via installed) asked
  every device with revision 0x0734 (from UDP 9710 and 63843) and 0x0735
  (from another port): 0x0061, 0x00C1, 0x0013 and 0x0021 of every device,
  and of the AVIOs only also 0x0075, 0x0077, 0x0081, 0x0083, 0x1006, 0x1008
  and 0x100A. Released Virgil (record version 0x072A) answered 0x0061,
  0x00C1, 0x0013 and 0x0021 of both revisions with 0x0060 (232 bytes),
  0x00C0 (368), 0x0011 (96) and 0x0020 (144); the AVIOs (0x0738) with
  0x0060 (280), 0x00C0 (368), 0x0011 (96) and 0x0020 (220), and their other
  answers were 0x0070, 0x0078, 0x0080, 0x0082, 0x1007, 0x1009 and 0x100B;
  all to 224.0.0.231:8702 [cap]
  `captures/owner-shop/elite1-2026-12-09-run2.pcapng`.
* Our device, answering only 0x0731, 0x073A and 0x073E then, was asked
  0x0061 61 times in 4 minutes and nothing else on the control port; Dante
  Controller showed it with no model, versions or address and its Device
  Config tab stayed on "Retrieving model information" [hw]
  `captures/owner-shop/elite1-2026-12-09-notes.txt` (run 2; the owner's
  screenshots). So answer whatever the revision.
* With those answered (any revision), Dante Controller on that PC showed
  our device in its routing grid both ways and in Device Info with model
  name, Dante version and address. Our interface answer then carried link
  speed 0 and a zero MAC and netmask: Device Info's Primary Link Speed and
  Network Status's Primary Status read "Unavailable" and the Status tab's
  MAC 00:00:00:00:00:00 [hw] `captures/owner-shop/elite1-2026-12-09-notes.txt`
  (run 3). Released Virgil's interface answers there carried 1000 and 10 at
  offset 36, which Device Info showed as 1Gbps and 10Mbps, an AVIO's 100
  (100Mbps); each carried its MAC, netmask 255.255.255.0 and the router's
  address in both the DNS and the gateway words [cap]
  `captures/owner-shop/elite1-2026-12-09-run2.pcapng`.
* With 0x0021 unanswered, Clock Status showed Sync red and Device Config's
  Clocking box stayed on "Retrieving model information"; its sample rate
  and encoding boxes said the device does not support configuring them
  [hw] (same notes, run 3).
* Its interface and clock queries had the bodies in the table, with
  revision 0x073A [cap] (same file, the last run).
* **The clock answer (0x0020)**, offsets from the body (packet offset 24),
  names from netaudio's parser [na] `responses/clock.rs`
  (`parse_ptp_clock_status`): record version at 0, 0x0020 at 2, u32
  congestion delay in µs at 4, u16 clock state at 8 (0 none, 1 passive,
  2 undisciplined, 3 disciplined), u16 servo state at 10 (0 faulty, 1
  reset, 2 synchronizing, 3 synchronized, 4 unknown, 5 delay reset, 6
  none), u16 clock source at 12, u8 preferred leader at 14, u8 stratum at
  15, i32 frequency offset in ppb at 16, then the PTPv1 uuids: the
  device's at 20, its master's at 28, the grandmaster's at 36 (6 bytes
  each). netaudio's endpoint writes 3 and 3 when its clock is usable,
  else 2 and 6, stratum 255 before it has a PTP data set, and more records
  from 44 [na] `monitoring.rs` (`clock_status`).
* What the shop's devices answered, following AVIO-DAI2 [cap]
  `captures/owner-shop/elite1-2026-12-09-run2.pcapng`:

  | | Released Virgil (two Pis, one PC) | AVIO followers | AVIO-DAI2, the leader |
  |---|---|---|---|
  | Length, record version | 144 bytes, 0x072A | 220 bytes, 0x0738 | 220 bytes, 0x0738 |
  | Congestion delay at 4 | 0 | 0 | 0 |
  | Clock, servo state at 8, 10 | 3, 3 | 3, 3 | 2, 6 |
  | Source at 12, preferred at 14 | 0, 0 | 0, 0 | 0, 1 |
  | Stratum at 15 | 0x9F (159) | 0x9F | 0x9D (157) |
  | Frequency offset at 16, ppb | -2750, -26, +17129 | +1131, +8600 | 0 |
  | At 20 | its MAC | its MAC | its MAC |
  | At 28 and 36 | the leader's MAC as an EUI-64 (`00 1d c1 ff fe 61 b6 ac`), 8 bytes each | the leader's MAC, 6 bytes, then 2 zero bytes | its own MAC, the same way |
  | From 44 | zeros | more records (not decoded) | the same |

  Dante Controller's Clock Status showed all of them with Sync green, the
  AVIOs' Primary v1 Multicast as Leader or Follower, Virgil's as N/A, and
  "Primary Leader Clocks: AVIOAI2-61b6ac, Unknown Device*" [hw] the
  owner's screenshot, 2026-12-09 (run 7). AVIO-DAO2's Status tab showed
  Frequency Offset 1 ppm (run 8). Our device did not answer 0x0021, and
  its Sync was red (runs 3 to 8). **NEEDS CAPTURE**: which sign an AVIO
  gives its frequency offset against the leader, and what it answers
  before it has locked.
* **Past offset 44** (M10 step 2), in the clock answers of AVIO-DAI2,
  AVIO-DAO2, the AVIO USB-C and the Tesira FORTÉ DAN (220 and 240 bytes,
  record versions 0x0738 and 0x0731) and DVS (224 bytes, 0x073C) [cap]
  `results/elite1-2026-12-15-check-10/`, `results/elite1-2026-12-15-check-9/`,
  `results/home-2026-12-15-check-10/kit-results/` (gitignored):
  * 44: u16 1, 46: u16 0x0034, 48: u16 a port state, 52: u16 0x0294
    (AVIOs), 0x02B4 (Tesira), 0x0234 (DVS).
  * The port states are IEEE 1588-2008's portState values [std] (clause
    8.2.5.3.1): 3 DISABLED, 4 LISTENING, 5 PRE_MASTER, 6 MASTER, 9 SLAVE.
    Each device's state at 48 matched its role: 6 while it led (state 2
    and 6 at 8 and 10, itself as master), 9 while it followed (3 and 3),
    5 just before leading, 4 for DVS with no leader (state 1 and 6).
  * From 96, a u16 count of ports, 3 for the AVIOs, 4 for the Tesira, 1
    for DVS, then 16-byte port entries from 112 with the port state at
    entry offset 4: the first entry repeats the state at 48, the others are
    3 (DISABLED). Then the device's, its master's and the grandmaster's
    EUI-64 (`001dc1fffe61b6ac`), 8 bytes each. The rest is not decoded.
  * Released Virgil and our device wrote nothing past 44, and Dante
    Controller showed "N/A" for their Primary v1 and v2 Multicast where it
    showed "Leader", "Follower" or "Listening" for these devices
    (section 7 above).
  * DVS's locked answer in full, body offsets [cap]
    `results/home-2026-12-15-check-10/kit-results/control-from-start.pcapng`
    (6.78 s; gitignored): from 44, `0001 0034 0009 0000 0234`, zeros, 0x0006
    at 62, zeros to 80, then `0000 0000 0060 0c00 0000 000c 0078 0040`
    (80; 81 held 0x04 in its answer before the lock, 0x00 after), `0001
    0000 0068 1000 0000 0001 0102 0100` (96), the port entry `0000 0010
    0009 0007 0001 0007 00b8 0010` (112), its own EUI-64, its master's and
    the grandmaster's (128, 136, 144), then `0000 0000 0000 0003 0001 0001
    0000 0000 0101`, zeros, `0041 0000 01` at 184 and zeros to 200 (224
    bytes in all). Between its answers before and after the lock only 11
    (servo state), 16 to 19 (offset) and 81 changed.
  * **Our device writes DVS's bytes from 44** (M10 step 7), with its own
    port state at 48 and 116 (IEEE 1588 portState [std]: 4 LISTENING with
    no leader, 9 SLAVE while locking or locked, 6 MASTER while leading),
    its uuid, its master's and the grandmaster's as EUI-64s (`ff fe` in the
    middle; zeros for none) at 128, 136 and 144, still under record version
    0x072A, 224 bytes. Dante Controller then showed Primary v1 Multicast
    "Leader" (in bold) for our device leading and "Follower" for it locked
    to another leader, where it had shown N/A; Primary v2 and Secondary v1
    and v2 stayed N/A, as for DVS [hw] this PC's Dante Controller,
    2026-12-15 (`results/home-2026-12-15-m10-step-3/vd-m16.log`,
    `vd-m17.log`, gitignored). So this is where it reads the role. Its
    header's "Primary Leader Clocks" then named our test device, which
    shared this PC's MAC with the leader DVS followed.
* **An AVIO's answers as it locks and leads** (M10 step 6) [cap] the same
  check 9 recording as below, AVIO-DAI2's unasked answers (body offsets):
  listening, clock state 1 and servo 6 at 8 and 10, port state 4 at 48 and
  116, 0x08 at 81; locking, 3 and 2, port state 9, 0x08 at 81; locked, 3
  and 3, port state 9, 0 at 81; taking the lead, 2 and 6 with port state 5
  (PRE_MASTER), then 6 (MASTER), 0 at 81; the stratum 157 once it led as
  Preferred Leader, else 159. Each at 119.89, 128.79, 137.74, 137.95 and
  140.30 s, and again in the same order later. So 0x08 at 81 marks a clock
  not yet locked (DVS wrote 0x04 there while its servo said 1, and 0 once
  locked: above). **Our device answers the same states** (M10 step 6):
  listening 1 and 6, locking 3 and 2, both with 0x08 at 81; locked 3 and
  3; leading 2 and 6 (before: 2 and 6 listening, 2 and 2 locking, as
  netaudio's endpoint, and nothing at 81).
* **DVS with no leader** (M10 step 5, with the owner's OK): this PC's
  Virgil service, the leader DVS followed, was stopped for 60 s while our
  `device` example received DVS's 01 and 02 at 96 kHz [cap]
  `results/home-2026-12-15-m10-step-5/dvs-no-leader.pcapng` (gitignored:
  the household PC's packets; the bytes below are all that is used):
  * Its media went on at the full rate (2,000 packets a second, 48 frames
    each), the media time advancing 48 samples a packet throughout. It
    stepped once, +1.72 ms, 2.2 s after the leader's last Sync, and
    when the restarted leader came back, by +71.6 ms and 0.26 s later
    +2.47 ms (the restarted leader's time was about 70 ms from the old
    one's). Every sample was zero, before, during and after, as nothing
    played on that PC, so whether its audio goes on is not seen.
  * It stopped sending Delay_Req. 3.2 s after the last Sync it published
    its clock answer unasked, 86 bytes, record version 0x073C: clock state
    1, servo 6, stratum 255, frequency offset −75 (its last), **its own
    id as master and grandmaster** (body offsets 28 and 36), port state 4
    (LISTENING) at 48. AVIO-DAI2 listening wrote its own id there too [cap]
    (check 9's recording, above). The frequency offset in its heartbeat's
    0x8001 stayed −75 for the whole minute.
  * When the leader came back: a 32-byte message on 8703, record version
    0x073C, operation 0x0010, four zero bytes; 0.1 s later its clock
    answer with clock state 3, servo 1, offset 0, the leader's id
    (`e0d55ee2391b0000`) as master and grandmaster, port state 9; 1.2 s
    later 3 and 3, offset −1871. Its 0x8001 then swung to −9996 and settled
    near +1000 within about 70 s.
  * Which way the offset's sign runs this does not settle: over 4 s the
    capture's own jitter (tens of microseconds) swamps a few ppm.
  * **Ours names itself** as master and grandmaster when it has no
    leader, as both do (M10 step 5); in the EUI-64s at 136 and 144 too,
    which neither 86-byte answer shows (inferred).
* **AVIOs publish their clock answer unasked** [cap]
  `results/elite1-2026-12-15-check-9/results-virgil-ELITE1-20261215-135622/control-after-receive.pcapng`
  (gitignored): AVIO-DAO2 (its uuid at 20, 192.168.8.206) and the AVIO
  at 192.168.8.103 multicast 31 and 28 0x0020 answers to
  224.0.0.231:8702 in 830 s with no query to them in the recording,
  AVIO-DAI2 (192.168.8.181) 42 with 5 queries, the Tesira 774. Each came as
  the clock changed: a new master and grandmaster, the state at 8 and 10,
  the stratum, the port state at 48 and 116, or 81; in bursts across the
  devices (at 116, 216, 808, 852 and 911 s), some 40 ms apart. A change of
  the frequency offset alone came only in answers to a query. Our device
  does the same (M10 step 7, our choice of limit): when its clock state,
  uuid, master or grandmaster changes, it publishes its answer, at most
  once a second.
* With our clock answer (kit 9: 3 and 3, stratum 159, our MAC, the leader's
  uuid as master and grandmaster, 6 bytes each, +20 to +25 ppm), Dante
  Controller showed our device's Sync green, Clock Source Dante, Primary
  and Secondary v1 and v2 Multicast N/A (as for released Virgil),
  Preferred Leader and Enable Sync To External unticked; the header still
  read "Primary Leader Clocks: AVIOAI2-61b6ac, Unknown Device*". Its Device
  View, Status tab: Mute Status Unmuted, Sync Status Locked, External Word
  Clock No, Preferred No, Frequency Offset 23 ppm. Device Config, Clocking:
  "Unicast Delay Requests", "This device does not support Unicast Delay
  Requests configuration" (before: "Retrieving model information"); Device
  Latency 4.0 msec, greyed. The Status tab's Tx and Rx Utilization and
  Errors read N/A (statistics, 0x0041, unanswered; an AVIO's showed
  5 Kbps, 3 Mbps and 0) [hw] the owner's screenshots, 2026-12-09 (notes,
  run 9).
* **The statistics answer (0x0040)**, as netaudio's endpoint builds it [na]
  `monitoring.rs` (`answer_status_query`, `StatusQuery::Statistics`), with
  names from its parser [na] `responses/conmon.rs`
  (`parse_interface_statistics_status`, `interface_statistics_record`):
  a 64-byte body (88-byte message), offsets from the body: record version
  at 0 (0x073C), 0x0040 at 2; interface group count at 8 (1), the group's
  pointer at 10 (36), the header record's pointer at 12 (16); the header
  record: 20 at 16, 1 at 20, capability mask (u32) at 32: 3 = utilization
  (1) and errors (2), read when the record version is 0x0713 or later; the
  group at 36: record count 1, its pointer at 38 (40); the record at 40:
  transmit and receive bytes per second (u32 each, which netaudio's parser
  turns into bits per second), cumulative transmit and receive errors (u32
  each) at 48 and 52, a status word at 56 (1: its upper half 0 marks the
  record netaudio reads), link speed at 60 (0 in netaudio's). No device on
  the shop network was asked for statistics in runs 2 and 7 [cap], so there
  is no released answer to compare. Dante Controller showed our device's
  Tx and Rx Utilization and Errors as N/A without it (run 9) [hw], and
  still N/A with it (run 10): it reads them from the heartbeat (0x8000,
  section 7, heartbeat records) and never asked us for statistics [hw]
  [cap].
* How often: in run 7 (15 minutes) every device on the shop network sent a
  clock answer every 15 to 48 s, 29 each; our device was asked 0x0021 119
  times (64-byte queries), by Dante software on Elite1 itself (from UDP
  9710, 50709 and 52167) and by Virgil-CSL-PI4 (released Virgil on a Pi,
  192.168.8.245), in bursts about 0.7 s apart repeated about every 43 s
  [cap] run 7's recording and our request log (not kept; the counts are in
  `captures/owner-shop/elite1-2026-12-09-notes.txt`, run 7). So a device's
  clock answer is asked for again within a minute; an answer given before
  the lock is soon replaced.
* The heartbeat's 0x8001 record carries the clock frequency offset: i32 ppb
  after a 4-byte extension [na] `heartbeat_clock.rs`. In run 2 each
  device's 0x8001 agreed with its clock answer: AVIO-DAO2 +1127 to +1153,
  AVIOUSBC +8594 to +8619, the leader 0, the Pis -1282 to -809 and +17440
  to +17633, the PC -26; released Virgil's record was 16 bytes, the
  AVIOs' 28 (16 more zero bytes) [cap] (same file).
* The answer is an 8702 message with the device's own next sequence number
  (not the query's), sent to 224.0.0.231:8702 and to each status subscriber;
  netaudio's endpoint answers the version query at once and the others 100
  ms later [na] `monitoring.rs` (`publication`, `delay_nanoseconds`),
  `packages/netaudio-endpoint/src/virtual_endpoint/runtime.rs`
  (`Channel::Control`, `status_ready`). Queries come in on the control port
  (the address from the 0x1001 answer) [na] (same file); [cap].
* netaudio's endpoint writes record version 0x073C in its answers; its 0x0060
  answer has the same field offsets as the start-up "Dante model" message
  below, in a 256-byte record [na] `monitoring.rs` (`STATUS_MESSAGE`,
  `answer_status_query`). Dante Controller showed the platform version from
  our start-up 0x0060 message, which uses Virgil's version 0x072A and
  232 bytes (4.1.6.2, see "Shown by Dante Controller").

**0x0011 interface**, 96 bytes as netaudio's endpoint sends it [na]
`monitoring.rs` (`answer_status_query`), read by netaudio's parser
[na] `responses/network.rs` (`parse_interface_status`),
`responses/conmon_common.rs` (`CONMON_INTERFACE_*`). Offsets from the start
of the packet:

| Offset | Size | Field |
|---|---|---|
| 24 | 2 | record version, 0x073C |
| 26 | 2 | 0x0011 |
| 32 | 2 | interface count, 1 to 8 |
| 36 | 4 | link speed, Mbit/s (0 when unknown) |
| 40 | 28 | one record per interface (below) |
| 64 | 2 | size of a configuration entry, 24 |
| 66 | 2 | offset of the configuration entries from 24, 48 |
| 68 | 2 | redundancy flags, 0 |
| 72 | 24 | configuration entry per interface; mode word 0 = nothing pending |

Interface record: mode (u16) at 0, MAC at 2, IPv4 address at 8, netmask at
12, DNS server at 16, gateway at 20. netaudio's endpoint writes 1 in the mode
word when the link is up; its parser reads 1 as "dynamic" addressing, 3 as
static, and reads the gateway and DNS server only for those two.

### Heartbeat (224.0.0.233:8708)

Released Virgil 0.8.7 multicasts a heartbeat from UDP port 8700 to
224.0.0.233:8708 about once a second, from start-up on [vcap]
`virgil-0.8.7-m3-control-{4,64}ch.pcap`.

Header, 32 bytes [na] `heartbeat.rs` (`HEARTBEAT_PROTOCOL`,
`HEARTBEAT_HEADER_SIZE`, the id at 8); values [vcap]:

| Offset | Size | Value |
|---|---|---|
| 0 | 2 | 0xFFFE |
| 2 | 2 | total length |
| 4 | 2 | sequence, +1 per message (shared with the 8702 notices) |
| 6 | 2 | process, 0 |
| 8 | 8 | device id |
| 16 | 8 | `Audinate` |
| 24 | 8 | 0x0008, 0x0001, 0x1000, 0x0000 |

Then records, each: length (u16, a multiple of 4, the whole record), type
(u16), extension length (u16), payload length (u16), then the extension (whose
first word is the message's sequence) and the payload [na] `heartbeat.rs`
(`parse_heartbeat_records`, `monitoring_payload`). Virgil sends three:

* 0x8001, 16 bytes: extension 4 (sequence, 0), payload 4: the clock frequency
  offset in parts per billion (i32), 0 on Virgil [na] `heartbeat_clock.rs`;
  [vcap].
* 0x8002, signal presence: extension 4, then tx count (u16) at 12, first tx
  index at 14, rx count at 16, first rx index at 18, offset of the level bytes
  at 20 (0x18), a zero word at 22, then one level byte per tx and per rx
  channel, padded to 4 bytes [na] `signal_presence.rs`. Virgil sends 0xFF for
  every channel (no signal) [vcap]: 32 bytes with 4 × 4 channels, 152 with 64
  × 64.
* 0x8003, flow latency: extension 4, then a count (u16) at 12, first index at
  14, entries offset at 16 (0x18), the sample rate (u32) at 20, then count
  u32 entries, latency in samples per receive flow [na]
  `heartbeat_connection_health.rs`. Virgil: count 64 (its receive flows), 48000,
  all entries 0; 280 bytes [vcap].

So a 4 × 4 heartbeat is 360 bytes and a 64 × 64 one is 480.

* 0x8004, late packets: extension 4, then a count (u16), first index,
  entries offset, then count u32 entries, late packets per receive flow
  [na] `heartbeat_connection_health.rs`. netaudio reads 0x8003 as the
  flow's latency and warns when it reaches 0.8 of the flow's configured
  latency (`latency_nanoseconds` of the receive flow record, 0x3200) [na]
  `netaudio-daemon/src/monitoring/issues/receivers.rs`,
  `monitoring/journal/model.rs`.
* An AVIO-DAO2 (2 receive channels) sends 0x8003 and 0x8004 with count 2;
  entry 0 is the flow it took from our transmitter. Its 0x8004 entry only
  grows over a run: a running count [cap]
  `captures/owner-shop/elite1-2026-12-09-run6-dao2-heartbeats.pcapng`.
* **0x8000, interface traffic**: length 36 with one interface, extension 4,
  then **4** in the payload length word (not the length minus 12, as in the
  other records; netaudio requires 4), the sequence at 8, words 0, 16 and
  0 at 10, 12 and 14, the interface count (u16) at 16, the entry width 16
  at 18, then per interface: bytes per second sent and received (u32 each)
  and transmit and receive errors (u32 each) [na]
  `heartbeat_interface_traffic.rs` (`parse_interface_traffic_record`,
  which turns the rates into bits per second ×8). AVIO-DAO2 sends it in
  every heartbeat, once a second, second after 0x8001 (records 0x8001,
  0x8000, 0x8002, 0x8003, 0x8004), with words 0, 16, 0, one interface,
  errors 0 [cap] `captures/owner-shop/elite1-2026-12-09-run7-dao2-heartbeats.pcapng`
  (886 heartbeats), `…-run6-dao2-heartbeats.pcapng`. Released Virgil
  0.8.7 sends no 0x8000 (records 0x8001, 0x8002, 0x8003) [vcap]
  `captures/virgil-0.8.7/virgil-0.8.7-m3-bench-4ch.pcap`.
* What an AVIO counts there: in run 6 AVIO-DAO2 received our 2-channel
  flow at 1500 packets a second (IP datagrams of 229 bytes, Ethernet
  frames of 243, 247 with the frame check sequence) [cap]
  `captures/owner-shop/elite1-2026-12-09-run6-media.pcapng`; while it
  played, DAO2's receive rate read 406,078 bytes a second (median of 861
  heartbeats), and 24,772 before the flow started (35,820 in run 7) [cap].
  So the rate counts whole Ethernet frames of all traffic, not UDP
  payloads (301,500 a second for the flow) or IP datagrams (343,500). Its
  transmit rate, with no transmit flow, was 352 to 1,158 bytes a second
  (PTP, heartbeats, mDNS).
* Dante Controller shows Tx and Rx Utilization from this record: an
  AVIO's Status tab read 5 Kbps and 3 Mbps (run 9) [hw], DAO2's rates ×8.
  With our 0x0040 answer and no 0x8000 record our device still read N/A
  (run 10) [hw], and in 15 minutes Dante Controller, on the same computer,
  asked vd-test for the clock 31 times, the interface once and never for
  statistics (0x0041) [cap]
  `captures/owner-shop/elite1-2026-12-09-run10-requests.txt`.
* With our 0x8000 record (run 11) Dante Controller showed our Tx
  Utilization 2 Mbps, Rx Utilization 3 Mbps, Errors 0 and 0 [hw] the
  owner's screenshot. Over the run we sent 1481 and received 2977 media
  packets a second (sine.log, 300 to 600 s), 2.88 and 3.50 Mbit/s as the
  record counted them (frames of 243 and 147 bytes, run 6's sizes for
  the same routes), so Dante Controller drops the fraction of a Mbps
  rather than rounding [hw] [cap] `captures/owner-shop/elite1-2026-12-09-notes.txt` (run 11).
  Its 0x8003 entry 0, 48000 Hz, with our packets timed as follows (section
  5); the late packets are the growth of 0x8004 over the whole run:

  | Run | Our packets against their media time | 0x8003, samples | Late packets |
  |---|---|---|---|
  | 4 | media time about 1.8 × 10⁹ s ahead of the leader's (TAI) | 96191 in every heartbeat | (not read) |
  | 5 | sent 0.57 to 3.61 ms after it | 96 to 6776, median 128 (2.7 ms) | 229 of about 1.33 M |
  | 6 | sent 0.97 to 2.27 ms before it | 263 to 299, median 279 (5.8 ms) | 31 of about 1.34 M |

  [cap] `captures/owner-shop/elite1-2026-12-09-run{4,5,6}-dao2-heartbeats.pcapng`.
  Dante Controller showed its Latency Status red in runs 5 and 6 (its own
  latency 1 ms) [hw] notes. The figure grows as our packets come earlier,
  and almost no packet was late though many came more than 1 ms after their
  media time (run 5).
* Run 7 stepped our send timing a minute at a time (frames sent at media
  time + d; with 32 frames a packet and a 1 ms tick its first frame leaves
  d + 0.67 to d + 1.67 ms after its media time, plus wake-up lag; measured
  for d = -3 ms in run 6 and on the bench). AVIO-DAO2's 0x8003 entry 0
  and the growth of its 0x8004 entry 0, per minute, two or three minutes
  per step [cap]
  `captures/owner-shop/elite1-2026-12-09-run7-dao2-heartbeats.pcapng`,
  steps from our log [hw] notes (run 7):

  | d | 0x8003, samples (median per minute) | New late packets per minute (of 90,000) |
  |---|---|---|
  | -3 ms | 279, 283, 279 (5.8 ms) | 2, 1299, 191 |
  | -1 ms | 199, 199, 195 (4.1 ms) | 11, 0, 7 |
  | 0 | 156, 126, 156 (2.6-3.3 ms; single heartbeats down to 96) | 53, 6, 0 |
  | +1 ms | 192, 176 (3.7-4.0 ms) | 168, 40 |
  | +2 ms | 216, 216 (4.5 ms) | 1114, 716 |
  | +3 ms | 278, 272 (5.7-5.8 ms) | 73,664, 74,828 |

  So the AVIO took packets up to about 3.7-4 ms after their media time and
  dropped later ones: it played our flow about 4 ms late, the
  `latency_ns` our transmit channels advertise (section 2), not its own
  1 ms. Its 0x8003 figure is lowest with d near 0 and grows about 1 ms
  per ms either way: with the latest arrival when packets come late, and
  as the packets come earlier than that. Dante Controller showed the
  Latency Status red with d = -3 ms and grey once the flow was gone [hw]
  notes.
* Dante Controller's Device View of AVIO-DAO2, Latency tab, while our flow
  came with d = -3 ms (each packet 1.0 to 2.3 ms before its media time):
  a histogram titled "vd-test @ 4 msec", Setting 4 msec, Peak 6.1 msec,
  Average 5.5 msec, Late 4, Duration 00:00:38, one red bar at the right
  edge of an axis from 0 to 4 ms [hw] the owner's screenshot, 2026-12-09
  (notes, run 7). So the receiver took the flow's latency from our
  transmitter (4 ms; its own setting is 1 ms), 0x8003 is the latency Dante
  Controller shows, and a packet that arrives before its media time counts
  as the setting plus how early it came: about 4 + 1.7 = 5.7 ms here, and
  4 + 0.3 ms with d = -1 ms (run 7's table). A packet after its media time
  counts as how late it came (runs 5 and 7). Within 0 and the setting is
  what the histogram's axis shows.
* The same tab with our flow on time (kit 8: d = 0, so each packet's first
  frame left 0.67 to 1.67 ms after its media time, plus wake-up lag):
  "vd-test @ 4 msec", Setting 4 msec, Peak 6.9 msec, Average 2.7 msec,
  Late 14, Duration 00:02:06. Seven bars, read from the screenshot on its
  log scale: green from 2 to about 3.3 ms (about 65, 32, 34 and 14 values),
  orange from about 3.3 to 4 ms (about 5 and 8), red past 4 ms (about 12)
  [hw] the owner's screenshot, 2026-12-09 (notes, run 8). The bars are a
  twelfth of the setting wide. About 170 values in 126 s, and about 140
  in 120 s below: about one a second, as often as the heartbeat's 0x8003
  (inferred). The bucket colours read as green below about 5/6 of the
  setting, orange up to it, red past it (inferred from one screenshot).
* Released Virgil on a Raspberry Pi (Virgil-CSL-PI4) feeding AVIO-DAO2, the
  same tab: "Virgil-CSL-PI4 @ 2 msec", Setting 2 msec, Peak 10.4 msec,
  Average 10.4 msec, Late 0, Duration 00:02:00; all of about 140 values in
  one red bar past 2 ms [hw] the owner's screenshot, 2026-12-09 (notes,
  run 8). Read with the rule above, its packets come about 8.4 ms before
  their media time, steadily (inferred; Elite1 cannot see that unicast
  flow).
* **Confirmed** (shop check 11, M10 step 6): with vd-virgil on Elite1
  receiving Virgil-CSL-PI4's TX 1 and 2 and AVIO-DAI2's CH1 and CH2, the
  arrival time (pktmon's) minus the media time differed by flow, the
  clocks' offset being common to all: the Pi's packets came 8.9 ms
  earlier against their media time than AVIO-DAI2's (medians over 10 s,
  15,032 and 30,064 packets; minimums 8.9 ms apart too), and vd-virgil's
  own to AVIO-DAO2 left 1.8 ms earlier than AVIO-DAI2's arrived [cap]
  `captures/owner-shop/elite1-2026-12-15-check-11-probe.txt`. An AVIO
  cannot send a packet before its last frame is sampled (16 frames, 0.33
  ms after its media time), so the Pi's packets come about 8.5 to 8.9 ms
  before their media time.
* Virgil 0.8.8's daemon on virgil-dante (Virgil check 1, Elite1, 2026-12-09
  evening): its channels advertised `latency_ns=6000000` (Virgil's
  transmit latency on Windows, 6 ms; 98 announcements) [cap]. AVIO-DAO2's
  CH1 and CH2 took vd-virgil's TX 1 and TX 2, status 0x0009, rx status
  0x0101 [cap] Virgil's network scan. For the last 50 s of the run its
  heartbeat carried 0x8003 entry 0 from 339 to 367 samples (7.1 to 7.6 ms;
  by the rule above, setting 6 ms plus packets about 1.3 ms early, as
  Virgil's rings send them: section 5) and its 0x8004 entry stayed 0
  [cap] `captures/owner-shop/elite1-2026-12-09-virgil-check-1-dao2.pcapng`.
  Nothing was heard from CH1 [hw] the owner, 2026-12-09. That says nothing
  about the 6 ms: the test signal was silence (next entry). Whether
  AVIO-DAO2 plays a flow advertising 6 ms on top of stamps 6 ms ahead:
  yes, check 3 below.
* Virgil check 2 (Elite1, 2026-12-09 evening), vd-virgil advertising 1 ms:
  every sample in its audio packets to AVIO-DAO2 was 0 (400 packets of 32
  frames, first byte 2, the first 12 frames of each captured) [cap]
  `captures/owner-shop/elite1-2026-12-09-virgil-check-2-media-1ms.pcapng`,
  and nothing was heard [hw] the owner. The cause was the test, not the
  wire: Virgil stepped its clock by 1,796,676,320 s when it locked to
  AVIO-DAI2 [log] Virgil's log in the check's results, and our test signal
  (`vd_tone play`) kept writing at its pre-step frames, so Virgil mixed
  silence. A Virgil client is told of a step by `clock_steps` [vsrc]
  `include/virgil/client.h`; vd_tone now realigns on it, and
  `tools/virgil-e2e.sh` reproduces the step on the netns bench by starting
  Virgil B on a Dante-like time base, `VIRGIL_TEST_PTP_EPOCH_S` [vsrc]
  `src/common/ptp.cpp`. AVIO-DAO2's
  heartbeat meanwhile carried 0x8003 entry 0 from 99 to 127 samples (2.1
  to 2.6 ms: setting 1 ms plus packets about 1.2 ms early) and its 0x8004
  entry stayed at 5099 for the 17 s recorded [cap]
  `captures/owner-shop/elite1-2026-12-09-virgil-check-2-dao2-1ms.pcapng`:
  no packet came late at 1 ms. (0x8004 counts up only in the first second
  of a subscription, which matches Virgil's stream starting.)
* Virgil check 3 (Elite1, 2026-12-09 evening): AVIO-DAO2 played vd-virgil's
  TX 1, the tone heard with the channels advertising 1 ms and with 6 ms
  [hw] the owner. Every captured sample of our packets was the tone vd_tone
  wrote, bit for bit, its click at media frame 288 of each second: Virgil's
  ring frame f stamped f + 6 ms, section 5 [cap]
  `captures/owner-shop/elite1-2026-12-09-virgil-check-3-media-1ms.pcapng`
  (the 6 ms sample, not kept, the same). AVIO-DAO2's 0x8003 entry 0 read
  103 to 127 samples at 1 ms and 335 to 359 (7.0 to 7.5 ms) at 6 ms, its
  0x8004 entry flat in both [cap]
  `captures/owner-shop/elite1-2026-12-09-virgil-check-3-dao2-steps-1-2.pcapng`.
* In the first 4 to 5 s of a new subscription AVIO-DAO2's 0x8003 entry read
  96047 or 96287 samples (2.0 s) while its 0x8004 entry rose by about 1500 a
  second, then the entry settled as above and 0x8004 stopped [cap] the same
  file and `captures/owner-shop/elite1-2026-12-09-virgil-check-3-dao2-step-3.pcapng`.
  The figures stay in the heartbeat across a resubscription: 0x8004 went
  9800, then 1649 at the new subscription; a gap with no flow entries came
  between [cap] the steps 1-2 file.
* With the subscription made but no media arriving (our audio thread asleep,
  next entry), AVIO-DAO2 sent the transmitter a new 0x0100 allocate for the
  same channels about every 5 s, 180 in 17 minutes, each answered with a new
  generation (flow id 2 once, while flow 1 was still ours), and its 0x8003
  entry read 0 from within 2 s of the media stopping to the end [cap] the step 3
  file. Our transmitter ends a flow 5 s after allocating it if no keepalive
  came (`KEEPALIVE_GRACE`, [na]); AVIO-DAO2 sends its keepalives from its
  media port to the port the media comes from (34 in each 10 s media sample
  [cap] the check 3 results), so with no media none came, which fits the
  5 s cycle (inferred).
* Our audio thread computed the next tick in media time and slept for
  `deadline - now`. A clock step published between the end of a tick and
  that read (Virgil's step at 20:42:46 in check 3) made the sleep about 57
  years: no media sent or received for the rest of the run, and Virgil
  counted 3 s of sending [log] its diagnostics report. Fixed in
  `crates/dante-net/src/audio.rs` (`next_sleep`); the stress test
  `audio_keeps_running_through_clock_steps` failed 3 of 3 before the fix.
* Analog loop in check 3, AVIOAO2 CH1 out to AVIOAI2 CH1 in, routed back to
  vd-virgil RX 1: the click came back 556 frames (11.58 ms) after its
  second, steadily, at -42.7 dBFS [hw] the kit's listener. That is 6 ms
  (Virgil's ring offset) + 1 ms (the advertised latency AVIO-DAO2 plays at)
  + 4 ms (vd-virgil's receive latency) + 0.58 ms through the AVIOs'
  converters and cable (inferred).
* Until vd-virgil's route replaced it, AVIO-DAO2 asked for `vd-test` by mDNS
  every 10 s (41 queries in 7 minutes): a receiver keeps a subscription to
  a device that has gone and keeps looking for it; Dante Controller still
  showed it [cap] the same file, [hw] the owner.
* AVIO-DAO2's Device View, Status tab: Manufacturer Audinate, Model Name
  AVIO-DAO2, Product Version 1.3.4, Dante Model DAO2, Dante Firmware
  Version 4.2.4.1, Hardware Version 4.2.3.4, ROM/Boot Version 2.0.0, Sync
  Status Locked, Frequency Offset 1 ppm [hw] the owner's screenshot,
  2026-12-09.
* Virgil check 4 (Elite1, 2026-12-10 morning): the tone heard in all three
  steps, with 1 ms, 6 ms and 1 ms again [hw] the owner. AVIO-DAO2's 0x8003
  entry read 96 to 128 samples at 1 ms and 328 to 372 at 6 ms [cap]
  `captures/owner-shop/elite1-2026-12-10-virgil-check-4-avio-step-1.pcapng`,
  `-step-2.pcapng`, `-step-3.pcapng` (AVIO traffic only).
* AVIO-DAO2 kept its subscription to vd-virgil TX 1 through both restarts of
  vd-virgil and asked the new one for the flow by itself (a 0x0100 to our
  flow control port answered about 5 s after vd-virgil stopped), with no
  one touching Dante Controller [cap] the step 2 and step 3 files.
* AVIO-DAO2 asks as soon as vd-virgil is back, which is before Virgil steps
  its clock to the leader (4 to 11 s after start [log] Virgil's log). For
  that time AVIO-DAO2's 0x8003 entry read 96287 or 96047 samples (2.0 s) and
  its 0x8004 entry (netaudio: late packets) rose, by about 1500 a second, to
  3535 (step 1), 13365 (step 2) and 3320 (step 3); after the step 0x8003
  settled and 0x8004 stayed flat, one more in step 3 about a minute later
  [cap] the three files. So the "first 4 to 5 s of a new subscription" seen
  in check 3 are our packets stamped with the computer's time before the
  step (inferred).
* vd-virgil, stopped, released its receive flow from AVIO-DAI2 (0x0101 to
  AVIO-DAI2's port 4455), and the restarted vd-virgil never asked for it
  again: no 0x0100 from vd-virgil to AVIO-DAI2 in steps 2 and 3, RX 1 silent
  from then on [cap] the step 2 and step 3 files, [log] the kit's listener,
  and no route into vd-virgil in Dante Controller at the end [hw] the
  owner's screenshot. Our device keeps receive subscriptions in memory only.
* Renames from Dante Controller reached Virgil (RX 1 at 11:56:16, TX 1 at
  11:56:21), which saved both in its configuration file [log] Virgil's log
  and `vd-virgil.conf`. Afterwards AVIO-DAO2 CH1 still named `TX 1` of
  vd-virgil, status 0x0009, rx status 0x0101 [log] Virgil's network page.
* vd-virgil's Device View, Status tab: Manufacturer virgil-dante, Model
  Name Virgil, Firmware Version 0.8.8 (the version Virgil sets), Dante Model
  virgil-dante, Dante Firmware Version 4.1.6.2, Hardware Version 4.1.3.1,
  ROM/Boot Version 1.0.0, Sync Status Locked, Frequency Offset 22 ppm, Tx
  Utilization 5 Mbps; the routing view showed a warning triangle on
  AVIOAO2 CH1's route from vd-virgil [hw] the owner's screenshots,
  2026-12-10. What the triangle stands for is not established.
* Virgil check 5 (Elite1, 2026-12-10 midday), with our receive routes kept
  across restarts: heard in all three steps [hw] the owner, and the tone
  cabled back through AVIO-DAI2 reached vd-virgil RX 1 in all three, with
  no one routing it again [log] the kit's listener. 3.5 s after each
  restart vd-virgil sent AVIO-DAI2 a 0x0100 for the route it had restored,
  answered at once [cap]
  `captures/owner-shop/elite1-2026-12-10-virgil-check-5-avio-step-2.pcapng`,
  `-step-3.pcapng`; step 1's came when the owner made the route [cap]
  `-step-1.pcapng`.
* With vd-virgil's channels advertising 6 ms the click came back 796 frames
  (16.58 ms) after its second, against 556 (11.58 ms) at 1 ms: 6 ms more,
  the advertised latency AVIO-DAO2 plays at [log] the kit's listener.
* The pre-step window again, both ways: AVIO-DAO2's 0x8003 entry read 96047
  and its 0x8004 entry rose by 1500 a second from vd-virgil's start (AVIO-DAO2
  asked for the flow within the second) until Virgil's step 10 s later, to
  13389, then settled [cap] the step 1 file, [log] Virgil's log. The
  packets vd-virgil received from AVIO-DAI2 in that window were 57 years old
  by its clock: Virgil reported 5612 packets older than the receive latency
  and a worst age of 1796921187598 ms [log] its diagnostics report. Our
  audio thread drops a packet older than the receive latency and counts it
  late (`crates/dante-net/src/audio.rs`, `receive`).

### Messages to 224.0.0.231:8702

All of them share the heartbeat's counter and its first 24 bytes, with
0xFFFF at offset 0: length, sequence, process, device id, `Audinate`. Then a
record: a version (u16) at 24 and an opcode (u16) at 26; record offsets below
count from 24 [na] `responses/mod.rs` (`CONMON_DANTE_MODEL_BODY_OFFSET` =
0x18), `responses/conmon_common.rs` (`parse_conmon_opcode`). Released Virgil
0.8.7 writes version 0x072A in every one [vcap].

**At start-up**, released Virgil 0.8.7 sends two messages, sequence 1 and 2,
then its first heartbeat (sequence 3) 1 ms later, and does not send them
again [vcap] `virgil-0.8.7-m3-control-{4,64}ch.pcap`:

* Opcode 0x0060, "Dante model", 232 bytes [na] `conmon_common.rs`
  (`CONMON_OPCODE_DANTE_MODEL_RESPONSE`), `responses/device.rs`
  (`parse_dante_model`). Record fields (u32 unless noted; versions are
  `major << 24 | minor << 16 | patch`):

  | Record offset | Field | Virgil 0.8.7 [vcap] |
  |---|---|---|
  | 0x08 | platform software version | 0x04010006 (4.1.6) |
  | 0x0C | platform hardware version | 0x04010003 (4.1.3) |
  | 0x10 | platform API version | 0 |
  | 0x14 | platform model id, 8 bytes | `Inferno-` |
  | 0x1C | primary capabilities (version ≥ 0x0200) | 0x00001000 |
  | 0x20 | preferred link speed (≥ 0x0200) | 0 |
  | 0x24 | device status flags (≥ 0x0704) | 0 |
  | 0x28, 0x2C | fourth part of the software and hardware versions (≥ 0x0701) | 2, 1 |
  | 0x30 | ROM boot word (≥ 0x0704) | 0x01000000 |
  | 0x34 | supported clock protocols (≥ 0x0707) | 0 |
  | 0x3C | read-only capabilities (≥ 0x070A) | 0 |
  | 0x40 | platform model name, 128 bytes, NUL-padded (≥ 0x070C) | `Inferno-AoIP` |
  | 0xC0 | monitoring capabilities (≥ 0x0717) | 0x0000001F |
  | 0xC4 | secondary capabilities (≥ 0x071E) | 0 |
  | 0xC8, 0xCC | domain capability values, validity (≥ 0x0723) | 0, 0 |

  The record ends at 0xD0 (plug-in records follow from version 0x0731 on).
  netaudio reads an 8-byte id as text only if it holds a NUL.
* Opcode 0x00C0, "make and model", 368 bytes [na] `conmon_common.rs`
  (`CONMON_OPCODE_MAKE_MODEL_RESPONSE`), `responses/device.rs`
  (`parse_make_model`):

  | Record offset | Field | Virgil 0.8.7 [vcap] |
  |---|---|---|
  | 0x08 | manufacturer id, 8 bytes | `Inferno-` |
  | 0x10 | product id, 8 bytes | `Inferno-` |
  | 0x18 | serial number id, 8 bytes | zero |
  | 0x20 | manufacturer software version | 0 |
  | 0x24 | manufacturer firmware version | 0x00080007 (0.8.7, Virgil's own version) |
  | 0x28 | manufacturer capabilities (≥ 0x0606) | 0 |
  | 0x2C, 0x30 | fourth parts of the two versions (≥ 0x0701) | 0, 0 |
  | 0x34 | manufacturer name, 128 bytes (≥ 0x0701) | `Inferno-AoIP` |
  | 0xB4 | product name, 128 bytes (≥ 0x0701) | `Virgil` |
  | 0x134 | product version (≥ 0x0704) | 0 |
  | 0x138 | friendly product version, text to the end (≥ 0x0712) | empty (32 zero bytes) |

* netaudio asks for these two with status queries (its managed commands
  `DanteModel`, `MakeModel`) [na] `spec/managed.rs`; released Virgil 0.8.7
  does not answer such queries (see "Monitoring port").

**Change notices**: after a receive-channel change, released Virgil 0.8.7
sends a 35-byte message, opcode 0x0102 (netaudio lists it as unmapped [na]
`conmon_common.rs`, `CONMON_OPCODE_UNMAPPED_0102_STATUS`) [vcap]
`virgil-0.8.7-m3-control-4ch.pcap`, `virgil-0.8.7-m3-bench-4ch.pcap`:

| Offset | Size | Value |
|---|---|---|
| 24 | 2 | 0x072A |
| 26 | 2 | 0x0102 |
| 28 | 4 | 0 |
| 32 | 2 | the bitmap's length in bytes, b: 0x0001 for channels 1 to 8 |
| 34 | b | a bitmap of receive channels: bit (n − 1) mod 8 of byte (n − 1) / 8 for channel n, or one zero byte |

* The bitmap reading fits every case seen: renaming rx 2 sent 0x02, renaming
  rx 1 sent 0x01; subscribing rx 4 sent 0x00 and at once 0x08; clearing rx 4
  sent 0x08, clearing rx 1 sent 0x01. Subscribing rx 1 sent only 0x00. A
  refused name reset sent 0x00. A notice with 0x00 also came 6 to 10 s after
  the last change, unasked.
* The word at 32 is the bitmap's length in bytes, as long as it takes to
  reach the changed channel's byte (DVS, below).
* A transmit rename, a device rename attempt and a latency change sent no
  notice.
* **DVS sends the same 0x0102** (record version 0x073C, 35 bytes, 0x0001 at
  32), about 1.0 s after the change: routing its rx 5 gave 0x10, its rx 3
  and 4 0x04 and then 0x0C, clearing rx 3 to 5 0x1C [cap]
  `results/home-2026-12-15-check-10/kit-results/control-after-receive.pcapng`
  and `control-from-start.pcapng` (gitignored: the household PC's packets).
  A DVS with 32 receive channels still wrote 0x0001 at 32 and one byte, for
  channels 1 to 5.
* **Channels 9 and above** (M10 step 5, our `route` tool on this PC routing
  DVS's receive channels to vd-virgil's, then clearing them): channel 9
  gave a 36-byte notice, 0x0002 at 32 and `00 01` from 34; channel 20 37
  bytes, 0x0003 and `00 00 08`; channels 31 and 32, set in one request, 38
  bytes, 0x0004 and `00 00 00 c0`. Each came 1.05 s after the change, and
  each clear gave the same notice as its route [cap] (this PC's capture of
  DVS's 8702 messages, 2026-12-15, not kept: the household PC's packets;
  the bytes are all here). So byte k of the bitmap holds channels 8k + 1 to
  8k + 8, the lowest bit first, and the bitmap runs to the byte the highest
  changed channel needs. **Ours sends the same** (M10 step 5).
* **Flow notices** (M10 step 2), the same 35-byte form with a bitmap of
  flow ids (bit n − 1 for flow n) [cap] (the same files):
  * 0x0104, its **transmit** flows: DVS sent it 1.0 s after it made a flow
    for our 0x0100 (flow 2: 0x02; flow 1: 0x01) and 1.0 s after it stopped
    one for our 0x0101 (0x02, 0x01). AVIO-DAI2 sent 0x0104 with 0x01 14 ms
    after it answered our 0x0100 for its flow 1, and 40 ms after it
    answered a 0x0101 and a new 0x0100 for it [cap]
    `captures/owner-shop/elite1-2026-12-09-run2.pcapng` (75.18 s, 78.76 s).
  * 0x0105, its **receive** flows: DVS sent it 0.1 s after each 0x0102 that
    changed a flow (0x03 when its multicast flow from vd-virgil began beside
    the unicast one, 0x02 when that ended, 0x01 for the unicast one), once
    in a 34-byte form with nothing after 32. AVIO-DAO2 sent 0x0102 and
    0x0105 (0x01 each) 14 ms after its 0x0100 to us was answered, and
    0x0105 again 70 ms after its 0x0102 (remap) was [cap] (run2, 98.80 s
    and 100.46 s).
  * Byte for byte as 0x0102 (M10 step 7): u32 0 at 28, the bitmap's length
    in bytes at 32 (0x0001 in every one seen), the bitmap from 34; record
    version 0x0738 from the AVIOs, 0x073C from DVS; several flows in one
    notice set several bits (DVS's 0x0105 with 0x03) [cap] run2 (75.19 s,
    98.81 s) and `results/home-2026-12-15-check-10/kit-results/` (both
    files).
  * Dante Controller (on this PC, 2026-12-15) asked DVS again within 1 ms
    of each: after a 0x0104, ARC 0x2600 (its transmit flows); after a
    0x0105, 0x3600 (its receive flows); after a 0x0102, 0x3400 (its
    receive channels) [cap] `control-after-receive.pcapng` (131.50 s,
    133.80 s, 298.10 s, 297.996 s). It asks our device with 0x2200 and
    0x3200 instead (protocol id below 0x2600, above).
  * AVIO-DAI2 also sent 0x010C (0x03) and 0x010D (0x02), not decoded [cap]
    `results/elite1-2026-12-15-check-10/` (gitignored).
  * Released Virgil sends neither 0x0104 nor 0x0105. Ours sends both
    since M10 step 7: 0x0104 with the ids of the transmit flows made,
    remapped or ended (unicast or multicast), 0x0105 with the numbers
    0x3200 lists that changed, as soon as the flow changes. On this PC
    Dante Controller then asked our device for 0x2200 or 0x3200 at once,
    which it had not done after the same changes without them [cap]
    `results/home-2026-12-16-flow-notices/` (gitignored: our device's
    traces beside DVS's name).
* **Other messages to 8702 and 8703 from the AVIOs, the Tesira and DVS**,
  not decoded (M10 step 2) [cap] the files above: 0x0070 (68 bytes; the
  AVIOs' holds `Audinate` and their model, `DAI2`) and 0x0078 (40 bytes),
  answers to Dante Controller's 0x0075 and 0x0077; 0x1007, 0x1009 and
  0x100B, answers to 0x1006, 0x1008 and 0x100A (AVIO-DAI2's 0x1009 lists
  the EUI-64s of the other devices on the network); 0x0084 (DVS, 92 bytes),
  its answer to 0x0085; 0x0100 (40 bytes) and 0x0106 (32 bytes) when an
  AVIO's sample rate was set; and to 224.0.0.230:8703, from the AVIOs,
  0x0010 (32 bytes), 0x0022 (64) and 0x0026 (80, holding the device's name
  and EUI-64). Dante Controller asks the AVIOs and DVS for these and not
  our device; none of them is behind anything it showed missing for ours
  so far (M10 step 3 compares its views).

### Devices not checked in M10

A RedNet and a Tio were not on hand during M10 (2026-12-15 and 16). What
we know of them comes from earlier captures and logs, marked [cap: RedNet]
and [cap] Tio where used: the RedNet's chan TXT without `dbcp1`, its
`fpp` as one number or a range, its 0x0100 with a block pointer, and its
own A query for the host; the Tio's 0x3010 to 8800. Nothing in M10 rests
on them; they are written off until one is available, and the plan's M10
step 8 says so.

### Setting the sample rate (0x0081) and the rate and encoding answers

Dante Controller 4.x on the shop PC set each AVIO's rate from its Device
Config tab with three packets, all in [cap]
`captures/owner-shop/elite1-2026-12-15-set-rate.pcapng` (AVIO-DAI2 and
AVIO-DAO2, firmware 4.2.4.1, 48 kHz to 96 kHz):

* First the control-address request 0x1001 to the device's 8800, the
  20-byte header alone, from an ephemeral port; the AVIO answered with its
  control address and port 8700 as above.
* Then, to that control address (port 8700) from UDP 9710, one 40-byte
  packet in the 8702 framing: `0xFFFF`, length 40, sequence, process
  0x1B28, the sender's 8-byte id (the PC's Dante NIC MAC and two zero
  bytes), `Audinate`, revision 0x0734, operation **0x0081**, then u32 100
  at 28, u32 1 at 32 and **the new rate (u32) at 36** (96000). It got no
  direct answer.
* The device answered by publishing, about 2 s later, to 224.0.0.231:8702:
  0x0100 (48 bytes), 0x0106 (40), **0x0080** (64), **0x0082** (60), then
  0x0102 and 0x0105 (43 each), revision 0x0738.
* The same set from a script on Elite1 (M10 step 6): AVIO-DAI2 published
  0x0100, 0x0106, 0x0080 and 0x0082 1.3 s after a set to 88200 and 1.6 s
  after one back to 48000, 0x0080 giving the new rate as current and
  configured. The AVIO USB-C, whose list holds 48000 alone, answered a set
  to 88200 with its 0x0080 6 ms later, still 48000, and changed nothing
  [cap] `captures/owner-shop/elite1-2026-12-15-check-11-probe.txt`.
* **0x0080, the rate** (offsets in the packet): u32 0 at 28, u16 24 at 32
  (the list's offset from the revision at 24), u16 4 at 34 (rates in the
  list), u32 current rate at 36 and u32 configured rate at 40 (both 96000),
  u16 2 and u16 0 at 44, then the list from 48: 44100, 48000, 88200,
  96000. These are the four choices Device Config's Sample Rate menu
  offered for both AVIOs [hw] (shop check 9, `docs/progress.md`).
  netaudio reads the same fields: list offset (from the body at 24) at
  body + 0x08, count at + 0x0A, current at + 0x0C, **requested** at
  + 0x10, **update mode** (u16) at + 0x14, where 0 means fixed and 1 or 2
  changeable, and the list no earlier than + 0x18 [na]
  `responses/conmon.rs` (`parse_configurable_u32_status`,
  `audio_update_mode_writable`).
* **0x0082, the encoding**, the same shape: u32 0 at 28, u16 24 and u16 3
  at 32, current 24 at 36 and configured 24 at 40 (bits), u16 2 and u16 0
  at 44, then the list from 48: 24, 16, 32. Device Config's Encoding menu
  showed PCM 24.
* A rate that cannot be changed: the AVIO USB-C answered 0x0080 in 52
  bytes with u16 1 at 34, current and configured 48000, **u16 0 at 44** (fixed) and the one-rate list 48000;
  its 0x0082 had the one-entry list 24 with u16 1 at 44. Each device
  published its 0x0080 within 1 ms of the query and its 0x0082 within
  100 ms [cap] `captures/owner-shop/elite1-2026-12-09-run2.pcapng`. The
  0x0735 queries later in that capture (from an ephemeral port, not 9710)
  got no 0x0080 or 0x0082 from any device.
* netaudio builds the set as operation 0x0081, u32 100, u32 1, u32 rate,
  and the probe as 0x0081, u32 100, u32 0, u32 0 (0x0083 the same for the
  encoding) [na] `commands/settings.rs` (`build_audio_config_write`,
  `build_audio_config_probe`).
* **What makes Dante Controller ask.** The Dante model answer (0x0060)
  carries primary capabilities, u32 at packet offset 52 (body + 0x1C):
  bit 0x0000_0008 sample rate configuration, 0x0000_0010 encoding,
  0x0000_0200 pull-up, 0x0000_0001 identify [na] `responses/mod.rs`
  (`DANTE_MODEL_SAMPLE_RATE_CAPABILITY_MASK` and its neighbours),
  `responses/device.rs` (`parse_dante_model`). The AVIOs sent 0x0D5050DB
  there (both bits), released Virgil 0x00001000 (neither), and Dante
  software asked 0x0081 and 0x0083 of the AVIOs and AVIO USB-C only, not
  of released Virgil [cap] `captures/owner-shop/elite1-2026-12-09-run2.pcapng`.
* The queries Dante software sent the AVIOs earlier (0x0081 and 0x0083,
  answered 0x0080 and 0x0082, see above) are the same 40 bytes with zeros
  at 32 and 36: u32 100 at 28 with revision 0x0734, zero with 0x0735 [cap]
  `captures/owner-shop/elite1-2026-12-09-run2.pcapng`. So u32 1 at 32
  makes it a set.
* Dante Controller showed a rate it cannot change, greyed, for a Tesira
  (48k, "does not support sample rate configuration"), and an empty box
  for vd-virgil, which does not answer 0x0081 [hw] (shop check 9).
* With both bits in our Dante model answer (word 0x00001018), Dante
  software on the owner's PC asked our bench device 0x0081 and 0x0083
  (revision 0x073A, from its port 8700) as soon as it read it. With our
  AVIO-shaped answers Device Config showed the Sample Rate menu enabled
  with 44.1k, 48k, 88.2k and 96k (update mode 2), and the Encoding as
  PCM 24, greyed, "This device does not support encoding configuration"
  (update mode 0) [hw] `captures/owner-pc/owner-pc-2026-12-15-rate-menu.txt`.
* Choosing 96k there brought up "Are you sure you want to change the
  sample rate for vd-rate from 48k to 96k?"; only after Yes did the set
  reach our device, from the Dante service on this PC (port 8700,
  revision 0x073A, process 0, that PC's MAC and two zero bytes as the id),
  in the shop's layout: u32 100 at 28, u32 1 at 32, 96000 at 36. The menu
  went on showing the **current** rate (48k), not the configured one
  (96k) our 0x0080 then gave. Without the rate settable (update mode 0,
  one rate) Device Config showed "48k" greyed, "This device does not
  support sample rate configuration", as for the Tesira [hw] (same file,
  runs 2 and 3).

### Clock settings, identify and capability words (M10 step 3)

Dante Controller on the owner's home PC with our bench device (the `device`
example, 4 x 4 at 96 kHz, reporting this PC's PTP leader as its own clock)
[cap] the requests our device traced, `results/home-2026-12-15-m10-step-3/`
(gitignored), and [hw] its screens, 2026-12-15:

* **Preferred Leader** (Clock Status, ticking the box) sends a 0x0021 of the
  query's length (92 bytes, revision 0x073A, from port 8700) with a body:
  u32 100 at 28, **u16 0x0002 at 32, u8 1 at 36**. The other bytes from 34
  on differed between two ticks and look like leftover memory (once an
  8-byte little-endian stack address at 40), so read only the fields named
  here (`vd-m11.log`, 23.83 s and 29.10 s).
* **Enable Sync To External** sends the same with **u16 0x0001 at 32 and
  u16 1 at 34** (83.29 s). So 32 is a mask of what to set: 0x0001 sync to
  external (value at 34), 0x0002 preferred leader (value at 36).
* **A query has u16 0 at 32**: so did every clock query in our recordings,
  346 of revision 0x0734 and 0x0735 (64 bytes, some with leftover bytes at
  34 and 35) and 34 of 0x073A and 0x073E (86 and 92 bytes); only Dante
  Controller's three sets had 0x0001 or 0x0002 there [cap] `captures/` and
  `results/`, every file, tallied with tshark (M10 step 4).
* **Our answer to a set** (M10 step 4, our choice): the clock answer, as to
  a query, with preferred leader at body 14 as set (1 or 0), the field an
  AVIO leader that was Preferred Leader filled with 1 (above); Enable Sync
  To External is not taken (we have no external clock), so its box clears
  again.
* Our device answered both as a clock query (0x0020, preferred 0 at body
  14); the boxes cleared again and nothing more came.
* **An AVIO's answer to the set** (shop check 11, M10 step 6): AVIO-DAI2,
  leading and already Preferred Leader, sent Dante Controller's tick (mask
  0x0002, 1 at 36, the leftovers zeroed) from Elite1, answered with its
  clock answer (0x0020, 220 bytes, record version 0x0738, preferred 1 at
  body 14) on 224.0.0.231:8702 28 and 33 ms later (two runs) and nothing
  unicast [cap]
  `captures/owner-shop/elite1-2026-12-15-check-11-probe.txt`. As ours does
  (after `STATUS_DELAY`, 100 ms). Its answer to a plain clock query came
  the same way, 17 to 94 ms after it for the three AVIOs over two runs
  (the file holds the second).
* **Unticking** (M10 step 4, our device then answering preferred 1 at body
  14, so the box stayed ticked): the same 0x0021 with mask 0x0002 and **0
  at 36**; 37 held 0x02 where the tick had 0x01 then 0x02 (leftovers)
  (`vd-m14.log`, 11.79 s tick, 19.34 s untick).
* Each tick sent the set while our clock answer named a leader (here
  ourselves: 2 and 6, master and grandmaster our uuid). While it named
  none (2 and 6, stratum 255, zero master; our PTP follower heard no
  Sync), three ticks sent nothing (`vd-m10-48k.log`).
* **Identify** (Device View's eye icon) was greyed with our capability word
  0x00001018 and enabled with 0x00001019 (identify bit 0x0000_0001, section
  7 above). A click sent a cmc 0x1001 (protocol 0x1200, 20 bytes) and then
  an 0x0063 to the control port: the 24-byte header and `0x073A, 0x0063,
  u32 100` (32 bytes), again after 2 s and 3 s while unanswered (`vd-m12.log`,
  46.44 s to 51.45 s). netaudio sends the same body and takes an 8702
  publication with operation 0x0062 as the device's confirmation [na]
  `commands/settings.rs` (`build_identify`), `dapi.rs`
  (`IDENTIFY_RESPONSE_OPCODE`, `parse_identify_confirmation`).
* **An AVIO's answer to Identify** (shop check 11): AVIO-DAO2, sent the
  same 0x0063 from Elite1, published 6 ms later (both runs) on
  224.0.0.231:8702 a
  32-byte 0x0062: the header with its own id, record version 0x0738,
  operation 0x0062 and four zero bytes (`ffff0020 43fe0000 001dc1fffe2fc3a0
  "Audinate" 0738 0062 00000000`), nothing unicast [cap]
  `captures/owner-shop/elite1-2026-12-15-check-11-probe.txt`.
* **Our answer to Identify** (M10 step 7; the AVIO's form, above, under
  our record version): an 8702 status message of 32 bytes, our record
  version, operation 0x0062 and zeros from 28, published at once; netaudio reads
  only the operation, the device id and the sequence of it [na] (same
  file, `parse_settings_publication`). Dante Controller took it: with it,
  one click sent one 0x0063 and no repeat (`vd-m15.log`, 28.63 s), where
  unanswered it sent three, 2 and 3 s apart (`vd-m12.log`, 46.44 s), and
  showed no error.
* **The AVIO's word 0x0D5050DB** in our Dante model answer added an "AES67
  Config" tab, Network Config's address choices ("Obtain an IP Address
  Automatically" ticked) and Reboot, and enabled the lock icon; Dante
  Controller then asked 0x0077, 0x1006 and 0x1008, three times each
  (unanswered), and showed Enable Sync To External as N/A, where it showed a
  box with 0x00001018 and 0x00001019. **Device rename** (Device Config)
  stayed greyed with all three words, as for DVS; what enables it is not
  known.
* **Sync Status** (Status tab) read "Disabled" while our clock answer said
  2 and 6 at 8 and 10, as leader or with no leader; kit 9's 3 and 3 gave
  "Locked", and DVS, following, showed "Locked" and 1 ppm. Our Primary v1
  and v2 Multicast stayed N/A (no records past 44, see above).
* Link speed 0 in our interface answer showed the Status tab's link icon
  as "?" and Device Info's Primary Link Speed as "Unavailable"; 1000 showed
  "1G" and "1Gbps".

## 8. Performance facts measured in Virgil

These come from Virgil's own C++ engine plus the current library, on an x86 VM [log]:

| Channels | Sender CPU | Receiver CPU |
|---|---|---|
| 8 | 11% | 8% |
| 32 | 14% | 10% |
| 64 | 16% | 14% |

* Cost barely grows with channel count. It is dominated by **per-packet
  syscalls and wake-ups**, so batching (sendmmsg/recvmmsg, one wake-up per tick)
  is the main win.
* On Windows, a non-blocking send can fail with WouldBlock under load unless
  SO_SNDBUF is raised (Virgil uses 1 MB) [log: Elite1].
* Minimum transmit latency today: about 2 ticks + 0.5 ms of engine budget, plus
  the sender split [log].
