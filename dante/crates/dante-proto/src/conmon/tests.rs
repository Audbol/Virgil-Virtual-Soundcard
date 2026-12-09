use super::*;
use crate::testutil::{udp_payloads, CONTROL_4CH};

/// Virgil's device id in the capture.
const VIRGIL: [u8; 8] = [0x02, 0xdf, 0xfb, 0x4f, 0xcd, 0x49, 0, 0];

fn virgil_4x4() -> Control {
    Control::new("virgil-b", VIRGIL, 4, 4).unwrap()
}

fn captured(port: u16, protocol: u16) -> Vec<&'static [u8]> {
    udp_payloads(CONTROL_4CH, port)
        .into_iter()
        .filter(|p| p.len() >= 2 && u16::from_be_bytes([p[0], p[1]]) == protocol)
        .collect()
}

#[test]
fn heartbeats_match_virgil() {
    let heartbeats = captured(HEARTBEAT_PORT, HEARTBEAT);
    assert!(heartbeats.len() > 10);
    let control = virgil_4x4();
    for &theirs in &heartbeats {
        let (id, sequence) = parse_heartbeat(theirs).unwrap();
        assert_eq!(id, VIRGIL);
        let mut monitor = Monitor::new(VIRGIL, 0);
        monitor.set_sequence(sequence - 1);
        let ours = monitor.heartbeat(&control).unwrap();
        assert_eq!(ours, theirs, "heartbeat {sequence}");
    }
}

#[test]
fn notices_match_virgil() {
    let notices: Vec<_> = captured(NOTICE_PORT, MANUFACTURER)
        .into_iter()
        .filter(|p| p.len() == 35)
        .collect();
    assert!(notices.len() >= 4);
    for &theirs in &notices {
        let sequence = u16::from_be_bytes([theirs[4], theirs[5]]);
        let mut monitor = Monitor::new(VIRGIL, 0);
        monitor.set_sequence(sequence - 1);
        assert_eq!(monitor.notice(theirs[34]), theirs);
    }
}

#[test]
fn control_address_matches_virgil() {
    let requests = udp_payloads(CONTROL_4CH, CMC_PORT);
    let (request, theirs) = (requests[0], requests[1]);
    let mut out = [0u8; 64];
    let n = answer_monitoring(request, VIRGIL, 0, [10, 77, 0, 2], CONTROL_PORT, &mut out).unwrap();
    assert_eq!(&out[..n], theirs);
    // Other opcodes, responses and junk get no answer.
    let mut other = request.to_vec();
    other[6..8].copy_from_slice(&0x3011u16.to_be_bytes());
    assert_eq!(
        answer_monitoring(&other, VIRGIL, 0, [0; 4], 1, &mut out),
        None
    );
    assert_eq!(
        answer_monitoring(theirs, VIRGIL, 0, [0; 4], 1, &mut out),
        None
    );
    for len in 0..request.len() {
        assert_eq!(
            answer_monitoring(&request[..len], VIRGIL, 0, [0; 4], 1, &mut out),
            None
        );
    }
}

#[test]
fn heartbeats_every_second_and_notices_on_changes() {
    let mut control = Control::new("vd-a", [1; 8], 64, 64).unwrap();
    let mut monitor = Monitor::new([1; 8], 0);
    let mut beats = Vec::new();
    let mut now = 0;
    while now <= 5_000 {
        if monitor.next_timeout().is_some_and(|at| at <= now) {
            monitor.poll(now, &control);
        }
        while let Some((group, packet)) = monitor.pop_transmit() {
            assert_eq!(group, Group::Heartbeat);
            assert_eq!(packet.len(), 480, "a 64 x 64 heartbeat");
            beats.push((now, parse_heartbeat(&packet).unwrap().1));
        }
        now += 10;
    }
    assert_eq!(
        beats.iter().map(|b| b.0).collect::<Vec<_>>(),
        [0, 1000, 2000, 3000, 4000, 5000]
    );
    assert!(beats.windows(2).all(|w| w[1].1 == w[0].1 + 1));

    // Route set, then its status, then a clear; tx renames send nothing.
    let mut buf = [0u8; 128];
    let n = crate::arc::encode_subscribe(
        &mut buf,
        crate::arc::protocol::ARC,
        1,
        &[crate::arc::Route {
            rx_channel: 3,
            source: Some(("01", "b")),
        }],
    )
    .unwrap();
    let mut out = [0u8; crate::arc::MAX_PACKET];
    control.answer(&buf[..n], &mut out).unwrap();
    control.set_rx_status(3, 0x0002);
    let n = crate::arc::encode_clear(&mut buf, crate::arc::protocol::ARC, 2, 3).unwrap();
    control.answer(&buf[..n], &mut out).unwrap();
    let mut rename = |transmit, name| {
        let n =
            crate::arc::encode_rename(&mut buf, crate::arc::protocol::ARC, 3, transmit, 1, name)
                .unwrap();
        control.answer(&buf[..n], &mut out).unwrap();
    };
    rename(true, Some("x"));
    rename(false, Some("y"));
    rename(false, None);
    while let Some(event) = control.pop_event() {
        monitor.on_event(event);
    }
    let kinds: Vec<u8> = core::iter::from_fn(|| monitor.pop_transmit())
        .map(|(group, packet)| {
            assert_eq!(group, Group::Notice);
            packet[34]
        })
        .collect();
    // Routed, status changed, cleared, rx renamed, rx name reset.
    assert_eq!(
        kinds,
        [
            notice::ROUTE,
            notice::STATUS,
            notice::STATUS,
            notice::RX_NAME,
            notice::ROUTE
        ]
    );
}
