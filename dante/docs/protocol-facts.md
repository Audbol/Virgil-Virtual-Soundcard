# Dante protocol facts

These are the facts a clean implementation needs. Each one names its source:

| Tag | Source |
|---|---|
| **[na]** | netaudio (Unlicense, chris-ritsen/network-audio-controller). The path is relative to its repo root. |
| **[cap]** | a packet capture from a real device. |
| **[log]** | a Virgil log or diagnostic report from a real setup. |
| **[std]** | a public standard. |
| **[vcap]** | a packet capture of released Virgil on the netns bench (PROVENANCE.md source 6). The file is in `captures/`. |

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
* TTLs: 120 s for records that carry a host name (A, SRV), 4500 s for the
  others. A querier refreshes a record at 80, 85, 90 and 95 % of its TTL
  (plus up to 2 %), and repeats a browse question at intervals that at least
  double, from 1 s up to 60 min. [std] RFC 6762 §5.2, §10.
* A message must not exceed 9000 bytes with its IP and UDP headers; staying
  within the link MTU avoids fragments. [std] RFC 6762 §17.
* mDNS packets, multicast or unicast, are sent with IP TTL 255. [std] RFC 6762
  §11.
* A responder must not multicast a record again less than a second after it
  last did, except to defend a name against a probe. [std] RFC 6762 §6.
  virgil-dante leaves such records out of the answer: the querier has just
  seen them.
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
* `_netaudio-bund` advertises multicast bundles. **NEEDS CAPTURE**: its TXT
  keys from a device that has a multicast flow.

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
| 0x1102 | property directory | [na] same |
| 0x2000 | tx channels, paged (layout below) | [na] `core/parser.rs`, `core/parser/audio.rs` |
| 0x2010 | tx friendly names, paged (layout below) | [na] `core/parser.rs` |
| 0x2200 | transmit (multicast) flow operations. **NEEDS CAPTURE**: 0x2201/0x2202 bodies | [na] `endpoint_control/mod.rs` |
| 0x3000 | rx channels, paged (layout below) | [na] `core/parser.rs` |
| 0x3010 | subscribe (route) | [na] `endpoint_control/mod.rs`; [cap] Tio |
| 0x3014 | clear receiver | [na] same |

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

### 0x1002 device name

The response carries the name at offset 10, NUL-terminated. netaudio's parser
rejects bytes after the NUL [na] `core/responses/device.rs`
(`parse_device_name`), and its responder sends exactly `11 + name length` bytes
[na] `endpoint_control/mod.rs`.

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
  **NEEDS CAPTURE**: a 0x2010 response with names from a real device.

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
pointer marks the end of the records. **NEEDS CAPTURE**: which devices send this
form.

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
  virgil-dante sends c = 2 and at most 2 records per request. **NEEDS CAPTURE**:
  a 0x3010 from Dante Controller, to settle c and the heap start for larger n.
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

Subscription status codes and their meanings are in [na] `packages/netaudio-core/src/subscription_status.rs`.
For example, 0x0101 = dynamic, connected. Use that table verbatim; it is public domain.

## 4. Flow control (UDP 4455)

The header has the same 10-byte shape. Its revision is **0x1102**, and datagrams
are at most 1400 bytes. The declared length must equal the datagram length
[na] `packages/netaudio-core/src/native_audio/source_control.rs`.

| Opcode | Meaning |
|---|---|
| 0x0100 | allocate (request a flow from a transmitter) |
| 0x0101 | stop |
| 0x0102 | remap / update ([na] `endpoint_control/source.rs`) |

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
  `AF_INET`). **NEEDS CAPTURE** to confirm.
* netaudio's responder refuses an endpoint whose port is 0 or whose address is
  unspecified, multicast or broadcast (0x0321) [na] `source.rs`.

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

Released Virgil 0.8.7 answers an 88-byte 0x0100 with 16 bytes and result
0x0001 [vcap] `virgil-0.8.7-control-64ch.pcap`. **To decode in M4**: what
those 16 bytes hold.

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
| 0x0301 | no slot names a channel |
| 0x0312 | slot count does not match the flow |
| 0x0321 | invalid destination |
| 0x03F0 | resource unavailable (no free flow, wrong rate or bits, too many slots, frames per packet out of range) |
| 0x8301 | success with a warning: a slot named an unknown channel (that slot becomes empty) |

From the field:

* A **RedNet sends 0x0100 with a block pointer** after the channel list. Reading
  channel slots from a fixed offset gets the wrong channels. Follow the pointer
  [cap, log: Virgil 0.8.5].
* **NEEDS CAPTURE**: a full 0x0100 request/response pair from Dante Controller to
  a RedNet and an AVIO, annotated byte by byte. We have this only for the
  RedNet → Virgil direction.

## 5. Media packets

These are unicast UDP to the port given in the flow setup [na] `packages/netaudio-core/src/native_audio/mod.rs`:

| Offset | Size | Field |
|---|---|---|
| 0 | 1 | discriminator = 2 |
| 1 | 4 | seconds (PTP time) |
| 5 | 4 | sub-second: the sample index within that second, `0 ≤ value < sample rate` [na] `native_audio/mod.rs` (`SampleTime`). **NEEDS CAPTURE** to confirm at 44.1/96 kHz |
| 9 | ... | interleaved PCM, big-endian, 16/24/32-bit, frames × channels |

* The packet is 9 bytes of header plus whole frames; a frame is one sample per
  slot of the flow. netaudio rejects an empty payload, a partial frame and
  datagrams over 65,507 bytes [na] `native_audio/mod.rs` (`Packet::decode`).
* 24-bit samples are the low three bytes of the big-endian two's-complement
  value; the receiver sign-extends from bit 23 [na] `native_audio/mod.rs`
  (`encode`, `Packet::samples`).

* **Reverse keepalive**: the receiver sends `KEEPALIVE\0` (10 bytes) back to the
  sender. An empty datagram is also accepted [na] `native_audio/mod.rs`.
* netaudio's transmitter expects a keepalive within 2 s, with a 5 s grace period
  at start [na] `packages/netaudio-endpoint/src/virtual_endpoint/transmit.rs`.
* A receiver must **keep sending keepalives even while it drops late
  packets**. Otherwise the sender tears the flow down and you get an outage loop
  [log: Virgil 0.8.6].

## 6. Clock

* Dante uses PTPv1 (IEEE 1588-2002) for its clock domain [std]. **NEEDS CAPTURE**:
  sync/follow-up/delay-req from an AVIO as leader, used as a reference for
  domain, subdomain ("_DFLT") and stratum fields.
* Conmon heartbeat on 224.0.0.233:8708 carries clock status that Dante Controller
  shows as "Sync Status" [na] `packages/netaudio-core/src/heartbeat_clock.rs`.

## 7. What Dante Controller needs to show a device

**TO DO**: fill this section in from netaudio before milestone M3. It covers:

- the cmc/conmon identity fields Dante Controller checks before it shows a
  device's details;
- device info and version queries;
- channel renames and latency changes.

Places to look:

- `packages/netaudio-endpoint/src/simulated.rs`
- `packages/netaudio-core/src/native_audio/endpoint_control/`
- `packages/netaudio-core/src/conmon_identity.rs`
- `packages/netaudio-core/src/device_identity.rs`

**NEEDS CAPTURE**: Dante Controller renaming a channel, and changing latency, on a
real device.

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
