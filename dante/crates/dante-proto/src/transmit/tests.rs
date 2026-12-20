use super::*;
use crate::flow::{parse_header, Allocate, AllocateReply};
use crate::testutil::{torture, udp_payloads, FLOWS_64CH, MEDIA_2CH};

fn config(channels: u16) -> Config {
    Config {
        channels,
        sample_rate: 48_000,
        encoding: Encoding::Pcm24,
        max_flows: 32,
        max_slots: 64,
    }
}

/// The 0x0100 requests released Virgil sent as a receiver [vcap].
fn virgil_requests(pcap: &[u8]) -> Vec<&[u8]> {
    udp_payloads(pcap, flow::PORT)
        .into_iter()
        .filter(|p| p.len() > 10 && p[6..8] == [0x01, 0x00] && p[8..10] == [0, 0])
        .collect()
}

fn request(slots: &[u16], fpp: u16, endpoint: Endpoint) -> Vec<u8> {
    let mut buf = [0u8; 256];
    let n = Allocate {
        sequence: 7,
        host_name: "vd-b",
        flow_name: "1_0",
        sample_rate: 48_000,
        bits: 24,
        frames_per_packet: fpp,
        slots,
        endpoints: &[endpoint],
    }
    .encode(&mut buf)
    .unwrap();
    buf[..n].to_vec()
}

const TO: Endpoint = Endpoint {
    family: flow::FAMILY_IPV4,
    port: 40_000,
    address: [10, 77, 0, 2],
};

fn answer(tx: &mut Transmitter, now: u64, request: &[u8]) -> Vec<u8> {
    let mut out = [0u8; 64];
    let n = tx.answer(now, request, &mut out).expect("an answer");
    out[..n].to_vec()
}

fn result(reply: &[u8]) -> u16 {
    parse_header(reply).unwrap().status
}

#[test]
fn virgil_receivers_get_flows() {
    let requests = virgil_requests(FLOWS_64CH);
    assert_eq!(requests.len(), 8);
    let mut tx = Transmitter::new(config(64));
    for (i, request) in requests.iter().enumerate() {
        let reply = answer(&mut tx, 0, request);
        let parsed = AllocateReply::parse(&reply).unwrap();
        assert_eq!(parsed.header.status, status::SUCCESS);
        assert_eq!(
            parsed.header.sequence,
            parse_header(request).unwrap().sequence
        );
        assert_eq!(parsed.handle.unwrap().0, i as u16 + 1);
        assert_eq!(reply.len(), 24);
    }
    let flows = tx.flows();
    assert_eq!(flows.len(), 8);
    // Flow 1 was asked for with channels 1 and 2 and six empty slots (the
    // route tool subscribes two channels per request); the others full.
    assert_eq!(flows[0].slots, [1, 2, 0, 0, 0, 0, 0, 0]);
    for (i, flow) in flows.iter().enumerate().skip(1) {
        let first = 8 * i as u16 + 1;
        assert_eq!(flow.slots, (first..first + 8).collect::<Vec<_>>());
    }
    for (i, flow) in flows.iter().enumerate() {
        assert_eq!(flow.frames_per_packet, 32);
        assert_eq!(flow.destination.address, [10, 77, 0, 2]);
        assert_eq!(flow.receiver, "virgil-b");
        assert_eq!(flow.name, alloc::format!("{}_0", i + 1));
    }
    let mut ids: Vec<u32> = flows.iter().map(|f| f.generation).collect();
    ids.dedup();
    assert_eq!(ids.len(), 8);
    assert_eq!(
        tx.take_changes(),
        (1..=8).map(Change::Added).collect::<Vec<_>>()
    );

    // The 2-channel capture: port 51451, where Virgil's media went.
    let requests = virgil_requests(MEDIA_2CH);
    let mut tx = Transmitter::new(config(2));
    assert_eq!(result(&answer(&mut tx, 0, requests[0])), status::SUCCESS);
    assert_eq!(tx.flows()[0].destination.port, 51_451);
    assert_eq!(tx.flows()[0].slots, [1, 2]);
}

#[test]
fn refusals() {
    let mut tx = Transmitter::new(config(4));
    let cases: [(Vec<u8>, u16); 6] = [
        (request(&[0, 0], 32, TO), status::NO_CHANNEL),
        (request(&[1], 2, TO), status::RESOURCE_UNAVAILABLE),
        (request(&[1], 49, TO), status::RESOURCE_UNAVAILABLE),
        (request(&[1; 65], 6, TO), status::RESOURCE_UNAVAILABLE),
        (
            request(&[1], 32, Endpoint::ipv4([239, 1, 2, 3], 4000)),
            status::INVALID_DESTINATION,
        ),
        (
            request(&[1], 32, Endpoint::ipv4([10, 0, 0, 1], 0)),
            status::INVALID_DESTINATION,
        ),
    ];
    for (request, expected) in cases {
        let reply = answer(&mut tx, 0, &request);
        assert_eq!((result(&reply), reply.len()), (expected, 10));
    }
    // Rate and bits must be ours. Another rate is refused with 0x0301, as
    // AVIO-DAI2 refuses it [cap], header only.
    let mut wrong = request(&[1], 32, TO);
    wrong[12..16].copy_from_slice(&44_100u32.to_be_bytes());
    let reply = answer(&mut tx, 0, &wrong);
    assert_eq!((result(&reply), reply.len()), (status::NO_CHANNEL, 10));
    let mut wrong = request(&[1], 32, TO);
    wrong[16..20].copy_from_slice(&16u32.to_be_bytes());
    assert_eq!(
        result(&answer(&mut tx, 0, &wrong)),
        status::RESOURCE_UNAVAILABLE
    );
    // Another revision.
    let mut wrong = request(&[1], 32, TO);
    wrong[0..2].copy_from_slice(&0x1101u16.to_be_bytes());
    assert_eq!(
        result(&answer(&mut tx, 0, &wrong)),
        status::UNSUPPORTED_REVISION
    );
    assert!(tx.flows().is_empty());

    // An unknown channel is dropped from its slot, with a warning.
    let reply = answer(&mut tx, 0, &request(&[3, 9], 32, TO));
    assert_eq!(result(&reply), status::UNKNOWN_CHANNEL);
    assert_eq!(tx.flows()[0].slots, [3, 0]);

    // No more than max_flows.
    let mut tx = Transmitter::new(Config {
        max_flows: 2,
        ..config(4)
    });
    for expected in [
        status::SUCCESS,
        status::SUCCESS,
        status::RESOURCE_UNAVAILABLE,
    ] {
        assert_eq!(
            result(&answer(&mut tx, 0, &request(&[1], 32, TO))),
            expected
        );
    }
    // Replies and junk get nothing.
    let reply = answer(&mut tx, 0, &request(&[1], 32, TO));
    let mut out = [0u8; 64];
    assert_eq!(tx.answer(0, &reply, &mut out), None);
    assert_eq!(tx.answer(0, &[1, 2, 3], &mut out), None);
}

#[test]
fn frames_per_packet_range() {
    let c = config(64);
    assert_eq!(c.frames_per_packet(1), 3..=48);
    assert_eq!(c.frames_per_packet(8), 3..=48);
    // (1472 - 9) / (16 × 3) = 30.
    assert_eq!(c.frames_per_packet(16), 3..=30);
    assert_eq!(c.frames_per_packet(64), 3..=7);
}

#[test]
fn frames_per_packet_range_at_96_khz() {
    let mut c = config(64);
    c.sample_rate = 96_000;
    // Dante Virtual Soundcard at 96 kHz asks for 4 slots of 60 frames.
    assert_eq!(c.frames_per_packet(4), 6..=96);
    // (1472 - 9) / (8 × 3) = 60.
    assert_eq!(c.frames_per_packet(8), 6..=60);
    c.sample_rate = 44_100;
    assert_eq!(c.frames_per_packet(4), 3..=48);
}

#[test]
fn stop_and_remap() {
    let mut tx = Transmitter::new(config(8));
    let reply = answer(&mut tx, 0, &request(&[1, 2], 32, TO));
    let (id, generation) = AllocateReply::parse(&reply).unwrap().handle.unwrap();
    tx.take_changes();
    let mut buf = [0u8; 64];

    let n = RemapRequest::encode(&mut buf, 2, id, generation, &[5, 6]).unwrap();
    let reply = answer(&mut tx, 0, &buf[..n]);
    assert_eq!(
        RemapReply::parse(&reply).unwrap().handle,
        Some((id, generation))
    );
    assert_eq!(tx.flows()[0].slots, [5, 6]);
    let n = RemapRequest::encode(&mut buf, 3, id, generation, &[5]).unwrap();
    assert_eq!(
        result(&answer(&mut tx, 0, &buf[..n])),
        status::SLOT_COUNT_MISMATCH
    );
    let n = RemapRequest::encode(&mut buf, 3, id, generation, &[0, 0]).unwrap();
    assert_eq!(result(&answer(&mut tx, 0, &buf[..n])), status::NO_CHANNEL);

    let n = StopRequest::encode(&mut buf, 4, id, generation + 1).unwrap();
    assert_eq!(
        result(&answer(&mut tx, 0, &buf[..n])),
        status::STALE_GENERATION
    );
    let n = StopRequest::encode(&mut buf, 4, id + 1, generation).unwrap();
    assert_eq!(result(&answer(&mut tx, 0, &buf[..n])), status::UNKNOWN_FLOW);
    let n = StopRequest::encode(&mut buf, 5, id, generation).unwrap();
    let reply = answer(&mut tx, 0, &buf[..n]);
    assert_eq!((result(&reply), reply.len()), (status::SUCCESS, 10));
    assert!(tx.flows().is_empty());
    assert_eq!(
        tx.take_changes(),
        [Change::Remapped(id), Change::Removed(id)]
    );

    // Virgil's own remap names its own handle: unknown here.
    let remap = udp_payloads(FLOWS_64CH, flow::PORT)
        .into_iter()
        .find(|p| p.len() == 34)
        .unwrap();
    assert_eq!(result(&answer(&mut tx, 0, remap)), status::UNKNOWN_FLOW);
}

#[test]
fn keepalives() {
    let mut tx = Transmitter::new(config(2));
    answer(&mut tx, 1_000, &request(&[1], 32, TO));
    let other = Endpoint::ipv4([10, 77, 0, 3], 40_000);
    answer(&mut tx, 1_000, &request(&[2], 32, other));
    tx.take_changes();
    assert_eq!(tx.next_timeout(), Some(6_000));

    // Keepalives from the destination only: Virgil's, netaudio's, empty.
    assert!(tx.heard(5_000, TO.address, TO.port, VIRGIL));
    assert!(!tx.heard(5_000, TO.address, TO.port + 1, VIRGIL));
    assert!(!tx.heard(5_000, TO.address, TO.port, b"hello"));
    tx.expire(5_999);
    assert_eq!(tx.flows().len(), 2);
    tx.expire(6_000);
    assert_eq!(tx.flows().len(), 1);
    assert_eq!(tx.take_changes(), [Change::Removed(2)]);
    assert!(tx.heard(6_500, TO.address, TO.port, media::KEEPALIVE));
    assert!(tx.heard(6_900, TO.address, TO.port, &[]));
    assert_eq!(tx.next_timeout(), Some(8_900));
    tx.expire(8_900);
    assert!(tx.flows().is_empty());
}

const VIRGIL: &[u8] = media::VIRGIL_KEEPALIVE;

#[test]
fn virgils_keepalive_is_one() {
    let keepalives: Vec<&[u8]> = udp_payloads(MEDIA_2CH, 51_451)
        .into_iter()
        .filter(|p| p.len() == 2)
        .collect();
    assert!(keepalives.len() >= 10);
    assert!(keepalives.iter().all(|k| media::is_keepalive(k)));
}

#[test]
fn damaged_requests() {
    let packets = [
        request(&[1, 2], 32, TO),
        virgil_requests(FLOWS_64CH)[0].to_vec(),
    ];
    for packet in &packets {
        torture(packet, |p| {
            let mut tx = Transmitter::new(config(64));
            let mut out = [0u8; 64];
            if let Some(n) = tx.answer(0, p, &mut out) {
                assert!(n >= 10);
            }
        });
    }
}

#[test]
fn multicast_flows_share_the_table() {
    let group = Endpoint::ipv4([239, 255, 184, 224], 4321);
    let mut tx = Transmitter::new(config(8));
    assert!(tx.add_multicast(32, group, &[1, 2], 16, "32_0"));
    assert_eq!(tx.take_changes(), [Change::Added(32)]);
    let flow = &tx.flows()[0];
    assert!(flow.is_multicast());
    assert_eq!((flow.destination, flow.frames_per_packet), (group, 16));
    assert_eq!(flow.receiver, "");
    // Refused: the id is taken, not a group, too many slots, no such channel.
    assert!(!tx.add_multicast(32, group, &[1], 16, "x"));
    assert!(!tx.add_multicast(31, TO, &[1], 16, "x"));
    assert!(!tx.add_multicast(31, group, &[1; 65], 16, "x"));
    assert!(!tx.add_multicast(31, group, &[9], 16, "x"));
    assert!(!tx.add_multicast(31, group, &[1], 0, "x"));
    assert!(tx.take_changes().is_empty());

    // A unicast flow takes another id; keepalives and expiry leave the
    // multicast flow alone, and its receiver cannot stop it.
    let reply = answer(&mut tx, 0, &request(&[3], 32, TO));
    let (id, generation) = AllocateReply::parse(&reply).unwrap().handle.unwrap();
    assert_eq!(id, 1);
    assert_eq!(tx.next_timeout(), Some(KEEPALIVE_GRACE));
    let mut buf = [0u8; 64];
    let n = StopRequest::encode(&mut buf, 2, 32, tx.flows()[0].generation).unwrap();
    assert_eq!(result(&answer(&mut tx, 0, &buf[..n])), status::UNKNOWN_FLOW);
    tx.expire(KEEPALIVE_GRACE * 10);
    assert_eq!(tx.flows().len(), 1);
    assert!(tx.flows()[0].is_multicast());
    assert_eq!(tx.next_timeout(), None);
    let _ = generation;

    assert!(!tx.remove_multicast(1));
    assert!(tx.remove_multicast(32));
    assert!(tx.flows().is_empty());
}
