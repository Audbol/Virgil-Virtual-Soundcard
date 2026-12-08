//! 0x1000 channel counts: never panic; what parses re-encodes to the same values.
#![no_main]
use dante_proto::arc::ChannelCounts;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok((header, counts)) = ChannelCounts::parse(data) {
        let mut buf = [0u8; 64];
        let n = counts.encode(&mut buf, &header).unwrap();
        let (again_header, again) = ChannelCounts::parse(&buf[..n]).unwrap();
        assert_eq!(again_header.protocol, header.protocol);
        assert_eq!(again_header.sequence, header.sequence);
        assert_eq!(again, counts);
    }
});
