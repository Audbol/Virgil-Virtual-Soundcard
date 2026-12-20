//! 0x0101 stop and 0x0102 remap, requests and replies: never panic; what
//! parses re-encodes to the same values.
#![no_main]
use dante_proto::flow::{self, RemapReply, RemapRequest, StopRequest};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let _ = flow::parse_header(data);
    let _ = flow::parse_stop_reply(data);
    let mut buf = vec![0u8; flow::MAX_PACKET];
    // The parsers accept any revision (the caller answers "unsupported
    // revision"); the encoders always write 0x1102. Compare from offset 2.
    if let Ok(stop) = StopRequest::parse(data) {
        let n = StopRequest::encode(
            &mut buf,
            stop.header.sequence,
            stop.flow_id,
            stop.generation,
        )
        .unwrap();
        let again = StopRequest::parse(&buf[..n]).unwrap();
        assert_eq!(
            (again.flow_id, again.generation),
            (stop.flow_id, stop.generation)
        );
        assert_eq!(&buf[2..n], &data[2..]);
    }
    if let Ok(remap) = RemapRequest::parse(data) {
        let slots: Vec<u16> = remap.slots().collect();
        assert_eq!(slots.len(), remap.slot_count());
        let mut big = vec![0u8; 18 + 2 * slots.len()];
        let n = RemapRequest::encode(
            &mut big,
            remap.header.sequence,
            remap.flow_id,
            remap.generation,
            &slots,
        )
        .unwrap();
        assert_eq!(&big[2..n], &data[2..]);
    }
    if let Ok(reply) = RemapReply::parse(data) {
        if let Some((id, generation)) = reply.handle {
            let n =
                RemapReply::encode(&mut buf, &reply.header, reply.header.status, id, generation)
                    .unwrap();
            assert_eq!(RemapReply::parse(&buf[..n]).unwrap(), reply);
        }
    }
});
