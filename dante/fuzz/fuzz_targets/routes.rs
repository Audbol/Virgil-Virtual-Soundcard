//! Saved receive routes, latency and multicast flows: never panic;
//! whatever parses writes back and reads the same again.
#![no_main]
use dante_proto::routes::{latency, multicast, parse, write, write_multicast, Route};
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
    let flows = multicast(&text);
    assert!(flows
        .iter()
        .all(|(f, c)| *f != 0 && !c.is_empty() && !c.contains(&0)));
    let listed = flows.iter().map(|(f, c)| (*f, c.as_slice()));
    assert_eq!(write_multicast(&mut again, listed), Ok(0));
    assert_eq!(multicast(&again), flows);
});
