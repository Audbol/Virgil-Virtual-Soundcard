use super::*;
use crate::dns::{Record, TYPE_AAAA};
use crate::testutil::{mdns_payloads, SUBSCRIBE};

const CHAN: [&str; 2] = ["_netaudio-chan", "_udp"];
const ARC: [&str; 2] = ["_netaudio-arc", "_udp"];
const PEER: Endpoint = Endpoint {
    address: [10, 77, 0, 9],
    port: dns::PORT,
};

fn txt(strings: &[&str]) -> Vec<u8> {
    let mut out = Vec::new();
    for s in strings {
        out.push(s.len() as u8);
        out.extend_from_slice(s.as_bytes());
    }
    out
}

fn query(questions: &[(&[u8], u16, bool)], known: &[(&[u8], &Data, u32)]) -> Vec<u8> {
    let mut buf = [0u8; 1500];
    let mut w = MessageWriter::new(&mut buf, 0x1234, 0).unwrap();
    for (name, qtype, unicast) in questions {
        let class = CLASS_IN | if *unicast { CLASS_TOP_BIT } else { 0 };
        w.question(name, *qtype, class).unwrap();
    }
    for (name, data, ttl) in known {
        w.record(
            Section::Answer,
            name,
            data.rtype(),
            CLASS_IN,
            *ttl,
            &data.out(),
        )
        .unwrap();
    }
    let len = w.len();
    buf[..len].to_vec()
}

fn drain(responder: &mut Responder) -> Vec<Transmit> {
    core::iter::from_fn(|| responder.pop_transmit()).collect()
}

/// A responder for "dev" at 10.77.0.1 with one arc service and two
/// channels, past probing and announcing.
fn ready_responder() -> Responder {
    let mut r = Responder::new("Dev", [10, 77, 0, 1], 7).unwrap();
    r.add_service("dev", &ARC, 4440, &txt(&["arcp_vers=2.7.41"]), 0)
        .unwrap();
    r.add_service("01@dev", &CHAN, 4455, &txt(&["txtvers=2", "fpp=32,2"]), 0)
        .unwrap();
    r.add_service("02@dev", &CHAN, 4455, &txt(&["txtvers=2", "fpp=32,2"]), 0)
        .unwrap();
    r.start(0);
    let mut now = 0;
    while let Some(at) = r.next_timeout() {
        now = at;
        r.poll(now);
    }
    assert!(now < 3000, "settled at {now} ms");
    drain(&mut r);
    r
}

fn answers_of(packet: &[u8]) -> Vec<(String, u16, bool, u32)> {
    let msg = Message::parse(packet).unwrap();
    msg.answers()
        .map(|r| (r.name.to_string(), r.rtype, r.cache_flush, r.ttl))
        .collect()
}

fn additional_types(packet: &[u8]) -> Vec<u16> {
    Message::parse(packet)
        .unwrap()
        .additionals()
        .map(|r| r.rtype)
        .collect()
}

#[test]
fn probes_then_announces() {
    let mut r = Responder::new("Dev", [10, 77, 0, 1], 1).unwrap();
    assert_eq!(r.host(), name(&["dev", "local"]).unwrap().as_slice());
    r.add_service("01@dev", &CHAN, 4455, &txt(&["txtvers=2"]), 0)
        .unwrap();
    assert_eq!(r.next_timeout(), None, "nothing before start");
    r.start(1000);
    let mut probes = Vec::new();
    let mut announcements = Vec::new();
    let mut now = 1000;
    while let Some(at) = r.next_timeout() {
        assert!(at >= now);
        now = at;
        r.poll(now);
        for t in drain(&mut r) {
            assert_eq!(t.to, Destination::Multicast);
            let msg = Message::parse(&t.packet).unwrap();
            if msg.is_response() {
                announcements.push((now, t.packet));
            } else {
                probes.push((now, t.packet));
            }
        }
    }
    assert_eq!(probes.len(), 3);
    assert!(probes[0].0 <= 1000 + PROBE_INTERVAL);
    assert_eq!(probes[1].0 - probes[0].0, PROBE_INTERVAL);
    assert_eq!(probes[2].0 - probes[1].0, PROBE_INTERVAL);
    let probe = Message::parse(&probes[0].1).unwrap();
    let asked: Vec<_> = probe
        .questions()
        .map(|q| (q.name.to_string(), q.qtype))
        .collect();
    assert_eq!(
        asked,
        [
            ("dev.local.".to_string(), TYPE_ANY),
            ("01@dev._netaudio-chan._udp.local.".to_string(), TYPE_ANY)
        ]
    );
    assert_eq!(probe.authorities().count(), 3, "A, SRV and TXT proposed");

    assert_eq!(announcements.len(), 2);
    assert_eq!(announcements[0].0 - probes[2].0, PROBE_INTERVAL);
    assert_eq!(announcements[1].0 - announcements[0].0, ANNOUNCE_INTERVAL);
    let announced = answers_of(&announcements[0].1);
    let expect = |name: &str, rtype, flush, ttl| (name.to_string(), rtype, flush, ttl);
    for record in [
        expect("dev.local.", TYPE_A, true, TTL_HOST),
        expect("_services._dns-sd._udp.local.", TYPE_PTR, false, TTL_OTHER),
        expect("_netaudio-chan._udp.local.", TYPE_PTR, false, TTL_OTHER),
        expect(
            "01@dev._netaudio-chan._udp.local.",
            TYPE_SRV,
            true,
            TTL_HOST,
        ),
        expect(
            "01@dev._netaudio-chan._udp.local.",
            TYPE_TXT,
            true,
            TTL_OTHER,
        ),
    ] {
        assert!(announced.contains(&record), "{record:?} in {announced:?}");
    }
    assert_eq!(announced.len(), 5);
    let msg = Message::parse(&announcements[0].1).unwrap();
    let srv = msg.answers().find(|r| r.rtype == TYPE_SRV).unwrap();
    assert!(
        matches!(srv.data, RData::Srv { port: 4455, target, .. } if target.to_string() == "dev.local.")
    );
}

#[test]
fn answers_a_browse_after_a_delay_with_additionals() {
    let mut r = ready_responder();
    let service = local_name(&CHAN).unwrap();
    r.handle(5000, &query(&[(&service, TYPE_PTR, false)], &[]), PEER);
    assert!(drain(&mut r).is_empty(), "shared answers wait 20-120 ms");
    let due = r.next_timeout().unwrap();
    assert!((5020..=5120).contains(&due), "{due}");
    r.poll(due);
    let sent = drain(&mut r);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].to, Destination::Multicast);
    let answers = answers_of(&sent[0].packet);
    assert_eq!(answers.len(), 2, "{answers:?}");
    assert!(answers.iter().all(|a| a.1 == TYPE_PTR && !a.2));
    let mut extra = additional_types(&sent[0].packet);
    extra.sort_unstable();
    assert_eq!(extra, [TYPE_A, TYPE_TXT, TYPE_TXT, TYPE_SRV, TYPE_SRV]);
    assert_eq!(r.next_timeout(), None);
}

#[test]
fn answers_a_resolve_at_once() {
    // What Virgil asks to resolve a subscription source.
    let mut r = ready_responder();
    let instance = local_name(&["01@dev", CHAN[0], CHAN[1]]).unwrap();
    let q = query(
        &[(&instance, TYPE_SRV, false), (&instance, TYPE_TXT, false)],
        &[],
    );
    r.handle(5000, &q, PEER);
    let sent = drain(&mut r);
    assert_eq!(sent.len(), 1);
    let answers = answers_of(&sent[0].packet);
    assert_eq!(answers.len(), 2);
    assert_eq!(additional_types(&sent[0].packet), [TYPE_A]);
    // Asked again within a second, as released Virgil does: answered once
    // the second since the first answer has passed, not left out.
    r.handle(5500, &q, PEER);
    assert!(drain(&mut r).is_empty());
    assert_eq!(r.next_timeout(), Some(6000));
    r.poll(5999);
    assert!(drain(&mut r).is_empty());
    r.poll(6000);
    let sent = drain(&mut r);
    assert_eq!(sent.len(), 1);
    assert_eq!(answers_of(&sent[0].packet).len(), 2);
    assert_eq!(r.next_timeout(), None);
    // Asked twice while held: answered once.
    r.handle(6100, &q, PEER);
    r.handle(6200, &q, PEER);
    assert!(drain(&mut r).is_empty());
    r.poll(7000);
    assert_eq!(drain(&mut r).len(), 1);
    assert_eq!(r.next_timeout(), None);
    // Case does not matter; a question for a type we lack gets nothing.
    let upper = local_name(&["01@DEV", "_NETAUDIO-CHAN", "_UDP"]).unwrap();
    r.handle(9000, &query(&[(&upper, TYPE_SRV, false)], &[]), PEER);
    assert_eq!(drain(&mut r).len(), 1);
    let host = name(&["dev", "local"]).unwrap();
    r.handle(9000, &query(&[(&host, TYPE_AAAA, false)], &[]), PEER);
    assert!(drain(&mut r).is_empty());
}

#[test]
fn known_answers_are_not_repeated() {
    let mut r = ready_responder();
    let service = local_name(&CHAN).unwrap();
    let one = Data::Ptr(local_name(&["01@dev", CHAN[0], CHAN[1]]).unwrap());
    let two = Data::Ptr(local_name(&["02@dev", CHAN[0], CHAN[1]]).unwrap());
    let q = query(
        &[(&service, TYPE_PTR, false)],
        &[
            (&service, &one, TTL_OTHER),
            (&service, &two, TTL_OTHER / 2 - 1),
        ],
    );
    r.handle(5000, &q, PEER);
    r.poll(r.next_timeout().unwrap());
    let sent = drain(&mut r);
    let msg = Message::parse(&sent[0].packet).unwrap();
    let answers: Vec<Record<'_>> = msg.answers().collect();
    assert_eq!(answers.len(), 1, "only the one known with too little TTL");
    assert!(answers[0].data_eq(&two.out()));
}

#[test]
fn legacy_and_unicast_queries() {
    let mut r = ready_responder();
    let host = name(&["dev", "local"]).unwrap();
    let legacy = Endpoint {
        address: [10, 77, 0, 9],
        port: 49152,
    };
    r.handle(5000, &query(&[(&host, TYPE_A, false)], &[]), legacy);
    let sent = drain(&mut r);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].to, Destination::Unicast(legacy));
    let msg = Message::parse(&sent[0].packet).unwrap();
    assert_eq!(msg.id, 0x1234, "the id is echoed");
    assert_eq!(msg.questions().count(), 1, "and the question");
    let a = msg.answers().next().unwrap();
    assert_eq!(a.ttl, LEGACY_TTL);
    assert!(!a.cache_flush);

    r.handle(5000, &query(&[(&host, TYPE_A, true)], &[]), PEER);
    let sent = drain(&mut r);
    assert_eq!(sent[0].to, Destination::Unicast(PEER));
    let msg = Message::parse(&sent[0].packet).unwrap();
    assert_eq!((msg.id, msg.questions().count()), (0, 0));
}

#[test]
fn conflicts() {
    // Someone else answers for our instance while we probe.
    let mut r = Responder::new("dev", [10, 77, 0, 1], 3).unwrap();
    r.add_service("01@dev", &CHAN, 4455, &txt(&["txtvers=2"]), 0)
        .unwrap();
    r.start(0);
    r.poll(r.next_timeout().unwrap());
    let probe = drain(&mut r).remove(0).packet;
    // Our own probe, looped back, is no conflict.
    r.handle(10, &probe, PEER);
    assert_eq!(r.pop_event(), None);

    let instance = local_name(&["01@dev", CHAN[0], CHAN[1]]).unwrap();
    let mut buf = [0u8; 512];
    let mut w = MessageWriter::new(&mut buf, 0, FLAGS_RESPONSE).unwrap();
    let srv = Data::Srv {
        priority: 0,
        weight: 0,
        port: 9999,
        target: name(&["other", "local"]).unwrap(),
    };
    w.record(
        Section::Answer,
        &instance,
        TYPE_SRV,
        CLASS_IN | CLASS_TOP_BIT,
        120,
        &srv.out(),
    )
    .unwrap();
    let len = w.len();
    r.handle(100, &buf[..len], PEER);
    assert_eq!(r.pop_event(), Some(Event::Conflict(instance.clone())));
    let mut announced = Vec::new();
    while let Some(at) = r.next_timeout() {
        r.poll(at);
        for t in drain(&mut r) {
            if Message::parse(&t.packet).unwrap().is_response() {
                announced.extend(answers_of(&t.packet));
            }
        }
    }
    assert!(!announced.is_empty());
    assert!(
        announced
            .iter()
            .all(|a| !a.0.starts_with("01@dev") && a.0 != "_netaudio-chan._udp.local."),
        "the instance and its pointer are withdrawn: {announced:?}"
    );

    // Published, then contradicted: we probe again.
    let mut r = ready_responder();
    r.handle(5000, &buf[..len], PEER);
    assert_eq!(r.pop_event(), None);
    r.poll(5000);
    let sent = drain(&mut r);
    assert_eq!(sent.len(), 1);
    assert!(!Message::parse(&sent[0].packet).unwrap().is_response());
}

#[test]
fn goodbyes() {
    let mut r = ready_responder();
    r.remove_service("02@dev", &CHAN).unwrap();
    let sent = drain(&mut r);
    assert_eq!(sent.len(), 1);
    let gone = answers_of(&sent[0].packet);
    assert_eq!(gone.len(), 3, "PTR, SRV, TXT: {gone:?}");
    assert!(gone.iter().all(|g| g.3 == 0));
    // The channel service is still used by 01@dev, so its listing stays.
    r.shutdown();
    let sent = drain(&mut r);
    let all: Vec<_> = sent.iter().flat_map(|t| answers_of(&t.packet)).collect();
    assert_eq!(all.len(), 1 + 2 + 3 * 2, "A, two listings, two instances");
    assert!(all.iter().all(|g| g.3 == 0));
    assert_eq!(r.next_timeout(), None);
}

#[test]
fn txt_data_changes_in_place() {
    let mut r = ready_responder();
    let new = txt(&["txtvers=2", "fpp=32,2", "latency_ns=10000000"]);
    r.update_txt("02@dev", &CHAN, &new, 5000).unwrap();
    // Announced at once and a second later, with the cache-flush bit and no
    // goodbye: the instance never goes away.
    let mut sent = Vec::new();
    while let Some(at) = r.next_timeout() {
        r.poll(at);
        sent.extend(drain(&mut r).into_iter().map(|t| (at, t.packet)));
    }
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0].0, 5000);
    assert_eq!(sent[1].0 - sent[0].0, ANNOUNCE_INTERVAL);
    for (_, packet) in &sent {
        let name = "02@dev._netaudio-chan._udp.local.".to_string();
        assert_eq!(answers_of(packet), [(name, TYPE_TXT, true, TTL_OTHER)]);
        let msg = Message::parse(packet).unwrap();
        let record = msg.answers().next().unwrap();
        assert!(matches!(record.data, RData::Txt(t) if t.bytes() == new.as_slice()));
    }
    // The same data again: nothing to send. No such instance: an error.
    r.update_txt("02@dev", &CHAN, &new, 9000).unwrap();
    assert_eq!(r.next_timeout(), None);
    assert_eq!(
        r.update_txt("03@dev", &CHAN, &new, 9000),
        Err(Error::BadValue)
    );
    assert!(r.update_txt("02@dev", &CHAN, &[9, b'x'], 9000).is_err());
}

#[test]
fn large_sets_are_split() {
    let mut r = Responder::new("big", [10, 77, 0, 1], 5).unwrap();
    let long_txt = txt(&[
        "txtvers=2",
        "dbcp1=0x1102",
        "dbcp=0x1004",
        "rate=48000",
        "pcm=3 e",
        "enc=24",
        "en=24",
        "latency_ns=4000000",
        "fpp=32,2",
        "nchan=64",
    ]);
    for i in 1..=64 {
        let label = format!("{i:02}@big");
        r.add_service(&label, &CHAN, 4455, &long_txt, 0).unwrap();
    }
    r.start(0);
    let mut records = 0;
    let mut messages = 0;
    let mut split_instances = 0;
    while let Some(at) = r.next_timeout() {
        r.poll(at);
        for t in drain(&mut r) {
            assert!(t.packet.len() <= MAX_MESSAGE);
            let msg = Message::parse(&t.packet).unwrap();
            if msg.is_response() {
                records += msg.answers().count();
                messages += 1;
                // Every pointer's SRV and TXT are in the same message.
                for ptr in msg.answers().filter(|a| a.rtype == TYPE_PTR) {
                    let RData::Ptr(target) = ptr.data else {
                        continue;
                    };
                    if target.first().is_some_and(|l| l.ends_with(b"@big")) {
                        let with = msg.answers().filter(|a| a.name.eq_name(&target)).count();
                        if with != 2 {
                            split_instances += 1;
                        }
                    }
                }
            }
        }
    }
    // Two announcements of A, the listing, and 64 times PTR, SRV, TXT.
    assert_eq!(records, 2 * (2 + 64 * 3));
    assert_eq!(split_instances, 0, "an instance's records share a message");
    assert!(messages > 2, "{messages}");
}

/// Hosts on one simulated link.
struct Node {
    address: [u8; 4],
    responder: Responder,
    browser: Browser,
}

fn run(nodes: &mut [Node], from: u64, to: u64) {
    let mut now = from;
    while now <= to {
        for node in nodes.iter_mut() {
            node.responder.poll(now);
            node.browser.poll(now);
        }
        loop {
            let mut sent = Vec::new();
            for (i, node) in nodes.iter_mut().enumerate() {
                while let Some(t) = node.responder.pop_transmit() {
                    sent.push((i, t));
                }
                while let Some(t) = node.browser.pop_transmit() {
                    sent.push((i, t));
                }
            }
            if sent.is_empty() {
                break;
            }
            for (i, t) in sent {
                let from = Endpoint {
                    address: nodes[i].address,
                    port: dns::PORT,
                };
                for node in nodes.iter_mut() {
                    let deliver = match t.to {
                        Destination::Multicast => true,
                        Destination::Unicast(to) => to.address == node.address,
                    };
                    if deliver {
                        node.responder.handle(now, &t.packet, from);
                        node.browser.handle(now, &t.packet);
                    }
                }
            }
        }
        now += 10;
    }
}

fn node(host: &str, address: [u8; 4], seed: u64) -> Node {
    let mut responder = Responder::new(host, address, seed).unwrap();
    responder
        .add_service(host, &ARC, 4440, &txt(&["arcp_vers=2.7.41"]), 0)
        .unwrap();
    for ch in ["01", "02"] {
        let label = format!("{ch}@{host}");
        let fpp = format!("fpp=32,{seed}");
        responder
            .add_service(&label, &CHAN, 4455, &txt(&["txtvers=2", &fpp]), 0)
            .unwrap();
    }
    responder.start(0);
    let mut browser = Browser::new(seed + 100);
    browser.browse(&ARC, 0).unwrap();
    browser.browse(&CHAN, 0).unwrap();
    Node {
        address,
        responder,
        browser,
    }
}

#[test]
fn two_hosts_find_each_other() {
    let mut nodes = [
        node("left", [10, 77, 0, 1], 1),
        node("right", [10, 77, 0, 2], 2),
    ];
    run(&mut nodes, 0, 6000);
    for (me, other, address, fpp) in [
        (0, "right", [10, 77, 0, 2], "32,2"),
        (1, "left", [10, 77, 0, 1], "32,1"),
    ] {
        let browser = &nodes[me].browser;
        let devices = browser.instances(&ARC);
        let device = devices.iter().find(|d| d.label == other).unwrap();
        assert!(device.is_resolved(), "{device:?}");
        assert_eq!(device.port, Some(4440));
        assert_eq!(device.address, Some(address));
        let channels: Vec<Instance> = browser
            .instances(&CHAN)
            .into_iter()
            .filter(|c| c.label.ends_with(&format!("@{other}")))
            .collect();
        assert_eq!(channels.len(), 2);
        for channel in &channels {
            assert!(channel.is_resolved(), "{channel:?}");
            assert_eq!(channel.port, Some(4455));
            assert_eq!(channel.txt().unwrap().text("fpp"), Some(fpp));
        }
    }
    // Quiet once everything is known: the browse interval has grown and
    // nothing expires for a while.
    let next = nodes[0].browser.next_timeout().unwrap();
    assert!(next > 6000 + 1000, "{next}");

    // One side leaves: its goodbyes clear it from the other's cache within
    // a second.
    nodes[1].responder.shutdown();
    run(&mut nodes, 6010, 7100);
    assert!(nodes[0]
        .browser
        .instances(&ARC)
        .iter()
        .all(|d| d.label != "right"));
}

#[test]
fn records_are_refreshed_before_they_expire() {
    let mut nodes = [
        node("left", [10, 77, 0, 1], 1),
        node("right", [10, 77, 0, 2], 2),
    ];
    run(&mut nodes, 0, 3000);
    // Past 80 % of the SRV's 120 s TTL, the browser asks again, and the
    // answer renews it, so nothing is lost at 120 s.
    run(&mut nodes, 3010, 130_000);
    let channels = nodes[0].browser.instances(&CHAN);
    let right: Vec<_> = channels
        .iter()
        .filter(|c| c.label.ends_with("@right"))
        .collect();
    assert_eq!(right.len(), 2);
    assert!(right.iter().all(|c| c.is_resolved()), "{right:?}");
}

#[test]
fn resolves_a_channel_from_virgil() {
    // The answers released Virgil sent when another Virgil subscribed to
    // 01@virgil-a and 02@virgil-a.
    let mut browser = Browser::new(9);
    let instance = local_name(&["01@virgil-a", CHAN[0], CHAN[1]]).unwrap();
    browser.resolve(&instance, 0).unwrap();
    browser.poll(0);
    let asked = browser.pop_transmit().unwrap();
    let msg = Message::parse(&asked.packet).unwrap();
    let questions: Vec<u16> = msg.questions().map(|q| q.qtype).collect();
    assert_eq!(questions, [TYPE_SRV, TYPE_TXT], "what Virgil asks, too");
    for packet in mdns_payloads(SUBSCRIBE) {
        browser.handle(10, packet);
    }
    let found = browser.instance(&instance);
    assert!(found.is_resolved(), "{found:?}");
    assert_eq!(found.label, "01@virgil-a");
    assert_eq!(found.port, Some(4455));
    assert_eq!(found.address, Some([10, 77, 0, 1]));
    assert_eq!(found.txt().unwrap().text("fpp"), Some("32,2"));
    // 02@virgil-a was not asked for, so it was not kept.
    let other = local_name(&["02@virgil-a", CHAN[0], CHAN[1]]).unwrap();
    assert!(browser.instance(&other).port.is_none());
    // The lookups are satisfied: nothing more to ask.
    browser.poll(20);
    assert!(browser.pop_transmit().is_none());
    let under = browser.instances_under(&local_name(&CHAN).unwrap());
    assert_eq!(under.len(), 1);
}

#[test]
fn lookups_give_up() {
    let mut browser = Browser::new(9);
    let instance = local_name(&["01@nobody", CHAN[0], CHAN[1]]).unwrap();
    browser.resolve(&instance, 0).unwrap();
    let mut asked = 0;
    while let Some(at) = browser.next_timeout() {
        assert!(at < 60_000);
        browser.poll(at);
        while browser.pop_transmit().is_some() {
            asked += 1;
        }
    }
    assert_eq!(asked, usize::from(LOOKUP_TRIES));
}

#[test]
fn bad_input_is_ignored() {
    let mut r = ready_responder();
    let mut b = Browser::new(1);
    b.browse(&CHAN, 0).unwrap();
    for packet in [&[][..], &[0; 11], &[0xFF; 40]] {
        r.handle(5000, packet, PEER);
        b.handle(5000, packet);
    }
    assert!(drain(&mut r).is_empty());
    assert!(r.add_service("dev", &ARC, 1, &[], 0).is_err(), "duplicate");
    assert!(
        r.add_service("x", &ARC, 1, &[5, b'a'], 0).is_err(),
        "bad TXT"
    );
    assert!(r.add_service(&"x".repeat(64), &ARC, 1, &[], 0).is_err());
    assert!(name(&[""]).is_err());
}

#[test]
fn known_answer_lists_are_trimmed_to_fit() {
    // 64 instances: their pointers do not all fit in one question message.
    let mut r = Responder::new("big", [10, 77, 0, 1], 5).unwrap();
    for i in 1..=64 {
        let label = format!("channel-number-{i:02}@big");
        r.add_service(&label, &CHAN, 4455, &[], 0).unwrap();
    }
    r.start(0);
    let mut b = Browser::new(6);
    b.browse(&CHAN, 0).unwrap();
    let mut now = 0;
    let mut asked = 0;
    while now < 4000 {
        r.poll(now);
        while let Some(t) = r.pop_transmit() {
            b.handle(now, &t.packet);
        }
        b.poll(now);
        while let Some(t) = b.pop_transmit() {
            let msg = Message::parse(&t.packet).unwrap();
            asked += msg.questions().filter(|q| q.qtype != TYPE_PTR).count();
        }
        now += 10;
    }
    assert_eq!(b.instances(&CHAN).len(), 64);
    assert_eq!(asked, 0, "the announcements carried every SRV and TXT");
    // The next browse question carries as many known answers as fit, with
    // the TTL they have left.
    let at = b.next_timeout().unwrap();
    b.poll(at);
    let packet = b.pop_transmit().unwrap().packet;
    assert!(packet.len() <= MAX_MESSAGE);
    let msg = Message::parse(&packet).unwrap();
    assert_eq!(msg.questions().count(), 1);
    let known: Vec<u32> = msg.answers().map(|a| a.ttl).collect();
    assert!(known.len() > 20 && known.len() < 64, "{}", known.len());
    assert!(known
        .iter()
        .all(|&ttl| ttl < TTL_OTHER && ttl > TTL_OTHER - 10));
    // The responder answers only the pointers that were left out.
    r.handle(at, &packet, PEER);
    r.poll(at + 200);
    let answered: usize = drain(&mut r)
        .iter()
        .map(|t| Message::parse(&t.packet).unwrap().answers().count())
        .sum();
    assert_eq!(answered, 64 - known.len());
}

#[test]
fn aliases() {
    // A device claims a multicast group under `<group reversed>.in-addr.local`
    // as an A record of its own address, probed like everything else.
    let mut r = Responder::new("dev", [10, 77, 0, 1], 5).unwrap();
    let alias = local_name(&["224", "184", "255", "239", "in-addr"]).unwrap();
    let host = r.host().to_vec();
    r.start(0);
    r.add_alias(&alias, 0).unwrap();
    assert_eq!(r.add_alias(&alias, 0), Err(Error::BadValue));
    assert_eq!(r.add_alias(&host, 0), Err(Error::BadValue));
    r.poll(r.next_timeout().unwrap());
    let probe = drain(&mut r).remove(0).packet;
    assert!(!Message::parse(&probe).unwrap().is_response());

    // Another host answers for it: a conflict, and we stop answering.
    let mut buf = [0u8; 512];
    let mut w = MessageWriter::new(&mut buf, 0, FLAGS_RESPONSE).unwrap();
    w.record(
        Section::Answer,
        &alias,
        TYPE_A,
        CLASS_IN | CLASS_TOP_BIT,
        120,
        &Data::A([10, 77, 0, 9]).out(),
    )
    .unwrap();
    let len = w.len();
    r.handle(100, &buf[..len], PEER);
    assert_eq!(r.pop_event(), Some(Event::Conflict(alias.clone())));

    // Withdrawn, and claimed again later: no conflict this time, announced
    // with our address.
    r.remove_alias(&alias);
    r.remove_alias(&host);
    r.add_alias(&alias, 1_000).unwrap();
    let mut announced = Vec::new();
    while let Some(at) = r.next_timeout() {
        r.poll(at);
        for t in drain(&mut r) {
            if Message::parse(&t.packet).unwrap().is_response() {
                announced.extend(answers_of(&t.packet));
            }
        }
        if at > 20_000 {
            break;
        }
    }
    assert!(announced
        .iter()
        .any(|a| a.0 == "224.184.255.239.in-addr.local." && a.1 == TYPE_A && a.3 == TTL_HOST));
    assert_eq!(r.pop_event(), None);
}

#[test]
fn announced_once_past_the_probes() {
    // A device holds a new multicast flow's `b.<flow>` keys until its bund
    // instance answers: not before start, not while it probes.
    let bund = ["_netaudio-bund", "_udp"];
    let mut r = Responder::new("dev", [10, 77, 0, 1], 3).unwrap();
    r.add_service("64@dev", &bund, 4455, &txt(&["txtvers=1"]), 0)
        .unwrap();
    assert!(!r.is_announced("64@dev", &bund));
    assert!(!r.is_announced("65@dev", &bund));
    assert!(!r.is_announced("64@dev", &CHAN));
    r.start(0);
    let mut probes = 0;
    while let Some(at) = r.next_timeout() {
        r.poll(at);
        let sent = drain(&mut r);
        if sent
            .iter()
            .any(|t| Message::parse(&t.packet).unwrap().is_response())
        {
            break;
        }
        probes += sent.len();
        assert!(!r.is_announced("64@dev", &bund), "still probing");
    }
    assert_eq!(probes, 3);
    assert!(r.is_announced("64@dev", &bund));
    r.remove_service("64@dev", &bund).unwrap();
    assert!(!r.is_announced("64@dev", &bund));
}

#[test]
fn a_resolved_instance_takes_updates() {
    // A transmitter's channel resolved once; its TXT changes later (a
    // multicast flow adds `b.64=1`) and the change is announced unasked.
    let mut r = Responder::new("dev", [10, 77, 0, 1], 4).unwrap();
    r.add_service("01@dev", &CHAN, 4455, &txt(&["txtvers=2", "id=1"]), 0)
        .unwrap();
    r.start(0);
    let mut b = Browser::new(2);
    let instance = local_name(&["01@dev", CHAN[0], CHAN[1]]).unwrap();
    // Runs both from `now` to `until`, 10 ms a step; returns `until`.
    fn step(r: &mut Responder, b: &mut Browser, mut now: u64, until: u64) -> u64 {
        while now < until {
            r.poll(now);
            b.poll(now);
            while let Some(t) = b.pop_transmit() {
                r.handle(now, &t.packet, PEER);
            }
            while let Some(t) = r.pop_transmit() {
                b.handle(now, &t.packet);
            }
            now += 10;
        }
        now
    }
    let now = step(&mut r, &mut b, 0, 1_500);
    b.resolve(&instance, now).unwrap();
    let now = step(&mut r, &mut b, now, 3_000);
    assert!(b.instance(&instance).is_resolved());
    assert!(!b.instance(&instance).txt().unwrap().has("b.64"));

    r.update_txt("01@dev", &CHAN, &txt(&["txtvers=2", "id=1", "b.64=1"]), now)
        .unwrap();
    let now = step(&mut r, &mut b, now, 6_000);
    let found = b.instance(&instance);
    assert_eq!(found.txt().unwrap().text("b.64"), Some("1"));

    // Other instances of the service stay out.
    r.add_service("02@dev", &CHAN, 4455, &txt(&["id=2"]), now)
        .unwrap();
    step(&mut r, &mut b, now, 9_000);
    let other = local_name(&["02@dev", CHAN[0], CHAN[1]]).unwrap();
    assert!(b.instance(&other).txt.is_none());
}
