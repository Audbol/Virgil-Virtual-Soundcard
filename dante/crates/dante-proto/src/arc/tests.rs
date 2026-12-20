use super::*;
use crate::testutil::torture;

fn request(opcode: u16, sequence: u16) -> Header {
    Header {
        protocol: protocol::ARC,
        sequence,
        opcode,
        status: status::REQUEST,
    }
}

const FORMAT: Format = Format {
    sample_rate: 48_000,
    bits: 24,
};

#[test]
fn header_framing() {
    let packet = [
        0x27, 0xFF, 0x00, 0x0A, 0x00, 0x01, 0x10, 0x00, 0x00, 0x00, 0xEE,
    ];
    // Bytes after the declared length are ignored.
    let (header, trimmed) = Header::parse(&packet).unwrap();
    assert_eq!(header, request(opcode::CHANNEL_COUNTS, 1));
    assert_eq!(trimmed.len(), 10);
    assert_eq!(Header::parse(&packet[..9]), Err(Error::Truncated));
    let mut long = packet;
    long[3] = 0x0C;
    assert_eq!(Header::parse(&long), Err(Error::BadLength));
    long[3] = 0x09;
    assert_eq!(Header::parse(&long), Err(Error::BadLength));
}

#[test]
fn queries_match_netaudio() {
    // netaudio `build_channel_count(1)` and `build_device_name(2)`.
    let mut buf = [0u8; 64];
    let n = encode_header(&mut buf, request(opcode::CHANNEL_COUNTS, 1)).unwrap();
    assert_eq!(
        &buf[..n],
        &[0x27, 0xFF, 0x00, 0x0A, 0x00, 0x01, 0x10, 0x00, 0x00, 0x00]
    );
    let n = encode_header(&mut buf, request(opcode::DEVICE_NAME, 2)).unwrap();
    assert_eq!(
        &buf[..n],
        &[0x27, 0xFF, 0x00, 0x0A, 0x00, 0x02, 0x10, 0x02, 0x00, 0x00]
    );
}

#[test]
fn range_requests_match_netaudio() {
    let mut buf = [0u8; 64];
    // netaudio `build_receivers(1, 7)`: page 1 starts at channel 17.
    let n =
        encode_range_request(&mut buf, protocol::ARC, 7, opcode::RX_CHANNELS, &[(17, 0)]).unwrap();
    assert_eq!(
        &buf[..n],
        &[
            0x27, 0xFF, 0x00, 0x10, 0x00, 0x07, 0x30, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x11,
            0x00, 0x00
        ]
    );
    // netaudio `build_transmitter_names(8, 3)`.
    let n = encode_range_request(&mut buf, protocol::ARC, 3, opcode::TX_NAMES, &[(1, 8)]).unwrap();
    assert_eq!(
        &buf[..n],
        &[
            0x27, 0xFF, 0x00, 0x10, 0x00, 0x03, 0x20, 0x10, 0x00, 0x00, 0x00, 0x01, 0x00, 0x01,
            0x00, 0x08
        ]
    );
    let parsed = RangeRequest::parse(&buf[..n]).unwrap();
    assert_eq!(parsed.header, request(opcode::TX_NAMES, 3));
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed.first(), Some((1, 8)));
}

#[test]
fn range_request_round_trip_and_errors() {
    let mut buf = [0u8; 64];
    let ranges = [(1, 4), (9, 0), (0, 3)];
    let n = encode_range_request(
        &mut buf,
        protocol::ARC_2809,
        9,
        opcode::TX_CHANNELS,
        &ranges,
    )
    .unwrap();
    let parsed = RangeRequest::parse(&buf[..n]).unwrap();
    assert!(parsed.ranges().eq(ranges.iter().copied()));
    // Length must be exactly 12 + 4n.
    let mut longer = [0u8; 64];
    longer[..n].copy_from_slice(&buf[..n]);
    longer[3] = (n + 2) as u8;
    assert_eq!(RangeRequest::parse(&longer[..n + 2]), Err(Error::BadLength));
    // A response is not a request.
    buf[9] = 1;
    assert_eq!(RangeRequest::parse(&buf[..n]), Err(Error::WrongDirection));
}

#[test]
fn ranges_resolve_like_netaudio() {
    assert_eq!(resolve_range(1, 0, 8), Some((1, 8)));
    assert_eq!(resolve_range(3, 5, 8), Some((3, 5)));
    assert_eq!(resolve_range(3, 99, 8), Some((3, 8)));
    assert_eq!(resolve_range(0, 5, 8), Some((5, 5)));
    assert_eq!(resolve_range(0, 0, 8), None);
    assert_eq!(resolve_range(0, 9, 8), None);
    assert_eq!(resolve_range(9, 0, 8), None);
    assert_eq!(resolve_range(1, 0, 0), None);
}

#[test]
fn channel_counts() {
    let counts = ChannelCounts {
        capabilities: 0,
        tx: 64,
        rx: 32,
        tx_flow_slots: 8,
        rx_flow_slots: 8,
        tx_flows: 16,
        rx_flows: 32,
        interfaces: 1,
    };
    let mut buf = [0u8; 128];
    let n = counts
        .encode(&mut buf, &request(opcode::CHANNEL_COUNTS, 4))
        .unwrap();
    assert_eq!(n, 56);
    assert_eq!(&buf[..10], &[0x27, 0xFF, 0, 56, 0, 4, 0x10, 0, 0, 1]);
    assert_eq!(&buf[12..16], &[0, 64, 0, 32]);
    assert_eq!(&buf[30..32], &[0, 1]);
    assert_eq!(
        ChannelCounts::parse(&buf[..n]),
        Ok((
            request(opcode::CHANNEL_COUNTS, 4).reply(status::SUCCESS),
            counts
        ))
    );
    // Below protocol id 0x2600 the flow counts are not read.
    buf[0..2].copy_from_slice(&0x2500u16.to_be_bytes());
    let (_, old) = ChannelCounts::parse(&buf[..n]).unwrap();
    assert_eq!((old.tx, old.tx_flows, old.interfaces), (64, 0, 0));
    // A short but valid response.
    buf[3] = 16;
    let (_, short) = ChannelCounts::parse(&buf[..16]).unwrap();
    assert_eq!((short.tx, short.rx, short.tx_flow_slots), (64, 32, 0));
    buf[3] = 14;
    assert_eq!(ChannelCounts::parse(&buf[..14]), Err(Error::Truncated));
    torture(&buf[..n], |p| {
        let _ = ChannelCounts::parse(p);
    });
}

#[test]
fn device_name() {
    let mut buf = [0u8; 64];
    let n = encode_device_name(&mut buf, &request(opcode::DEVICE_NAME, 2), "Virgil-pc").unwrap();
    assert_eq!(n, 11 + 9);
    assert_eq!(&buf[10..n], b"Virgil-pc\0");
    let (header, name) = parse_device_name(&buf[..n]).unwrap();
    assert_eq!(header.status, status::SUCCESS);
    assert_eq!(name, "Virgil-pc");
    // Bytes after the NUL are tolerated.
    buf[n] = b'x';
    buf[3] += 1;
    assert_eq!(parse_device_name(&buf[..n + 1]).unwrap().1, "Virgil-pc");
    // No terminator.
    buf[n - 1] = b'!';
    buf[n] = b'!';
    assert_eq!(parse_device_name(&buf[..n + 1]), Err(Error::Unterminated));
    // An error status is not a name.
    let n = encode_header(
        &mut buf,
        request(opcode::DEVICE_NAME, 2).reply(status::TOO_LONG),
    )
    .unwrap();
    assert_eq!(parse_device_name(&buf[..n]), Err(Error::WrongKind));
}

#[test]
fn tx_page_matches_netaudio_responder() {
    // What netaudio's responder (`Endpoint::channels`) writes for two
    // channels "tx-1", "tx-2" at 48 kHz / 24 bit.
    let expected: &[u8] = &[
        0x27, 0xFF, 0x00, 0x37, 0x00, 0x05, 0x20, 0x00, 0x00, 0x01, // header
        0x02, 0x02, // capacity, count
        0x00, 0x01, 0x00, 0x00, 0x00, 0x1C, 0x00, 0x2C, // channel 1
        0x00, 0x02, 0x00, 0x00, 0x00, 0x1C, 0x00, 0x32, // channel 2
        0x00, 0x00, 0xBB, 0x80, 0x01, 0x01, 0x00, 0x18, // descriptor
        0x00, 0x00, 0x00, 0x18, 0x00, 0x00, 0x00, 0x00, //
        b't', b'x', b'-', b'1', 0, 0, // name 1, padding
        b't', b'x', b'-', b'2', 0, // name 2
    ];
    let mut buf = [0u8; MAX_PACKET];
    let mut page =
        TxChannelsPageWriter::new(&mut buf, &request(opcode::TX_CHANNELS, 5), 2, FORMAT).unwrap();
    page.push(1, 0, "tx-1").unwrap();
    page.push(2, 0, "tx-2").unwrap();
    assert_eq!(page.push(3, 0, "tx-3"), Err(Error::BadCount));
    let n = page.finish(false).unwrap();
    assert_eq!(&buf[..n], expected);

    let parsed = TxChannelsPage::parse(expected).unwrap();
    assert!(!parsed.more() && !parsed.is_older_form());
    assert_eq!(parsed.len(), 2);
    let channels: Vec<_> = parsed.iter().collect();
    assert_eq!(channels[1].number, 2);
    assert_eq!(channels[1].name, Some("tx-2"));
    let format = channels[0].format.unwrap();
    assert_eq!(format.sample_rate, 48_000);
    assert_eq!(format.encoding(), Some(24));
    assert!(format.encodings().eq([24]));
    torture(expected, |p| {
        if let Ok(page) = TxChannelsPage::parse(p) {
            for c in page.iter() {
                let _ = c.format.map(|f| f.encodings().count());
            }
        }
    });
}

#[test]
fn rx_page_matches_netaudio_responder() {
    // netaudio's responder for one channel "rx-1", subscribed to tx-1@dev.
    let expected: &[u8] = &[
        0x27, 0xFF, 0x00, 0x3F, 0x00, 0x09, 0x30, 0x00, 0x00, 0x01, // header
        0x01, 0x01, // capacity, count
        0x00, 0x01, 0x04, 0x00, 0x00, 0x20, 0x00, 0x30, 0x00, 0x36, // record
        0x00, 0x3A, 0x01, 0x01, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00, //
        0x00, 0x00, 0xBB, 0x80, 0x01, 0x01, 0x00, 0x18, // descriptor
        0x00, 0x00, 0x00, 0x18, 0x00, 0x00, 0x00, 0x00, //
        b't', b'x', b'-', b'1', 0, 0, // subscribed channel, padding
        b'd', b'e', b'v', 0, // subscribed device
        b'r', b'x', b'-', b'1', 0, // name
    ];
    let record = RxRecord {
        number: 1,
        flags: RX_FLAG_RENAME_PROHIBITED,
        subscription: Some(("tx-1", "dev")),
        name: "rx-1",
        available_interfaces: 1,
        asserted_interfaces: 1,
        subscription_status: 0x0101,
    };
    let mut buf = [0u8; MAX_PACKET];
    let mut page =
        RxChannelsPageWriter::new(&mut buf, &request(opcode::RX_CHANNELS, 9), 1, FORMAT).unwrap();
    page.push(&record).unwrap();
    let n = page.finish(false).unwrap();
    assert_eq!(&buf[..n], expected);

    let parsed = RxChannelsPage::parse(expected).unwrap();
    let channel = parsed.get(0).unwrap();
    assert_eq!(channel.number, 1);
    assert_eq!(channel.flags, RX_FLAG_RENAME_PROHIBITED);
    assert_eq!(channel.tx_channel, Some("tx-1"));
    assert_eq!(channel.tx_device, Some("dev"));
    assert_eq!(channel.name, "rx-1");
    assert_eq!(channel.subscription_status, 0x0101);
    assert_eq!(channel.format.unwrap().encoding(), Some(24));
    torture(expected, |p| {
        if let Ok(page) = RxChannelsPage::parse(p) {
            let _ = page.iter().count();
        }
    });
}

#[test]
fn rx_paging() {
    let mut buf = [0u8; MAX_PACKET];
    let mut page = RxChannelsPageWriter::new(
        &mut buf,
        &request(opcode::RX_CHANNELS, 1),
        RX_PER_PAGE,
        FORMAT,
    )
    .unwrap();
    let names = [
        "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p",
    ];
    for (i, name) in names.iter().enumerate() {
        page.push(&RxRecord {
            number: 17 + i as u16,
            flags: 0,
            subscription: None,
            name,
            available_interfaces: 0,
            asserted_interfaces: 0,
            subscription_status: 0,
        })
        .unwrap();
    }
    let n = page.finish(true).unwrap();
    let parsed = RxChannelsPage::parse(&buf[..n]).unwrap();
    assert!(parsed.more());
    assert_eq!(parsed.len(), 16);
    assert!(parsed.iter().map(|c| c.number).eq(17..33));
    assert!(parsed.iter().all(|c| c.tx_channel.is_none()));
    assert_eq!(parsed.get(15).unwrap().name, "p");
}

#[test]
fn page_writer_rolls_back_when_full() {
    let long = "abcdefghijklmnopqrstuvwxyz01234"; // 31 characters
    let mut buf = [0u8; 120];
    let mut page =
        TxChannelsPageWriter::new(&mut buf, &request(opcode::TX_CHANNELS, 1), 4, FORMAT).unwrap();
    page.push(1, 0, long).unwrap();
    assert_eq!(page.push(2, 0, long), Err(Error::NoSpace));
    let n = page.finish(true).unwrap();
    let parsed = TxChannelsPage::parse(&buf[..n]).unwrap();
    assert!(parsed.more());
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed.get(0).unwrap().name, Some(long));
}

#[test]
fn tx_names_round_trip() {
    let mut buf = [0u8; MAX_PACKET];
    let mut page = TxNamesPageWriter::new(&mut buf, &request(opcode::TX_NAMES, 3), 4).unwrap();
    page.push(1, "Kick").unwrap();
    page.push(2, "Snare").unwrap();
    let n = page.finish(false).unwrap();
    // Table of 4 × 8 bytes, as netaudio reserves; names after it. The
    // channel number is at offset 0 too, as Virgil writes it.
    assert_eq!(&buf[10..12], &[4, 2]);
    assert_eq!(&buf[12..18], &[0, 1, 0, 1, 0, 44]);
    let parsed = TxNamesPage::parse(&buf[..n]).unwrap();
    assert!(parsed.iter().eq([(1, "Kick"), (2, "Snare")]));

    // netaudio's responder sends an empty table; that parses as no names.
    let mut empty = [0u8; MAX_PACKET];
    let empty_len = TxNamesPageWriter::new(&mut empty, &request(opcode::TX_NAMES, 3), 4)
        .unwrap()
        .finish(false)
        .unwrap();
    assert_eq!(empty_len, 12 + 32);
    assert!(TxNamesPage::parse(&empty[..empty_len]).unwrap().is_empty());
    torture(&buf[..n], |p| {
        if let Ok(page) = TxNamesPage::parse(p) {
            let _ = page.iter().count();
        }
    });
}

#[test]
fn older_page_forms() {
    // 0x2000 with 00 00 at offset 10: records end with channel number 0 and
    // the names start 4 bytes after the terminator.
    let tx: &[u8] = &[
        0x27, 0xFF, 0x00, 0x1A, 0x00, 0x01, 0x20, 0x00, 0x00, 0x01, 0x00, 0x00, // header
        0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x18, // channel 1, name at 24
        0x00, 0x00, 0x00, 0x00, // terminator
        b'a', 0,
    ];
    let page = TxChannelsPage::parse(tx).unwrap();
    assert!(page.is_older_form());
    assert_eq!(page.len(), 1);
    assert_eq!(page.get(0).unwrap().name, Some("a"));
    assert_eq!(page.get(0).unwrap().format, None);
    torture(tx, |p| {
        if let Ok(page) = TxChannelsPage::parse(p) {
            let _ = page.iter().count();
        }
    });

    // 0x2010 with 00 00 at offset 10: the first name pointer ends the records.
    let names: &[u8] = &[
        0x27, 0xFF, 0x00, 0x1C, 0x00, 0x01, 0x20, 0x10, 0x00, 0x01, 0x00, 0x00, // header
        0x00, 0x00, 0x00, 0x01, 0x00, 0x18, // channel 1, name at 24
        0x00, 0x00, 0x00, 0x02, 0x00, 0x1A, // channel 2, name at 26
        b'x', 0, b'y', 0,
    ];
    let page = TxNamesPage::parse(names).unwrap();
    assert!(page.iter().eq([(1, "x"), (2, "y")]));
    torture(names, |p| {
        if let Ok(page) = TxNamesPage::parse(p) {
            let _ = page.iter().count();
        }
    });
}

#[test]
fn page_errors() {
    let mut buf = [0u8; MAX_PACKET];
    let mut page =
        TxChannelsPageWriter::new(&mut buf, &request(opcode::TX_CHANNELS, 5), 2, FORMAT).unwrap();
    page.push(1, 0, "tx-1").unwrap();
    page.push(2, 0, "tx-2").unwrap();
    let n = page.finish(false).unwrap();
    let good = buf;

    // Count above capacity.
    buf[11] = 3;
    assert_eq!(TxChannelsPage::parse(&buf[..n]), Err(Error::BadCount));
    buf = good;
    // Capacity above a page.
    buf[10] = 33;
    buf[11] = 1;
    assert_eq!(TxChannelsPage::parse(&buf[..n]), Err(Error::BadCount));
    buf = good;
    // A name pointer into the table.
    buf[19] = 12;
    assert_eq!(TxChannelsPage::parse(&buf[..n]), Err(Error::BadPointer));
    buf = good;
    // Channels out of order.
    buf[21] = 1;
    assert_eq!(TxChannelsPage::parse(&buf[..n]), Err(Error::BadSequence));
    buf = good;
    // Not terminated: cut the last NUL.
    buf[3] = (n - 1) as u8;
    assert_eq!(
        TxChannelsPage::parse(&buf[..n - 1]),
        Err(Error::Unterminated)
    );
    buf = good;
    // A request is not a page; nor is another opcode.
    buf[9] = 0;
    assert_eq!(TxChannelsPage::parse(&buf[..n]), Err(Error::WrongDirection));
    buf = good;
    assert_eq!(RxChannelsPage::parse(&buf[..n]), Err(Error::WrongKind));
}

#[test]
fn empty_tx_page_is_not_older_form() {
    // At 96 kHz a descriptor at offset 12 would start with 00 01 and read as
    // channel 1 of the older form; an empty page therefore has none.
    let mut buf = [0u8; 64];
    let format = Format {
        sample_rate: 96_000,
        bits: 24,
    };
    let n = TxChannelsPageWriter::new(&mut buf, &request(opcode::TX_CHANNELS, 1), 0, format)
        .unwrap()
        .finish(false)
        .unwrap();
    assert_eq!(n, 12);
    assert!(TxChannelsPage::parse(&buf[..n]).unwrap().is_empty());
}

#[test]
fn subscribe_matches_netaudio() {
    // netaudio `build_add_subscriptions(&[(1, "01", "virgil-a")], 0x1234)`:
    // records at 12, names packed from offset 8 + 44 = 52.
    let mut expected = [0u8; 64];
    expected[..12].copy_from_slice(&[
        0x27, 0xFF, 0x00, 0x40, 0x12, 0x34, 0x30, 0x10, 0x00, 0x00, 0x02, 0x01,
    ]);
    expected[12..18].copy_from_slice(&[0x00, 0x01, 0x00, 0x34, 0x00, 0x37]);
    expected[52..55].copy_from_slice(b"01\0");
    expected[55..64].copy_from_slice(b"virgil-a\0");

    let route = Route {
        rx_channel: 1,
        source: Some(("01", "virgil-a")),
    };
    let mut buf = [0u8; 128];
    let n = encode_subscribe(&mut buf, protocol::ARC, 0x1234, &[route]).unwrap();
    assert_eq!(&buf[..n], &expected[..]);

    let parsed = SubscribeRequest::parse(&expected).unwrap();
    assert_eq!(parsed.header, request(opcode::SUBSCRIBE, 0x1234));
    assert_eq!(parsed.capacity, 2);
    assert_eq!(parsed.iter().collect::<Vec<_>>(), [route]);
    torture(&expected, |p| {
        if let Ok(r) = SubscribeRequest::parse(p) {
            let _ = r.iter().count();
        }
    });
}

/// Dante Controller's own 0x3010 requests, from the shop recordings
/// (`docs/protocol-facts.md` section 3, "0x3010 subscribe"): a table of c
/// 20-byte slots, one record, and the names right after the table: c = 2
/// to AVIO-DAO2 (protocol 0x27FF), c = 8 to released Virgil on the Pi
/// (0x2729).
#[test]
fn dante_controllers_subscribe_requests_parse() {
    let request = |head: &[u8; 18], capacity: usize, names: &[u8]| {
        let mut packet = head.to_vec();
        packet.resize(12 + 20 * capacity, 0);
        packet.extend_from_slice(names);
        packet
    };
    // elite1-2026-12-10-virgil-check-4-avio-step-1.pcapng, frame 97.
    let to_avio = request(
        &[
            0x27, 0xFF, 0x00, 0x43, 0xDB, 0xB3, 0x30, 0x10, 0x00, 0x00, 0x02, 0x01, 0x00, 0x01,
            0x00, 0x34, 0x00, 0x39,
        ],
        2,
        b"TX 1 vd-virgil ",
    );
    // elite1-2026-12-14-dc-virgil-pi4-receives-multicast.pcapng, frame 166.
    let to_pi = request(
        &[
            0x27, 0x29, 0x00, 0xBF, 0x01, 0x7C, 0x30, 0x10, 0x00, 0x00, 0x08, 0x01, 0x00, 0x01,
            0x00, 0xAC, 0x00, 0xB0,
        ],
        8,
        b"CH1 AVIOAI2-61b6ac ",
    );
    for (packet, length, capacity, source) in [
        (&to_avio, 67, 2, ("TX 1", "vd-virgil")),
        (&to_pi, 191, 8, ("CH1", "AVIOAI2-61b6ac")),
    ] {
        assert_eq!(packet.len(), length);
        let parsed = SubscribeRequest::parse(packet).unwrap();
        assert_eq!(parsed.capacity, capacity);
        let route = Route {
            rx_channel: 1,
            source: Some(source),
        };
        assert_eq!(parsed.iter().collect::<Vec<_>>(), [route]);
    }
}

#[test]
fn subscribe_round_trip_and_errors() {
    let routes = [
        Route {
            rx_channel: 2,
            source: Some(("02", "virgil-a")),
        },
        Route {
            rx_channel: 300,
            source: None,
        },
    ];
    let mut buf = [0u8; 128];
    let n = encode_subscribe(&mut buf, protocol::ARC, 7, &routes).unwrap();
    let request = SubscribeRequest::parse(&buf[..n]).unwrap();
    assert_eq!(request.len(), 2);
    assert_eq!(request.iter().collect::<Vec<_>>(), routes);
    assert_eq!(request.get(2), None);

    // What the encoder refuses.
    assert_eq!(
        encode_subscribe(&mut buf, protocol::ARC, 7, &[]),
        Err(Error::BadCount)
    );
    assert_eq!(
        encode_subscribe(&mut buf, protocol::ARC, 7, &[routes[1]; 3]),
        Err(Error::BadCount)
    );
    let zero = Route {
        rx_channel: 0,
        source: None,
    };
    assert_eq!(
        encode_subscribe(&mut buf, protocol::ARC, 7, &[zero]),
        Err(Error::BadValue)
    );
    let empty = Route {
        rx_channel: 1,
        source: Some(("", "virgil-a")),
    };
    assert_eq!(
        encode_subscribe(&mut buf, protocol::ARC, 7, &[empty]),
        Err(Error::BadValue)
    );
    assert_eq!(
        encode_subscribe(&mut buf[..51], protocol::ARC, 7, &routes),
        Err(Error::NoSpace)
    );

    // What the parser refuses.
    let n = encode_subscribe(&mut buf, protocol::ARC, 7, &routes).unwrap();
    let mut bad = buf;
    bad[11] = 3; // more records than slots
    assert_eq!(SubscribeRequest::parse(&bad[..n]), Err(Error::BadCount));
    let mut bad = buf;
    bad[14..16].copy_from_slice(&[0, 0]); // device pointer without a channel pointer
    assert_eq!(SubscribeRequest::parse(&bad[..n]), Err(Error::BadPointer));
    let mut bad = buf;
    bad[14..16].copy_from_slice(&[0, 20]); // a name inside the reserved table
    assert_eq!(SubscribeRequest::parse(&bad[..n]), Err(Error::BadPointer));
    let mut bad = buf;
    bad[8] = 0x01; // a reply, not a request
    assert_eq!(
        SubscribeRequest::parse(&bad[..n]),
        Err(Error::WrongDirection)
    );
    let mut short = [0u8; 40];
    short[..12].copy_from_slice(&buf[..12]);
    short[2..4].copy_from_slice(&40u16.to_be_bytes());
    assert_eq!(SubscribeRequest::parse(&short), Err(Error::Truncated));
}

#[test]
fn rx_page_with_more_slots_than_our_writer_uses() {
    // Capacity 32, two records filled, more pages: other devices may reserve
    // more slots than RX_PER_PAGE and fill fewer than they reserve.
    let heap = 12 + 32 * 20;
    let mut packet = vec![0u8; heap + 4];
    packet[..12].copy_from_slice(&[
        0x27, 0xFF, 0x00, 0x00, 0x00, 0x01, 0x30, 0x00, 0x81, 0x12, 32, 2,
    ]);
    let len = packet.len() as u16;
    packet[2..4].copy_from_slice(&len.to_be_bytes());
    for (i, name) in b"ab".iter().copied().enumerate() {
        let row = 12 + 20 * i;
        packet[row + 1] = i as u8 + 1;
        let at = (heap + 2 * i) as u16;
        packet[row + 10..row + 12].copy_from_slice(&at.to_be_bytes());
        packet[heap + 2 * i] = name;
    }
    let page = RxChannelsPage::parse(&packet).unwrap();
    assert_eq!(page.capacity, 32);
    assert!(page.more());
    assert!(page.iter().map(|c| c.name).eq(["a", "b"]));
    // The table must still fit in the packet.
    let mut short = packet[..heap - 1].to_vec();
    short[2..4].copy_from_slice(&(heap as u16 - 1).to_be_bytes());
    assert_eq!(
        RxChannelsPage::parse(&short).map(|_| ()),
        Err(Error::Truncated)
    );
}

/// Dante Controller's 0x1101 to an AVIO, 2 ms then back to 1 ms; the second
/// carries leftover bytes of an earlier request between the entries and the
/// values (`captures/owner-shop/elite1-2026-12-14-dc-sets-avio-latency.pcapng`).
const DC_SET_2MS: [u8; 40] = [
    0x28, 0x09, 0x00, 0x28, 0x01, 0x46, 0x11, 0x01, 0x00, 0x00, 0x05, 0x03, 0x82, 0x05, 0x00, 0x20,
    0x02, 0x11, 0x00, 0x20, 0x83, 0x01, 0x00, 0x24, 0, 0, 0, 0, 0, 0, 0, 0, 0x00, 0x1e, 0x84, 0x80,
    0x00, 0x1e, 0x84, 0x80,
];
const DC_SET_1MS: [u8; 40] = [
    0x28, 0x09, 0x00, 0x28, 0x01, 0x49, 0x11, 0x01, 0x00, 0x00, 0x05, 0x03, 0x82, 0x05, 0x00, 0x20,
    0x02, 0x11, 0x00, 0x10, 0x83, 0x01, 0x00, 0x24, 0x82, 0x19, 0x83, 0x01, 0x83, 0x02, 0x83, 0x06,
    0x00, 0x0f, 0x42, 0x40, 0x00, 0x0f, 0x42, 0x40,
];

#[test]
fn set_latency_in_both_forms() {
    let (h, unicast, rx) = parse_set_latency(&DC_SET_2MS).unwrap();
    assert_eq!((h.protocol, h.sequence), (0x2809, 0x0146));
    assert_eq!((unicast, rx), (2_000_000, 2_000_000));
    assert_eq!(parse_set_latency(&DC_SET_1MS).unwrap().1, 1_000_000);

    // netaudio's form, which our client sends.
    let mut buf = [0u8; 64];
    let n = encode_set_latency(&mut buf, protocol::ARC, 7, 5_000_000).unwrap();
    assert_eq!(parse_set_latency(&buf[..n]).unwrap().1, 5_000_000);

    // Only the receive latency: it counts for both.
    let mut one = DC_SET_2MS;
    one[12..14].copy_from_slice(&0x0201u16.to_be_bytes());
    assert_eq!(parse_set_latency(&one).unwrap().1, 2_000_000);
    // Neither latency, a value pointer into the entries, a value past the end.
    let mut none = one;
    none[20..22].copy_from_slice(&0x0202u16.to_be_bytes());
    assert_eq!(parse_set_latency(&none), Err(Error::WrongKind));
    let mut inside = DC_SET_2MS;
    inside[15] = 0x10;
    assert_eq!(parse_set_latency(&inside), Err(Error::BadPointer));
    let mut past = DC_SET_2MS;
    past[15] = 0x26;
    assert_eq!(parse_set_latency(&past), Err(Error::Truncated));
    torture(&DC_SET_1MS, |d| {
        let _ = parse_set_latency(d);
    });
}

#[test]
fn set_latency_reply_as_an_avio_gives_it() {
    let (h, _, _) = parse_set_latency(&DC_SET_2MS).unwrap();
    let mut buf = [0u8; 64];
    let n = encode_set_latency_reply(&mut buf, &h, 2_000_000, 2_000_000).unwrap();
    let r = &buf[..n];
    assert_eq!(Header::parse(r).unwrap().0, h.reply(status::SUCCESS));
    assert_eq!(&r[10..12], &[2, 2]);
    for (row, id) in [(12, property::UNICAST_LATENCY), (16, property::RX_LATENCY)] {
        assert_eq!(u16_at(r, row), Some(id));
        let at = usize::from(u16_at(r, row + 2).unwrap());
        assert!(at >= 20);
        assert_eq!(u32_at(r, at), Some(2_000_000));
    }
}

/// AVIOAI2-61b6ac's 0x1102 answer to Dante Controller
/// (`captures/owner-shop/elite1-2026-12-14-dc-reads-avio-from-start.pcapng`).
const AVIO_DIRECTORY: [u8; 136] = [
    0x28, 0x09, 0x00, 0x88, 0x00, 0x10, 0x11, 0x02, 0x00, 0x01, 0x00, 0x1f, 0x80, 0x20, 0x00, 0x01,
    0x80, 0x21, 0x00, 0x03, 0x00, 0x22, 0x00, 0x03, 0x00, 0x23, 0x00, 0x03, 0x00, 0x24, 0x00, 0x01,
    0x80, 0x60, 0x00, 0x03, 0x00, 0x62, 0x00, 0x03, 0x00, 0x63, 0x00, 0x01, 0x02, 0x01, 0x00, 0x03,
    0x82, 0x04, 0x00, 0x03, 0x82, 0x05, 0x00, 0x03, 0x02, 0x0a, 0x00, 0x01, 0x02, 0x0b, 0x00, 0x01,
    0x02, 0x10, 0x00, 0x03, 0x02, 0x11, 0x00, 0x03, 0x02, 0x12, 0x00, 0x03, 0x02, 0x13, 0x00, 0x01,
    0x02, 0x14, 0x00, 0x01, 0x02, 0x22, 0x00, 0x03, 0x83, 0x01, 0x00, 0x03, 0x83, 0x06, 0x00, 0x01,
    0x83, 0x02, 0x00, 0x01, 0x83, 0x21, 0x00, 0x01, 0x03, 0x10, 0x00, 0x01, 0x03, 0x11, 0x00, 0x01,
    0x03, 0x12, 0x00, 0x01, 0x03, 0x03, 0x00, 0x03, 0x83, 0xf0, 0x00, 0x01, 0x06, 0x01, 0x00, 0x01,
    0x03, 0x09, 0x00, 0x01, 0x02, 0x09, 0x00, 0x01,
];

#[test]
fn property_directory_as_an_avio_gives_it() {
    let dir = PropertyDirectory::parse(&AVIO_DIRECTORY).unwrap();
    assert_eq!(dir.header.status, status::SUCCESS);
    assert_eq!(dir.entries().count(), 31);
    assert_eq!(dir.access(property::UNICAST_LATENCY), Some(access::SET));
    assert_eq!(dir.access(property::RX_LATENCY), Some(access::SET));
    assert_eq!(dir.access(property::MAX_LATENCY), Some(access::READ));
    assert_eq!(dir.access(0x0209), Some(access::READ));
    assert_eq!(dir.access(0x1234), None);

    // Ours, built from the same entries, is the same packet.
    let entries: Vec<(u16, u16)> = dir.entries().collect();
    let mut buf = [0u8; 256];
    let n =
        encode_property_directory(&mut buf, &dir.header.reply(status::REQUEST), &entries).unwrap();
    assert_eq!(&buf[..n], &AVIO_DIRECTORY[..]);
    // No entries: netaudio's answer.
    let n =
        encode_property_directory(&mut buf, &request(opcode::PROPERTY_DIRECTORY, 3), &[]).unwrap();
    assert_eq!(n, 12);
    assert_eq!(
        PropertyDirectory::parse(&buf[..n])
            .unwrap()
            .entries()
            .count(),
        0
    );

    // More entries counted than the packet holds.
    let mut over = AVIO_DIRECTORY;
    over[11] = 32;
    assert_eq!(PropertyDirectory::parse(&over), Err(Error::Truncated));
    torture(&AVIO_DIRECTORY, |d| {
        if let Ok(dir) = PropertyDirectory::parse(d) {
            let _ = dir.entries().count();
        }
    });
}
