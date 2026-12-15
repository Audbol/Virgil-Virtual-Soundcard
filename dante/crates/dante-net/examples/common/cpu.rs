//! The process's CPU time, for the `load` and `rio` examples.

/// A reading: CPU used and a reference clock in the same unit, and the
/// tick-sampled user + kernel time in 100 ns units where there is one.
#[derive(Clone, Copy)]
#[cfg_attr(
    not(any(target_os = "linux", all(windows, target_arch = "x86_64"))),
    allow(dead_code)
)]
pub struct Reading {
    used: u64,
    reference: u64,
    sampled: Option<u64>,
}

/// CPU used over the reference clock between two readings, %.
pub fn percent(a: Option<Reading>, b: Option<Reading>) -> Option<f64> {
    let (a, b) = (a?, b?);
    let span = b.reference.checked_sub(a.reference)?;
    (span > 0).then(|| 100.0 * b.used.saturating_sub(a.used) as f64 / span as f64)
}

/// The tick-sampled times between two readings over `secs`, %.
pub fn sampled_percent(a: Option<Reading>, b: Option<Reading>, secs: f64) -> Option<f64> {
    let used = b?.sampled?.checked_sub(a?.sampled?)?;
    Some(100.0 * used as f64 / 1e7 / secs)
}

/// Cycles this process used and the time-stamp counter, which Windows
/// counts thread cycles in; and its process times.
#[cfg(all(windows, target_arch = "x86_64"))]
pub fn now() -> Option<Reading> {
    use core::ffi::c_void;
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn QueryProcessCycleTime(process: *mut c_void, cycles: *mut u64) -> i32;
        fn GetProcessTimes(
            process: *mut c_void,
            creation: *mut u64,
            exit: *mut u64,
            kernel: *mut u64,
            user: *mut u64,
        ) -> i32;
    }
    let (mut cycles, mut times) = (0u64, [0u64; 4]);
    // SAFETY: the pseudo-handle of this process; every pointer is to a
    // writable u64 (a FILETIME has the same size and layout).
    let (ok, sampled) = unsafe {
        let process = GetCurrentProcess();
        let ok = QueryProcessCycleTime(process, &mut cycles) != 0;
        let [c, e, k, u] = &mut times;
        let sampled = GetProcessTimes(process, c, e, k, u) != 0;
        (ok, sampled.then_some(times[2] + times[3]))
    };
    // SAFETY: reading the time-stamp counter has no preconditions on
    // x86-64.
    let reference = unsafe { core::arch::x86_64::_rdtsc() };
    ok.then_some(Reading {
        used: cycles,
        reference,
        sampled,
    })
}

/// CPU time this process used and the monotonic clock, ns.
#[cfg(target_os = "linux")]
pub fn now() -> Option<Reading> {
    let read = |clock| {
        let mut ts = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: `ts` is a valid, writable timespec.
        let r = unsafe { libc::clock_gettime(clock, &mut ts) };
        (r == 0).then(|| ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64)
    };
    Some(Reading {
        used: read(libc::CLOCK_PROCESS_CPUTIME_ID)?,
        reference: read(libc::CLOCK_MONOTONIC)?,
        sampled: None,
    })
}

/// Not counted here.
#[cfg(not(any(target_os = "linux", all(windows, target_arch = "x86_64"))))]
pub fn now() -> Option<Reading> {
    None
}
