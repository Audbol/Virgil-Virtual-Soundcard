//! Monitoring: the control-address answer and the heartbeat parser never
//! panic, and an answer is 32 bytes for our id.
#![no_main]
use dante_proto::conmon;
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
});
