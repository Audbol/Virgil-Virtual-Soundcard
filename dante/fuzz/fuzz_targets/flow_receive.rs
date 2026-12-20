//! The receiver's flow table: routes set and located from the first bytes,
//! then any datagrams taken as replies from either transmitter, and media
//! counts that move or stand still. Nothing panics, every request it sends
//! parses, statuses stay known codes, and a channel at another sample rate
//! is never in a flow and shows 0x0010.
#![no_main]
use dante_proto::flow::AllocateRequest;
use dante_proto::media::Encoding;
use dante_proto::receive::{subscription, Config, Location, Multicast, Receiver, SETTLE};
use libfuzzer_sys::fuzz_target;

const KNOWN: [u16; 10] = [
    subscription::NONE,
    subscription::UNRESOLVED,
    subscription::IN_PROGRESS,
    subscription::DYNAMIC,
    subscription::STATIC,
    subscription::NO_CONNECTION,
    subscription::NO_RX,
    subscription::TX_FAIL,
    subscription::TX_ACCESS_CONTROL_DENIED,
    subscription::CHANNEL_FORMAT,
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
        multicast_port: 4321,
        multicast_groups: 2,
    });
    let devices = ["b", "c"];
    // (channel, device) located at another rate than ours, last word.
    let mut other_rate: Vec<(u16, usize)> = Vec::new();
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
                // Device c's channels 4 to 7 and 12 to 15 say 96 kHz, b's
                // 48 kHz; the rest say nothing.
                sample_rate: match (byte >> 7, byte & 0x04) {
                    (_, 0) => None,
                    (0, _) => Some(48_000),
                    _ => Some(96_000),
                },
                // Odd channels with a frame count: in a multicast flow of
                // either device, on the group port or another.
                multicast: (byte & 0x11 == 0x11).then_some(Multicast {
                    flow: 64,
                    slot: u16::from(byte & 0x03),
                    slots: 2,
                    group: [239, 255, 1, byte >> 7],
                    port: if byte & 0x08 != 0 { 4321 } else { 4322 },
                    frames_per_packet: u16::from(byte & 0x0F) * 4,
                    sample_rate: 48_000,
                    bits: 24,
                }),
            };
            let key = (u16::from(byte & 0x0F), usize::from(byte >> 7));
            other_rate.retain(|&k| k != key);
            if location.sample_rate == Some(96_000) {
                other_rate.push(key);
            }
            rx.locate(&channel, device, Some(location));
        }
    }
    let mut now = 0;
    for datagram in rest.split(|&b| b == 0xA5).take(8) {
        let moved = datagram.first().copied().unwrap_or(0);
        for (k, port) in [5000, 5001, 5002, 4321].into_iter().enumerate() {
            rx.note_media(port, u64::from((moved >> k) & 1), now);
        }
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
        while let Some(refusal) = rx.pop_refusal() {
            assert!(!refusal.rx.is_empty() && refusal.rx.iter().all(|n| (1..=8).contains(n)));
        }
        for flow in rx.flows() {
            let device = usize::from(flow.device == "c");
            assert!(flow.slots.iter().all(|&c| !other_rate.contains(&(c, device))));
        }
        // Once the routes have settled and been planned.
        for (n, &byte) in setup.iter().enumerate() {
            let key = (u16::from(byte & 0x0F), usize::from(byte >> 7));
            if now >= SETTLE && byte & 0x40 != 0 && other_rate.contains(&key) {
                assert_eq!(rx.status(n as u16 + 1), subscription::CHANNEL_FORMAT);
            }
        }
        // One unicast flow per port, one multicast flow per group.
        let groups = rx.flows().iter().filter(|f| f.group.is_some()).count();
        assert!(groups <= 2 && rx.flows().len() - groups <= 3);
        now += 900;
    }
    rx.clear();
});
