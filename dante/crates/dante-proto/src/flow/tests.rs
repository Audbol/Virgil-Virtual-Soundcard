use super::*;
use crate::testutil::torture;

const ENDPOINT: Endpoint = Endpoint {
    family: FAMILY_IPV4,
    port: 5004,
    address: [10, 0, 0, 2],
};

#[test]
fn allocate_matches_netaudio_builder() {
    // netaudio `source_control::allocate` for host "rx", flow "f", 48 kHz,
    // 24 bit, 16 frames per packet, slots [1, 2], media to 10.0.0.2:5004.
    let expected: &[u8] = &[
        0x11, 0x02, 0x00, 0x48, 0x00, 0x01, 0x01, 0x00, 0x00, 0x00, // header
        0x00, 0x34, // host name pointer
        0x00, 0x00, 0xBB, 0x80, // sample rate
        0x00, 0x00, 0x00, 0x18, // bits
        0x00, 0x01, 0x00, 0x02, // interfaces, slots
        0x00, 0x40, // endpoint pointer
        0x00, 0x01, 0x00, 0x02, // slots
        0x00, 0x20, // block pointer
        0x0A, 0x00, 0x00, 0x02, 0x00, 0x10, 0x00, 0x37, // block
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, //
        b'r', b'x', 0, b'f', 0, // names
        0, 0, 0, 0, 0, 0, 0, // padding to 8
        0x08, 0x02, 0x13, 0x8C, 10, 0, 0, 2, // endpoint
    ];
    let allocate = Allocate {
        sequence: 1,
        host_name: "rx",
        flow_name: "f",
        sample_rate: 48_000,
        bits: 24,
        frames_per_packet: 16,
        slots: &[1, 2],
        endpoints: &[ENDPOINT],
    };
    let mut buf = [0u8; MAX_PACKET];
    let n = allocate.encode(&mut buf).unwrap();
    assert_eq!(&buf[..n], expected);

    let parsed = AllocateRequest::parse(expected).unwrap();
    assert_eq!(parsed.header.protocol, REVISION);
    assert_eq!(parsed.host_name, "rx");
    assert_eq!(parsed.flow_name, "f");
    assert_eq!((parsed.sample_rate, parsed.bits), (48_000, 24));
    assert_eq!(parsed.frames_per_packet, 16);
    assert!(parsed.slots().eq([1, 2]));
    assert_eq!(parsed.interface_count(), 1);
    assert!(parsed.endpoints().eq([ENDPOINT]));
    assert!(ENDPOINT.is_unicast_ipv4());
    torture(expected, |p| {
        if let Ok(r) = AllocateRequest::parse(p) {
            let _ = (r.slots().count(), r.endpoints().count());
        }
    });
}

#[test]
fn allocate_follows_the_block_pointer() {
    // Strings and endpoint first, the parameter block last: positions differ
    // from netaudio's builder, so only pointers lead to the right fields.
    let packet: &[u8] = &[
        0x11, 0x02, 0x00, 0x40, 0x00, 0x07, 0x01, 0x00, 0x00, 0x00, // header
        0x00, 0x1E, // host name at 30
        0x00, 0x00, 0xAC, 0x44, // 44.1 kHz
        0x00, 0x00, 0x00, 0x20, // 32 bit
        0x00, 0x01, 0x00, 0x01, // 1 interface, 1 slot
        0x00, 0x20, // endpoint at 32
        0x00, 0x03, // slot: tx channel 3
        0x00, 0x2C, // block at 44
        b'h', 0, // 30: host name
        0x08, 0x02, 0x10, 0x00, 192, 168, 1, 20, // 32: endpoint
        b'f', b'l', 0, 0, // 40: flow name
        0x0A, 0x00, 0x00, 0x02, 0x00, 0x20, 0x00, 0x28, // 44: block
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    ];
    let parsed = AllocateRequest::parse(packet).unwrap();
    assert_eq!(parsed.header.sequence, 7);
    assert_eq!(parsed.host_name, "h");
    assert_eq!(parsed.flow_name, "fl");
    assert_eq!((parsed.sample_rate, parsed.bits), (44_100, 32));
    assert_eq!(parsed.frames_per_packet, 32);
    assert!(parsed.slots().eq([3]));
    assert!(parsed
        .endpoints()
        .eq([Endpoint::ipv4([192, 168, 1, 20], 4096)]));

    // A block pointer into the fixed part is refused.
    let mut bad = packet.to_vec();
    bad[29] = 0x1C;
    assert_eq!(AllocateRequest::parse(&bad), Err(Error::BadPointer));
    torture(packet, |p| {
        let _ = AllocateRequest::parse(p);
    });
}

#[test]
fn allocate_reply() {
    let request = Header {
        protocol: REVISION,
        sequence: 1,
        opcode: opcode::ALLOCATE,
        status: 0,
    };
    let mut buf = [0u8; MAX_PACKET];
    // netaudio `allocation_committed` for flow 3, generation 0x01020304.
    let n =
        encode_allocate_reply(&mut buf, &request, status::SUCCESS, 3, 0x0102_0304, &[1]).unwrap();
    assert_eq!(
        &buf[..n],
        &[
            0x11, 0x02, 0x00, 0x18, 0x00, 0x01, 0x01, 0x00, 0x00, 0x01, 0x00, 0x03, 0x01, 0x02,
            0x03, 0x04, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00
        ]
    );
    let reply = AllocateReply::parse(&buf[..n]).unwrap();
    assert_eq!(reply.handle, Some((3, 0x0102_0304)));
    assert!(reply.outcomes().eq([1]));
    torture(&buf[..n], |p| {
        if let Ok(r) = AllocateReply::parse(p) {
            let _ = r.outcomes().count();
        }
    });

    // Failure replies are header-only.
    let n = encode_status(&mut buf, &request, status::RESOURCE_UNAVAILABLE).unwrap();
    assert_eq!(n, 10);
    let reply = AllocateReply::parse(&buf[..n]).unwrap();
    assert_eq!(reply.header.status, status::RESOURCE_UNAVAILABLE);
    assert_eq!(reply.handle, None);
    // A request is not a reply.
    assert_eq!(
        encode_allocate_reply(&mut buf, &request, status::NO_CHANNEL, 1, 1, &[1]),
        Err(Error::BadValue)
    );
}

#[test]
fn stop_and_remap() {
    let mut buf = [0u8; MAX_PACKET];
    let n = StopRequest::encode(&mut buf, 4, 3, 9).unwrap();
    assert_eq!(
        &buf[..n],
        &[
            0x11, 0x02, 0x00, 0x10, 0x00, 0x04, 0x01, 0x01, 0x00, 0x00, 0x00, 0x03, 0x00, 0x00,
            0x00, 0x09
        ]
    );
    let stop = StopRequest::parse(&buf[..n]).unwrap();
    assert_eq!((stop.flow_id, stop.generation), (3, 9));
    let r = encode_status(&mut buf, &stop.header, status::SUCCESS).unwrap();
    assert_eq!(parse_stop_reply(&buf[..r]).unwrap().status, status::SUCCESS);

    let n = RemapRequest::encode(&mut buf, 5, 3, 9, &[4, 0, 6]).unwrap();
    assert_eq!(n, 24);
    let remap = RemapRequest::parse(&buf[..n]).unwrap();
    assert_eq!((remap.flow_id, remap.generation), (3, 9));
    assert!(remap.slots().eq([4, 0, 6]));
    torture(&buf[..n], |p| {
        if let Ok(r) = RemapRequest::parse(p) {
            let _ = r.slots().count();
        }
    });
    let header = remap.header;
    let n = RemapReply::encode(&mut buf, &header, status::UNKNOWN_CHANNEL, 3, 9).unwrap();
    assert_eq!(n, 22);
    let reply = RemapReply::parse(&buf[..n]).unwrap();
    assert_eq!(reply.handle, Some((3, 9)));
    assert_eq!(reply.header.status, status::UNKNOWN_CHANNEL);
}

#[test]
fn framing_is_strict() {
    let mut buf = [0u8; MAX_PACKET + 1];
    let n = StopRequest::encode(&mut buf, 1, 1, 1).unwrap();
    // Datagram longer than declared.
    assert_eq!(StopRequest::parse(&buf[..n + 1]), Err(Error::BadLength));
    // Over 1400 bytes.
    buf[2..4].copy_from_slice(&((MAX_PACKET + 1) as u16).to_be_bytes());
    assert_eq!(parse_header(&buf[..MAX_PACKET + 1]), Err(Error::BadLength));
    // Wrong opcode and wrong direction.
    let n = StopRequest::encode(&mut buf, 1, 1, 1).unwrap();
    assert_eq!(RemapRequest::parse(&buf[..n]), Err(Error::WrongKind));
    assert_eq!(parse_stop_reply(&buf[..n]), Err(Error::WrongDirection));
}
