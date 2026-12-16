//! How late the audio thread wakes on this machine, alone or with busy
//! threads competing for the CPU. No network: the thread runs its tick
//! (1 ms, or `--tick US`) with no flows and counts its own wake-ups.
//!
//!     cargo run --release -p dante-net --example wakeups -- [SECS] [BUSY] [--tick US] [--no-realtime]
//!
//! SECS defaults to 30; BUSY threads (default 0) spin at normal priority in
//! this process for the whole run. `--no-realtime` leaves the audio thread
//! at normal priority.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use dante_net::audio::{Audio, Config, Ring, Stats};
use dante_net::clock::MediaClock;
use dante_net::dante_proto::media::Encoding;

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let tick_us = match args.iter().position(|a| a == "--tick") {
        Some(i) if i + 1 < args.len() => {
            args.remove(i);
            args.remove(i).parse::<i64>().expect("--tick: microseconds")
        }
        _ => 1000,
    };
    let realtime = !args.iter().any(|a| a == "--no-realtime");
    let mut numbers = args.iter().filter_map(|a| a.parse::<u64>().ok());
    let secs = numbers.next().unwrap_or(30);
    let busy = numbers.next().unwrap_or(0);

    let stop = Arc::new(AtomicBool::new(false));
    let spinners: Vec<_> = (0..busy)
        .map(|_| {
            let stop = stop.clone();
            std::thread::spawn(move || {
                let mut x = 0u64;
                while !stop.load(Ordering::Relaxed) {
                    x = std::hint::black_box(x.wrapping_mul(6364136223846793005).wrapping_add(1));
                }
            })
        })
        .collect();

    let mut audio = Audio::start(
        Config {
            sample_rate: 48_000,
            encoding: Encoding::Pcm24,
            clock: Arc::new(MediaClock::new()),
            tick_ns: tick_us * 1000,
            send_delay_ns: 0,
            tx: Arc::new(Ring::new(1, 1024)),
            rx: Arc::new(Ring::new(1, 1024)),
            realtime: realtime.then_some(60),
            tx_ring_offset: 0,
            rx_ring_offset: 0,
            registered_io: None,
        },
        Vec::new(),
        Vec::new(),
    )
    .expect("audio thread");
    std::thread::sleep(Duration::from_secs(secs));
    let s = &audio.shared().stats;
    let worst = s.take_max_wakeup_lag() as f64 / 48.0;
    let wakeups = Stats::get(&s.wakeups);
    let over: Vec<u64> = s.lag_over.iter().map(Stats::get).collect();
    audio.stop();
    stop.store(true, Ordering::Relaxed);
    for t in spinners {
        let _ = t.join();
    }
    println!(
        "{secs} s, tick {tick_us} us, {busy} busy threads, {}: {wakeups} wake-ups, late by >0.5 ms {}, >1 ms {}, >2 ms {}, >4 ms {}, worst {worst:.2} ms; real-time scheduling {}",
        if realtime { "real-time asked" } else { "normal priority" },
        over[0],
        over[1],
        over[2],
        over[3],
        match audio.realtime() {
            Some(true) => "granted",
            Some(false) => "refused",
            None => "not asked",
        }
    );
}
