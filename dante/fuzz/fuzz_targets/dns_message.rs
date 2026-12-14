//! DNS messages: never panic; every name and record of a message that parses
//! can be read, and the message re-encodes (names decompressed, then
//! compressed again by our writer) to one that says the same. TXT data also
//! goes through the lenient Dante readers.
#![no_main]
use std::fmt::Write;

use dante_proto::discovery::{group_claims, split_channel, BundInfo, ChanInfo, Fpp};
use dante_proto::dns::{
    check_wire_name, Message, MessageWriter, Name, RData, RDataOut, Section, CLASS_TOP_BIT,
    MAX_NAME,
};
use dante_proto::Error;
use libfuzzer_sys::fuzz_target;

fn wire(name: &Name<'_>, buf: &mut [u8; MAX_NAME]) -> usize {
    let n = name.to_wire(buf).unwrap();
    check_wire_name(&buf[..n]).unwrap();
    assert!(name.eq_wire(&buf[..n]));
    n
}

fn data_out<'b>(data: RData<'b>, target: &'b mut [u8; MAX_NAME]) -> RDataOut<'b> {
    match data {
        RData::A(a) => RDataOut::A(a),
        RData::Ptr(n) => {
            let len = wire(&n, target);
            RDataOut::Ptr(&target[..len])
        }
        RData::Srv {
            priority,
            weight,
            port,
            target: t,
        } => {
            let len = wire(&t, target);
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

fn rewrite(msg: &Message<'_>, buf: &mut [u8]) -> Result<usize, Error> {
    let mut w = MessageWriter::new(buf, msg.id, msg.flags)?;
    let mut name = [0u8; MAX_NAME];
    for q in msg.questions() {
        let n = wire(&q.name, &mut name);
        let class = q.class | if q.unicast { CLASS_TOP_BIT } else { 0 };
        w.question(&name[..n], q.qtype, class)?;
    }
    for section in [Section::Answer, Section::Authority, Section::Additional] {
        for r in msg.section(section) {
            let n = wire(&r.name, &mut name);
            let mut target = [0u8; MAX_NAME];
            let data = data_out(r.data, &mut target);
            let class = r.class | if r.cache_flush { CLASS_TOP_BIT } else { 0 };
            w.record(section, &name[..n], r.rtype, class, r.ttl, &data)?;
        }
    }
    Ok(w.len())
}

fuzz_target!(|data: &[u8]| {
    let Ok(msg) = Message::parse(data) else {
        return;
    };
    let mut text = String::new();
    for q in msg.questions() {
        write!(text, "{}", q.name).unwrap();
    }
    for r in msg.records() {
        write!(text, "{}", r.name).unwrap();
        if let Some(label) = r.name.first() {
            if let Ok(label) = std::str::from_utf8(label) {
                let _ = split_channel(label);
            }
        }
        if let RData::Txt(txt) = r.data {
            let _ = ChanInfo::parse(&txt);
            let _ = BundInfo::parse(&txt);
            for (_, value) in txt.entries() {
                if let Ok(value) = std::str::from_utf8(value.unwrap_or(&[])) {
                    let _ = Fpp::parse(value);
                }
            }
        }
    }
    // A group claim read back names a multicast group.
    for (group, _) in group_claims(&msg) {
        assert_eq!(group[0] & 0xF0, 0xE0);
    }

    let mut buf = vec![0u8; usize::from(u16::MAX)];
    let len = match rewrite(&msg, &mut buf) {
        Ok(len) => len,
        // Decompressed names can make a message bigger than any buffer.
        Err(Error::NoSpace) => return,
        Err(e) => panic!("rewrite: {e}"),
    };
    let again = Message::parse(&buf[..len]).unwrap();
    assert_eq!((again.id, again.flags), (msg.id, msg.flags));
    assert!(again
        .questions()
        .map(|q| (q.qtype, q.class, q.unicast))
        .eq(msg.questions().map(|q| (q.qtype, q.class, q.unicast))));
    for (a, b) in again.questions().zip(msg.questions()) {
        assert!(a.name.eq_name(&b.name));
    }
    assert_eq!(again.records().count(), msg.records().count());
    for (a, b) in again.records().zip(msg.records()) {
        assert!(a.name.eq_name(&b.name));
        assert_eq!(
            (a.rtype, a.class, a.cache_flush, a.ttl),
            (b.rtype, b.class, b.cache_flush, b.ttl)
        );
        let mut target = [0u8; MAX_NAME];
        assert!(a.data_eq(&data_out(b.data, &mut target)));
    }
});
