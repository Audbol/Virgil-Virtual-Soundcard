//! Multicast transmit flows (0x2201, 0x2202, the 0x2200 list): never panic;
//! what parses re-encodes to the same values.
#![no_main]
use dante_proto::arc::flows::{self, CreateFlow, TxFlow, TxFlows};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let mut buf = vec![0u8; 4096 + 2 * data.len()];
    if let Ok((h, r)) = CreateFlow::parse(data) {
        let channels: Vec<u16> = r.channels().collect();
        assert_eq!(channels.len(), r.channel_count());
        r.addresses().for_each(drop);
        let n =
            flows::encode_create(&mut buf, h.protocol, h.sequence, r.flow, r.flags, &channels)
                .unwrap();
        let (_, again) = CreateFlow::parse(&buf[..n]).unwrap();
        assert_eq!((again.flow, again.flags), (r.flow, r.flags));
        assert!(again.channels().eq(channels.iter().copied()));
        let n = flows::encode_create_reply(&mut buf, &h, r.flow).unwrap();
        assert_eq!(n, 16);
    }
    if let Ok((h, flow)) = flows::parse_delete(data) {
        let n = flows::encode_delete(&mut buf, h.protocol, h.sequence, flow).unwrap();
        assert_eq!(flows::parse_delete(&buf[..n]).unwrap().1, flow);
    }
    if let Ok(list) = TxFlows::parse(data) {
        let views: Vec<_> = (0..list.len()).map(|i| list.get(i).unwrap()).collect();
        let channels: Vec<Vec<u16>> = views.iter().map(|v| v.channels().collect()).collect();
        let records: Vec<TxFlow<'_>> = views
            .iter()
            .zip(&channels)
            .map(|(v, c)| TxFlow {
                flow: v.flow,
                flags: v.flags,
                sample_rate: v.sample_rate,
                bits: v.bits,
                address: v.address,
                port: v.port,
                frames_per_packet: v.frames_per_packet,
                name: v.name.unwrap_or(""),
                channels: c,
            })
            .collect();
        let capacity = data[10];
        if let Ok(n) = flows::encode_tx_flows(&mut buf, &list.header, capacity, &records, false) {
            let again = TxFlows::parse(&buf[..n]).unwrap();
            assert_eq!(again.len(), records.len());
            for (i, r) in records.iter().enumerate() {
                let v = again.get(i).unwrap();
                assert_eq!((v.flow, v.address, v.port), (r.flow, r.address, r.port));
                assert!(v.channels().eq(r.channels.iter().copied()));
            }
        }
    }
});
