use super::*;
use crate::testutil::{mdns_payloads, torture, BROWSE, SUBSCRIBE};

fn wire(labels: &[&str]) -> Vec<u8> {
    let labels: Vec<&[u8]> = labels.iter().map(|l| l.as_bytes()).collect();
    let mut out = [0u8; MAX_NAME];
    let len = encode_name(&labels, &mut out).unwrap();
    out[..len].to_vec()
}

fn data_out<'b>(data: RData<'b>, target: &'b mut [u8; MAX_NAME]) -> RDataOut<'b> {
    match data {
        RData::A(a) => RDataOut::A(a),
        RData::Ptr(n) => {
            let len = n.to_wire(target).unwrap();
            RDataOut::Ptr(&target[..len])
        }
        RData::Srv {
            priority,
            weight,
            port,
            target: t,
        } => {
            let len = t.to_wire(target).unwrap();
            RDataOut::Srv {
                priority,
                weight,
                port,
                target: &target[..len],
            }
        }
        RData::Txt(t) => RDataOut::Txt(t.bytes()),
        RData::Other(raw) => RDataOut::Raw(raw),
    }
}

/// Re-encodes every question and record of a message without compression
/// hints from the original, parses the result and checks it says the same.
fn round_trip(message: &Message<'_>) {
    let mut buf = [0u8; 9000];
    let mut writer = MessageWriter::new(&mut buf, message.id, message.flags).unwrap();
    for q in message.questions() {
        let mut name = [0u8; MAX_NAME];
        let len = q.name.to_wire(&mut name).unwrap();
        let class = q.class | if q.unicast { CLASS_TOP_BIT } else { 0 };
        writer.question(&name[..len], q.qtype, class).unwrap();
    }
    for (section, records) in [
        (Section::Answer, message.answers()),
        (Section::Authority, message.authorities()),
        (Section::Additional, message.additionals()),
    ] {
        for r in records {
            let mut name = [0u8; MAX_NAME];
            let len = r.name.to_wire(&mut name).unwrap();
            let mut target = [0u8; MAX_NAME];
            let data = data_out(r.data, &mut target);
            let class = r.class | if r.cache_flush { CLASS_TOP_BIT } else { 0 };
            writer
                .record(section, &name[..len], r.rtype, class, r.ttl, &data)
                .unwrap();
        }
    }
    let len = writer.len();
    let again = Message::parse(&buf[..len]).unwrap();
    assert_eq!(again.id, message.id);
    assert_eq!(again.flags, message.flags);
    assert_eq!(again.questions().count(), message.questions().count());
    for (a, b) in again.questions().zip(message.questions()) {
        assert!(a.name.eq_name(&b.name));
        assert_eq!((a.qtype, a.class, a.unicast), (b.qtype, b.class, b.unicast));
    }
    assert_eq!(again.records().count(), message.records().count());
    for (a, b) in again.records().zip(message.records()) {
        assert!(a.name.eq_name(&b.name), "{} != {}", a.name, b.name);
        assert_eq!(
            (a.rtype, a.class, a.cache_flush, a.ttl),
            (b.rtype, b.class, b.cache_flush, b.ttl)
        );
        let mut target = [0u8; MAX_NAME];
        let ours = data_out(b.data, &mut target);
        assert!(a.data_eq(&ours));
    }
}

#[test]
fn wire_names() {
    let name = wire(&["01@virgil-a", "_netaudio-chan", "_udp", "local"]);
    assert_eq!(name[0], 11);
    assert_eq!(&name[1..12], b"01@virgil-a");
    assert_eq!(*name.last().unwrap(), 0);
    check_wire_name(&name).unwrap();
    assert_eq!(
        Dotted(&name).to_string(),
        "01@virgil-a._netaudio-chan._udp.local."
    );
    assert!(wire_eq(
        &name,
        &wire(&["01@VIRGIL-A", "_netaudio-chan", "_UDP", "local"])
    ));
    assert!(!wire_eq(
        &name,
        &wire(&["01@virgil-a", "_netaudio-chan", "_udp"])
    ));
    // A dot inside a label is part of the label.
    assert_eq!(Dotted(&wire(&["a.b", "local"])).to_string(), "a\\.b.local.");

    let mut out = [0u8; MAX_NAME + 10];
    assert_eq!(encode_name(&[b""], &mut out), Err(Error::BadValue));
    assert_eq!(encode_name(&[&[b'x'; 64]], &mut out), Err(Error::BadValue));
    let long: &[u8] = &[b'x'; 63];
    assert_eq!(encode_name(&[long; 4], &mut out), Err(Error::BadValue));
    assert_eq!(
        encode_name(&[long, long, long, &long[..61]], &mut out),
        Ok(255)
    );
    assert_eq!(encode_name(&[b"abc"], &mut [0u8; 4]), Err(Error::NoSpace));
    assert_eq!(encode_name(&[], &mut out), Ok(1));

    assert_eq!(check_wire_name(&[]), Err(Error::Truncated));
    assert_eq!(check_wire_name(&[1, b'a']), Err(Error::Truncated));
    assert_eq!(check_wire_name(&[1, b'a', 0, 0]), Err(Error::BadLength));
    assert_eq!(check_wire_name(&[0xC0, 0x0C]), Err(Error::BadValue));
}

#[test]
fn txt_strings() {
    let mut data = [0u8; 64];
    let mut len = 0;
    let strings: [&[&str]; 6] = [
        &["txtvers=2"],
        &["FPP=", "32,2"],
        &[""],
        &["default"],
        &["fpp=99"],
        &["=orphan"],
    ];
    for string in strings {
        let parts: Vec<&[u8]> = string.iter().map(|s| s.as_bytes()).collect();
        len = put_txt_string(&mut data, len, &parts).unwrap();
    }
    let txt = Txt::parse(&data[..len]).unwrap();
    assert_eq!(txt.text("txtvers"), Some("2"));
    assert_eq!(txt.text("fpp"), Some("32,2"), "first one wins, any case");
    assert!(txt.has("default"));
    assert_eq!(txt.value("default"), None);
    assert!(!txt.has("missing"));
    assert_eq!(txt.strings().count(), 5, "the empty string is skipped");
    assert_eq!(txt.entries().count(), 4, "an empty key is skipped");

    assert!(Txt::parse(&[]).is_ok());
    assert!(Txt::parse(&[0]).is_ok());
    assert_eq!(Txt::parse(&[3, b'a']).unwrap_err(), Error::BadLength);
    assert_eq!(
        put_txt_string(&mut data, 0, &[&[b'x'; 256]]),
        Err(Error::BadValue)
    );
}

#[test]
fn writer_compresses_and_round_trips() {
    let service = wire(&["_netaudio-chan", "_udp", "local"]);
    let instance = wire(&["01@virgil-a", "_netaudio-chan", "_udp", "local"]);
    let host = wire(&["virgil-a", "local"]);
    let mut txt = [0u8; 32];
    let txt_len = put_txt_string(&mut txt, 0, &[b"txtvers=2"]).unwrap();

    let mut buf = [0u8; 512];
    let mut w = MessageWriter::new(&mut buf, 0, FLAGS_RESPONSE).unwrap();
    w.record(
        Section::Answer,
        &service,
        TYPE_PTR,
        CLASS_IN,
        4500,
        &RDataOut::Ptr(&instance),
    )
    .unwrap();
    let srv = RDataOut::Srv {
        priority: 0,
        weight: 0,
        port: 4455,
        target: &host,
    };
    w.record(Section::Answer, &instance, TYPE_SRV, CLASS_IN, 120, &srv)
        .unwrap();
    let txt_out = RDataOut::Txt(&txt[..txt_len]);
    w.record(
        Section::Answer,
        &instance,
        TYPE_TXT,
        CLASS_IN | CLASS_TOP_BIT,
        4500,
        &txt_out,
    )
    .unwrap();
    let a = RDataOut::A([10, 77, 0, 1]);
    w.record(
        Section::Additional,
        &host,
        TYPE_A,
        CLASS_IN | CLASS_TOP_BIT,
        120,
        &a,
    )
    .unwrap();
    assert_eq!(w.count(), 4);
    assert_eq!(
        w.question(&host, TYPE_A, CLASS_IN),
        Err(Error::BadSequence),
        "questions come first"
    );
    assert_eq!(
        w.record(Section::Answer, &host, TYPE_A, CLASS_IN, 1, &a),
        Err(Error::BadSequence),
        "sections in order"
    );
    let len = w.len();
    let uncompressed = 12
        + (service.len() + 10 + instance.len())
        + (instance.len() + 10 + 6 + host.len())
        + (instance.len() + 10 + txt_len)
        + (host.len() + 10 + 4);
    assert!(len < uncompressed - 60, "{len} vs {uncompressed}");

    let msg = Message::parse(&buf[..len]).unwrap();
    assert!(msg.is_response());
    assert_eq!(msg.answers().count(), 3);
    assert_eq!(msg.additionals().count(), 1);
    let records: Vec<_> = msg.records().collect();
    assert!(records[0].name.eq_wire(&service));
    assert!(records[0].data_eq(&RDataOut::Ptr(&instance)));
    assert!(matches!(records[0].data, RData::Ptr(n) if n.first() == Some(&b"01@virgil-a"[..])));
    assert!(records[1].data_eq(&srv));
    assert!(!records[1].cache_flush);
    assert!(records[2].cache_flush);
    assert!(records[2].data_eq(&txt_out));
    assert!(records[3].data_eq(&a));
    assert!(!records[3].data_eq(&RDataOut::A([10, 77, 0, 2])));
    assert!(!records[3].data_eq(&srv));
    assert!(records[1].name.suffix_eq_wire(1, &service));
    assert_eq!(
        records[1].name.to_string(),
        "01@virgil-a._netaudio-chan._udp.local."
    );
    round_trip(&msg);
    torture(&buf[..len], |p| {
        if let Ok(m) = Message::parse(p) {
            round_trip(&m);
        }
    });
}

#[test]
fn writer_rolls_back_when_full() {
    let host = wire(&["virgil-a", "local"]);
    let a = RDataOut::A([10, 77, 0, 1]);
    // Room for three records: the first is 30 bytes, the others compress to
    // 16. Another name takes 30 again.
    let mut buf = [0u8; 12 + 30 + 16 + 16];
    let mut w = MessageWriter::new(&mut buf, 7, FLAGS_RESPONSE).unwrap();
    w.record(Section::Answer, &host, TYPE_A, CLASS_IN, 120, &a)
        .unwrap();
    w.record(Section::Answer, &host, TYPE_A, CLASS_IN, 120, &a)
        .unwrap();
    let mark = w.mark();
    let len = w.len();
    w.record(Section::Answer, &host, TYPE_A, CLASS_IN, 120, &a)
        .unwrap();
    w.rollback(mark);
    assert_eq!(w.len(), len);
    let other = wire(&["somebody-else", "local"]);
    assert_eq!(
        w.record(Section::Answer, &other, TYPE_A, CLASS_IN, 120, &a),
        Err(Error::NoSpace)
    );
    assert_eq!(w.len(), len, "a failed record leaves nothing behind");
    let msg = Message::parse(&buf[..len]).unwrap();
    assert_eq!(msg.answers().count(), 2);
    assert_eq!(msg.id, 7);
    assert!(MessageWriter::new(&mut [0u8; 11], 0, 0).is_err());
}

#[test]
fn bad_pointers_are_rejected() {
    let header = |qd: u8| [0, 0, 0, 0, 0, qd, 0, 0, 0, 0, 0, 0];
    let message = |body: &[u8]| {
        let mut m = header(1).to_vec();
        m.extend_from_slice(body);
        m
    };
    // A pointer to itself, forward, and two pointers to each other.
    let selfloop = message(&[0xC0, 12, 0, 1, 0, 1]);
    assert_eq!(Message::parse(&selfloop).unwrap_err(), Error::BadPointer);
    let forward = message(&[0xC0, 14, 0, 0, 1, 0, 1]);
    assert_eq!(Message::parse(&forward).unwrap_err(), Error::BadPointer);
    // "a" then a pointer back to "a": a loop through the label.
    let label_loop = message(&[1, b'a', 0xC0, 12, 0, 1, 0, 1]);
    assert_eq!(Message::parse(&label_loop).unwrap_err(), Error::BadPointer);
    // A good pointer: the second question points at the first one's name.
    let mut good = header(2).to_vec();
    good.extend_from_slice(&[1, b'a', 0, 0, 1, 0, 1, 0xC0, 12, 0, 1, 0x80, 1]);
    let msg = Message::parse(&good).unwrap();
    let questions: Vec<_> = msg.questions().collect();
    assert!(questions[1].name.eq_name(&questions[0].name));
    assert!(questions[1].unicast);
    assert_eq!(questions[1].class, CLASS_IN);
    // Label types 0x40 and 0x80 are not used.
    assert_eq!(
        Message::parse(&message(&[0x41, 0, 0, 1, 0, 1])).unwrap_err(),
        Error::BadValue
    );
    // A name longer than 255 bytes, built from pointers.
    let mut long = header(5).to_vec();
    let mut previous: Option<u16> = None;
    for _ in 0..5 {
        let at = long.len() as u16;
        long.push(60);
        long.extend_from_slice(&[b'x'; 60]);
        match previous {
            None => long.push(0),
            Some(p) => long.extend_from_slice(&(0xC000u16 | p).to_be_bytes()),
        }
        long.extend_from_slice(&[0, 1, 0, 1]);
        previous = Some(at);
    }
    assert_eq!(Message::parse(&long).unwrap_err(), Error::BadLength);
    // Nonzero opcode or response code.
    let mut query = header(0);
    query[2] = 0x08;
    assert_eq!(Message::parse(&query).unwrap_err(), Error::WrongKind);
    query[2] = 0;
    query[3] = 0x03;
    assert_eq!(Message::parse(&query).unwrap_err(), Error::WrongKind);
    assert_eq!(
        Message::parse(&header(0)[..11]).unwrap_err(),
        Error::Truncated
    );
}

#[test]
fn rdata_lengths_are_checked() {
    let host = wire(&["h", "local"]);
    let build = |rtype: u16, rdata: &[u8]| {
        let mut m = vec![0, 0, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, 0];
        m.extend_from_slice(&host);
        m.extend_from_slice(&rtype.to_be_bytes());
        m.extend_from_slice(&[0, 1, 0, 0, 0, 120]);
        m.extend_from_slice(&(rdata.len() as u16).to_be_bytes());
        m.extend_from_slice(rdata);
        m
    };
    assert!(Message::parse(&build(TYPE_A, &[1, 2, 3, 4])).is_ok());
    assert_eq!(
        Message::parse(&build(TYPE_A, &[1, 2, 3])).unwrap_err(),
        Error::BadLength
    );
    // A PTR whose name runs past its data length.
    let mut ptr = build(TYPE_PTR, &host);
    let len_at = ptr.len() - host.len() - 2;
    ptr[len_at + 1] -= 1;
    assert_eq!(Message::parse(&ptr).unwrap_err(), Error::BadLength);
    assert_eq!(
        Message::parse(&build(TYPE_SRV, &[0; 6])).unwrap_err(),
        Error::BadLength
    );
    assert_eq!(
        Message::parse(&build(TYPE_TXT, &[5, b'a'])).unwrap_err(),
        Error::BadLength
    );
    let mut truncated = build(TYPE_A, &[1, 2, 3, 4]);
    truncated.pop();
    assert_eq!(Message::parse(&truncated).unwrap_err(), Error::Truncated);
    // Unknown types are kept raw; trailing bytes are ignored.
    let mut aaaa = build(TYPE_AAAA, &[0; 16]);
    aaaa.extend_from_slice(&[0xFF; 3]);
    let msg = Message::parse(&aaaa).unwrap();
    assert!(matches!(msg.answers().next().unwrap().data, RData::Other(d) if d.len() == 16));
}

#[test]
fn virgil_captures_parse_and_round_trip() {
    let mut responses = 0;
    let mut chan_txt = 0;
    for pcap in [BROWSE, SUBSCRIBE] {
        for payload in mdns_payloads(pcap) {
            let msg = Message::parse(payload).unwrap();
            round_trip(&msg);
            if !msg.is_response() {
                continue;
            }
            responses += 1;
            assert_eq!(msg.flags, FLAGS_RESPONSE);
            for record in msg.records() {
                if let RData::Txt(txt) = record.data {
                    if record
                        .name
                        .suffix_eq_wire(1, &wire(&["_netaudio-chan", "_udp", "local"]))
                    {
                        chan_txt += 1;
                        assert_eq!(txt.text("fpp"), Some("32,2"));
                        assert_eq!(txt.text("dbcp1"), Some("0x1102"));
                    }
                }
            }
        }
    }
    assert!(responses >= 5, "{responses} responses");
    assert!(chan_txt >= 2, "{chan_txt} chan TXT records");
}

#[test]
fn a_name_repeating_itself_is_not_compressed_into_itself() {
    // Found by fuzzing: "x.y.x.y" once compressed its second "x.y" into a
    // pointer to its own unfinished first one, which loops.
    let name = wire(&["x", "y", "x", "y"]);
    let mut buf = [0u8; 128];
    let mut w = MessageWriter::new(&mut buf, 0, 0).unwrap();
    w.question(&name, TYPE_PTR, CLASS_IN).unwrap();
    w.question(&name, TYPE_SRV, CLASS_IN).unwrap();
    let len = w.len();
    let msg = Message::parse(&buf[..len]).unwrap();
    for q in msg.questions() {
        assert!(q.name.eq_wire(&name));
    }
    // The second question is one pointer to the first.
    assert_eq!(len, HEADER_LEN + (name.len() + 4) + (2 + 4));
}
