//! 0x2010 transmit friendly-name pages: never panic; a page that parses can be
//! rebuilt with the writer and parses to the same names.
#![no_main]
use dante_proto::arc::{TxNamesPage, TxNamesPageWriter};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(page) = TxNamesPage::parse(data) else {
        return;
    };
    let names: Vec<(u16, &str)> = page.iter().collect();
    assert_eq!(names.len(), page.len());

    let capacity = if page.capacity == 0 {
        names.len() as u8
    } else {
        page.capacity
    };
    let mut buf = vec![0u8; usize::from(u16::MAX)];
    let Ok(mut writer) = TxNamesPageWriter::new(&mut buf, &page.header, capacity) else {
        return;
    };
    for &(number, name) in &names {
        if writer.push(number, name).is_err() {
            return; // Shared strings in the input can make the rebuild bigger.
        }
    }
    let n = writer.finish(page.more()).unwrap();
    let again = TxNamesPage::parse(&buf[..n]).unwrap();
    assert_eq!(again.more(), page.more());
    assert!(again.iter().eq(names.iter().copied()));
});
