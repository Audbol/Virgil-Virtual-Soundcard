//! The ARC server: any datagram gets no answer or a well-formed one that
//! echoes the request, and the device's pages still read back afterwards.
//! The first byte picks the device (4 x 4 or 64 x 64, routes set or not).
#![no_main]
use std::sync::OnceLock;

use dante_proto::arc::{self, opcode, protocol, Header, Route, RxChannelsPage, TxNamesPage};
use dante_proto::control::Control;
use libfuzzer_sys::fuzz_target;

fn devices() -> &'static [Control; 4] {
    static DEVICES: OnceLock<[Control; 4]> = OnceLock::new();
    DEVICES.get_or_init(|| {
        let mut routed = Control::new("vd-a", [1; 8], 64, 64).unwrap();
        let mut buf = vec![0u8; arc::MAX_PACKET];
        let mut out = vec![0u8; arc::MAX_PACKET];
        let routes = [
            Route {
                rx_channel: 1,
                source: Some(("01", "virgil-b")),
            },
            Route {
                rx_channel: 64,
                source: Some(("Long channel name 64", "a-device")),
            },
        ];
        let n = arc::encode_subscribe(&mut buf, protocol::ARC, 1, &routes).unwrap();
        routed.answer(&buf[..n], &mut out).unwrap();
        let mut small = Control::new("vd-b", [2; 8], 4, 4).unwrap();
        small.set_tx_name(1, "Kick In").unwrap();
        [
            small.clone(),
            Control::new("vd-c", [3; 8], 64, 64).unwrap(),
            routed,
            Control::new("vd-d", [4; 8], 0, 1).unwrap(),
        ]
    })
}

fn read_back(c: &mut Control, out: &mut [u8]) {
    let mut buf = [0u8; 16];
    for op in [opcode::TX_NAMES, opcode::RX_CHANNELS] {
        let n = arc::encode_range_request(&mut buf, protocol::ARC, 1, op, &[(1, 0)]).unwrap();
        let m = c.answer(&buf[..n], out).unwrap();
        if op == opcode::TX_NAMES {
            TxNamesPage::parse(&out[..m]).unwrap();
        } else {
            RxChannelsPage::parse(&out[..m]).unwrap();
        }
    }
}

fuzz_target!(|data: &[u8]| {
    let Some((&pick, rest)) = data.split_first() else {
        return;
    };
    let mut c = devices()[usize::from(pick) % 4].clone();
    let mut out = vec![0u8; arc::MAX_PACKET];
    // Up to four datagrams, split at each 0xA5 byte.
    for datagram in rest.split(|&b| b == 0xA5).take(4) {
        if let Some(n) = c.answer(datagram, &mut out) {
            assert!(n <= arc::MAX_PACKET);
            let (asked, _) = Header::parse(datagram).unwrap();
            let (answer, _) = Header::parse(&out[..n]).unwrap();
            assert_eq!(
                (answer.protocol, answer.sequence, answer.opcode),
                (asked.protocol, asked.sequence, asked.opcode)
            );
            assert_ne!(answer.status, arc::status::REQUEST);
        }
        while c.pop_event().is_some() {}
    }
    read_back(&mut c, &mut out);
});
