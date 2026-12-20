//! 0x3000 receive channel pages: never panic; a page that parses can be
//! rebuilt with the writer and parses to the same channels.
#![no_main]
use dante_proto::arc::{Format, RxChannelsPage, RxChannelsPageWriter, RxRecord};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(page) = RxChannelsPage::parse(data) else {
        return;
    };
    let channels: Vec<_> = page.iter().collect();
    assert_eq!(channels.len(), page.len());
    assert!(channels.windows(2).all(|w| w[0].number < w[1].number));

    let format = channels
        .iter()
        .find_map(|c| c.format)
        .map(|f| Format {
            sample_rate: f.sample_rate,
            bits: f.encoding().unwrap_or(24),
        })
        .unwrap_or(Format {
            sample_rate: 48_000,
            bits: 24,
        });
    let mut buf = vec![0u8; usize::from(u16::MAX)];
    let Ok(mut writer) = RxChannelsPageWriter::new(&mut buf, &page.header, page.capacity, format)
    else {
        return;
    };
    let records: Vec<RxRecord> = channels
        .iter()
        .map(|c| RxRecord {
            number: c.number,
            flags: c.flags,
            subscription: c.tx_channel.zip(c.tx_device),
            name: c.name,
            available_interfaces: c.available_interfaces,
            asserted_interfaces: c.asserted_interfaces,
            subscription_status: c.subscription_status,
        })
        .collect();
    for r in &records {
        if writer.push(r).is_err() {
            return; // Shared strings in the input can make the rebuild bigger.
        }
    }
    let n = writer.finish(page.more()).unwrap();
    let again = RxChannelsPage::parse(&buf[..n]).unwrap();
    assert_eq!(again.more(), page.more());
    assert_eq!(again.len(), records.len());
    for (a, r) in again.iter().zip(&records) {
        assert_eq!((a.number, a.flags, a.name), (r.number, r.flags, r.name));
        assert_eq!(a.tx_channel.zip(a.tx_device), r.subscription);
        assert_eq!(a.subscription_status, r.subscription_status);
        assert_eq!(
            (a.available_interfaces, a.asserted_interfaces),
            (r.available_interfaces, r.asserted_interfaces)
        );
    }
});
