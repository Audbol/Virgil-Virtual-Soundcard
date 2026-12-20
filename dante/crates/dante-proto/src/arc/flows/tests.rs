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

// Recorded: captures/owner-shop/elite1-2026-12-14-dc-virgil-pi4-receives-multicast.pcapng,
// frame 192: released Virgil's 0x3200 answer on a Raspberry Pi while
// AVIOAI2's two-channel multicast flow fed its receive channel 1.
const PI_RX_FLOWS: &str = "2729006201823200000110010048000000000000000000000000000000000000000000000000000000000000800210e1c0a808f50009000108000000001e84800000000000010000000100010000bb8000000018000100020001002c004400460034";

/// Record `i` of a 0x3200 answer, its pointers followed: (flow, flags,
/// rate, bits, interfaces, word count), the address block, each slot's
/// bitmap, the status block, and every pointer it holds.
#[allow(clippy::type_complexity)]
fn rx_record(p: &[u8], i: usize) -> ([u32; 6], Vec<u8>, Vec<Vec<u8>>, Vec<u8>, Vec<usize>) {
    let word = |at: usize| usize::from(u16::from_be_bytes([p[at], p[at + 1]]));
    let r = word(12 + 2 * i);
    let slots = word(r + 14);
    let words = word(r + 16);
    let fields = [
        word(r) as u32,
        word(r + 2) as u32,
        u32::from_be_bytes([p[r + 4], p[r + 5], p[r + 6], p[r + 7]]),
        word(r + 10) as u32,
        word(r + 12) as u32,
        words as u32,
    ];
    let pointers: Vec<usize> = (0..slots + 2).map(|k| word(r + 18 + 2 * k)).collect();
    let address = p[pointers[0]..pointers[0] + 8].to_vec();
    let bitmaps = (0..slots)
        .map(|k| p[pointers[1 + k]..pointers[1 + k] + 2 * words].to_vec())
        .collect();
    let status = p[pointers[slots + 1]..pointers[slots + 1] + 16].to_vec();
    (fields, address, bitmaps, status, pointers)
}

#[test]
fn receive_flow_list_as_released_virgil_gives_it() {
    let pi = bytes(PI_RX_FLOWS);
    assert_eq!(pi.len(), 98);
    let (header, _) = Header::parse(&bytes("27290010018232000000000100010000")).unwrap();
    let mut buf = [0u8; 256];
    let flow = RxFlow {
        flow: 1,
        sample_rate: 48_000,
        bits: 24,
        address: [192, 168, 8, 245],
        port: 4321,
        rx: &[1, 0],
        latency_ns: 2_000_000,
    };
    let (n, listed) = encode_rx_flows(&mut buf, &header, 16, &[flow], 8).unwrap();
    // 100 bytes to the Pi's 98: its blocks come first and need no padding.
    assert_eq!((n, listed), (100, 1));
    let ours = &buf[..n];
    assert_eq!((&ours[..2], &ours[4..12]), (&pi[..2], &pi[4..12]));
    let (fields, mut address, bitmaps, status, pointers) = rx_record(ours, 0);
    let pi_record = rx_record(&pi, 0);
    assert_eq!(fields, [1, 1, 48_000, 24, 1, 1]);
    assert_eq!(bitmaps, [vec![0x00, 0x01], vec![0x00, 0x00]]);
    assert_eq!(
        status,
        [0, 9, 0, 1, 8, 0, 0, 0, 0x00, 0x1e, 0x84, 0x80, 0, 0, 0, 0]
    );
    // The same content as the Pi's, but for the address tag: we write it as
    // the AVIO and netaudio do (8, 2); released Virgil writes 0x80.
    assert_eq!(address[..2], [0x08, 0x02]);
    address[0] = 0x80;
    assert_eq!(
        (fields, address, bitmaps, status),
        (pi_record.0, pi_record.1, pi_record.2, pi_record.3)
    );
    // Laid out as netaudio reads it: the record first, the blocks it points
    // to after its pointer table, none overlapping.
    let record = usize::from(u16::from_be_bytes([ours[12], ours[13]]));
    let table_end = record + 18 + 2 * pointers.len();
    let mut blocks: Vec<(usize, usize)> = vec![(pointers[0], 8), (pointers[3], 16)];
    blocks.extend(pointers[1..3].iter().map(|&p| (p, 2)));
    blocks.sort_unstable();
    assert!(blocks[0].0 >= table_end);
    assert!(blocks.windows(2).all(|b| b[0].0 + b[0].1 <= b[1].0));
    assert!(blocks.iter().all(|&(p, len)| p + len <= n));
}

#[test]
fn receive_flow_list_pages() {
    let (header, _) = Header::parse(&bytes("27290010018232000000000100010000")).unwrap();
    let rx: Vec<u16> = (1..=8).collect();
    let flow = |flow| RxFlow {
        flow,
        sample_rate: 48_000,
        bits: 24,
        address: [10, 77, 0, 2],
        port: 4321,
        rx: &rx,
        latency_ns: 4_000_000,
    };
    let flows: Vec<RxFlow<'_>> = (1..=20).map(flow).collect();
    // Eight slots and 128 channels: 8-word bitmaps; what fits in a packet.
    let mut buf = [0u8; crate::arc::MAX_PACKET];
    let (n, listed) = encode_rx_flows(&mut buf, &header, 16, &flows, 128).unwrap();
    assert!(listed > 1 && listed < 16, "{listed}");
    assert_eq!(u16::from_be_bytes([buf[8], buf[9]]), status::MORE_PAGES);
    assert_eq!((buf[10], usize::from(buf[11])), (16, listed));
    assert_eq!(usize::from(u16::from_be_bytes([buf[2], buf[3]])), n);
    for i in 0..listed {
        let (fields, _, bitmaps, _, _) = rx_record(&buf[..n], i);
        assert_eq!(fields[0] as usize, i + 1);
        for (k, bitmap) in bitmaps.iter().enumerate() {
            // Channel k + 1: bit k of the first word.
            let mut want = vec![0u8; 16];
            want[1] = 1 << k;
            assert_eq!(bitmap, &want);
        }
    }
    assert!((12 + 2 * listed..12 + 32).all(|at| buf[at] == 0));
    // A page holds at most `capacity`.
    let (_, listed) = encode_rx_flows(&mut buf, &header, 16, &flows, 8).unwrap();
    assert_eq!(listed, 16);
    assert_eq!(u16::from_be_bytes([buf[8], buf[9]]), status::MORE_PAGES);
    let (_, listed) = encode_rx_flows(&mut buf, &header, 16, &flows[..3], 8).unwrap();
    assert_eq!(listed, 3);
    assert_eq!(u16::from_be_bytes([buf[8], buf[9]]), status::SUCCESS);
    // No flows: 44 bytes, as an empty list; a flow that cannot fit at all.
    assert_eq!(
        encode_rx_flows(&mut buf, &header, 16, &[], 8).unwrap(),
        (44, 0)
    );
    assert_eq!(
        encode_rx_flows(&mut buf[..60], &header, 16, &flows, 128),
        Err(Error::NoSpace)
    );
}
