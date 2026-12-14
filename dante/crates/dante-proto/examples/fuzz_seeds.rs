//! Writes valid packets as seed corpora for the fuzz targets, so the fuzzer
//! starts from packets that parse and reaches deeper code sooner.
//!
//!   cargo run -p dante-proto --example fuzz_seeds -- fuzz/corpus

use dante_proto::arc::{self, opcode, Format, Header, RxRecord};
use dante_proto::discovery::{self, Device, TxChannel};
use dante_proto::flow::{self, Allocate, Endpoint, RemapRequest, StopRequest};
use dante_proto::mdns::{Browser, Responder};
use dante_proto::media::{self, MediaHeader};
use std::{env, fs, path::Path};

/// UDP payloads to or from port 5353 in an Ethernet pcap.
fn mdns_payloads(pcap: &[u8]) -> Vec<&[u8]> {
    udp_payloads(pcap, 5353)
}

/// UDP payloads to or from `port` in an Ethernet pcap.
fn udp_payloads(pcap: &[u8], port: u16) -> Vec<&[u8]> {
    let le32 = |at: usize| u32::from_le_bytes(pcap[at..at + 4].try_into().unwrap());
    let mut out = Vec::new();
    let mut pos = 24;
    while pos + 16 <= pcap.len() {
        let len = le32(pos + 8) as usize;
        let frame = &pcap[pos + 16..pos + 16 + len];
        pos += 16 + len;
        if frame[12..14] != [0x08, 0x00] || frame[23] != 17 {
            continue;
        }
        let udp = 14 + usize::from(frame[14] & 0x0F) * 4;
        let ports = [
            u16::from_be_bytes([frame[udp], frame[udp + 1]]),
            u16::from_be_bytes([frame[udp + 2], frame[udp + 3]]),
        ];
        if ports.contains(&port) {
            out.push(&frame[udp + 8..]);
        }
    }
    out
}

/// mDNS seeds: Virgil's packets from the captures, and what our responder
/// and browser send for a small device.
fn dns_seeds(root: &Path) {
    let mut packets: Vec<Vec<u8>> = Vec::new();
    for pcap in [
        &include_bytes!("../../../captures/virgil-0.8.7/virgil-0.8.7-mdns-browse.pcap")[..],
        include_bytes!("../../../captures/virgil-0.8.7/virgil-0.8.7-mdns-4ch.pcap"),
    ] {
        packets.extend(mdns_payloads(pcap).into_iter().map(<[u8]>::to_vec));
    }
    let channels = [
        TxChannel {
            default_name: "01",
            name: "TX 1",
        },
        TxChannel {
            default_name: "02",
            name: "02",
        },
    ];
    let device = Device::new("seed", [1; 8], "virgil-dante", "seed", &channels);
    let mut responder = Responder::new("seed", [10, 77, 0, 1], 1).unwrap();
    device.publish(&mut responder, 0).unwrap();
    responder.start(0);
    let mut browser = Browser::new(2);
    browser.browse(&discovery::CHAN, 0).unwrap();
    let mut now = 0;
    while now < 3000 {
        responder.poll(now);
        browser.poll(now);
        while let Some(t) = responder.pop_transmit() {
            packets.push(t.packet);
        }
        while let Some(t) = browser.pop_transmit() {
            packets.push(t.packet);
        }
        now += 50;
    }
    for (i, packet) in packets.iter().enumerate() {
        save(root, "dns_message", &format!("m{i:02}"), packet);
        for control in [0u8, 1] {
            let mut seeded = vec![control];
            seeded.extend_from_slice(packet);
            save(root, "mdns_handle", &format!("m{i:02}_{control}"), &seeded);
        }
    }
}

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

    dns_seeds(root);
    control_seeds(root);
    flow_table_seeds(root);

    println!("seeds written to {}", root.display());
}

/// Control seeds: Virgil's ARC, cmc and conmon packets from the M3 captures,
/// and our own requests for each opcode a device answers.
fn control_seeds(root: &Path) {
    use dante_proto::arc::{protocol, Route};
    let captures: [&[u8]; 2] = [
        include_bytes!("../../../captures/virgil-0.8.7/virgil-0.8.7-m3-control-4ch.pcap"),
        include_bytes!("../../../captures/virgil-0.8.7/virgil-0.8.7-m3-control-64ch.pcap"),
    ];
    let mut arc_packets: Vec<Vec<u8>> = Vec::new();
    let mut conmon_packets: Vec<Vec<u8>> = Vec::new();
    for pcap in captures {
        arc_packets.extend(
            udp_payloads(pcap, arc::PORT)
                .into_iter()
                .map(<[u8]>::to_vec),
        );
        for port in [8800, 8702, 8708] {
            conmon_packets.extend(udp_payloads(pcap, port).into_iter().map(<[u8]>::to_vec));
        }
    }
    let mut buf = vec![0u8; arc::MAX_PACKET];
    let mut ours = |n: usize, buf: &[u8]| arc_packets.push(buf[..n].to_vec());
    ours(
        arc::encode_set_device_name(&mut buf, protocol::ARC, 1, Some("stage-left")).unwrap(),
        &buf,
    );
    ours(
        arc::encode_set_device_name(&mut buf, protocol::ARC, 1, None).unwrap(),
        &buf,
    );
    let ids = [0x0210, 0x0213, 0x0214, 0x8205, 0x8301, 0x8021];
    ours(
        arc::encode_property_request(&mut buf, protocol::ARC, 2, &ids).unwrap(),
        &buf,
    );
    ours(
        arc::encode_set_latency(&mut buf, protocol::ARC, 3, 2_000_000).unwrap(),
        &buf,
    );
    ours(
        arc::encode_rename(&mut buf, protocol::ARC, 4, true, 1, Some("Kick In")).unwrap(),
        &buf,
    );
    ours(
        arc::encode_rename(&mut buf, protocol::ARC, 5, false, 2, None).unwrap(),
        &buf,
    );
    ours(
        arc::encode_clear(&mut buf, protocol::ARC, 6, 3).unwrap(),
        &buf,
    );
    let routes = [Route {
        rx_channel: 2,
        source: Some(("01", "virgil-b")),
    }];
    ours(
        arc::encode_subscribe(&mut buf, protocol::ARC, 7, &routes).unwrap(),
        &buf,
    );
    for op in [
        opcode::TX_CHANNELS,
        opcode::TX_NAMES,
        opcode::RX_CHANNELS,
        opcode::TX_FLOWS,
    ] {
        ours(
            arc::encode_range_request(&mut buf, protocol::ARC, 8, op, &[(1, 0)]).unwrap(),
            &buf,
        );
    }
    for op in [
        opcode::CHANNEL_COUNTS,
        opcode::DEVICE_INFO,
        opcode::PROPERTY_DIRECTORY,
    ] {
        ours(arc::encode_header(&mut buf, request(op)).unwrap(), &buf);
    }
    let directory = [
        (arc::property::UNICAST_LATENCY, arc::access::SET),
        (arc::property::MAX_LATENCY, arc::access::READ),
    ];
    ours(
        arc::encode_property_directory(&mut buf, &request(opcode::PROPERTY_DIRECTORY), &directory)
            .unwrap(),
        &buf,
    );
    // Multicast transmit flows: 0x2201, 0x2202 and a 0x2200 list.
    let mc = arc::flows::TxFlow {
        flow: 64,
        flags: 2,
        sample_rate: 48_000,
        bits: 24,
        address: [239, 255, 184, 224],
        port: 4321,
        frames_per_packet: 16,
        name: "64_0",
        channels: &[1, 2],
    };
    let n =
        arc::flows::encode_create(&mut buf, arc::protocol::ARC_2729, 3, 64, 2, &[1, 2]).unwrap();
    save(root, "arc_tx_flows", "create", &buf[..n]);
    ours(n, &buf);
    let n = arc::flows::encode_delete(&mut buf, arc::protocol::ARC_2729, 4, 64).unwrap();
    save(root, "arc_tx_flows", "delete", &buf[..n]);
    ours(n, &buf);
    let n = arc::flows::encode_tx_flows(&mut buf, &request(opcode::TX_FLOWS), 16, &[mc, mc], false)
        .unwrap();
    save(root, "arc_tx_flows", "list", &buf[..n]);
    for (i, packet) in arc_packets.iter().enumerate() {
        save(root, "arc_device_requests", &format!("p{i:03}"), packet);
        // control_answer: device byte, then the datagram.
        let mut seed = vec![(i % 4) as u8];
        seed.extend_from_slice(packet);
        save(root, "control_answer", &format!("p{i:03}"), &seed);
    }
    for (i, packet) in conmon_packets.iter().enumerate() {
        save(root, "conmon", &format!("p{i:03}"), packet);
    }
    println!(
        "control seeds: {} arc, {} conmon",
        arc_packets.len(),
        conmon_packets.len()
    );
}

/// Flow-table seeds: Virgil's flow requests and replies from the 64-channel
/// capture, joined with 0xA5 as the targets split them, and for the
/// receiver a setup of eight route bytes in front.
fn flow_table_seeds(root: &Path) {
    let pcap: &[u8] =
        include_bytes!("../../../captures/virgil-0.8.7/virgil-0.8.7-control-64ch.pcap");
    let packets = udp_payloads(pcap, flow::PORT);
    let (requests, replies): (Vec<&[u8]>, Vec<&[u8]>) = packets
        .iter()
        .partition(|p| p.len() > 10 && p[8..10] == [0, 0]);
    let mut joined = Vec::new();
    for (i, packet) in requests.iter().take(8).enumerate() {
        save(root, "flow_transmit", &format!("virgil_{i}"), packet);
        joined.extend_from_slice(packet);
        joined.push(0xA5);
    }
    save(root, "flow_transmit", "virgil_all", &joined);
    let setup = [0x61u8, 0x62, 0x63, 0x64, 0xE1, 0xE2, 0x45, 0x00];
    for (i, reply) in replies.iter().take(4).enumerate() {
        let mut seed = setup.to_vec();
        seed.extend_from_slice(reply);
        save(root, "flow_receive", &format!("virgil_reply_{i}"), &seed);
    }
    let mut buf = [0u8; 64];
    let header = flow::parse_header(requests[0]).unwrap();
    let n = flow::encode_allocate_reply(&mut buf, &header, 0x0001, 1, 1, &[1]).unwrap();
    let mut seed = setup.to_vec();
    seed.extend_from_slice(&buf[..n]);
    save(root, "flow_receive", "ours", &seed);
}
