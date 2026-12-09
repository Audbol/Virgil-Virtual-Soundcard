use super::*;
use crate::flow::{parse_header, status, AllocateRequest};
use crate::transmit::{self, Transmitter};

const B: [u8; 4] = [10, 77, 0, 2];
const C: [u8; 4] = [10, 77, 0, 3];

fn config(channels: u16, ports: &[u16]) -> Config {
    Config {
        channels,
        host_name: "vd-a".into(),
        address: [10, 77, 0, 1],
        sample_rate: 48_000,
        encoding: Encoding::Pcm24,
        frames_per_packet: 32,
        slots: 8,
        ports: ports.to_vec(),
    }
}

fn at(address: [u8; 4], channel: u16) -> Option<Location> {
    Some(Location {
        address,
        port: 4455,
        channel,
        frames_per_packet: None,
    })
}

fn sent(rx: &mut Receiver) -> Vec<([u8; 4], u16, Vec<u8>)> {
    core::iter::from_fn(|| rx.pop_transmit()).collect()
}

/// Polls at `now`, then once the routes have settled; returns that time.
fn settle(rx: &mut Receiver, now: u64) -> u64 {
    rx.poll(now);
    rx.poll(now + SETTLE);
    now + SETTLE
}

fn transmitter(channels: u16, max_flows: u16) -> Transmitter {
    Transmitter::new(transmit::Config {
        channels,
        sample_rate: 48_000,
        encoding: Encoding::Pcm24,
        max_flows,
        max_slots: 8,
    })
}

#[test]
fn routes_become_flows() {
    let mut rx = Receiver::new(config(4, &[5000, 5001]));
    rx.set_route(1, Some(("01", "vd-b")));
    rx.set_route(2, Some(("02", "VD-B")));
    rx.set_route(3, Some(("01", "vd-c")));
    settle(&mut rx, 0);
    assert!(sent(&mut rx).is_empty());
    assert_eq!(rx.status(1), subscription::UNRESOLVED);
    assert_eq!(rx.status(4), subscription::NONE);
    assert_eq!(
        rx.unresolved(),
        [
            ("01".into(), "vd-b".into()),
            ("02".into(), "VD-B".into()),
            ("01".into(), "vd-c".into())
        ]
    );

    rx.locate("01", "vd-b", at(B, 1));
    rx.locate("02", "vd-b", at(B, 2));
    rx.locate("01", "vd-c", at(C, 5));
    // Nothing until the routes have been still for SETTLE.
    rx.poll(1_000);
    assert_eq!(rx.next_timeout(), Some(1_000 + SETTLE));
    rx.poll(1_000 + SETTLE - 1);
    assert!(sent(&mut rx).is_empty());
    rx.poll(1_000 + SETTLE);
    assert!(rx.unresolved().is_empty());
    let requests = sent(&mut rx);
    assert_eq!(requests.len(), 2);
    let (address, port, ref bytes) = requests[0];
    assert_eq!((address, port), (B, 4455));
    let request = AllocateRequest::parse(bytes).unwrap();
    assert_eq!(request.slots().collect::<Vec<_>>(), [1, 2]);
    assert_eq!((request.host_name, request.flow_name), ("vd-a", "1_0"));
    assert_eq!((request.sample_rate, request.bits), (48_000, 24));
    assert_eq!(request.frames_per_packet, 32);
    assert_eq!(
        request.endpoints().collect::<Vec<_>>(),
        [Endpoint::ipv4([10, 77, 0, 1], 5000)]
    );
    let request = AllocateRequest::parse(&requests[1].2).unwrap();
    assert_eq!(request.slots().collect::<Vec<_>>(), [5]);
    assert_eq!(request.flow_name, "2_0");
    assert_eq!(rx.flows()[1].rx, [3]);
    assert_eq!(rx.status(3), subscription::IN_PROGRESS);
    assert!(rx.take_changed());
}

#[test]
fn replies_retries_and_refusals() {
    let mut rx = Receiver::new(config(2, &[5000]));
    rx.set_route(1, Some(("01", "vd-b")));
    rx.locate("01", "vd-b", at(B, 1));
    let t = settle(&mut rx, 0);
    let first = sent(&mut rx).remove(0).2;

    // Unanswered: asked three times, a second apart, then later again.
    assert_eq!(rx.next_timeout(), Some(t + REPLY_TIMEOUT));
    rx.poll(t + 999);
    assert!(sent(&mut rx).is_empty());
    rx.poll(t + 1_000);
    rx.poll(t + 2_000);
    assert_eq!(sent(&mut rx).len(), 2);
    rx.poll(t + 3_000);
    assert!(sent(&mut rx).is_empty());
    assert_eq!(rx.status(1), subscription::NO_CONNECTION);
    assert_eq!(rx.next_timeout(), Some(t + 3_000 + RETRY));
    rx.poll(t + 3_000 + RETRY);
    let again = sent(&mut rx).remove(0).2;
    assert_eq!(rx.status(1), subscription::IN_PROGRESS);

    // A reply to an old request is not ours any more.
    let mut tx = transmitter(2, 1);
    let mut out = [0u8; 64];
    let n = tx.answer(0, &first, &mut out).unwrap();
    assert!(!rx.on_reply(18_000, B, &out[..n]));
    // A refusal: asked again after RETRY.
    let n = tx.answer(0, &again, &mut out).unwrap();
    assert_eq!(
        parse_header(&out[..n]).unwrap().status,
        status::RESOURCE_UNAVAILABLE
    );
    assert!(rx.on_reply(18_000, B, &out[..n]));
    assert_eq!(rx.status(1), subscription::TX_FAIL);
    assert_eq!(rx.next_timeout(), Some(18_000 + RETRY));
}

#[test]
fn our_transmitter_accepts_our_requests() {
    let mut tx = transmitter(16, 8);
    let mut rx = Receiver::new(config(10, &[5000, 5001, 5002]));
    for n in 1..=10 {
        let channel = format!("{n:02}");
        rx.set_route(n, Some((&channel, "vd-b")));
        rx.locate(&channel, "vd-b", at(B, n + 6));
    }
    settle(&mut rx, 0);
    let mut out = [0u8; 64];
    for (address, port, request) in sent(&mut rx) {
        assert_eq!((address, port), (B, 4455));
        let n = tx.answer(0, &request, &mut out).unwrap();
        assert!(rx.on_reply(1, address, &out[..n]));
    }
    // Ten channels in flows of eight and two.
    let flows = rx.flows();
    assert_eq!(flows.len(), 2);
    assert_eq!(flows[0].slots, (7..=14).collect::<Vec<_>>());
    assert_eq!(flows[1].slots, [15, 16]);
    assert_eq!(flows[1].rx, [9, 10]);
    assert!((1..=10).all(|n| rx.status(n) == subscription::DYNAMIC));
    assert_eq!(tx.flows().len(), 2);
    assert_eq!(
        tx.flows()[0].destination,
        Endpoint::ipv4([10, 77, 0, 1], 5000)
    );
    assert_eq!(tx.flows()[1].destination.port, 5001);
    let State::Running(id, generation) = flows[1].state else {
        panic!("running");
    };
    assert_eq!(
        (id, generation),
        (tx.flows()[1].id, tx.flows()[1].generation)
    );

    // Unrouting channel 10 stops the second flow and asks for a smaller one.
    rx.take_changed();
    rx.set_route(10, None);
    settle(&mut rx, 1_000);
    let requests = sent(&mut rx);
    assert_eq!(requests.len(), 2);
    let n = tx.answer(5, &requests[0].2, &mut out).unwrap();
    assert_eq!(parse_header(&out[..n]).unwrap().status, status::SUCCESS);
    assert_eq!(tx.flows().len(), 1);
    let n = tx.answer(5, &requests[1].2, &mut out).unwrap();
    assert!(rx.on_reply(1_300, B, &out[..n]));
    assert_eq!(rx.flows()[1].slots, [15]);
    // On the next port, not the one just given up.
    assert_eq!(rx.flows()[1].port, 5002);
    assert_eq!(tx.flows()[1].destination.port, 5002);
    assert_eq!(rx.status(10), subscription::NONE);
    assert!(rx.take_changed());

    // Shutdown stops both.
    rx.clear();
    for (_, _, request) in sent(&mut rx) {
        tx.answer(7, &request, &mut out).unwrap();
    }
    assert!(tx.flows().is_empty());
}

#[test]
fn out_of_ports() {
    let mut rx = Receiver::new(config(2, &[5000]));
    rx.set_route(1, Some(("01", "vd-b")));
    rx.set_route(2, Some(("01", "vd-c")));
    rx.locate("01", "vd-b", at(B, 1));
    rx.locate("01", "vd-c", at(C, 1));
    settle(&mut rx, 0);
    assert_eq!(sent(&mut rx).len(), 1);
    assert_eq!(rx.status(1), subscription::IN_PROGRESS);
    assert_eq!(rx.status(2), subscription::NO_RX);

    // vd-b goes away: its flow ends and vd-c gets the port.
    rx.locate("01", "vd-b", None);
    settle(&mut rx, 1_000);
    assert_eq!(rx.status(1), subscription::UNRESOLVED);
    assert_eq!(rx.flows().len(), 1);
    assert_eq!(rx.flows()[0].address, C);
}

#[test]
fn a_flow_given_up_while_asking_is_stopped_when_answered() {
    let mut tx = transmitter(8, 8);
    let mut rx = Receiver::new(config(4, &[5000, 5001]));
    let mut out = [0u8; 64];
    for n in 1..=2 {
        let channel = format!("{n:02}");
        rx.set_route(n, Some((&channel, "vd-b")));
        rx.locate(&channel, "vd-b", at(B, n));
    }
    settle(&mut rx, 0);
    let first = sent(&mut rx).remove(0).2;
    // A third channel before the answer: the flow is planned again.
    rx.set_route(3, Some(("03", "vd-b")));
    rx.locate("03", "vd-b", at(B, 3));
    settle(&mut rx, 100);
    let second = sent(&mut rx);
    assert_eq!(second.len(), 1);
    let request = AllocateRequest::parse(&second[0].2).unwrap();
    assert_eq!(request.slots().collect::<Vec<_>>(), [1, 2, 3]);
    assert_eq!(request.endpoints().next().unwrap().port, 5001);

    // The first request's late answer gets a stop.
    let n = tx.answer(400, &first, &mut out).unwrap();
    let late = out[..n].to_vec();
    assert_eq!(tx.flows().len(), 1);
    assert!(rx.on_reply(400, B, &late));
    let stop = sent(&mut rx);
    assert_eq!(stop.len(), 1);
    let n = tx.answer(401, &stop[0].2, &mut out).unwrap();
    assert_eq!(parse_header(&out[..n]).unwrap().status, status::SUCCESS);
    assert!(tx.flows().is_empty());
    // Only once.
    assert!(!rx.on_reply(402, B, &late));
    assert!(sent(&mut rx).is_empty());

    let n = tx.answer(403, &second[0].2, &mut out).unwrap();
    assert!(rx.on_reply(403, B, &out[..n]));
    assert!((1..=3).all(|n| rx.status(n) == subscription::DYNAMIC));
    assert_eq!(tx.flows()[0].slots, [1, 2, 3]);
}

fn avio(frames_per_packet: Option<u16>) -> Option<Location> {
    Some(Location {
        address: B,
        port: 4455,
        channel: 1,
        frames_per_packet,
    })
}

/// An AVIO advertises `fpp=16,16` and sends 16 frames per packet whatever
/// is asked (`docs/protocol-facts.md` section 4): ask for what is
/// advertised when a flow can carry it, else for the configured number.
#[test]
fn asks_for_the_advertised_frames_per_packet() {
    let asked = |advertised: Option<u16>| {
        let mut rx = Receiver::new(config(1, &[5000]));
        rx.set_route(1, Some(("CH1", "avio")));
        rx.locate("CH1", "avio", avio(advertised));
        settle(&mut rx, 0);
        let requests = sent(&mut rx);
        assert_eq!(requests.len(), 1);
        AllocateRequest::parse(&requests[0].2)
            .unwrap()
            .frames_per_packet
    };
    assert_eq!(asked(Some(16)), 16);
    assert_eq!(asked(Some(3)), 3);
    assert_eq!(asked(Some(48)), 48);
    assert_eq!(asked(None), 32);
    // Below ceil(48 kHz × 62.5 µs) = 3, or above 48: the configured number.
    assert_eq!(asked(Some(2)), 32);
    assert_eq!(asked(Some(0)), 32);
    assert_eq!(asked(Some(49)), 32);
}

/// A transmitter that starts advertising another number has its flow
/// asked for again with it.
#[test]
fn a_new_frames_per_packet_asks_again() {
    let mut rx = Receiver::new(config(1, &[5000, 5001]));
    rx.set_route(1, Some(("CH1", "avio")));
    rx.locate("CH1", "avio", avio(None));
    let now = settle(&mut rx, 0);
    let first = sent(&mut rx);
    assert_eq!(
        AllocateRequest::parse(&first[0].2)
            .unwrap()
            .frames_per_packet,
        32
    );
    rx.locate("CH1", "avio", avio(Some(16)));
    settle(&mut rx, now + 1);
    let asks: Vec<u16> = sent(&mut rx)
        .iter()
        .filter_map(|(_, _, bytes)| AllocateRequest::parse(bytes).ok())
        .map(|request| request.frames_per_packet)
        .collect();
    assert_eq!(asks, [16]);
    assert_eq!(rx.flows().len(), 1);
    assert_eq!(rx.flows()[0].frames_per_packet, 16);
}

#[test]
fn subscription_statuses_are_described_as_netaudio_does() {
    use super::subscription::describe;
    let row = |code, rx| {
        let d = describe(code, rx);
        (d.identifier, d.severity, d.label)
    };
    assert_eq!(row(0x0000, 0), ("NONE", "none", "Not subscribed"));
    assert_eq!(
        row(0x0009, 0x0101),
        ("DYNAMIC", "ok", "Subscribed (unicast)")
    );
    assert_eq!(
        row(0x0008, 0),
        ("IN_PROGRESS", "progress", "Establishing flow")
    );
    assert_eq!(
        row(0x0001, 0x0101),
        ("DYNAMIC", "ok", "Subscribed (unicast)")
    );
    assert_eq!(row(0x0001, 0), ("UNRESOLVED", "error", "Unresolved"));
    assert_eq!(row(0x0001, 0x0100).0, "unknown");
    assert_eq!(
        row(0x0015, 0),
        ("TX_FAIL", "error", "Transmitter setup failed")
    );
    assert_eq!(row(0x0023, 0).1, "warning");
    assert_eq!(row(0x00FF, 0), ("SYSTEM_FAIL", "error", "SYSTEM_FAIL"));
    assert_eq!(
        row(0x0006, 0),
        ("unknown", "warning", "Unknown subscription status")
    );
    assert_eq!(row(0xFFFF, 0xFFFF).0, "unknown");
}
