//! The requests a device answers and the responses that go with them (0x1001,
//! 0x1003, 0x1100, 0x1101, 0x2013 / 0x3001, 0x3014): never panic; what
//! parses re-encodes to the same values.
#![no_main]
use dante_proto::arc::{self, Properties, PropertyRequest, RenameRequest};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    // Room for any name the input can hold.
    let mut buf = vec![0u8; arc::MAX_PACKET + data.len()];
    if let Ok((h, name)) = arc::parse_set_device_name(data) {
        let n = arc::encode_set_device_name(&mut buf, h.protocol, h.sequence, name).unwrap();
        assert_eq!(arc::parse_set_device_name(&buf[..n]).unwrap().1, name);
    }
    if let Ok((h, info)) = arc::parse_device_info(data) {
        if let Ok(n) = arc::encode_device_info(&mut buf, &h, &info) {
            let (_, again) = arc::parse_device_info(&buf[..n]).unwrap();
            assert_eq!(again, info);
        }
    }
    if let Ok(request) = PropertyRequest::parse(data) {
        let ids: Vec<u16> = request.ids().collect();
        let h = request.header;
        let n = arc::encode_property_request(&mut buf, h.protocol, h.sequence, &ids).unwrap();
        assert!(PropertyRequest::parse(&buf[..n])
            .unwrap()
            .ids()
            .eq(ids.iter().copied()));
    }
    if let Ok(props) = Properties::parse(data) {
        for (id, _) in props.rows() {
            let _ = props.long(id);
        }
    }
    if let Ok(dir) = arc::PropertyDirectory::parse(data) {
        let entries: Vec<(u16, u16)> = dir.entries().collect();
        let n = arc::encode_property_directory(&mut buf, &dir.header, &entries).unwrap();
        assert!(arc::PropertyDirectory::parse(&buf[..n])
            .unwrap()
            .entries()
            .eq(entries.iter().copied()));
    }
    if let Ok((h, first, second)) = arc::parse_set_latency(data) {
        let n = arc::encode_set_latency(&mut buf, h.protocol, h.sequence, first).unwrap();
        assert_eq!(arc::parse_set_latency(&buf[..n]).unwrap().1, first);
        let n = arc::encode_set_latency_reply(&mut buf, &h, first, second).unwrap();
        assert_eq!(&buf[2..4], &(n as u16).to_be_bytes());
    }
    if let Ok(r) = RenameRequest::parse(data) {
        let h = r.header;
        let n = arc::encode_rename(
            &mut buf, h.protocol, h.sequence, r.transmit, r.channel, r.name,
        )
        .unwrap();
        assert_eq!(RenameRequest::parse(&buf[..n]).unwrap(), r);
        let n = arc::encode_rename_reply(&mut buf, &r, arc::status::SUCCESS).unwrap();
        assert!(arc::Header::parse(&buf[..n]).is_ok());
    }
    if let Ok((h, channel)) = arc::parse_clear(data) {
        let n = arc::encode_clear(&mut buf, h.protocol, h.sequence, channel).unwrap();
        assert_eq!(arc::parse_clear(&buf[..n]).unwrap().1, channel);
    }
});
