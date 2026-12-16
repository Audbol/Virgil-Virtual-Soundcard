use super::*;
use crate::arc::{
    access, encode_clear, encode_header, encode_property_request, encode_range_request,
    encode_rename, encode_set_device_name, encode_set_latency, encode_subscribe, parse_device_info,
    parse_device_name, ChannelCounts, Properties, PropertyDirectory, Route, RxChannelsPage,
    TxChannelsPage, TxNamesPage, MAX_PACKET,
};
use alloc::vec;

const ID: [u8; 8] = [0x02, 0xdf, 0xfb, 0x4f, 0xcd, 0x49, 0, 0];

fn device(tx: u16, rx: u16) -> Control {
    Control::new("vd-a", ID, tx, rx).unwrap()
}

fn request(opcode: u16) -> Vec<u8> {
    let mut buf = vec![0u8; 16];
    let n = encode_header(
        &mut buf,
        Header {
            protocol: protocol::ARC,
            sequence: 7,
            opcode,
            status: status::REQUEST,
        },
    )
    .unwrap();
    buf.truncate(n);
    buf
}

fn ask(c: &mut Control, datagram: &[u8]) -> Option<Vec<u8>> {
    let mut out = vec![0u8; MAX_PACKET];
    let n = c.answer(datagram, &mut out)?;
    out.truncate(n);
    Some(out)
}

/// The first `len` bytes of `packet`, with the length field to match.
fn cut(packet: &[u8], len: usize) -> Vec<u8> {
    let mut short = packet[..len].to_vec();
    short[2..4].copy_from_slice(&(len as u16).to_be_bytes());
    short
}

fn status_of(answer: &[u8]) -> u16 {
    u16::from_be_bytes([answer[8], answer[9]])
}

fn range(opcode: u16, first: u16, last: u16) -> Vec<u8> {
    let mut buf = vec![0u8; 64];
    let n = encode_range_request(&mut buf, protocol::ARC, 9, opcode, &[(first, last)]).unwrap();
    buf.truncate(n);
    buf
}

/// (channel, name, route, status) of one receive record.
type RxRow = (u16, String, Option<(String, String)>, u16);

fn rx_page(c: &mut Control, first: u16) -> Vec<RxRow> {
    let answer = ask(c, &range(opcode::RX_CHANNELS, first, 0)).unwrap();
    let page = RxChannelsPage::parse(&answer).unwrap();
    page.iter()
        .map(|r| {
            let source = r
                .tx_channel
                .zip(r.tx_device)
                .map(|(c, d)| (c.into(), d.into()));
            (r.number, r.name.into(), source, r.subscription_status)
        })
        .collect()
}

#[test]
fn counts_name_and_info() {
    let mut c = device(4, 4);
    let answer = ask(&mut c, &request(opcode::CHANNEL_COUNTS)).unwrap();
    assert_eq!(answer.len(), 44);
    let (header, counts) = ChannelCounts::parse(&answer).unwrap();
    assert_eq!((header.sequence, header.status), (7, status::SUCCESS));
    assert_eq!((counts.tx, counts.rx, counts.tx_flow_slots), (4, 4, 4));
    // Virgil's 4 x 4 answer, byte for byte after the sequence [vcap].
    assert_eq!(
        &answer[8..32],
        &[0, 1, 0, 0x30, 0, 4, 0, 4, 0, 4, 0, 4, 0, 8, 0, 0x40, 0, 0x40, 0, 8, 0, 1, 0, 1]
    );

    let answer = ask(&mut c, &request(opcode::DEVICE_NAME)).unwrap();
    assert_eq!(parse_device_name(&answer).unwrap().1, "vd-a");

    let answer = ask(&mut c, &request(opcode::DEVICE_INFO)).unwrap();
    let (_, info) = parse_device_info(&answer).unwrap();
    assert_eq!(info.model_name, "vd-a");
    assert_eq!(info.display_name, "virgil-dante-02dffb4fcd490000");
    assert_eq!(info.model_code, "virgil-dante");
    assert_eq!(info.port, None);

    let mut longer = request(opcode::DEVICE_NAME);
    longer.extend_from_slice(&[0, 0]);
    longer[3] = 12;
    assert_eq!(status_of(&ask(&mut c, &longer).unwrap()), status::TOO_LONG);
}

#[test]
fn properties_and_latency() {
    let mut c = device(2, 2);
    let mut buf = vec![0u8; 64];
    let ids = [
        property::DEFAULT_FPP,
        property::MIN_FPP,
        property::UNICAST_LATENCY,
        property::CLOCK_DOMAIN,
    ];
    let n = encode_property_request(&mut buf, protocol::ARC, 1, &ids).unwrap();
    let answer = ask(&mut c, &buf[..n]).unwrap();
    let props = Properties::parse(&answer).unwrap();
    assert_eq!(props.word(property::DEFAULT_FPP), Some(32));
    assert_eq!(props.word(property::MIN_FPP), Some(2));
    assert_eq!(props.long(property::UNICAST_LATENCY), Some(4_000_000));
    // An unknown id: a row of 0 and the id.
    assert!(props.rows().any(|row| row == (0, property::CLOCK_DOMAIN)));

    // The bare header, as Dante Controller sends it: Virgil's answer.
    let bare = cut(&buf, arc::HEADER_LEN);
    let answer = ask(&mut c, &bare).unwrap();
    assert_eq!(status_of(&answer), status::SUCCESS);
    assert_eq!(answer.len(), arc::BARE_PROPERTIES_REPLY_LEN);
    assert_eq!(&answer[2..4], &[0, 120]);
    assert!(answer[10..].iter().all(|&b| b == 0));

    // Short and long requests.
    let short = cut(&buf, n - 2);
    assert_eq!(status_of(&ask(&mut c, &short).unwrap()), status::TOO_SHORT);
    let mut long = buf[..n].to_vec();
    long.extend_from_slice(&[0, 0]);
    let long = cut(&long, n + 2);
    assert_eq!(status_of(&ask(&mut c, &long).unwrap()), status::TOO_LONG);

    let n = encode_set_latency(&mut buf, protocol::ARC, 2, 2_000_000).unwrap();
    assert_eq!(status_of(&ask(&mut c, &buf[..n]).unwrap()), status::SUCCESS);
    assert_eq!(c.pop_event(), Some(Event::Latency));
    assert_eq!(c.latency_ns(), 2_000_000);
    let n = encode_property_request(&mut buf, protocol::ARC, 3, &[property::RX_LATENCY]).unwrap();
    let answer = ask(&mut c, &buf[..n]).unwrap();
    assert_eq!(
        Properties::parse(&answer)
            .unwrap()
            .long(property::RX_LATENCY),
        Some(2_000_000)
    );
}

#[test]
fn latency_limits_hold_and_show() {
    let mut c = device(2, 2);
    let mut buf = vec![0u8; 64];
    // Without limits any latency is taken; the directory lists no range.
    let n = encode_set_latency(&mut buf, protocol::ARC, 2, 300_000_000).unwrap();
    assert_eq!(status_of(&ask(&mut c, &buf[..n]).unwrap()), status::SUCCESS);
    assert_eq!(c.pop_event(), Some(Event::Latency));
    let answer = ask(&mut c, &request(opcode::PROPERTY_DIRECTORY)).unwrap();
    let dir = PropertyDirectory::parse(&answer).unwrap();
    assert_eq!(dir.access(property::UNICAST_LATENCY), Some(access::SET));
    assert_eq!(dir.access(property::MIN_LATENCY), None);

    c.latency_limits = Some(LatencyLimits {
        min_ns: 500_000,
        max_ns: 200_000_000,
    });
    // The range shows in the properties and in the directory, read only;
    // the latencies are settable (Dante Controller's menu needs all three).
    let ids = [
        property::MIN_LATENCY,
        property::MAX_LATENCY,
        property::DEFAULT_LATENCY,
    ];
    let n = encode_property_request(&mut buf, protocol::ARC, 3, &ids).unwrap();
    let answer = ask(&mut c, &buf[..n]).unwrap();
    let props = Properties::parse(&answer).unwrap();
    assert_eq!(props.long(property::MIN_LATENCY), Some(500_000));
    assert_eq!(props.long(property::MAX_LATENCY), Some(200_000_000));
    assert!(props
        .rows()
        .any(|row| row == (0, property::DEFAULT_LATENCY)));
    let answer = ask(&mut c, &request(opcode::PROPERTY_DIRECTORY)).unwrap();
    let dir = PropertyDirectory::parse(&answer).unwrap();
    for (id, word) in [
        (property::UNICAST_LATENCY, access::SET),
        (property::RX_LATENCY, access::SET),
        (property::MIN_LATENCY, access::READ),
        (property::MAX_LATENCY, access::READ),
        (property::RX_FPP, access::READ),
    ] {
        assert_eq!(dir.access(id), Some(word), "{id:#06x}");
    }
    for (ns, status) in [
        (499_999, REFUSED),
        (200_000_001, REFUSED),
        (500_000, status::SUCCESS),
        (200_000_000, status::SUCCESS),
    ] {
        let n = encode_set_latency(&mut buf, protocol::ARC, 4, ns).unwrap();
        assert_eq!(status_of(&ask(&mut c, &buf[..n]).unwrap()), status, "{ns}");
    }
    assert_eq!(c.latency_ns(), 200_000_000);
    assert_eq!(c.rx_latency_ns, 200_000_000);
}

#[test]
fn renames_show_in_pages() {
    let mut c = device(4, 4);
    let mut buf = vec![0u8; 64];
    let n = encode_rename(&mut buf, protocol::ARC, 1, true, 1, Some("Kick In")).unwrap();
    let answer = ask(&mut c, &buf[..n]).unwrap();
    assert_eq!((answer.len(), status_of(&answer)), (12, status::SUCCESS));
    assert_eq!(c.pop_event(), Some(Event::TxName(1)));
    let n = encode_rename(&mut buf, protocol::ARC, 2, false, 2, Some("Vox")).unwrap();
    let answer = ask(&mut c, &buf[..n]).unwrap();
    assert_eq!((answer.len(), status_of(&answer)), (10, status::SUCCESS));
    assert_eq!(c.pop_event(), Some(Event::RxName(2)));

    let answer = ask(&mut c, &range(opcode::TX_NAMES, 1, 4)).unwrap();
    let names: Vec<(u16, &str)> = TxNamesPage::parse(&answer).unwrap().iter().collect();
    assert_eq!(names, [(1, "Kick In"), (2, "02"), (3, "03"), (4, "04")]);
    // Virgil writes the channel number at offset 0 of each record too.
    assert_eq!(&answer[12..14], &[0, 1]);
    // 0x2000 keeps the default names.
    let answer = ask(&mut c, &range(opcode::TX_CHANNELS, 1, 0)).unwrap();
    let page = TxChannelsPage::parse(&answer).unwrap();
    assert_eq!(page.get(0).unwrap().name, Some("01"));
    assert_eq!(page.get(0).unwrap().flags, TX_FLAGS);
    assert_eq!(rx_page(&mut c, 1)[1].1, "Vox");

    // Reset to the default (no name), refused names, unknown channels.
    let n = encode_rename(&mut buf, protocol::ARC, 3, true, 1, None).unwrap();
    assert_eq!(status_of(&ask(&mut c, &buf[..n]).unwrap()), status::SUCCESS);
    assert_eq!(c.tx()[0].name, "01");
    assert_eq!(c.pop_event(), Some(Event::TxName(1)));
    let n = encode_rename(&mut buf, protocol::ARC, 3, false, 2, None).unwrap();
    assert_eq!(status_of(&ask(&mut c, &buf[..n]).unwrap()), status::SUCCESS);
    assert_eq!(c.pop_event(), Some(Event::RxNameReset(2)));
    // Already the default: no change, no event.
    assert_eq!(status_of(&ask(&mut c, &buf[..n]).unwrap()), status::SUCCESS);
    let n = encode_rename(&mut buf, protocol::ARC, 4, true, 9, Some("x")).unwrap();
    assert_eq!(status_of(&ask(&mut c, &buf[..n]).unwrap()), REFUSED);
    let long = "x".repeat(32);
    let n = encode_rename(&mut buf, protocol::ARC, 5, false, 1, Some(&long)).unwrap();
    assert_eq!(status_of(&ask(&mut c, &buf[..n]).unwrap()), REFUSED);
    assert_eq!(c.pop_event(), None);
}

#[test]
fn subscribe_and_clear() {
    let mut c = device(2, 4);
    let mut buf = vec![0u8; 128];
    let routes = [
        Route {
            rx_channel: 1,
            source: Some(("01", "virgil-b")),
        },
        Route {
            rx_channel: 9,
            source: Some(("02", "virgil-b")),
        },
    ];
    let n = encode_subscribe(&mut buf, protocol::ARC, 1, &routes).unwrap();
    let answer = ask(&mut c, &buf[..n]).unwrap();
    // Channel 9 does not exist: a warning, the rest applied.
    assert_eq!(status_of(&answer), status::UNKNOWN_RECEIVER);
    assert_eq!(c.pop_event(), Some(Event::Routed(1)));
    let page = rx_page(&mut c, 1);
    assert_eq!(
        page[0],
        (
            1,
            "01".into(),
            Some(("01".into(), "virgil-b".into())),
            UNRESOLVED
        )
    );
    assert_eq!(page[1].2, None);

    c.set_rx_status(1, 0x0002);
    assert_eq!(c.pop_event(), Some(Event::RxStatus(1)));
    c.set_rx_status(1, 0x0002);
    assert_eq!(c.pop_event(), None);
    assert_eq!(rx_page(&mut c, 1)[0].3, 0x0002);
    // Receiving: one interface available and in use, like Virgil [vcap].
    let interfaces = |c: &mut Control| {
        let answer = ask(c, &range(opcode::RX_CHANNELS, 1, 0)).unwrap();
        let page = RxChannelsPage::parse(&answer).unwrap();
        let r = page.iter().next().unwrap();
        (r.available_interfaces, r.asserted_interfaces)
    };
    assert_eq!(interfaces(&mut c), (0, 0));
    c.set_rx_status(1, RECEIVING);
    assert_eq!(c.pop_event(), Some(Event::RxStatus(1)));
    assert_eq!(interfaces(&mut c), (1, 1));
    assert_eq!(rx_page(&mut c, 1)[0].3, 0x0009);
    // Receiving multicast too, as AVIO-DAO2 shows it [cap].
    c.set_rx_status(1, 0x000A);
    assert_eq!(interfaces(&mut c), (1, 1));
    c.set_rx_status(1, 0x0010);
    assert_eq!(interfaces(&mut c), (0, 0));
    c.set_rx_status(1, RECEIVING);
    while c.pop_event().is_some() {}

    let n = encode_clear(&mut buf, protocol::ARC, 2, 1).unwrap();
    assert_eq!(status_of(&ask(&mut c, &buf[..n]).unwrap()), status::SUCCESS);
    assert_eq!(c.pop_event(), Some(Event::Unrouted(1)));
    assert_eq!(rx_page(&mut c, 1)[0], (1, "01".into(), None, 0));
    let n = encode_clear(&mut buf, protocol::ARC, 3, 7).unwrap();
    assert_eq!(
        status_of(&ask(&mut c, &buf[..n]).unwrap()),
        status::UNKNOWN_RECEIVER
    );
    let short = cut(&buf, n - 1);
    assert_eq!(status_of(&ask(&mut c, &short).unwrap()), status::TOO_SHORT);
}

#[test]
fn routes_set_locally_show_like_subscriptions() {
    let mut c = device(2, 4);
    assert_eq!(c.set_route(2, Some(("CH1", "AVIOAI2-61b6ac"))), Ok(()));
    assert_eq!(c.pop_event(), Some(Event::Routed(2)));
    assert_eq!(
        rx_page(&mut c, 1)[1],
        (
            2,
            "02".into(),
            Some(("CH1".into(), "AVIOAI2-61b6ac".into())),
            UNRESOLVED
        )
    );
    for (n, source) in [
        (0, Some(("CH1", "dev"))),
        (5, Some(("CH1", "dev"))),
        (1, Some(("", "dev"))),
        (1, Some(("CH1", "bad_name"))),
        (5, None),
    ] {
        assert_eq!(
            c.set_route(n, source),
            Err(Error::BadValue),
            "{n} {source:?}"
        );
    }
    assert_eq!(c.pop_event(), None);
    assert_eq!(c.set_route(2, None), Ok(()));
    assert_eq!(c.pop_event(), Some(Event::Unrouted(2)));
    assert_eq!(rx_page(&mut c, 1)[1], (2, "02".into(), None, 0));
}

#[test]
fn sixty_four_channels_take_several_pages() {
    let mut c = device(64, 64);
    for n in 1..=64 {
        c.set_tx_name(n, &format!("Long channel name {n:02}"))
            .unwrap();
        c.set_rx_name(n, &format!("Another long name {n:02}"))
            .unwrap();
    }
    for (opcode, per) in [(opcode::TX_NAMES, 32), (opcode::RX_CHANNELS, 16)] {
        let mut first = 1;
        let mut seen = 0;
        loop {
            let answer = ask(&mut c, &range(opcode, first, 0)).unwrap();
            assert!(answer.len() <= MAX_PACKET);
            let (len, more) = if opcode == opcode::TX_NAMES {
                let page = TxNamesPage::parse(&answer).unwrap();
                (page.len(), page.more())
            } else {
                let page = RxChannelsPage::parse(&answer).unwrap();
                (page.len(), page.more())
            };
            assert!(len > 0 && len <= per);
            seen += len;
            first += len as u16;
            if !more {
                break;
            }
        }
        assert_eq!(seen, 64);
    }
    let answer = ask(&mut c, &range(opcode::TX_FLOWS, 1, 0)).unwrap();
    assert_eq!((answer.len(), answer[10], answer[11]), (44, 16, 0));
}

#[test]
fn device_name_protocols_and_unknown_requests() {
    let mut c = device(1, 1);
    let mut buf = vec![0u8; 64];
    let n = encode_set_device_name(&mut buf, protocol::ARC, 1, Some("stage-left")).unwrap();
    assert_eq!(status_of(&ask(&mut c, &buf[..n]).unwrap()), status::SUCCESS);
    assert_eq!(c.pop_event(), Some(Event::DeviceName));
    assert_eq!(c.name(), "stage-left");
    let n = encode_set_device_name(&mut buf, protocol::ARC, 2, Some("bad name")).unwrap();
    assert_eq!(status_of(&ask(&mut c, &buf[..n]).unwrap()), REFUSED);
    let n = encode_set_device_name(&mut buf, protocol::ARC, 3, None).unwrap();
    assert_eq!(status_of(&ask(&mut c, &buf[..n]).unwrap()), status::SUCCESS);
    assert_eq!(c.name(), "vd-a");

    // Other protocol ids are answered with their own id.
    let mut counts = request(opcode::CHANNEL_COUNTS);
    counts[0..2].copy_from_slice(&protocol::ARC_2809.to_be_bytes());
    let answer = ask(&mut c, &counts).unwrap();
    assert_eq!(&answer[0..2], &protocol::ARC_2809.to_be_bytes());
    counts[0..2].copy_from_slice(&0x1234u16.to_be_bytes());
    assert_eq!(
        status_of(&ask(&mut c, &counts).unwrap()),
        status::UNSUPPORTED_REVISION
    );
    assert_eq!(
        status_of(&ask(&mut c, &request(0x2204)).unwrap()),
        status::FRONTEND_UNAVAILABLE
    );
    assert_eq!(
        status_of(&ask(&mut c, &request(opcode::PROPERTY_DIRECTORY)).unwrap()),
        status::SUCCESS
    );
    // Responses and garbage get nothing.
    let mut response = request(opcode::DEVICE_NAME);
    response[9] = 1;
    assert_eq!(ask(&mut c, &response), None);
    assert_eq!(ask(&mut c, &[0x27, 0xff, 0, 4]), None);
}

#[test]
fn damaged_requests_never_panic() {
    let mut c = device(8, 8);
    let mut buf = vec![0u8; 128];
    let mut packets: Vec<Vec<u8>> = Vec::new();
    let mut add = |n: usize, buf: &[u8]| packets.push(buf[..n].to_vec());
    add(
        encode_rename(&mut buf, protocol::ARC, 1, true, 1, Some("abc")).unwrap(),
        &buf,
    );
    add(
        encode_rename(&mut buf, protocol::ARC, 1, false, 2, Some("abc")).unwrap(),
        &buf,
    );
    add(encode_clear(&mut buf, protocol::ARC, 1, 2).unwrap(), &buf);
    add(
        encode_set_latency(&mut buf, protocol::ARC, 1, 1_000_000).unwrap(),
        &buf,
    );
    add(
        encode_property_request(&mut buf, protocol::ARC, 1, &[1, 2]).unwrap(),
        &buf,
    );
    add(
        encode_set_device_name(&mut buf, protocol::ARC, 1, Some("x")).unwrap(),
        &buf,
    );
    let routes = [Route {
        rx_channel: 1,
        source: Some(("01", "y")),
    }];
    add(
        encode_subscribe(&mut buf, protocol::ARC, 1, &routes).unwrap(),
        &buf,
    );
    for opcode in [
        opcode::TX_CHANNELS,
        opcode::RX_CHANNELS,
        opcode::TX_NAMES,
        opcode::TX_FLOWS,
    ] {
        let r = range(opcode, 1, 0);
        add(r.len(), &r);
    }
    add(DC_CREATE_FLOW.len(), &DC_CREATE_FLOW);
    add(
        crate::arc::flows::encode_delete(&mut buf, protocol::ARC_2729, 1, 64).unwrap(),
        &buf,
    );
    c.add_multicast(3, &[1, 2]).unwrap();
    let mut out = vec![0u8; MAX_PACKET];
    for packet in packets {
        for cut in 0..packet.len() {
            c.answer(&packet[..cut], &mut out);
        }
        for i in 0..packet.len() {
            for value in [0x00, 0x01, 0x7F, 0xFF] {
                let mut damaged = packet.clone();
                damaged[i] = value;
                c.answer(&damaged, &mut out);
            }
        }
    }
}

#[test]
fn dante_controllers_latency_request_is_taken() {
    // Dante Controller's 0x1101 to an AVIO, 2 ms
    // (`captures/owner-shop/elite1-2026-12-14-dc-sets-avio-latency.pcapng`).
    let request = [
        0x28, 0x09, 0x00, 0x28, 0x01, 0x46, 0x11, 0x01, 0x00, 0x00, 0x05, 0x03, 0x82, 0x05, 0x00,
        0x20, 0x02, 0x11, 0x00, 0x20, 0x83, 0x01, 0x00, 0x24, 0, 0, 0, 0, 0, 0, 0, 0, 0x00, 0x1e,
        0x84, 0x80, 0x00, 0x1e, 0x84, 0x80,
    ];
    let mut c = device(2, 2);
    c.latency_limits = Some(LatencyLimits {
        min_ns: 500_000,
        max_ns: 200_000_000,
    });
    let answer = ask(&mut c, &request).unwrap();
    assert_eq!(status_of(&answer), status::SUCCESS);
    assert_eq!(answer.len(), 28);
    assert_eq!(&answer[2..8], &[0x00, 0x1c, 0x01, 0x46, 0x11, 0x01]);
    assert_eq!(
        &answer[20..28],
        &[0x00, 0x1e, 0x84, 0x80, 0x00, 0x1e, 0x84, 0x80]
    );
    assert_eq!(c.pop_event(), Some(Event::Latency));
    assert_eq!(c.latency_ns(), 2_000_000);
}

/// Dante Controller's 0x2201 to vd-home (2 x 2): flow 64 of channels 1 and 2
/// (`captures/owner-pc/owner-pc-2026-12-14-dc-creates-flow-on-vd-home.pcapng`).
const DC_CREATE_FLOW: [u8; 60] = [
    0x27, 0x29, 0x00, 0x3c, 0x06, 0x67, 0x22, 0x01, 0x00, 0x00, 0x01, 0x01, 0x00, 0x10, 0x00, 0x00,
    0x00, 0x40, 0x00, 0x02, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x00, 0x02, 0x00, 0x01, 0x00, 0x02, 0x00,
    0x28, 0, 0, 0x0a, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x00, 0x01, 0, 0,
];

/// (flow, group, port, frames per packet, channels) of a listed flow.
type FlowRow = (u16, [u8; 4], u16, u16, Vec<u16>);

fn tx_flow_list(c: &mut Control, first: u16) -> (u16, Vec<FlowRow>) {
    use crate::arc::flows::TxFlows;
    let answer = ask(c, &range(opcode::TX_FLOWS, first, 0)).unwrap();
    let list = TxFlows::parse(&answer).unwrap();
    let flows = (0..list.len())
        .map(|i| {
            let f = list.get(i).unwrap();
            assert_eq!((f.sample_rate, f.bits), (48_000, 24));
            assert_eq!(f.name, Some(format!("{}_0", f.flow).as_str()));
            (
                f.flow,
                f.address,
                f.port,
                f.frames_per_packet,
                f.channels().collect(),
            )
        })
        .collect();
    (list.header.status, flows)
}

#[test]
fn dante_controller_makes_and_deletes_a_multicast_flow() {
    use crate::arc::flows;
    let mut c = device(2, 2);
    let answer = ask(&mut c, &DC_CREATE_FLOW).unwrap();
    // As released Virgil answers it: count 1, the flow at 14.
    assert_eq!(
        answer,
        [
            0x27, 0x29, 0x00, 0x10, 0x06, 0x67, 0x22, 0x01, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00,
            0x00, 0x40
        ]
    );
    assert_eq!(c.pop_event(), Some(Event::Multicast(64)));
    let group = multicast_group(ID, 64, 0);
    assert_eq!(
        tx_flow_list(&mut c, 1),
        (
            status::SUCCESS,
            vec![(64, group, MULTICAST_PORT, MULTICAST_FPP, vec![1, 2])]
        )
    );
    assert_eq!(c.multicast()[0].flags, 0x0002);
    // The same flow again is refused.
    assert_eq!(
        status_of(&ask(&mut c, &DC_CREATE_FLOW).unwrap()),
        REFUSED_FLOW
    );
    assert_eq!(c.pop_event(), None);

    let mut buf = vec![0u8; 32];
    let n = flows::encode_delete(&mut buf, protocol::ARC_2729, 8, 64).unwrap();
    let answer = ask(&mut c, &buf[..n]).unwrap();
    assert_eq!((answer.len(), status_of(&answer)), (10, status::SUCCESS));
    assert_eq!(c.pop_event(), Some(Event::Multicast(64)));
    assert_eq!(tx_flow_list(&mut c, 1), (status::SUCCESS, vec![]));
    assert_eq!(
        ask(&mut c, &range(opcode::TX_FLOWS, 1, 0)).unwrap().len(),
        44
    );
    // Deleting it again succeeds and changes nothing.
    let answer = ask(&mut c, &buf[..n]).unwrap();
    assert_eq!(status_of(&answer), status::SUCCESS);
    assert_eq!(c.pop_event(), None);
}

#[test]
fn multicast_frames_per_packet_follow_the_rate() {
    // As AVIO-DAI2 sends its own: 16 frames at 44.1 and 48 kHz, 32 at
    // 88.2 and 96 kHz (`docs/protocol-facts.md` section 4).
    for (rate, fpp) in [(44_100, 16), (48_000, 16), (88_200, 32), (96_000, 32)] {
        assert_eq!(multicast_frames_per_packet(rate), fpp);
        let mut c = device(2, 2);
        c.format.sample_rate = rate;
        // Dante Controller leaves it to the device (0 in its 0x2201).
        assert_eq!(
            status_of(&ask(&mut c, &DC_CREATE_FLOW).unwrap()),
            status::SUCCESS
        );
        // A flow restored from the routes file.
        c.add_multicast(3, &[2]).unwrap();
        let fpps: Vec<u16> = c.multicast().iter().map(|f| f.frames_per_packet).collect();
        assert_eq!(fpps, [fpp, fpp], "{rate} Hz");
    }
}

#[test]
fn multicast_flows_refused() {
    use crate::arc::flows;
    let mut c = device(2, 2);
    let mut buf = vec![0u8; 128];
    let mut status = |c: &mut Control, flow: u16, channels: &[u16]| {
        let n = flows::encode_create(&mut buf, protocol::ARC_2729, 1, flow, 2, channels).unwrap();
        status_of(&ask(c, &buf[..n]).unwrap())
    };
    assert_eq!(status(&mut c, 64, &[3]), REFUSED_FLOW); // no channel 3
    assert_eq!(status(&mut c, 65, &[1]), REFUSED_FLOW); // past 64
    assert_eq!(status(&mut c, 64, &[1, 2, 1]), REFUSED_FLOW); // 3 > min(tx, 8)
    let mut class = DC_CREATE_FLOW;
    class[57] = 3; // AES67
    assert_eq!(status_of(&ask(&mut c, &class).unwrap()), REFUSED_FLOW);
    let mut rate = DC_CREATE_FLOW;
    rate[21] = 1; // a sample rate that is not ours
    assert_eq!(status_of(&ask(&mut c, &rate).unwrap()), REFUSED_FLOW);
    assert_eq!(
        status_of(&ask(&mut c, &cut(&DC_CREATE_FLOW, 40)).unwrap()),
        status::TOO_SHORT
    );
    assert_eq!(c.pop_event(), None);
    assert!(c.multicast().is_empty());
    assert_eq!(status(&mut c, 1, &[2]), status::SUCCESS);
    assert_eq!(c.add_multicast(1, &[1]), Err(Error::BadValue));
}

#[test]
fn multicast_groups_differ_and_move() {
    let mut c = device(8, 8);
    for flow in 1..=TX_FLOW_NUMBERS {
        c.add_multicast(flow, &[1]).unwrap();
    }
    let mut groups: Vec<[u8; 4]> = c.multicast().iter().map(|f| f.group).collect();
    for g in &groups {
        assert_eq!(&g[..2], &[239, 255]);
        assert!(g[2] != 255 && g[3] != 0 && g[3] != 255);
    }
    groups.sort();
    groups.dedup();
    assert_eq!(groups.len(), usize::from(TX_FLOW_NUMBERS));
    while c.pop_event().is_some() {}

    let before = c.multicast()[0].group;
    let after = c.regroup_multicast(1).unwrap();
    assert_ne!(before, after);
    assert_eq!(c.multicast()[0].group, after);
    assert_eq!(c.pop_event(), Some(Event::Multicast(1)));
    assert_eq!(c.regroup_multicast(65), None);

    // 64 flows take a page of 16 and say more follow.
    let (code, page) = tx_flow_list(&mut c, 1);
    assert_eq!((code, page.len()), (status::MORE_PAGES, 16));
    assert_eq!(page.first().unwrap().0, 1);
    let (code, page) = tx_flow_list(&mut c, 49);
    assert_eq!((code, page.len()), (status::SUCCESS, 16));
    assert_eq!(page.last().unwrap().0, 64);
    assert!(c.remove_multicast(64));
    assert!(!c.remove_multicast(64));
}

#[test]
fn receive_flows_listed_by_number() {
    let mut c = device(1, 8);
    let answer = ask(&mut c, &range(opcode::RX_FLOWS, 1, 0)).unwrap();
    assert_eq!((answer.len(), answer[10], answer[11]), (44, 16, 0));
    let one = ReceivedFlow {
        address: [10, 77, 0, 2],
        port: 4321,
        rx: vec![1, 2],
    };
    let two = ReceivedFlow {
        address: [10, 77, 0, 2],
        port: 14000,
        rx: vec![0, 5],
    };
    assert_eq!(c.set_received_flows(vec![one.clone(), two.clone()]), [1, 2]);
    let numbers = |answer: &[u8]| -> Vec<u16> {
        (0..usize::from(answer[11]))
            .map(|i| {
                let at = 12 + 2 * i;
                let r = usize::from(u16::from_be_bytes([answer[at], answer[at + 1]]));
                u16::from_be_bytes([answer[r], answer[r + 1]])
            })
            .collect()
    };
    let answer = ask(&mut c, &range(opcode::RX_FLOWS, 1, 0)).unwrap();
    assert_eq!(status_of(&answer), status::SUCCESS);
    assert_eq!(numbers(&answer), [1, 2]);
    let answer = ask(&mut c, &range(opcode::RX_FLOWS, 2, 0)).unwrap();
    assert_eq!(numbers(&answer), [2]);
    let answer = ask(&mut c, &range(opcode::RX_FLOWS, 3, 0)).unwrap();
    assert_eq!((answer.len(), answer[11]), (44, 0));
    assert_eq!(c.received_flows().len(), 2);
    // The numbers whose flow changed, for the 0x0105 notice.
    assert!(c
        .set_received_flows(vec![one.clone(), two.clone()])
        .is_empty());
    let mut moved = two.clone();
    moved.rx = vec![0, 6];
    assert_eq!(c.set_received_flows(vec![one.clone(), moved]), [2]);
    // The first ends: the second is listed as 1 now.
    assert_eq!(c.set_received_flows(vec![two.clone()]), [1, 2]);
    assert_eq!(c.set_received_flows(Vec::new()), [1]);
}
