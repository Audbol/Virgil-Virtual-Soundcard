//! How late the audio thread wakes on this machine, alone or with busy
//! threads competing for the CPU. No network: the thread runs its tick
//! (1 ms, or `--tick US`) with no flows and counts its own wake-ups.
//!
//!     cargo run --release -p dante-net --example wakeups -- [SECS] [BUSY] [--tick US] [--spin US] [--cpu N] [--no-realtime]
//!
//! SECS defaults to 30; BUSY threads (default 0) spin at normal priority in
//! this process for the whole run. `--spin US` has the thread wait the last
//! microseconds before each wake-up busy (`Config::spin_ns`, Windows);
//! `--cpu N` keeps the process on CPU N (0 first), to compare CPUs.
//! `--no-realtime` leaves the audio thread at normal priority. It prints the
//! mean lag and the process's CPU time too.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use dante_net::audio::{Audio, Config, Ring, Stats};
use dante_net::clock::MediaClock;
use dante_net::dante_proto::media::Encoding;

// Only its plain CPU time here.
#[allow(dead_code)]
#[path = "common/cpu.rs"]
mod cpu;

/// A microseconds option `name`, taken out of `args`.
fn option(args: &mut Vec<String>, name: &str) -> Option<i64> {
    let i = args.iter().position(|a| a == name)?;
    if i + 1 >= args.len() {
        panic!("{name}: a number");
    }
    args.remove(i);
    Some(args.remove(i).parse().expect("a number"))
}

/// Keeps this process, and the threads it starts, on CPU `n`.
fn pin(n: u32) -> bool {
    #[cfg(windows)]
    {
        use core::ffi::c_void;
        #[link(name = "kernel32")]
        extern "system" {
            fn GetCurrentProcess() -> *mut c_void;
            fn SetProcessAffinityMask(process: *mut c_void, mask: usize) -> i32;
        }
        // SAFETY: the pseudo-handle of this process and a plain mask.
        unsafe { SetProcessAffinityMask(GetCurrentProcess(), 1usize << n) != 0 }
    }
    #[cfg(target_os = "linux")]
    {
        // SAFETY: a zeroed set with one CPU, for this thread; the audio
        // thread, started after, inherits it.
        unsafe {
            let mut set: libc::cpu_set_t = core::mem::zeroed();
            libc::CPU_SET(n as usize, &mut set);
            libc::sched_setaffinity(0, core::mem::size_of::<libc::cpu_set_t>(), &set) == 0
        }
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = n;
        false
    }
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let tick_us = option(&mut args, "--tick").unwrap_or(1000);
    let spin_us = option(&mut args, "--spin").unwrap_or(0);
    let cpu_n = option(&mut args, "--cpu");
    if let Some(n) = cpu_n {
        assert!(pin(n as u32), "--cpu {n}: refused");
    }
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
            spin_ns: spin_us * 1000,
        },
        Vec::new(),
        Vec::new(),
    )
    .expect("audio thread");
    let cpu0 = cpu::now();
    std::thread::sleep(Duration::from_secs(secs));
    let cpu1 = cpu::now();
    let s = &audio.shared().stats;
    let worst = s.take_max_wakeup_lag() as f64 / 48.0;
    let wakeups = Stats::get(&s.wakeups);
    let mean = Stats::get(&s.wakeup_lag_ns) as f64 / wakeups.max(1) as f64 / 1e6;
    let over: Vec<u64> = s.lag_over.iter().map(Stats::get).collect();
    audio.stop();
    stop.store(true, Ordering::Relaxed);
    for t in spinners {
        let _ = t.join();
    }
    println!(
        "{secs} s, tick {tick_us} us, spin {spin_us} us, cpu {}, {busy} busy threads, {}: {wakeups} wake-ups, mean lag {mean:.3} ms, late by >0.5 ms {}, >1 ms {}, >2 ms {}, >4 ms {}, worst {worst:.2} ms; process cpu {}; real-time scheduling {}",
        cpu_n.map_or("any".to_string(), |n| n.to_string()),
        if realtime { "real-time asked" } else { "normal priority" },
        over[0],
        over[1],
        over[2],
        over[3],
        cpu::percent(cpu0, cpu1).map_or("not counted".to_string(), |p| format!("{p:.1} %")),
        match audio.realtime() {
            Some(true) => "granted",
            Some(false) => "refused",
            None => "not asked",
        }
    );
}
