use super::*;
use crate::dns::{Message, RData, Txt};
use crate::mdns::{self, Browser, Endpoint};
use crate::testutil::{mdns_payloads, SUBSCRIBE};

#[test]
fn channel_labels() {
    assert_eq!(split_channel("01@virgil-a"), Some(("01", "virgil-a")));
    assert_eq!(
        split_channel("Mic @ stage@rednet"),
        Some(("Mic @ stage", "rednet"))
    );
    assert_eq!(split_channel("nobody"), None);
    assert_eq!(split_channel("@dev"), None);
    assert_eq!(split_channel("01@"), None);
}

#[test]
fn fpp_forms() {
    let fpp = |d, min, max| {
        Some(Fpp {
            default: d,
            min,
            max,
        })
    };
    assert_eq!(Fpp::parse("32"), fpp(32, None, None));
    assert_eq!(Fpp::parse("32,2"), fpp(32, Some(2), None));
    assert_eq!(Fpp::parse("32,16-64"), fpp(32, Some(16), Some(64)));
    assert_eq!(Fpp::parse("16-64"), fpp(16, Some(16), Some(64)));
    assert_eq!(Fpp::parse(" 48 "), fpp(48, None, None));
    for bad in ["", "x", "32,", "32,a-b", "-", "32,16-"] {
        assert_eq!(Fpp::parse(bad), None, "{bad:?}");
    }
}

#[test]
fn chan_txt_from_virgil() {
    let mut seen = 0;
    for packet in mdns_payloads(SUBSCRIBE) {
        let msg = Message::parse(packet).unwrap();
        for record in msg.records() {
            if let RData::Txt(txt) = record.data {
                if record
                    .name
                    .suffix_eq_wire(1, &mdns::local_name(&CHAN).unwrap())
                {
                    seen += 1;
                    let info = ChanInfo::parse(&txt);
                    assert_eq!(info.rate, Some(48_000));
                    assert_eq!(info.encoding, Some(24));
                    assert_eq!(info.pcm, Some((3, 0xe)));
                    assert_eq!(
                        info.fpp,
                        Some(Fpp {
                            default: 32,
                            min: Some(2),
                            max: None
                        })
                    );
                    assert_eq!(info.latency_ns, Some(4_000_000));
                    assert_eq!(info.dbcp1, Some(0x1102));
                    assert_eq!(info.dbcp, Some(0x1004));
                    assert!(info.id.is_some() && info.nchan.is_some());
                }
            }
        }
    }
    assert!(seen > 0);
}

#[test]
fn chan_txt_is_read_leniently() {
    // RedNet style: no dbcp1, a single fpp, odd spacing; junk values are
    // dropped, not errors.
    let txt = TxtBuilder::new()
        .pair("txtvers", "2")
        .unwrap()
        .pair("fpp", "16")
        .unwrap()
        .pair("rate", "lots")
        .unwrap()
        .pair("en", "32")
        .unwrap()
        .pair("pcm", "4")
        .unwrap()
        .finish();
    let info = ChanInfo::parse(&Txt::parse(&txt).unwrap());
    assert_eq!(info.dbcp1, None);
    assert_eq!(info.fpp.unwrap().default, 16);
    assert_eq!(info.rate, None);
    assert_eq!(info.encoding, Some(32), "en when there is no enc");
    assert_eq!(info.pcm, None);
    assert!(!info.default_name);
    assert_eq!(
        ChanInfo::parse(&Txt::parse(&[]).unwrap()),
        ChanInfo::default()
    );
}

#[test]
fn device_txt_matches_virgil() {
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
    let device = Device::new(
        "vd-a",
        [0, 0x1d, 0xc1, 0xff, 0xfe, 1, 2, 3],
        "virgil-dante",
        "vd",
        &channels,
    );
    let arc = device.arc_txt().unwrap();
    let arc = Txt::parse(&arc).unwrap();
    assert_eq!(arc.text("arcp_vers"), Some("2.7.41"));
    assert_eq!(arc.text("mf"), Some("virgil-dante"));
    let cmc = device.cmc_txt().unwrap();
    let cmc = Txt::parse(&cmc).unwrap();
    assert_eq!(cmc.text("id"), Some("001dc1fffe010203"));
    assert_eq!(cmc.text("process"), Some("0"));
    let chan = device.chan_txt(2, true).unwrap();
    let info = ChanInfo::parse(&Txt::parse(&chan).unwrap());
    assert_eq!(
        info,
        ChanInfo {
            id: Some(2),
            nchan: Some(2),
            rate: Some(48_000),
            encoding: Some(24),
            pcm: Some((3, 0xe)),
            fpp: Some(Fpp {
                default: 32,
                min: Some(2),
                max: None
            }),
            latency_ns: Some(4_000_000),
            dbcp1: Some(0x1102),
            dbcp: Some(0x1004),
            default_name: true,
            bundle: None,
        }
    );
    assert_eq!(decimal(0, &mut [0; 4]), "0");
    assert_eq!(decimal(4_000_000, &mut [0; 20]), "4000000");
}

#[test]
fn a_published_device_is_found() {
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
    let device = Device::new("VD-A", [1; 8], "virgil-dante", "vd", &channels);
    let mut responder = mdns::Responder::new(device.name, [10, 77, 0, 1], 4).unwrap();
    device.publish(&mut responder, 0).unwrap();
    responder.start(0);
    let mut browser = Browser::new(5);
    browser.browse(&ARC, 0).unwrap();
    browser.browse(&CHAN, 0).unwrap();
    let from = Endpoint {
        address: [10, 77, 0, 1],
        port: crate::dns::PORT,
    };
    let mut now = 0;
    while now < 5000 {
        responder.poll(now);
        browser.poll(now);
        while let Some(t) = browser.pop_transmit() {
            responder.handle(now, &t.packet, from);
        }
        while let Some(t) = responder.pop_transmit() {
            browser.handle(now, &t.packet);
        }
        now += 10;
    }
    let devices = browser.instances(&ARC);
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].label, "VD-A");
    assert_eq!(devices[0].port, Some(4440));
    assert_eq!(
        crate::dns::Dotted(devices[0].host.as_deref().unwrap()).to_string(),
        "vd-a.local.",
        "the SRV target is the lower-case host"
    );
    let mut labels: Vec<_> = browser
        .instances(&CHAN)
        .into_iter()
        .map(|c| {
            let info = ChanInfo::parse(&c.txt().unwrap());
            (c.label, info.id.unwrap(), info.default_name, c.address)
        })
        .collect();
    labels.sort();
    let address = Some([10, 77, 0, 1]);
    assert_eq!(
        labels,
        [
            ("01@VD-A".into(), 1, true, address),
            ("02@VD-A".into(), 2, true, address),
            ("TX 1@VD-A".into(), 1, false, address),
        ]
    );
}

fn strings(txt: &[u8]) -> Vec<String> {
    Txt::parse(txt)
        .unwrap()
        .strings()
        .map(|s| String::from_utf8(s.to_vec()).unwrap())
        .collect()
}

#[test]
fn multicast_flows_in_chan_and_bund_txt() {
    let channels = [
        TxChannel {
            default_name: "01",
            name: "01",
        },
        TxChannel {
            default_name: "02",
            name: "02",
        },
        TxChannel {
            default_name: "03",
            name: "03",
        },
    ];
    let bundles = [
        Bundle {
            flow: 64,
            channels: &[1, 2],
            group: [239, 255, 184, 224],
            port: 4321,
            frames_per_packet: 16,
        },
        Bundle {
            flow: 2,
            channels: &[2],
            group: [239, 255, 178, 144],
            port: 4321,
            frames_per_packet: 16,
        },
    ];
    let mut device = Device::new("vd-a", [0; 8], "m", "m", &channels);
    device.bundles = &bundles;
    // Released Virgil puts `b.64=1` last, after `default` [vcap]
    // (captures/owner-shop/elite1-2026-12-14-dc-multicast-flow-virgil-pi4.pcapng).
    let one = strings(&device.chan_txt(1, true).unwrap());
    assert_eq!(&one[one.len() - 2..], ["default", "b.64=1"]);
    let two = strings(&device.chan_txt(2, false).unwrap());
    assert_eq!(&two[two.len() - 2..], ["b.64=2", "b.2=1"]);
    assert!(!strings(&device.chan_txt(3, true).unwrap())
        .iter()
        .any(|s| s.starts_with("b.")));

    // The AVIO's bund TXT for its flow 2 of CH1, at 1 ms [cap]
    // (captures/owner-shop/elite1-2026-12-14-avio-multicast-flow.pcapng).
    device.latency_ns = 1_000_000;
    let avio = Bundle {
        channels: &[1],
        ..bundles[1]
    };
    assert_eq!(
        strings(&device.bund_txt(&avio).unwrap()),
        [
            "txtvers=1",
            "id=2",
            "nchan=1",
            "latency_ns=1000000",
            "fpp=16",
            "rate=48000",
            "enc=24",
            "a.0=239.255.178.144",
            "p.0=4321"
        ]
    );
    assert_eq!(bund_label(2, "AVIOAI2-61b6ac"), "2@AVIOAI2-61b6ac");

    // Published: a bund instance per flow, on the flow-control port.
    let mut responder = mdns::Responder::new("vd-a", [10, 77, 0, 1], 1).unwrap();
    device.publish(&mut responder, 0).unwrap();
    responder.start(0);
    let want = |flow: &str| mdns::local_name(&[&format!("{flow}@vd-a"), BUND[0], BUND[1]]).unwrap();
    let mut seen = [false, false];
    for now in (0..10_000).step_by(250) {
        responder.poll(now);
        while let Some(t) = responder.pop_transmit() {
            let m = Message::parse(&t.packet).unwrap();
            for r in m.records() {
                // Records are checked when the message is parsed.
                if let RData::Srv { port, .. } = r.data {
                    for (i, flow) in ["64", "2"].iter().enumerate() {
                        if r.name.eq_wire(&want(flow)) {
                            assert_eq!(port, 4455);
                            seen[i] = true;
                        }
                    }
                }
            }
        }
    }
    assert_eq!(seen, [true, true]);
    assert_eq!(
        group_name([239, 255, 184, 224]).unwrap(),
        mdns::local_name(&["224", "184", "255", "239", "in-addr"]).unwrap()
    );
}

/// TXT data of `strings`.
fn txt_of(strings: &[&str]) -> Vec<u8> {
    let mut out = Vec::new();
    for s in strings {
        out.push(s.len() as u8);
        out.extend_from_slice(s.as_bytes());
    }
    out
}

#[test]
fn group_claims_and_goodbyes() {
    // AVIOAI2-61b6ac giving up 239.255.109.137 as Dante Controller deleted
    // its multicast flow 2
    // (captures/owner-shop/elite1-2026-12-14-vd-virgil-receives-avio-multicast.pcapng,
    // frame 206): the claim with TTL 0, its host record in the additionals.
    let goodbye: [u8; 88] = [
        0x00, 0x00, 0x84, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x03, 0x31, 0x33,
        0x37, 0x03, 0x31, 0x30, 0x39, 0x03, 0x32, 0x35, 0x35, 0x03, 0x32, 0x33, 0x39, 0x07, 0x69,
        0x6e, 0x2d, 0x61, 0x64, 0x64, 0x72, 0x05, 0x6c, 0x6f, 0x63, 0x61, 0x6c, 0x00, 0x00, 0x01,
        0x80, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x04, 0xa9, 0xfe, 0xad, 0xb6, 0x0e, 0x41, 0x56,
        0x49, 0x4f, 0x41, 0x49, 0x32, 0x2d, 0x36, 0x31, 0x62, 0x36, 0x61, 0x63, 0xc0, 0x24, 0x00,
        0x01, 0x80, 0x01, 0x00, 0x00, 0x00, 0x78, 0x00, 0x04, 0xc0, 0xa8, 0x08, 0xb5,
    ];
    let message = Message::parse(&goodbye).unwrap();
    let claims: Vec<_> = group_claims(&message).collect();
    assert_eq!(claims, [([239, 255, 109, 137], 0)]);

    // Our own claims read back; announced, they carry their TTL.
    let response = |name: &[u8], ttl: u32| {
        let mut buf = [0u8; 512];
        let mut w = dns::MessageWriter::new(&mut buf, 0, 0x8400).unwrap();
        let class = dns::CLASS_IN | dns::CLASS_TOP_BIT;
        let a = dns::RDataOut::A([10, 0, 0, 1]);
        w.record(dns::Section::Answer, name, dns::TYPE_A, class, ttl, &a)
            .unwrap();
        let len = w.len();
        buf[..len].to_vec()
    };
    let ours = response(&group_name([239, 255, 184, 224]).unwrap(), 120);
    let message = Message::parse(&ours).unwrap();
    assert_eq!(
        group_claims(&message).collect::<Vec<_>>(),
        [([239, 255, 184, 224], 120)]
    );

    // Not claims: other names under in-addr.local, unicast addresses,
    // octets that are not decimal bytes, and queries.
    for bad in [
        &["1", "0", "0", "10", "in-addr"][..],
        &["137", "109", "255", "239", "in-addr", "x"],
        &["137", "109", "255", "in-addr"],
        &["137", "109", "256", "239", "in-addr"],
        &["137", "1x9", "255", "239", "in-addr"],
        &["0137", "109", "255", "239", "in-addr"],
        &["137", "109", "255", "239", "in-arpa"],
    ] {
        let bytes = response(&mdns::local_name(bad).unwrap(), 0);
        let message = Message::parse(&bytes).unwrap();
        assert_eq!(group_claims(&message).count(), 0, "{bad:?}");
    }
    let mut query = goodbye;
    query[2] = 0x00;
    assert_eq!(group_claims(&Message::parse(&query).unwrap()).count(), 0);
}

#[test]
fn multicast_flows_of_an_avio() {
    // AVIOAI2-61b6ac's CH1 while it was in multicast flow 2, and the flow's
    // bund TXT (captures/owner-shop/elite1-2026-12-14-avio-multicast-flow.pcapng,
    // frame 14).
    let chan = txt_of(&[
        "txtvers=2",
        "dbcp1=0x1200",
        "id=1",
        "dbcp=0x1004",
        "rate=48000",
        "en=24",
        "pcm=3 e",
        "enc=24",
        "latency_ns=1000000",
        "fpp=16,16",
        "nchan=2",
        "b.2=1",
    ]);
    let info = ChanInfo::parse(&Txt::parse(&chan).unwrap());
    assert_eq!(info.id, Some(1));
    assert_eq!(info.bundle, Some((2, 1)));
    let bund = txt_of(&[
        "txtvers=1",
        "id=2",
        "nchan=1",
        "latency_ns=1000000",
        "fpp=16",
        "rate=48000",
        "enc=24",
        "a.0=239.255.178.144",
        "p.0=4321",
    ]);
    assert_eq!(
        BundInfo::parse(&Txt::parse(&bund).unwrap()),
        BundInfo {
            id: Some(2),
            nchan: Some(1),
            latency_ns: Some(1_000_000),
            fpp: Some(16),
            rate: Some(48_000),
            encoding: Some(24),
            group: Some([239, 255, 178, 144]),
            port: Some(4321),
        }
    );

    // Lenient: a bad value is left out, the first good `b.` key counts.
    let odd = txt_of(&["b.x=1", "b.0=1", "b.3=0", "b.7", "b.9=2", "b.4=1"]);
    assert_eq!(
        ChanInfo::parse(&Txt::parse(&odd).unwrap()).bundle,
        Some((9, 2))
    );
    for bad in [
        "1.2.3",
        "1.2.3.4.5",
        "256.1.1.1",
        "1..2.3",
        " 1.2.3.4x",
        "+1.2.3.4",
    ] {
        let t = txt_of(&[&format!("a.0={bad}")]);
        assert_eq!(
            BundInfo::parse(&Txt::parse(&t).unwrap()).group,
            None,
            "{bad:?}"
        );
    }
    let t = txt_of(&["a.0= 10.0.0.1 ", "fpp=16,16-32"]);
    let info = BundInfo::parse(&Txt::parse(&t).unwrap());
    assert_eq!(info.group, Some([10, 0, 0, 1]));
    assert_eq!(info.fpp, Some(16));
}

#[test]
fn fpp_is_written_as_read() {
    for text in ["16", "16,2", "32,2", "32,16-64"] {
        assert_eq!(Fpp::parse(text).unwrap().to_string(), text);
    }
}
