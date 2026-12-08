//! The mDNS responder and browser fed any datagram, from an mDNS or a legacy
//! port: they never panic, and everything they send parses and fits.
#![no_main]
use std::sync::OnceLock;

use dante_proto::discovery::{self, Device, TxChannel};
use dante_proto::dns::Message;
use dante_proto::mdns::{self, Browser, Endpoint, Responder, MAX_MESSAGE};
use libfuzzer_sys::fuzz_target;

/// A published two-channel device and a browser that knows it.
fn ready() -> &'static (Responder, Browser) {
    static READY: OnceLock<(Responder, Browser)> = OnceLock::new();
    READY.get_or_init(|| {
        let channels = [
            TxChannel {
                default_name: "01",
                name: "TX 1",
            },
            TxChannel {
                default_name: "02",
                name: "02",
            },
        ];
        let device = Device::new("fuzz", [1; 8], "virgil-dante", "fuzz", &channels);
        let mut r = Responder::new("fuzz", [10, 77, 0, 1], 1).unwrap();
        device.publish(&mut r, 0).unwrap();
        r.start(0);
        let mut b = Browser::new(2);
        b.browse(&discovery::CHAN, 0).unwrap();
        b.browse(&discovery::ARC, 0).unwrap();
        let instance = mdns::local_name(&["01@other", "_netaudio-chan", "_udp"]).unwrap();
        b.resolve(&instance, 0).unwrap();
        let mut now = 0;
        while now < 4000 {
            r.poll(now);
            b.poll(now);
            while let Some(t) = r.pop_transmit() {
                b.handle(now, &t.packet);
            }
            while b.pop_transmit().is_some() {}
            now += 50;
        }
        (r, b)
    })
}

fn check(packet: &[u8]) {
    assert!(packet.len() <= MAX_MESSAGE);
    Message::parse(packet).unwrap();
}

fuzz_target!(|data: &[u8]| {
    let Some((&control, packet)) = data.split_first() else {
        return;
    };
    let (r, b) = ready();
    let (mut r, mut b) = (r.clone(), b.clone());
    let port = if control & 1 == 1 { 49152 } else { 5353 };
    let from = Endpoint {
        address: [10, 77, 0, 9],
        port,
    };
    let start = 5000 + u64::from(control >> 1) * 1000;
    r.handle(start, packet, from);
    b.handle(start, packet);
    while let Some(event) = r.pop_event() {
        let _ = event;
    }
    for step in 0..6u64 {
        let now = start + step * u64::from(control | 1) * 40;
        r.poll(now);
        b.poll(now);
        while let Some(t) = r.pop_transmit() {
            check(&t.packet);
            b.handle(now, &t.packet);
        }
        while let Some(t) = b.pop_transmit() {
            check(&t.packet);
            r.handle(now, &t.packet, from);
        }
    }
    let _ = b.instances(&discovery::CHAN);
});
