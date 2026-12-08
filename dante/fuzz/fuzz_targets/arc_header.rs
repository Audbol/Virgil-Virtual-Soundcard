//! ARC header and range requests: never panic; what parses re-encodes to the
//! same values.
#![no_main]
use dante_proto::arc::{self, Header, RangeRequest};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok((header, packet)) = Header::parse(data) {
        assert!(packet.len() >= arc::HEADER_LEN && packet.len() <= data.len());
        let mut buf = [0u8; arc::HEADER_LEN];
        let n = arc::encode_header(&mut buf, header).unwrap();
        assert_eq!(Header::parse(&buf[..n]).unwrap().0, header);
    }
    if let Ok(request) = RangeRequest::parse(data) {
        let ranges: Vec<(u16, u16)> = request.ranges().collect();
        assert_eq!(ranges.len(), request.len());
        assert_eq!(request.first(), ranges.first().copied());
        for &(first, last) in &ranges {
            if let Some((a, b)) = arc::resolve_range(first, last, 64) {
                assert!(1 <= a && a <= b && b <= 64);
            }
        }
        let h = request.header;
        let mut buf = vec![0u8; 12 + 4 * ranges.len()];
        let n = arc::encode_range_request(&mut buf, h.protocol, h.sequence, h.opcode, &ranges)
            .unwrap();
        let again = RangeRequest::parse(&buf[..n]).unwrap();
        assert_eq!(again.header, h);
        assert!(again.ranges().eq(ranges.iter().copied()));
    }
});
