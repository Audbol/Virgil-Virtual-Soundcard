//! 0x2000 transmit channel pages: never panic; a page that parses can be
//! rebuilt with the writer and parses to the same channels.
#![no_main]
use dante_proto::arc::{Format, TxChannelsPage, TxChannelsPageWriter};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(page) = TxChannelsPage::parse(data) else {
        return;
    };
    let channels: Vec<_> = page.iter().collect();
    assert_eq!(channels.len(), page.len());
    assert!(channels.windows(2).all(|w| w[0].number < w[1].number));
    for c in &channels {
        if let Some(f) = c.format {
            let _ = (f.encodings().count(), f.encoding());
        }
    }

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
    let capacity = if page.is_older_form() {
        page.len() as u8
    } else {
        page.capacity
    };
    let mut buf = vec![0u8; usize::from(u16::MAX)];
    let Ok(mut writer) = TxChannelsPageWriter::new(&mut buf, &page.header, capacity, format) else {
        return;
    };
    for c in &channels {
        if writer
            .push(c.number, c.flags, c.name.unwrap_or(""))
            .is_err()
        {
            return; // Shared strings in the input can make the rebuild bigger.
        }
    }
    let n = writer.finish(page.more()).unwrap();
    let again = TxChannelsPage::parse(&buf[..n]).unwrap();
    assert_eq!(again.more(), page.more());
    assert_eq!(again.len(), channels.len());
    for (a, b) in again.iter().zip(&channels) {
        assert_eq!((a.number, a.flags), (b.number, b.flags));
        assert_eq!(a.name, Some(b.name.unwrap_or("")));
    }
});
