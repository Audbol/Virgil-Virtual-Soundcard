//! 0x0100 allocate requests and replies: never panic; what parses re-encodes
//! to the same values.
#![no_main]
use dante_proto::flow::{self, Allocate, AllocateReply, AllocateRequest, Endpoint};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(request) = AllocateRequest::parse(data) {
        let slots: Vec<u16> = request.slots().collect();
        let endpoints: Vec<Endpoint> = request.endpoints().collect();
        assert_eq!(slots.len(), request.slot_count());
        assert_eq!(endpoints.len(), request.interface_count());
        let allocate = Allocate {
            sequence: request.header.sequence,
            host_name: request.host_name,
            flow_name: request.flow_name,
            sample_rate: request.sample_rate,
            bits: request.bits,
            frames_per_packet: request.frames_per_packet,
            slots: &slots,
            endpoints: &endpoints,
        };
        let mut buf = vec![0u8; usize::from(u16::MAX)];
        if let Ok(n) = allocate.encode(&mut buf) {
            let again = AllocateRequest::parse(&buf[..n]);
            if n <= flow::MAX_PACKET {
                let again = again.unwrap();
                assert_eq!(again.host_name, request.host_name);
                assert_eq!(again.flow_name, request.flow_name);
                assert_eq!(
                    (again.sample_rate, again.bits, again.frames_per_packet),
                    (request.sample_rate, request.bits, request.frames_per_packet)
                );
                assert!(again.slots().eq(slots.iter().copied()));
                assert!(again.endpoints().eq(endpoints.iter().copied()));
            }
        }
    }
    if let Ok(reply) = AllocateReply::parse(data) {
        let outcomes: Vec<u16> = reply.outcomes().collect();
        if let Some((id, generation)) = reply.handle {
            let mut buf = vec![0u8; 24 + 2 * outcomes.len()];
            let n = flow::encode_allocate_reply(
                &mut buf,
                &reply.header,
                reply.header.status,
                id,
                generation,
                &outcomes,
            )
            .unwrap();
            if n <= flow::MAX_PACKET {
                let again = AllocateReply::parse(&buf[..n]).unwrap();
                assert_eq!(again.handle, reply.handle);
                assert!(again.outcomes().eq(outcomes.iter().copied()));
            }
        } else {
            assert!(outcomes.is_empty());
        }
    }
});
