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
