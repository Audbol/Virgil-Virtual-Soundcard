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
        multicast_port: 4321,
        multicast_groups: 2,
    }
}

fn at(address: [u8; 4], channel: u16) -> Option<Location> {
    Some(Location {
        address,
        port: 4455,
        channel,
        frames_per_packet: None,
        sample_rate: None,
        multicast: None,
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

fn rated(address: [u8; 4], channel: u16, rate: u32) -> Option<Location> {
    at(address, channel).map(|l| Location {
        sample_rate: Some(rate),
        ..l
    })
}

/// A Dante receiver does not ask for a channel whose chan TXT says another
/// rate; a Dante transmitter refuses a request at another rate with 0x03F0
/// (`docs/protocol-facts.md` section 4, "A flow at another sample rate").
#[test]
fn a_channel_at_another_rate_is_not_asked_for() {
    let mut tx = transmitter(4, 4);
    let mut rx = Receiver::new(config(4, &[5000, 5001]));
    rx.set_route(1, Some(("01", "vd-b")));
    rx.set_route(2, Some(("02", "vd-b")));
    rx.set_route(3, Some(("01", "vd-c")));
    rx.locate("01", "vd-b", rated(B, 1, 48_000));
    rx.locate("02", "vd-b", rated(B, 2, 48_000));
    rx.locate("01", "vd-c", rated(C, 1, 96_000));
    let t = settle(&mut rx, 0);
    let requests = sent(&mut rx);
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].0, B);
    assert_eq!(rx.status(3), subscription::CHANNEL_FORMAT);
    assert_eq!(rx.status(1), subscription::IN_PROGRESS);
    let mut out = [0u8; 64];
    let n = tx.answer(0, &requests[0].2, &mut out).unwrap();
    assert!(rx.on_reply(t, B, &out[..n]));
    assert_eq!(rx.status(2), subscription::DYNAMIC);

    // vd-c comes to our rate: asked for.
    rx.locate("01", "vd-c", rated(C, 1, 48_000));
    let t = settle(&mut rx, t + 1);
    let requests = sent(&mut rx);
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].0, C);
    assert_eq!(rx.status(3), subscription::IN_PROGRESS);

    // vd-b moves to 96 kHz under a running flow: stopped, not asked again.
    rx.locate("01", "vd-b", rated(B, 1, 96_000));
    rx.locate("02", "vd-b", rated(B, 2, 96_000));
    settle(&mut rx, t + 1);
    let requests = sent(&mut rx);
    assert_eq!(requests.len(), 1);
    let n = tx.answer(1, &requests[0].2, &mut out).unwrap();
    assert_eq!(parse_header(&out[..n]).unwrap().status, status::SUCCESS);
    assert!(tx.flows().is_empty());
    assert!(rx.flows().iter().all(|f| f.address == C));
    assert_eq!(rx.status(1), subscription::CHANNEL_FORMAT);
    assert_eq!(rx.status(2), subscription::CHANNEL_FORMAT);

    // A transmitter that says no rate is asked; ours refuses another rate
    // with 0x0301, as AVIO-DAI2 does.
    let mut rx = Receiver::new(Config {
        sample_rate: 96_000,
        ..config(1, &[5000])
    });
    rx.set_route(1, Some(("01", "vd-b")));
    rx.locate("01", "vd-b", at(B, 1));
    let t = settle(&mut rx, 0);
    let request = sent(&mut rx).remove(0).2;
    let n = tx.answer(2, &request, &mut out).unwrap();
    assert_eq!(parse_header(&out[..n]).unwrap().status, status::NO_CHANNEL);
    assert!(rx.on_reply(t, B, &out[..n]));
    assert_eq!(rx.status(1), subscription::TX_FAIL);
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

#[test]
fn a_flow_that_brings_no_media_is_asked_for_again() {
    let mut tx = transmitter(2, 8);
    let mut rx = Receiver::new(config(2, &[5000]));
    rx.set_route(1, Some(("01", "vd-b")));
    rx.locate("01", "vd-b", at(B, 1));
    let t = settle(&mut rx, 0);
    let first = sent(&mut rx).remove(0).2;
    let mut out = [0u8; 64];
    let n = tx.answer(0, &first, &mut out).unwrap();
    assert!(rx.on_reply(t, B, &out[..n]));
    let old = rx.flows()[0].state;
    rx.take_changed();

    // Media coming: the count moves, nothing is asked.
    rx.note_media(5000, 7, t);
    rx.note_media(5000, 7, t + MEDIA_TIMEOUT - 1);
    rx.note_media(5000, 900, t + MEDIA_TIMEOUT + 100);
    rx.note_media(5000, 900, t + 2 * MEDIA_TIMEOUT + 99);
    // Another port, or a total that moves, says nothing about this flow.
    rx.note_media(5001, 0, t);
    rx.note_media(5001, 0, t + 3 * MEDIA_TIMEOUT);
    rx.poll(t + 2 * MEDIA_TIMEOUT + 99);
    assert!(sent(&mut rx).is_empty());
    assert!(!rx.take_changed());
    assert_eq!(rx.status(1), subscription::DYNAMIC);

    // MEDIA_TIMEOUT with none (the transmitter restarted and forgot the
    // flow): asked for again, the same flow on the same port, and no stop
    // of the old handle.
    let now = t + 2 * MEDIA_TIMEOUT + 100;
    rx.note_media(5000, 900, now);
    let again = sent(&mut rx);
    assert_eq!(again.len(), 1);
    let request = AllocateRequest::parse(&again[0].2).unwrap();
    assert_eq!(request.slots().collect::<Vec<_>>(), [1]);
    assert_eq!(request.endpoints().next().unwrap().port, 5000);
    assert_eq!(rx.status(1), subscription::IN_PROGRESS);
    assert!(rx.take_changed());
    // While asking, reports change nothing; the reply runs it again.
    rx.note_media(5000, 900, now + MEDIA_TIMEOUT);
    assert!(sent(&mut rx).is_empty());
    // The restarted transmitter gave its first handle to another flow.
    let mut restarted = transmitter(2, 8);
    restarted.answer(0, &first, &mut out).unwrap();
    let n = restarted.answer(0, &again[0].2, &mut out).unwrap();
    assert!(rx.on_reply(now + 1, B, &out[..n]));
    assert_eq!(rx.status(1), subscription::DYNAMIC);
    assert_ne!(rx.flows()[0].state, old);
    assert_eq!(rx.flows().len(), 1);

    // The running flow's clock starts again at its reply: the total it
    // had before is no reason to ask at once.
    rx.note_media(5000, 900, now + MEDIA_TIMEOUT + 2);
    assert!(sent(&mut rx).is_empty());
    rx.note_media(5000, 901, now + MEDIA_TIMEOUT + 3);
    rx.note_media(5000, 901, now + 2 * MEDIA_TIMEOUT + 2);
    assert!(sent(&mut rx).is_empty());
    rx.note_media(5000, 901, now + 2 * MEDIA_TIMEOUT + 3);
    assert_eq!(sent(&mut rx).len(), 1);
}

#[test]
fn multicast_flows_are_not_asked_for_again() {
    let mut rx = Receiver::new(config(2, &[5000]));
    rx.set_route(1, Some(("01", "vd-b")));
    rx.locate("01", "vd-b", in_flow(1, 3, 1, 2, [239, 255, 0, 3]));
    settle(&mut rx, 0);
    assert!(sent(&mut rx).is_empty());
    assert_eq!(rx.flows()[0].state, State::Joined);
    let port = rx.flows()[0].port;
    rx.note_media(port, 0, 1_000);
    rx.note_media(port, 0, 1_000 + 10 * MEDIA_TIMEOUT);
    assert!(sent(&mut rx).is_empty());
    assert_eq!(rx.status(1), subscription::STATIC);
}

fn avio(frames_per_packet: Option<u16>) -> Option<Location> {
    Some(Location {
        address: B,
        port: 4455,
        channel: 1,
        frames_per_packet,
        sample_rate: None,
        multicast: None,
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

/// Channel `channel` of an AVIO at B in slot `slot` of its multicast flow
/// `flow` of `slots` slots to `group`, as AVIOAI2-61b6ac's flow 2
/// (`docs/protocol-facts.md` section 2).
fn in_flow(channel: u16, flow: u16, slot: u16, slots: u16, group: [u8; 4]) -> Option<Location> {
    Some(Location {
        address: B,
        port: 4455,
        channel,
        frames_per_packet: Some(16),
        sample_rate: Some(48_000),
        multicast: Some(Multicast {
            flow,
            slot,
            slots,
            group,
            port: 4321,
            frames_per_packet: 16,
            sample_rate: 48_000,
            bits: 24,
        }),
    })
}

#[test]
fn channels_in_a_multicast_flow_join_it() {
    let g = [239, 255, 178, 144];
    let mut rx = Receiver::new(config(4, &[5000, 5001]));
    rx.set_route(1, Some(("CH2", "avio")));
    rx.set_route(3, Some(("CH1", "avio")));
    rx.locate("CH1", "avio", in_flow(1, 2, 1, 2, g));
    rx.locate("CH2", "avio", in_flow(2, 2, 2, 2, g));
    settle(&mut rx, 0);
    // No request: the flow is joined, each channel in its slot.
    assert!(sent(&mut rx).is_empty());
    assert!(rx.take_changed());
    let flow = &rx.flows()[0];
    assert_eq!(rx.flows().len(), 1);
    assert_eq!(
        (flow.group, flow.port, flow.state),
        (Some(g), 4321, State::Joined)
    );
    assert_eq!(
        (flow.slots.as_slice(), flow.rx.as_slice()),
        (&[1, 2][..], &[3, 1][..])
    );
    assert_eq!(flow.frames_per_packet, 16);
    assert_eq!(rx.status(1), subscription::STATIC);
    assert_eq!(rx.status(3), subscription::STATIC);
    assert_eq!(
        subscription::describe(subscription::STATIC, 0).label,
        "Subscribed (multicast)"
    );
    assert_eq!(rx.next_timeout(), None);

    // A second receive channel from the same channel: unicast for that one.
    rx.set_route(4, Some(("CH1", "avio")));
    let t = settle(&mut rx, 1_000);
    let requests = sent(&mut rx);
    assert_eq!(requests.len(), 1);
    let request = AllocateRequest::parse(&requests[0].2).unwrap();
    assert_eq!(request.slots().collect::<Vec<_>>(), [1]);
    assert_eq!(rx.status(4), subscription::IN_PROGRESS);
    assert_eq!(rx.status(3), subscription::STATIC);

    // Routes removed: the flow goes, with nothing to send.
    rx.set_route(1, None);
    rx.set_route(3, None);
    rx.set_route(4, None);
    settle(&mut rx, t + 1);
    assert!(rx.flows().is_empty());
    assert!(sent(&mut rx).is_empty());
}

#[test]
fn a_unicast_flow_moves_to_a_new_multicast_flow_and_back() {
    // As AVIOAO2 did with vd-virgil's flow 64 (check 7m).
    let g = [239, 255, 19, 68];
    let mut rx = Receiver::new(config(2, &[5000]));
    rx.set_route(1, Some(("01", "vd-b")));
    rx.locate("01", "vd-b", at(B, 1));
    let t = settle(&mut rx, 0);
    let ask = sent(&mut rx).remove(0).2;
    let mut tx = transmitter(2, 4);
    let mut out = [0u8; 64];
    let n = tx.answer(0, &ask, &mut out).unwrap();
    assert!(rx.on_reply(t, B, &out[..n]));
    assert_eq!(rx.status(1), subscription::DYNAMIC);

    // The channel's chan TXT gains b.64=1 and the bund is found: the
    // unicast flow is stopped and the multicast flow joined.
    let mut moved = at(B, 1).unwrap();
    moved.multicast = in_flow(1, 64, 1, 2, g).unwrap().multicast;
    rx.locate("01", "vd-b", Some(moved));
    let t = settle(&mut rx, t + 100);
    let stops = sent(&mut rx);
    assert_eq!(stops.len(), 1);
    assert_eq!(&stops[0].2[6..8], [0x01, 0x01], "a 0x0101 stop");
    assert_eq!(rx.flows()[0].group, Some(g));
    assert_eq!(rx.flows()[0].rx, [1, 0]);
    assert_eq!(rx.status(1), subscription::STATIC);

    // The flow is deleted: asked for by unicast again, at once.
    rx.locate("01", "vd-b", at(B, 1));
    assert!(rx.next_timeout().is_some_and(|at| at <= t), "due now");
    rx.poll(t + 100);
    let asks = sent(&mut rx);
    assert_eq!(asks.len(), 1);
    assert_eq!(&asks[0].2[6..8], [0x01, 0x00], "a 0x0100 request");
    assert_eq!(rx.flows()[0].group, None);
    assert_eq!(rx.status(1), subscription::IN_PROGRESS);
}

#[test]
fn multicast_flows_this_device_cannot_take_are_asked_for_by_unicast() {
    let g = |d| [239, 255, 0, d];
    let unicast = |rx: &mut Receiver| {
        settle(rx, 0);
        let groups = rx.flows().iter().filter(|f| f.group.is_some()).count();
        (groups, sent(rx).len())
    };
    let one = |m: fn(&mut Multicast)| {
        let mut rx = Receiver::new(config(1, &[5000]));
        rx.set_route(1, Some(("CH1", "avio")));
        let mut l = in_flow(1, 2, 1, 1, g(1)).unwrap();
        m(l.multicast.as_mut().unwrap());
        rx.locate("CH1", "avio", Some(l));
        unicast(&mut rx)
    };
    assert_eq!(one(|_| {}), (1, 0));
    assert_eq!(one(|m| m.port = 4322), (0, 1), "another port");
    assert_eq!(one(|m| m.sample_rate = 96_000), (0, 1), "another rate");
    assert_eq!(one(|m| m.bits = 16), (0, 1), "another width");
    assert_eq!(one(|m| m.slot = 2), (0, 1), "a slot past nchan");
    assert_eq!(one(|m| m.slot = 0), (0, 1), "slot 0");
    assert_eq!(one(|m| m.group = [10, 0, 0, 1]), (0, 1), "not a group");
    assert_eq!(one(|m| m.frames_per_packet = 0), (0, 1), "no frames");
    assert_eq!(
        one(|m| m.frames_per_packet = 491),
        (0, 1),
        "too big a packet"
    );
    assert_eq!(one(|m| m.frames_per_packet = 487), (1, 0));

    // Two groups at most (the config); the third flow's channel is unicast.
    let mut rx = Receiver::new(config(3, &[5000]));
    for (n, name) in [(1, "CH1"), (2, "CH2"), (3, "CH3")] {
        rx.set_route(n, Some((name, "avio")));
        rx.locate(name, "avio", in_flow(n, n, 1, 1, g(n as u8)));
    }
    assert_eq!(unicast(&mut rx), (2, 1));
    assert_eq!(rx.status(3), subscription::IN_PROGRESS);

    // None when the caller has no sockets for groups.
    let mut c = config(1, &[5000]);
    c.multicast_groups = 0;
    let mut rx = Receiver::new(c);
    rx.set_route(1, Some(("CH1", "avio")));
    rx.locate("CH1", "avio", in_flow(1, 2, 1, 1, g(1)));
    assert_eq!(unicast(&mut rx), (0, 1));
}

/// Replies to `request` with result `code` only, as a refusing transmitter
/// does.
fn refuse(request: &[u8], code: u16) -> Vec<u8> {
    let mut out = [0u8; 16];
    let n = flow::encode_status(&mut out, &parse_header(request).unwrap(), code).unwrap();
    out[..n].to_vec()
}

#[test]
fn a_refusal_is_reported_once_per_code() {
    let mut rx = Receiver::new(config(2, &[5000]));
    rx.set_route(1, Some(("Left", "Elite1")));
    rx.set_route(2, Some(("Right", "Elite1")));
    rx.locate("Left", "Elite1", at(B, 43265));
    rx.locate("Right", "Elite1", at(B, 43266));
    let mut t = settle(&mut rx, 0);
    let ask = sent(&mut rx).remove(0).2;
    assert_eq!(rx.pop_refusal(), None);

    // Dante Via's access control: 0x0060, as an Audinate receiver shows.
    assert!(rx.on_reply(t, B, &refuse(&ask, status::ACCESS_DENIED)));
    assert_eq!(rx.status(1), subscription::TX_ACCESS_CONTROL_DENIED);
    assert_eq!(rx.status(2), subscription::TX_ACCESS_CONTROL_DENIED);
    assert_eq!(
        rx.pop_refusal(),
        Some(Refusal {
            device: "Elite1".into(),
            address: B,
            rx: alloc::vec![1, 2],
            code: status::ACCESS_DENIED,
        })
    );
    assert_eq!(rx.pop_refusal(), None);

    // Refused the same way again after RETRY: not reported again.
    t += RETRY;
    rx.poll(t);
    let again = sent(&mut rx).remove(0).2;
    assert!(rx.on_reply(t, B, &refuse(&again, status::ACCESS_DENIED)));
    assert_eq!(rx.pop_refusal(), None);

    // Another code is: any other refusal shows TX_FAIL.
    t += RETRY;
    rx.poll(t);
    let again = sent(&mut rx).remove(0).2;
    assert!(rx.on_reply(t, B, &refuse(&again, status::RESOURCE_UNAVAILABLE)));
    assert_eq!(rx.status(1), subscription::TX_FAIL);
    assert_eq!(
        rx.pop_refusal().map(|r| r.code),
        Some(status::RESOURCE_UNAVAILABLE)
    );

    // Set up at last; a later refusal is new again.
    t += RETRY;
    rx.poll(t);
    let again = sent(&mut rx).remove(0).2;
    let request = AllocateRequest::parse(&again).unwrap();
    assert_eq!(request.slots().collect::<Vec<_>>(), [43265, 43266]);
    assert_eq!(
        subscription::refused(status::NO_CHANNEL),
        subscription::TX_FAIL
    );
    assert_eq!(rx.flows()[0].refused, Some(status::RESOURCE_UNAVAILABLE));
    let mut ok = [0u8; 64];
    let n = flow::encode_allocate_reply(
        &mut ok,
        &parse_header(&again).unwrap(),
        status::SUCCESS,
        1,
        7,
        &[1],
    )
    .unwrap();
    assert!(rx.on_reply(t, B, &ok[..n]));
    assert_eq!(rx.status(1), subscription::DYNAMIC);
    assert_eq!(rx.flows()[0].refused, None);
}

/// At most REFUSALS wait; the oldest go first.
#[test]
fn refusals_not_taken_are_bounded() {
    let mut rx = Receiver::new(config(1, &[5000]));
    rx.set_route(1, Some(("01", "vd-b")));
    rx.locate("01", "vd-b", at(B, 1));
    let mut t = settle(&mut rx, 0);
    for code in 0..REFUSALS as u16 + 3 {
        let ask = sent(&mut rx).remove(0).2;
        assert!(rx.on_reply(t, B, &refuse(&ask, 0x0400 + code)));
        t += RETRY;
        rx.poll(t);
    }
    let codes: Vec<u16> = core::iter::from_fn(|| rx.pop_refusal())
        .map(|r| r.code)
        .collect();
    assert_eq!(codes.len(), REFUSALS);
    assert_eq!(codes[0], 0x0403);
}
