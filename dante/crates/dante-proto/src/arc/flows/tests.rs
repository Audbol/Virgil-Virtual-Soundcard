use super::*;
use crate::arc::protocol;
use crate::testutil::torture;

// Recorded: captures/owner-shop/elite1-2026-12-14-dc-multicast-flow-virgil-pi4.pcapng
// (Dante Controller on Elite1 and released Virgil on a Raspberry Pi) and
// captures/owner-pc/owner-pc-2026-12-14-dc-creates-flow-on-vd-home.pcapng.
const DC_CREATE_PI: &str = "2729003c0125220100000101001000800040000200000000000000000000000200010002002800000a00000000000000000000000000000000010000";
const DC_CREATE_HOME: &str = "2729003c0667220100000101001000000040000200000000000000000000000200010002002800000a00000000000000000000000000000000010000";
const PI_CREATE_REPLY: &str = "27290010012522010001000100000040";
const PI_FLOWS: &str = "272900680126220000011001005000000000000000000000000000000000000000000000000000000000000036345f3000000000800210e1efffb8e00a000001000000000010002c0000000000000000004000020000bb800000001800010002003400010002003c";
const DC_DELETE: &str = "27290010012822020000000100000040";
const PI_DELETE_REPLY: &str = "2729000a012822020001";

fn bytes(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

const PI_FLOW: TxFlow<'static> = TxFlow {
    flow: 64,
    flags: 0x0002,
    sample_rate: 48_000,
    bits: 24,
    address: [239, 255, 184, 224],
    port: 4321,
    frames_per_packet: 16,
    name: "64_0",
    channels: &[1, 2],
};

#[test]
fn dante_controllers_create_requests_parse() {
    for hex in [DC_CREATE_PI, DC_CREATE_HOME] {
        let packet = bytes(hex);
        let (header, request) = CreateFlow::parse(&packet).unwrap();
        assert_eq!(header.protocol, protocol::ARC_2729);
        assert_eq!(request.flow, 64);
        assert_eq!(request.flags, 0x0002);
        assert_eq!(request.sample_rate, 0);
        assert_eq!(request.encoding, 0);
        assert_eq!(request.frames_per_packet, 0);
        assert_eq!(request.media_class, 1);
        assert_eq!(request.label, None);
        assert_eq!(request.channel_count(), 2);
        assert!(request.channels().eq([1, 2]));
        assert_eq!(request.addresses().count(), 0);
    }
}

#[test]
fn create_request_round_trips() {
    let mut buf = [0u8; 128];
    let n = encode_create(&mut buf, protocol::ARC_2729, 0x0667, 64, 0x0002, &[1, 2]).unwrap();
    assert_eq!(&buf[..n], &bytes(DC_CREATE_HOME)[..]);
}

#[test]
fn create_request_with_addresses_and_label() {
    // netaudio's layout [na] commands/flows.rs: an address and a label.
    let mut p = vec![0u8; 72];
    p[..10].copy_from_slice(&[0x27, 0x29, 0, 72, 0, 9, 0x22, 0x01, 0, 0]);
    p[10..12].copy_from_slice(&0x0101u16.to_be_bytes());
    p[16..18].copy_from_slice(&3u16.to_be_bytes());
    p[18..20].copy_from_slice(&0x0006u16.to_be_bytes());
    p[28..30].copy_from_slice(&1u16.to_be_bytes());
    p[30..32].copy_from_slice(&1u16.to_be_bytes());
    p[32..34].copy_from_slice(&64u16.to_be_bytes()); // the address
    p[34..36].copy_from_slice(&5u16.to_be_bytes()); // channel 5
    p[36..38].copy_from_slice(&40u16.to_be_bytes()); // the block
    p[40] = BLOCK_TAG;
    p[48..50].copy_from_slice(&32u16.to_be_bytes());
    p[50..52].copy_from_slice(&60u16.to_be_bytes()); // the label
    p[56..58].copy_from_slice(&3u16.to_be_bytes());
    p[60..63].copy_from_slice(b"mc\0");
    p[64..72].copy_from_slice(&[8, 2, 0x10, 0xE1, 239, 1, 2, 3]);
    let (_, request) = CreateFlow::parse(&p).unwrap();
    assert_eq!(request.flow, 3);
    assert_eq!(request.label, Some("mc"));
    assert_eq!(request.frames_per_packet, 32);
    assert_eq!(request.media_class, 3);
    assert!(request.channels().eq([5]));
    assert!(request.addresses().eq([([239, 1, 2, 3], 4321)]));
}

#[test]
fn create_request_refusals() {
    let good = bytes(DC_CREATE_PI);
    let with = |at: usize, value: u8| {
        let mut p = good.clone();
        p[at] = value;
        CreateFlow::parse(&p).map(|_| ())
    };
    assert_eq!(with(11, 0x02), Err(Error::BadValue)); // not 0x0101
    assert_eq!(with(17, 0), Err(Error::BadValue)); // flow 0
    assert_eq!(with(31, 0), Err(Error::BadCount)); // no channels
    assert_eq!(with(29, 3), Err(Error::BadCount)); // three addresses
    assert_eq!(with(35, 0), Err(Error::BadValue)); // channel 0
    assert_eq!(with(37, 0x10), Err(Error::BadPointer)); // block in the table
    assert_eq!(with(37, 0x30), Err(Error::Truncated)); // block past the end
    assert_eq!(with(40, 0x0B), Err(Error::BadValue)); // block tag
    let mut unterminated = good.clone();
    unterminated[51] = 0x3B; // a label in the last byte, not NUL
    unterminated[59] = 0x41;
    assert_eq!(
        CreateFlow::parse(&unterminated).map(|_| ()),
        Err(Error::Unterminated)
    );
    assert_eq!(
        CreateFlow::parse(&bytes(PI_CREATE_REPLY)).map(|_| ()),
        Err(Error::WrongDirection)
    );
    torture(&good, |p| {
        if let Ok((_, r)) = CreateFlow::parse(p) {
            assert!(r.channels().count() == r.channel_count());
            r.addresses().for_each(drop);
        }
    });
}

#[test]
fn create_reply_as_released_virgil_gives_it() {
    let (header, _) = CreateFlow::parse(&bytes(DC_CREATE_PI)).unwrap();
    let mut buf = [0u8; 32];
    let n = encode_create_reply(&mut buf, &header, 64).unwrap();
    assert_eq!(&buf[..n], &bytes(PI_CREATE_REPLY)[..]);
    assert_eq!(
        encode_create_reply(&mut buf[..15], &header, 64),
        Err(Error::NoSpace)
    );
}

#[test]
fn delete_round_trips() {
    let packet = bytes(DC_DELETE);
    let (header, flow) = parse_delete(&packet).unwrap();
    assert_eq!((header.sequence, flow), (0x0128, 64));
    let mut buf = [0u8; 32];
    let n = encode_delete(&mut buf, protocol::ARC_2729, 0x0128, 64).unwrap();
    assert_eq!(&buf[..n], &packet[..]);
    let n = super::super::encode_header(&mut buf, header.reply(status::SUCCESS)).unwrap();
    assert_eq!(&buf[..n], &bytes(PI_DELETE_REPLY)[..]);
    let mut short = packet[..15].to_vec();
    short[3] = 15;
    assert_eq!(parse_delete(&short).map(|_| ()), Err(Error::Truncated));
    let mut long = packet.clone();
    long.extend_from_slice(&[0, 0]);
    long[3] = 18;
    assert_eq!(parse_delete(&long).map(|_| ()), Err(Error::BadLength));
    let mut zero = packet.clone();
    zero[15] = 0;
    assert_eq!(parse_delete(&zero).map(|_| ()), Err(Error::BadValue));
    torture(&packet, |p| {
        let _ = parse_delete(p);
    });
}

#[test]
fn flow_list_as_released_virgil_gives_it() {
    let (header, _) = Header::parse(&bytes("27290010012622000000000100010000")).unwrap();
    let mut buf = [0u8; 256];
    let n = encode_tx_flows(&mut buf, &header, 16, &[PI_FLOW], false).unwrap();
    let mut expected = bytes(PI_FLOWS);
    // We write the address tag as the AVIO and netaudio do (8, 2); released
    // Virgil writes 0x80 there.
    expected[52] = 0x08;
    assert_eq!(&buf[..n], &expected[..]);

    for packet in [&buf[..n], &bytes(PI_FLOWS)[..]] {
        let flows = TxFlows::parse(packet).unwrap();
        assert_eq!(flows.len(), 1);
        let flow = flows.get(0).unwrap();
        assert_eq!(
            (flow.flow, flow.flags, flow.sample_rate, flow.bits),
            (64, 2, 48_000, 24)
        );
        assert_eq!((flow.address, flow.port), ([239, 255, 184, 224], 4321));
        assert_eq!((flow.frames_per_packet, flow.name), (16, Some("64_0")));
        assert!(flow.channels().eq([1, 2]));
        assert_eq!(flows.get(1), None);
    }
    torture(&expected, |p| {
        if let Ok(flows) = TxFlows::parse(p) {
            for i in 0..flows.len() {
                flows.get(i).unwrap().channels().for_each(drop);
            }
        }
    });
}

#[test]
fn flow_list_pages() {
    let (header, _) = Header::parse(&bytes("27290010012622000000000100010000")).unwrap();
    let mut buf = [0u8; 2048];
    let flows = [PI_FLOW; 3];
    assert_eq!(
        encode_tx_flows(&mut buf, &header, 2, &flows, false),
        Err(Error::BadCount)
    );
    let n = encode_tx_flows(&mut buf, &header, 2, &flows[..2], true).unwrap();
    let list = TxFlows::parse(&buf[..n]).unwrap();
    assert_eq!(list.header.status, status::MORE_PAGES);
    assert_eq!(list.len(), 2);
    assert_eq!(
        encode_tx_flows(&mut buf[..100], &header, 2, &flows[..2], false),
        Err(Error::NoSpace)
    );
    let n = encode_tx_flows(&mut buf, &header, 16, &[], false).unwrap();
    assert_eq!(n, 44);
}
