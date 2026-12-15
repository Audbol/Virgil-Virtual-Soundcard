//! Monitoring: the control-address answer, the heartbeat parser, the
//! status-query parser and the setting parser never panic; an answer is 32
//! bytes for our id, a query that parses gets the answer its kind promises,
//! and a setting is never also a query and only changes to a rate offered.
#![no_main]
use dante_proto::conmon::{self, Link, Monitor, Query, Setting};
use dante_proto::control::Control;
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
    if let Some(setting) = conmon::parse_setting(data) {
        assert_eq!(conmon::parse_query(data), None);
        let value = u32::from_be_bytes([data[36], data[37], data[38], data[39]]);
        assert_ne!(value, 0);
        let control = Control::new("fuzz", [7; 8], 2, 2).unwrap();
        let mut monitor = Monitor::new([7; 8], 0);
        monitor.set_rate_settable(true);
        let change = monitor.on_setting(0, setting, &control);
        match setting {
            Setting::SampleRate(rate) => {
                assert_eq!(value, rate);
                let offered = conmon::SAMPLE_RATES.contains(&rate);
                assert_eq!(change, (offered && rate != control.format.sample_rate).then_some(rate));
            }
            Setting::Encoding(bits) => {
                assert_eq!(value, bits);
                assert_eq!(change, None);
            }
        }
    }
});
