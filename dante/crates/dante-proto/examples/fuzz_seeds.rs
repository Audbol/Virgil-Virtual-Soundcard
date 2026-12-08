//! Writes valid packets as seed corpora for the fuzz targets, so the fuzzer
//! starts from packets that parse and reaches deeper code sooner.
//!
//!   cargo run -p dante-proto --example fuzz_seeds -- fuzz/corpus

use dante_proto::arc::{self, opcode, Format, Header, RxRecord};
use dante_proto::flow::{self, Allocate, Endpoint, RemapRequest, StopRequest};
use dante_proto::media::{self, MediaHeader};
use std::{env, fs, path::Path};

fn save(root: &Path, target: &str, name: &str, bytes: &[u8]) {
    let dir = root.join(target);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(name), bytes).unwrap();
}

fn request(op: u16) -> Header {
    Header {
        protocol: arc::protocol::ARC,
        sequence: 1,
        opcode: op,
        status: 0,
    }
}

const FORMAT: Format = Format {
    sample_rate: 48_000,
    bits: 24,
};

fn main() {
    let root = env::args().nth(1).unwrap_or_else(|| "fuzz/corpus".into());
    let root = Path::new(&root);
    let mut buf = vec![0u8; arc::MAX_PACKET];

    // ARC header and range requests.
    let n = arc::encode_header(&mut buf, request(opcode::CHANNEL_COUNTS)).unwrap();
    save(root, "arc_header", "query", &buf[..n]);
    for (name, op, ranges) in [
        ("rx_page", opcode::RX_CHANNELS, &[(17u16, 0u16)][..]),
        ("tx_names", opcode::TX_NAMES, &[(1, 64)][..]),
        (
            "several",
            opcode::TX_CHANNELS,
            &[(1, 4), (0, 9), (33, 0)][..],
        ),
    ] {
        let n = arc::encode_range_request(&mut buf, arc::protocol::ARC, 2, op, ranges).unwrap();
        save(root, "arc_header", name, &buf[..n]);
    }

    // 0x1000 and 0x1002.
    let counts = arc::ChannelCounts {
        tx: 64,
        rx: 64,
        tx_flow_slots: 8,
        rx_flow_slots: 8,
        tx_flows: 32,
        rx_flows: 32,
        interfaces: 1,
        ..Default::default()
    };
    let n = counts
        .encode(&mut buf, &request(opcode::CHANNEL_COUNTS))
        .unwrap();
    save(root, "arc_channel_counts", "counts", &buf[..n]);
    let n = arc::encode_device_name(&mut buf, &request(opcode::DEVICE_NAME), "virgil-a").unwrap();
    save(root, "arc_device_name", "name", &buf[..n]);

    // 0x2000 pages.
    let mut page =
        arc::TxChannelsPageWriter::new(&mut buf, &request(opcode::TX_CHANNELS), 32, FORMAT)
            .unwrap();
    for i in 1..=32u16 {
        page.push(i, 0, &format!("TX {i}")).unwrap();
    }
    let n = page.finish(true).unwrap();
    save(root, "arc_tx_channels", "full_page", &buf[..n]);
    let older: &[u8] = &[
        0x27, 0xFF, 0x00, 0x1A, 0x00, 0x01, 0x20, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x18, 0x00, 0x00, 0x00, 0x00, b'a', 0,
    ];
    save(root, "arc_tx_channels", "older_form", older);

    // 0x3000 pages.
    let mut page =
        arc::RxChannelsPageWriter::new(&mut buf, &request(opcode::RX_CHANNELS), 16, FORMAT)
            .unwrap();
    for i in 1..=16u16 {
        let name = format!("RX {i}");
        page.push(&RxRecord {
            number: i,
            flags: arc::RX_FLAG_RENAME_PROHIBITED,
            subscription: (i % 2 == 0).then_some(("TX 1", "virgil-b")),
            name: &name,
            available_interfaces: 1,
            asserted_interfaces: 1,
            subscription_status: 0x0101,
        })
        .unwrap();
    }
    let n = page.finish(false).unwrap();
    save(root, "arc_rx_channels", "page", &buf[..n]);

    // 0x2010 pages.
    let mut page = arc::TxNamesPageWriter::new(&mut buf, &request(opcode::TX_NAMES), 8).unwrap();
    for (i, name) in ["Kick", "Snare", "Hat"].iter().enumerate() {
        page.push(i as u16 + 1, name).unwrap();
    }
    let n = page.finish(false).unwrap();
    save(root, "arc_tx_names", "names", &buf[..n]);
    let older: &[u8] = &[
        0x27, 0xFF, 0x00, 0x1C, 0x00, 0x01, 0x20, 0x10, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x01, 0x00, 0x18, 0x00, 0x00, 0x00, 0x02, 0x00, 0x1A, b'x', 0, b'y', 0,
    ];
    save(root, "arc_tx_names", "older_form", older);

    // 0x3010 requests: a route and a clear.
    let routes = [
        arc::Route {
            rx_channel: 1,
            source: Some(("01", "virgil-a")),
        },
        arc::Route {
            rx_channel: 2,
            source: None,
        },
    ];
    let n = arc::encode_subscribe(&mut buf, arc::protocol::ARC, 1, &routes).unwrap();
    save(root, "arc_subscribe", "two_routes", &buf[..n]);

    // Flow control.
    let endpoints = [Endpoint::ipv4([10, 77, 0, 2], 14_000)];
    let n = Allocate {
        sequence: 1,
        host_name: "virgil-b",
        flow_name: "flow-1",
        sample_rate: 48_000,
        bits: 24,
        frames_per_packet: 48,
        slots: &[1, 2, 3, 4, 0, 0, 7, 8],
        endpoints: &endpoints,
    }
    .encode(&mut buf)
    .unwrap();
    save(root, "flow_allocate", "allocate", &buf[..n]);
    let (header, _) = Header::parse(&buf[..n]).unwrap();
    let n =
        flow::encode_allocate_reply(&mut buf, &header, flow::status::SUCCESS, 1, 7, &[1]).unwrap();
    save(root, "flow_allocate", "reply", &buf[..n]);
    let n = flow::encode_status(&mut buf, &header, flow::status::RESOURCE_UNAVAILABLE).unwrap();
    save(root, "flow_allocate", "refused", &buf[..n]);

    let n = StopRequest::encode(&mut buf, 3, 1, 7).unwrap();
    save(root, "flow_stop_remap", "stop", &buf[..n]);
    let (stop, _) = Header::parse(&buf[..n]).unwrap();
    let n = flow::encode_status(&mut buf, &stop, flow::status::SUCCESS).unwrap();
    save(root, "flow_stop_remap", "stop_reply", &buf[..n]);
    let n = RemapRequest::encode(&mut buf, 4, 1, 7, &[2, 1, 0, 4]).unwrap();
    save(root, "flow_stop_remap", "remap", &buf[..n]);
    let (remap, _) = Header::parse(&buf[..n]).unwrap();
    let n = flow::RemapReply::encode(&mut buf, &remap, flow::status::SUCCESS, 1, 7).unwrap();
    save(root, "flow_stop_remap", "remap_reply", &buf[..n]);

    // Media: 2 channels × 6 frames of 24-bit, and a keepalive.
    let mut packet = vec![0u8; media::HEADER_LEN + 2 * 6 * 3];
    MediaHeader::from_frame(48_000 * 1_700_000_000 + 123, 48_000)
        .unwrap()
        .write(&mut packet)
        .unwrap();
    let samples: Vec<i32> = (0..12).map(|i| i * 0x0101_0100).collect();
    media::encode24(&samples, &mut packet[media::HEADER_LEN..]);
    save(root, "media", "pcm24", &packet);
    save(root, "media", "keepalive", media::KEEPALIVE);

    println!("seeds written to {}", root.display());
}
