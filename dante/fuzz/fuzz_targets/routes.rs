//! Saved receive routes and latency: never panic; whatever parses writes
//! back and reads the same again.
#![no_main]
use dante_proto::routes::{latency, parse, write, Route};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let text = String::from_utf8_lossy(data);
    let routes: Vec<Route> = parse(&text).collect();
    assert!(routes.iter().all(Route::valid));
    let kept = latency(&text);
    assert!(kept.map_or(true, |l| l.valid()));
    let mut again = String::new();
    assert_eq!(write(&mut again, routes.iter().copied(), kept), Ok(0));
    assert!(parse(&again).eq(routes.iter().copied()));
    assert_eq!(latency(&again), kept);
});
