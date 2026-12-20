//! Monitoring: the control-address answer, the heartbeat parser, the
//! status-query parser and the setting parser never panic; an answer is 32
//! bytes for our id, a query that parses gets the answer its kind promises,
//! and a setting is never also a query, only changes to a rate offered,
//! and a clock setting reads only what its mask names.
#![no_main]
use dante_proto::conmon::{self, Link, Monitor, Query, Setting};
use dante_proto::control::{Control, Event};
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
        let control = Control::new("fuzz", [7; 8], 2, 2).unwrap();
        let mut monitor = Monitor::new([7; 8], 0);
        monitor.set_rate_settable(true);
        let change = monitor.on_setting(0, setting, &control);
        let value = || u32::from_be_bytes([data[36], data[37], data[38], data[39]]);
        match setting {
            Setting::SampleRate(rate) => {
                assert_eq!(value(), rate);
                assert_ne!(rate, 0);
                let offered = conmon::SAMPLE_RATES.contains(&rate);
                let asked = offered && rate != control.format.sample_rate;
                assert_eq!(change, asked.then_some(Event::SampleRate(rate)));
            }
            Setting::Encoding(bits) => {
                assert_eq!(value(), bits);
                assert_ne!(bits, 0);
                assert_eq!(change, None);
            }
            Setting::Clock(clock) => {
                let mask = u16::from_be_bytes([data[32], data[33]]);
                assert_eq!(clock.preferred_leader.is_some(), mask & 2 != 0);
                assert_eq!(clock.sync_to_external.is_some(), mask & 1 != 0);
                assert_eq!(clock.preferred_leader, clock.preferred_leader.map(|_| data[36] != 0));
                // Not preferred before: only a tick changes it.
                let ticked = clock.preferred_leader == Some(true);
                assert_eq!(change, ticked.then_some(Event::PreferredLeader(true)));
                assert_eq!(monitor.preferred_leader(), ticked);
            }
            Setting::Identify => {
                assert_eq!(&data[26..28], &[0x00, 0x63]);
                assert_eq!(change, Some(Event::Identify));
            }
        }
    }
});
