//! Monitoring: the control-address answer, the heartbeat parser and the
//! status-query parser never panic; an answer is 32 bytes for our id, and a
//! query that parses gets the answer its kind promises.
#![no_main]
use dante_proto::conmon::{self, Link, Monitor, Query};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let mut out = [0u8; 64];
    if let Some(n) = conmon::answer_monitoring(data, [7; 8], 3, [10, 0, 0, 1], 8700, &mut out) {
        assert_eq!(n, 32);
        assert_eq!(&out[12..20], &[7; 8]);
        assert_eq!(&out[4..8], &data[4..8]);
    }
    if let Some((id, _)) = conmon::parse_heartbeat(data) {
        assert_eq!(&id[..], &data[8..16]);
    }
    if let Some(query) = conmon::parse_query(data) {
        assert_eq!(&data[16..24], conmon::TAG);
        let mut monitor = Monitor::new([7; 8], 0);
        monitor.set_link(Link::default());
        let answered = monitor.on_query(0, query);
        assert_eq!(answered, !matches!(query, Query::Clock | Query::Statistics));
    }
});
