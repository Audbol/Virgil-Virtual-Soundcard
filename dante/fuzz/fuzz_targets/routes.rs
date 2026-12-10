//! Saved receive routes: never panic; whatever parses writes back and reads
//! the same routes again.
#![no_main]
use dante_proto::routes::{parse, write, Route};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let text = String::from_utf8_lossy(data);
    let routes: Vec<Route> = parse(&text).collect();
    assert!(routes.iter().all(Route::valid));
    let mut again = String::new();
    assert_eq!(write(&mut again, routes.iter().copied()), Ok(0));
    assert!(parse(&again).eq(routes.iter().copied()));
});
