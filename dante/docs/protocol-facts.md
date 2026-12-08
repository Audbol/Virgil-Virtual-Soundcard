# Dante protocol facts

These are the facts a clean implementation needs. Each one names its source:

| Tag | Source |
|---|---|
| **[na]** | netaudio (Unlicense, chris-ritsen/network-audio-controller). The path is relative to its repo root. |
| **[cap]** | a packet capture from a real device. |
| **[log]** | a Virgil log or diagnostic report from a real setup. |
| **[std]** | a public standard. |

**NEEDS CAPTURE** marks a fact we still have to confirm on the wire.

All multi-byte fields are big-endian unless noted.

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

Services, all `._udp.local.`: `_netaudio-arc`, `_netaudio-cmc`, `_netaudio-dbc`,
`_netaudio-chan`, `_netaudio-bund`. Sources: [na] `packages/netaudio-core/src/protocol.rs` and
`packages/netaudio-endpoint/src/advertisement.rs`; [cap].

| Record | TXT keys | Source |
|---|---|---|
| arc | `arcp_vers`, `arcp_min`, `router_vers` (netaudio uses 2.7.255 / 2.7.255 / 4.0.0) | [na] `packages/netaudio-endpoint/src/advertisement.rs` |
| cmc | `cmcp_vers`, `cmcp_min` (1.2.0), `id` (hex), `process`, `channels`, `mf`, `model`, `server_vers` | [na] same |
| dbc | `dbcp1`, `dbcp` = `0x1102` | [na] same |
| chan | one per transmit channel, instance `<channel>@<device>`. Keys: `txtvers=2`, `id` (1-based), `nchan`, `dbcp1`, `dbcp`, `rate`, `en`, `enc` (bits), `pcm` = "<bytes> <hex mask>", `fpp` = "<default>,<min>-<max>", `latency_ns`, flag `at2`, optional `subdomain` | [na] same |

Facts from the field:

* **The SRV target must be the device's own host name**, lower case
  (`<device>.local.`), and the responder **must answer A queries** for it.
  The RedNet resolves the host through its own A query. Without an answer it
  never subscribes [cap, log: RedNet, Virgil 0.8.4/0.8.5].
* **A RedNet's chan TXT may have no `dbcp1` key, and `fpp` may be a single
  number or a range.** Parse both leniently [cap: RedNet].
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

Result codes [na]:

| Value | Meaning |
|---|---|
| 0x0001 | success |
| 0x8112 | more pages follow |
| 0x0022 | error |
| 0x0030 | frontend unavailable |

Requests with protocol 0x2809/0x280C/0x280F must be answered with the same id
[na] (`common_arc_protocol_opcodes`).

### Opcodes

| Opcode | Meaning | Source |
|---|---|---|
| 0x1000 | channel counts. tx count at body offset 12, rx at 14 | [na] `packages/netaudio-core/src/parser.rs` |
| 0x1001 | set device name | [na] `protocol.rs` |
| 0x1002 | device name | [na] `native_audio/endpoint_control/mod.rs` |
| 0x1102 | property directory | [na] same |
| 0x2000 | tx channel info (8-byte records: number@0, group@4, name ptr@6) | [na] `parser.rs` |
| 0x2010 | tx friendly names (6-byte records: number@2, name ptr@4) | [na] `parser.rs` |
| 0x2200 | transmit (multicast) flow operations. **NEEDS CAPTURE**: 0x2201/0x2202 bodies | [na] `endpoint_control/mod.rs` |
| 0x3000 | rx channels, paged | [na] `parser.rs` |
| 0x3010 | subscribe (route) | [na] `endpoint_control/mod.rs`; [cap] Tio |
| 0x3014 | clear receiver | [na] same |

Paging [na] `parser.rs`:

* The body starts with a 2-byte header. Pages hold 16 rx or 32 tx channels.
* Request payload: `00 00 00 01 <start_hi> <start_lo> 00 00`.
* Strings are referenced by **u16 pointers from the start of the body**, and are
  NUL-terminated.

The rx record is 20 bytes:

| Offset | Field |
|---|---|
| 0 | channel number |
| 2 | flags (0x0008 can subscribe to self; 0x0400 rename prohibited) |
| 6 | tx channel name ptr |
| 8 | tx device name ptr |
| 10 | rx channel name ptr |
| 12 | rx status |
| 14 | subscription status |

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
| 5 | 4 | sub-second, in samples or subsample units. **NEEDS CAPTURE** to pin the unit at 44.1/96 kHz |
| 9 | ... | interleaved PCM, big-endian, 16/24/32-bit, frames × channels |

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
