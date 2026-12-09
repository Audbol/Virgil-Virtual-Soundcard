//! The receiver's flow table: routes set and located from the first bytes,
//! then any datagrams taken as replies from either transmitter. Nothing
//! panics, every request it sends parses, and statuses stay known codes.
#![no_main]
use dante_proto::flow::AllocateRequest;
use dante_proto::media::Encoding;
use dante_proto::receive::{subscription, Config, Location, Receiver};
use libfuzzer_sys::fuzz_target;

const KNOWN: [u16; 7] = [
    subscription::NONE,
    subscription::UNRESOLVED,
    subscription::IN_PROGRESS,
    subscription::DYNAMIC,
    subscription::NO_CONNECTION,
    subscription::NO_RX,
    subscription::TX_FAIL,
];

fuzz_target!(|data: &[u8]| {
    if data.len() < 8 {
        return;
    }
    let (setup, rest) = data.split_at(8);
    let mut rx = Receiver::new(Config {
        channels: 8,
        host_name: "vd-a".into(),
        address: [10, 0, 0, 1],
        sample_rate: 48_000,
        encoding: Encoding::Pcm24,
        frames_per_packet: 32,
        slots: 4,
        ports: vec![5000, 5001, 5002],
    });
    let devices = ["b", "c"];
    for (n, &byte) in setup.iter().enumerate() {
        let channel = format!("{:02}", byte & 0x0F);
        let device = devices[usize::from(byte >> 7)];
        if byte & 0x40 != 0 {
            rx.set_route(n as u16 + 1, Some((&channel, device)));
        }
        if byte & 0x20 != 0 {
            let location = Location {
                address: [10, 0, 0, 2 + (byte >> 7)],
                port: 4455,
                channel: u16::from(byte & 0x0F),
                frames_per_packet: (byte & 0x10 != 0).then_some(u16::from(byte & 0x0F) * 4),
            };
            rx.locate(&channel, device, Some(location));
        }
    }
    let mut now = 0;
    for datagram in rest.split(|&b| b == 0xA5).take(8) {
        rx.poll(now);
        while let Some((_, _, request)) = rx.pop_transmit() {
            if request.len() > 16 {
                AllocateRequest::parse(&request).unwrap();
            }
        }
        for address in [[10, 0, 0, 2], [10, 0, 0, 3]] {
            rx.on_reply(now, address, datagram);
        }
        assert!((1..=8).all(|n| KNOWN.contains(&rx.status(n))));
        assert!(rx.flows().len() <= 3);
        now += 900;
    }
    rx.clear();
});
