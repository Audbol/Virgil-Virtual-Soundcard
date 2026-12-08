//! 0x1002 device name: never panic; what parses re-encodes to the same name.
#![no_main]
use dante_proto::arc;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok((header, name)) = arc::parse_device_name(data) {
        assert!(!name.contains('\0'));
        let mut buf = vec![0u8; arc::HEADER_LEN + name.len() + 1];
        let n = arc::encode_device_name(&mut buf, &header, name).unwrap();
        assert_eq!(arc::parse_device_name(&buf[..n]).unwrap().1, name);
    }
});
