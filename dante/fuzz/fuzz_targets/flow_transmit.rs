//! The transmitter's flow table: any datagrams on 4455 get no answer or a
//! well-formed reply to the same request, keepalives and expiry never
//! panic, and the table stays within its limits. Datagrams split at 0xA5.
#![no_main]
use dante_proto::flow::{self, parse_header};
use dante_proto::media::Encoding;
use dante_proto::transmit::{Config, Transmitter};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let config = Config {
        channels: 16,
        sample_rate: 48_000,
        encoding: Encoding::Pcm24,
        max_flows: 4,
        max_slots: 8,
    };
    let mut tx = Transmitter::new(config);
    let mut out = [0u8; flow::MAX_PACKET];
    for (i, datagram) in data.split(|&b| b == 0xA5).take(8).enumerate() {
        let now = 700 * i as u64;
        if let Some(n) = tx.answer(now, datagram, &mut out) {
            let asked = parse_header(datagram).unwrap();
            let reply = parse_header(&out[..n]).unwrap();
            assert!(!reply.is_request());
            assert_eq!((reply.sequence, reply.opcode), (asked.sequence, asked.opcode));
        }
        tx.heard(now, [10, 0, 0, 1], 4000, datagram);
        tx.expire(now);
        assert!(tx.flows().len() <= 4);
        for flow in tx.flows() {
            assert!(!flow.slots.is_empty() && flow.slots.len() <= 8);
            assert!(flow.slots.iter().all(|&c| c <= 16));
            assert!(flow.destination.is_unicast_ipv4());
            assert!(config
                .frames_per_packet(flow.slots.len())
                .contains(&flow.frames_per_packet));
        }
        tx.take_changes();
    }
});
