//! The C interface Virgil calls, `include/virgil_dante.h`: one Dante device
//! per process on [`dante_net::device::Device`], with Virgil's own sample
//! rings and Virgil's own PTP clock.
//!
//! Virgil runs its PTP servo itself and publishes its estimate with
//! `vg_dante_set_clock`, on its own monotonic clock (`mono_ns` in the
//! config). The device's media clock reads ours ([`dante_net::sys::mono_ns`]),
//! so the estimate is moved onto ours by the difference of the two, measured
//! when the device starts.
//!
//! Audio stays muted until Virgil's clock has locked to the PTP leader
//! (or Virgil leads), as a Dante device's does: Virgil does not say when
//! it has locked, so [`ExternalLock`] judges it from the leader and the
//! estimates Virgil gives.
//!
//! Receive routes are kept across restarts in a file per device name
//! ([`saved`]); a started device asks for them again. So is the latency a
//! controller set, while Virgil's own setting stays what it was then; it
//! also moves where received audio goes in Virgil's ring.
//!
//! Every function catches panics (in builds that unwind) and answers as it
//! would on a failure.

#![deny(unsafe_op_in_unsafe_fn)]

use std::ffi::{c_char, c_int, c_uint, c_void, CStr, CString};
use std::io;
use std::net::Ipv4Addr;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::Duration;

use dante_net::audio::{Ring, Shared, Stats};
use dante_net::clock::MediaClock;
use dante_net::dante_proto::conmon::{self, Identity};
use dante_net::dante_proto::control::{valid_channel_name, Event, LatencyLimits};
use dante_net::dante_proto::external_clock::ExternalLock;
use dante_net::dante_proto::flow::status;
use dante_net::dante_proto::ptp::Clock;
use dante_net::dante_proto::receive::Refusal;
use dante_net::dante_proto::routes::Latency;
use dante_net::device::{Config, Device};
use dante_net::sys;

mod link;
mod saved;
mod scan;

use saved::{Loaded, Saved};

/// `VgDanteConfig`.
#[repr(C)]
pub struct VgDanteConfig {
    pub name: *const c_char,
    pub bind_ip: *const c_char,
    pub sample_rate: u32,
    pub tx_channels: u32,
    pub rx_channels: u32,
    pub tx_latency_ns: u32,
    pub rx_latency_ns: u32,
    pub tx_send_delay_ns: u32,
    pub tx_ring: *mut i32,
    pub tx_ring_frames: u32,
    pub rx_ring: *mut i32,
    pub rx_ring_frames: u32,
    pub mono_ns: Option<unsafe extern "C" fn() -> i64>,
    pub log: Option<unsafe extern "C" fn(c_int, *const c_char)>,
    pub tx_names: *const *const c_char,
    pub rx_names: *const *const c_char,
    pub alt_port: u16,
}

/// `VgDanteRxStats`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VgDanteRxStats {
    pub packets: u64,
    pub late_packets: u64,
    pub gaps: u64,
    pub missing_samples: u64,
    pub max_age_samples: u64,
    pub recv_errors: u64,
}

/// `VgDanteTxStats`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VgDanteTxStats {
    pub late_wakeups: u64,
    pub dropped_samples: u64,
    pub max_lag_samples: u64,
    pub clock_jumps: u64,
    pub send_errors: u64,
    pub max_wakeup_lag_samples: u64,
    pub lag_over_0_5ms: u64,
    pub lag_over_1ms: u64,
    pub lag_over_2ms: u64,
    pub lag_over_4ms: u64,
    pub running_wakeups: u64,
}

type RenameFn = unsafe extern "C" fn(c_int, u32, *const c_char);
type RateFn = unsafe extern "C" fn(u32);
type PreferredFn = unsafe extern "C" fn(c_int);
type IdentifyFn = unsafe extern "C" fn();
type LogFn = unsafe extern "C" fn(c_int, *const c_char);

/// How long the device thread runs between looks at the clock leader and
/// the renames.
const SLICE: Duration = Duration::from_millis(50);
/// Most channels each way.
const MAX_CHANNELS: u32 = 512;
/// The receive latencies Virgil takes: 500 us to its `kMaxLatencyUs`
/// (`src/common/config.cpp`, `include/virgil/config.h`); its receive ring
/// holds the largest.
const VIRGIL_MIN_LATENCY_NS: u32 = 500_000;
const VIRGIL_MAX_LATENCY_NS: u32 = 200_000_000;

/// The rename callback. Held while it runs, so clearing it waits for a
/// rename in flight, as Virgil expects (`src/daemon/engine.cpp`, `stop`).
static RENAME: Mutex<Option<RenameFn>> = Mutex::new(None);
/// The sample-rate callback, held while it runs like the rename callback.
static RATE: Mutex<Option<RateFn>> = Mutex::new(None);
/// The Preferred Leader callback, held while it runs like the others.
static PREFERRED: Mutex<Option<PreferredFn>> = Mutex::new(None);
/// The Identify callback, held while it runs like the others.
static IDENTIFY: Mutex<Option<IdentifyFn>> = Mutex::new(None);
/// Why the last start failed.
static LAST_ERROR: Mutex<Option<CString>> = Mutex::new(None);
/// The version `vg_dante_set_version` gave, for the next start.
static VERSION: Mutex<Option<(u8, u8, u16)>> = Mutex::new(None);
/// The caller's clock estimate and where it goes.
static CLOCK: Mutex<ClockBridge> = Mutex::new(ClockBridge {
    estimate: None,
    offset: 0,
    media: None,
    lock: ExternalLock::new(),
});
/// The running device's state, for the calls without a handle.
static LIVE: Mutex<Option<Arc<Live>>> = Mutex::new(None);

/// The caller's estimate `(last_sync, shift, freq_scale)` on its monotonic
/// clock, the running device's media clock with the difference between
/// the caller's clock and ours, and the leader `vg_dante_set_clock_master`
/// gave (a PTPv1 uuid) with whether the clock has locked to it.
struct ClockBridge {
    estimate: Option<(i64, i64, f64)>,
    offset: i64,
    media: Option<Arc<MediaClock>>,
    lock: ExternalLock,
}

impl ClockBridge {
    fn publish(&self) {
        if let (Some(media), Some(estimate)) = (&self.media, self.estimate) {
            media.publish(to_ours(estimate, self.offset));
        }
    }
}

/// The caller's estimate `ptp = t + shift + (t - last_sync) * rate`, `t`
/// on its clock, on ours, which reads `offset` less.
fn to_ours((last_sync, shift, rate): (i64, i64, f64), offset: i64) -> Clock {
    Clock {
        at: last_sync.saturating_sub(offset),
        shift: shift.saturating_add(offset),
        rate,
    }
}

/// What the running device shares with the calls.
struct Live {
    stop: AtomicBool,
    healthy: AtomicBool,
    audio: Arc<Shared>,
    names: Mutex<Names>,
    preferred_leader: AtomicBool,
}

#[derive(Default)]
struct Names {
    tx: Vec<String>,
    rx: Vec<String>,
}

/// What `vg_dante_start` returns.
struct Handle {
    live: Arc<Live>,
    thread: Option<JoinHandle<()>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn guard<T>(failed: T, f: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(failed)
}

#[derive(Clone, Copy)]
struct Log(Option<LogFn>);

impl Log {
    fn say(self, level: c_int, text: &str) {
        let Some(log) = self.0 else { return };
        let text = CString::new(text.replace('\0', " ")).unwrap_or_default();
        // SAFETY: the caller's log function takes a level and a C string.
        unsafe { log(level, text.as_ptr()) };
    }
}

const ERROR: c_int = 0;
const WARNING: c_int = 1;
const INFO: c_int = 2;

/// A C string as UTF-8, or `None`.
///
/// # Safety
///
/// `text` is null or a NUL-terminated string.
unsafe fn text<'a>(text: *const c_char) -> Option<&'a str> {
    if text.is_null() {
        return None;
    }
    // SAFETY: as the caller promises.
    unsafe { CStr::from_ptr(text) }.to_str().ok()
}

/// Starts the Dante device. Returns an opaque handle, or NULL on failure
/// (`vg_dante_last_error` says why).
///
/// # Safety
///
/// `config` is null or points to a `VgDanteConfig` as the header describes:
/// its strings NUL-terminated, its rings valid until `vg_dante_stop`
/// returns, its name arrays null or `tx_channels` / `rx_channels` entries.
#[no_mangle]
pub unsafe extern "C" fn vg_dante_start(config: *const VgDanteConfig) -> *mut c_void {
    guard(std::ptr::null_mut(), || {
        // SAFETY: as the caller promises.
        let Some(config) = (unsafe { config.as_ref() }) else {
            fail("no config");
            return std::ptr::null_mut();
        };
        // SAFETY: as the caller promises.
        match unsafe { start(config) } {
            Ok(handle) => {
                *lock(&LAST_ERROR) = None;
                Box::into_raw(Box::new(handle)).cast()
            }
            Err(e) => {
                let mut why = e.to_string();
                // Virgil's start-up message looks for "in use"
                // (`src/daemon/engine.cpp`).
                if e.kind() == io::ErrorKind::AddrInUse && !why.contains("in use") {
                    why += " (address in use)";
                }
                Log(config.log).say(ERROR, &format!("virgil-dante: {why}"));
                fail(&why);
                std::ptr::null_mut()
            }
        }
    })
}

fn fail(why: &str) {
    *lock(&LAST_ERROR) = CString::new(why.replace('\0', " ")).ok();
}

/// # Safety
///
/// As [`vg_dante_start`].
unsafe fn start(c: &VgDanteConfig) -> io::Result<Handle> {
    let invalid = |what: String| io::Error::new(io::ErrorKind::InvalidInput, what);
    let log = Log(c.log);
    let mut live_slot = lock(&LIVE);
    if live_slot.is_some() {
        return Err(invalid("a Dante device is already running".into()));
    }
    // SAFETY: as the caller promises.
    let name = unsafe { text(c.name) }.ok_or_else(|| invalid("no device name".into()))?;
    // SAFETY: as the caller promises.
    let bind = unsafe { text(c.bind_ip) }.ok_or_else(|| invalid("no bind address".into()))?;
    let interface: Ipv4Addr = bind
        .trim()
        .parse()
        .map_err(|_| invalid(format!("bad bind address {bind:?}")))?;
    let channels = |n: u32, what: &str| {
        u16::try_from(n)
            .ok()
            .filter(|_| n <= MAX_CHANNELS)
            .ok_or_else(|| invalid(format!("{n} {what} channels (at most {MAX_CHANNELS})")))
    };
    let tx = channels(c.tx_channels, "transmit")?;
    let rx = channels(c.rx_channels, "receive")?;
    // SAFETY: as the caller promises.
    let tx_ring = unsafe { lent_ring(c.tx_ring, tx, c.tx_ring_frames, "transmit") }?;
    // SAFETY: as the caller promises.
    let rx_ring = unsafe { lent_ring(c.rx_ring, rx, c.rx_ring_frames, "receive") }?;

    let mut config = Config::new(interface, name, tx, rx);
    let (mac, netmask, speed) = adapter_of(interface);
    match mac {
        Some(mac) => config = config.with_mac(mac),
        None => log.say(
            WARNING,
            &format!("virgil-dante: no MAC found for {interface}; Dante Controller on this computer may refuse it"),
        ),
    }
    if let Some(netmask) = netmask {
        config.link.netmask = netmask.octets();
    }
    config.link.speed_mbps = speed.unwrap_or(0);
    if c.alt_port != 0 {
        // The header: the first of four ports, in the order ARC, CMC,
        // flow control, info (`docs/protocol-facts.md` section 7, "Monitoring port").
        let alt = c.alt_port;
        if alt > u16::MAX - 3 {
            return Err(invalid(format!("alternative port {alt} too high")));
        }
        config.arc_port = alt;
        config.cmc_port = alt + 1;
        config.flow_port = alt + 2;
        config.control_port = alt + 3;
    }
    config.ptp = false;
    config.ptp_lead = false;
    config.mute_until_locked = true;
    // Virgil's stamps are already its transmit latency ahead of the audio
    // (`docs/protocol-facts.md` section 5, "Virgil's rings"), so receivers
    // need only the network's margin on top: our channels advertise that,
    // not the transmit latency again (an AVIO-DAO2 played nothing of a
    // 6 ms flow: section 7).
    let tx_latency = if c.tx_latency_ns != 0 {
        c.tx_latency_ns
    } else {
        config.tx_latency_ns
    };
    config.tx_latency_ns = advertised_latency_ns(log);
    if c.rx_latency_ns != 0 {
        config.rx_latency_ns = c.rx_latency_ns;
    }
    // A controller may set only what Virgil takes as its receive latency
    // (its config.cpp); its receive ring holds the largest.
    let limits = LatencyLimits {
        min_ns: VIRGIL_MIN_LATENCY_NS,
        max_ns: VIRGIL_MAX_LATENCY_NS,
    };
    config.latency_limits = Some(limits);
    // What the last run kept: the latency now, the routes once started.
    let (mut kept, routes) = match Saved::for_device(name) {
        Some(saved) => {
            let (kept, routes) = Kept::load(saved, config.rx_latency_ns, log);
            (Some(kept), routes)
        }
        None => (None, Vec::new()),
    };
    if let Some(latency) = kept.as_ref().and_then(|k| k.latency) {
        if limits.allows(latency.ns) {
            config.tx_latency_ns = latency.ns;
            config.rx_latency_ns = latency.ns;
        }
    }
    config.preferred_leader = kept.as_ref().is_some_and(|k| k.preferred_leader);
    let mut identity = Identity::virgil_dante("Virgil");
    if let Some((major, minor, patch)) = *lock(&VERSION) {
        identity.firmware = conmon::version(major, minor, patch);
    }
    config.identity = identity;
    // Device Config offers every rate only when Virgil can change to one.
    config.rate_settable = lock(&RATE).is_some();
    // SAFETY: as the caller promises.
    config.tx_names = unsafe { names(c.tx_names, tx, true, log) };
    // SAFETY: as the caller promises.
    config.rx_names = unsafe { names(c.rx_names, rx, false, log) };

    let media = Arc::new(MediaClock::new());
    let settings = &mut config.audio;
    if c.sample_rate != 0 {
        settings.sample_rate = c.sample_rate;
    }
    // Virgil's rings: transmit frame f is stamped f + the transmit latency
    // and sent at media time f + the send delay, so the stamp's send delay
    // is their difference; a received stamp w goes to frame w + the receive
    // latency (`docs/protocol-facts.md` section 5, "Virgil's rings"), also
    // after Dante Controller changes it.
    settings.tx_ring_offset = frames(tx_latency, settings.sample_rate);
    settings.rx_ring_follows_latency = true;
    settings.send_delay_ns = i64::from(c.tx_send_delay_ns) - i64::from(tx_latency);
    settings.clock = media.clone();
    settings.tx_ring = Some(tx_ring);
    settings.rx_ring = Some(rx_ring);
    // Windows: the audio thread's busy wait before each wake-up.
    let spin_us = std::env::var("VIRGIL_DANTE_SPIN_US").ok();
    settings.spin_ns = spin_ns(tx_latency, c.tx_send_delay_ns, spin_us.as_deref());
    if cfg!(windows) && spin_us.is_some() {
        log.say(
            WARNING,
            &format!(
                "virgil-dante: the audio thread waits busy {} us before each wake-up (VIRGIL_DANTE_SPIN_US)",
                settings.spin_ns / 1000
            ),
        );
    }
    // Windows: RIO, unless `VIRGIL_DANTE_NO_RIO` is set, a way back to
    // ordinary sockets should a system misbehave with it.
    if std::env::var_os("VIRGIL_DANTE_NO_RIO").is_some() {
        settings.registered_io = false;
        if cfg!(windows) {
            log.say(
                WARNING,
                "virgil-dante: media through ordinary sockets (VIRGIL_DANTE_NO_RIO)",
            );
        }
    }

    // The caller's clock estimate, on ours, before audio starts.
    {
        let mut clock = lock(&CLOCK);
        clock.offset = c.mono_ns.map_or(0, |f| {
            offset_of(|| {
                // SAFETY: the caller's clock function takes nothing.
                unsafe { f() }
            })
        });
        clock.media = Some(media.clone());
        clock.publish();
    }

    let ports = (
        config.arc_port,
        config.cmc_port,
        config.flow_port,
        config.control_port,
    );
    let mut device = match Device::start(config) {
        Ok(device) => device,
        Err(e) => {
            lock(&CLOCK).media = None;
            return Err(e);
        }
    };
    let (leader, locked) = clock_lock();
    device.set_clock_leader(leader, locked);
    log.say(
        INFO,
        "virgil-dante: audio stays muted until Virgil's clock has locked to the PTP leader",
    );
    if device.registered_io() {
        log.say(INFO, "virgil-dante: media through registered I/O (RIO)");
    }
    if let Some(kept) = &mut kept {
        restore_routes(&mut device, &routes, &kept.path(), log);
        let multicast = std::mem::take(&mut kept.multicast);
        restore_multicast(&mut device, &multicast, &kept.path(), log);
        if kept.stale {
            kept.save(&device, log);
        }
    }
    let live = Arc::new(Live {
        stop: AtomicBool::new(false),
        healthy: AtomicBool::new(true),
        audio: device.audio_shared(),
        names: Mutex::new(Names {
            tx: device.control.tx().iter().map(|s| s.name.clone()).collect(),
            rx: device.control.rx().iter().map(|s| s.name.clone()).collect(),
        }),
        preferred_leader: AtomicBool::new(device.preferred_leader()),
    });
    log.say(
        INFO,
        &format!(
            "virgil-dante {}: {name} on {interface}, {tx} out / {rx} in, ports ARC {} CMC {} flow {} info {}, stamps {} us ahead, channels advertise {} us",
            env!("CARGO_PKG_VERSION"),
            ports.0,
            ports.1,
            ports.2,
            ports.3,
            tx_latency / 1000,
            device.control.latency_ns() / 1000
        ),
    );
    let thread = {
        let live = live.clone();
        std::thread::Builder::new()
            .name("virgil-dante".into())
            .spawn(move || drive(device, &live, kept, log))?
    };
    *live_slot = Some(live.clone());
    Ok(Handle {
        live,
        thread: Some(thread),
    })
}

/// The latency our transmit channels advertise to receivers.
const ADVERTISED_LATENCY_NS: u32 = 1_000_000;

/// [`ADVERTISED_LATENCY_NS`], or for tests the microseconds in
/// `VIRGIL_DANTE_ADVERTISE_US` (Virgil check 2 compares it with Virgil's
/// transmit latency).
fn advertised_latency_ns(log: Log) -> u32 {
    let Ok(text) = std::env::var("VIRGIL_DANTE_ADVERTISE_US") else {
        return ADVERTISED_LATENCY_NS;
    };
    match text.trim().parse::<u32>() {
        Ok(us @ 1..=100_000) => {
            log.say(
                WARNING,
                &format!(
                    "virgil-dante: transmit channels advertise {us} us (VIRGIL_DANTE_ADVERTISE_US)"
                ),
            );
            us * 1000
        }
        _ => ADVERTISED_LATENCY_NS,
    }
}

/// The audio thread's busy wait before each wake-up on Windows, whose
/// timers wake it about 0.36 ms late on average: [`LOW_LATENCY_SPIN_NS`]
/// when the transmit latency leaves the sending thread less than
/// [`SPIN_BELOW_NS`] after Virgil's send delay and Virgil's tick is 1 ms,
/// else none; or the microseconds in `env` (`VIRGIL_DANTE_SPIN_US`, 0 to
/// 1000) for tests and computers that need otherwise.
///
/// Virgil does not pass its tick, but its send delay is at least two ticks
/// and 0.5 ms (`docs/protocol-facts.md` section 5), so a send delay under
/// [`SPIN_MIN_SEND_DELAY_NS`] means a tick under 1 ms. At a 0.5 ms tick the
/// busy wait held Virgil's own engine up thousands of times in 2 minutes
/// on Elite1, against about 70 without it, and lost more audio, not less;
/// at a 1 ms tick it helped (`docs/progress.md`, M13).
fn spin_ns(tx_latency_ns: u32, send_delay_ns: u32, env: Option<&str>) -> i64 {
    if let Some(us) = env
        .and_then(|t| t.trim().parse::<i64>().ok())
        .filter(|us| (0..=1000).contains(us))
    {
        return us * 1000;
    }
    let send_delay = i64::from(send_delay_ns);
    if i64::from(tx_latency_ns) - send_delay < SPIN_BELOW_NS && send_delay >= SPIN_MIN_SEND_DELAY_NS
    {
        LOW_LATENCY_SPIN_NS
    } else {
        0
    }
}

/// See [`spin_ns`]: halves how late packets go, for about 40 % of a CPU
/// core with 16 frames a packet (`docs/progress.md`, M11 "Steadier timing
/// on Windows").
const LOW_LATENCY_SPIN_NS: i64 = 250_000;
/// See [`spin_ns`].
const SPIN_BELOW_NS: i64 = 2_000_000;
/// See [`spin_ns`]: Virgil's send delay at a 1 ms tick is 2.5 ms or more.
const SPIN_MIN_SEND_DELAY_NS: i64 = 2_500_000;

/// `ns` in frames at `rate`, rounded as Virgil rounds.
fn frames(ns: u32, rate: u32) -> u64 {
    (u64::from(ns) * u64::from(rate) + 500_000_000) / 1_000_000_000
}

/// The caller's ring, as a [`Ring`] of `channels` channels.
///
/// # Safety
///
/// `samples` is null or points to `frames * channels` `i32`s that stay
/// valid until the device stops.
unsafe fn lent_ring(
    samples: *mut i32,
    channels: u16,
    frames: u32,
    what: &str,
) -> io::Result<Arc<Ring>> {
    if channels == 0 {
        return Ok(Arc::new(Ring::new(0, 1)));
    }
    let frames = usize::try_from(frames).unwrap_or(0);
    // SAFETY: as the caller promises.
    unsafe { Ring::from_raw(samples, usize::from(channels), frames) }
        .map(Arc::new)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "the {what} ring needs memory and a power-of-two frame count, not {frames}"
                ),
            )
        })
}

/// The caller's channel names, `count` of them; an empty one, or one
/// Dante cannot carry (said in the log), is Virgil's default, `TX n` or
/// `RX n` (released Virgil's friendly names, `docs/protocol-facts.md`
/// section 2; Virgil saves only names that differ from them).
///
/// # Safety
///
/// `names` is null or points to `count` pointers, each null or to a
/// NUL-terminated string.
unsafe fn names(names: *const *const c_char, count: u16, tx: bool, log: Log) -> Vec<String> {
    (0..usize::from(count))
        .map(|i| {
            let name = if names.is_null() {
                ""
            } else {
                // SAFETY: as the caller promises.
                unsafe { text(*names.add(i)) }.unwrap_or("")
            };
            if valid_channel_name(name) {
                return name.to_owned();
            }
            if !name.is_empty() {
                log.say(
                    WARNING,
                    &format!(
                        "virgil-dante: {} channel {} keeps its default name: {name:?} is not a Dante name",
                        if tx { "transmit" } else { "receive" },
                        i + 1
                    ),
                );
            }
            default_name(tx, i + 1)
        })
        .collect()
}

/// Virgil's name for channel `n` (1-based) when none is given.
fn default_name(tx: bool, n: usize) -> String {
    format!("{} {n}", if tx { "TX" } else { "RX" })
}

/// The caller's clock minus ours, from the closest of a few readings.
fn offset_of(theirs: impl Fn() -> i64) -> i64 {
    (0..7)
        .map(|_| {
            let before = sys::mono_ns();
            let t = theirs();
            let after = sys::mono_ns();
            (after - before, t - (before + (after - before) / 2))
        })
        .min_by_key(|&(spread, _)| spread)
        .map_or(0, |(_, offset)| offset)
}

/// The MAC and netmask of the adapter that has `address`.
fn adapter_of(address: Ipv4Addr) -> (Option<[u8; 6]>, Option<Ipv4Addr>, Option<u32>) {
    use network_interface::{Addr, NetworkInterface, NetworkInterfaceConfig};
    let Ok(interfaces) = NetworkInterface::show() else {
        return (None, None, None);
    };
    let Some((interface, netmask)) = interfaces.iter().find_map(|i| {
        i.addr.iter().find_map(|a| match a {
            Addr::V4(v4) if v4.ip == address => Some((i, v4.netmask)),
            _ => None,
        })
    }) else {
        return (None, None, None);
    };
    let mac = interface.mac_addr.as_deref().and_then(|text| {
        let bytes: Vec<u8> = text
            .split([':', '-'])
            .map(|part| u8::from_str_radix(part, 16).ok())
            .collect::<Option<_>>()?;
        let mac: [u8; 6] = bytes.try_into().ok()?;
        (mac != [0; 6]).then_some(mac)
    });
    let speed = link::speed_mbps(&interface.name, interface.index);
    (mac, netmask, speed)
}

/// The device thread: runs the device, passes the clock leader on and
/// tells the caller about renames.
/// What the device keeps across restarts ([`saved`]).
struct Kept {
    saved: Saved,
    /// The latency a controller set, kept while Virgil's own setting is
    /// `own_ns`.
    latency: Option<Latency>,
    own_ns: u32,
    /// Whether the file holds a latency no longer kept.
    stale: bool,
    /// Whether the last save failed (said once).
    failing: bool,
    /// The multicast flows the last run kept, until they are made again.
    multicast: Vec<saved::Multicast>,
    /// Whether a controller made the device Preferred Leader.
    preferred_leader: bool,
}

impl Kept {
    /// Reads what the last run kept; returns the routes to restore once the
    /// device runs. Virgil's own receive latency is `own_ns`.
    fn load(mut saved: Saved, own_ns: u32, log: Log) -> (Self, Vec<(u16, String, String)>) {
        let path = saved.path.display().to_string();
        let loaded = saved.load().unwrap_or_else(|e| {
            log.say(
                WARNING,
                &format!("virgil-dante: cannot read the receive routes and latency in {path}: {e}"),
            );
            Loaded::default()
        });
        let latency = match loaded.latency {
            Some(l) if l.replaced_ns == own_ns => {
                log.say(
                    INFO,
                    &format!(
                        "virgil-dante: latency {} us, as a controller set it ({path}); Virgil's own setting is still {} us",
                        l.ns / 1000,
                        own_ns / 1000
                    ),
                );
                Some(l)
            }
            Some(l) => {
                log.say(
                    INFO,
                    &format!(
                        "virgil-dante: a controller had set the latency to {} us over Virgil's {} us; Virgil's setting is now {} us, so that applies",
                        l.ns / 1000,
                        l.replaced_ns / 1000,
                        own_ns / 1000
                    ),
                );
                None
            }
            None => None,
        };
        let kept = Kept {
            saved,
            latency,
            own_ns,
            stale: loaded.latency.is_some() && latency.is_none(),
            failing: false,
            multicast: loaded.multicast,
            preferred_leader: loaded.preferred_leader,
        };
        if kept.preferred_leader {
            log.say(
                INFO,
                &format!("virgil-dante: Preferred Leader, as a controller set it ({path})"),
            );
        }
        (kept, loaded.routes)
    }

    fn path(&self) -> String {
        self.saved.path.display().to_string()
    }

    /// Saves the receive routes and latency after a change; says so once
    /// when that fails, and when a route cannot be kept.
    fn save(&mut self, device: &Device, log: Log) {
        let multicast: Vec<saved::Multicast> = device
            .control
            .multicast()
            .iter()
            .map(|f| (f.flow, f.channels.clone()))
            .collect();
        match self.saved.save(
            device.control.rx(),
            self.latency,
            &multicast,
            self.preferred_leader,
        ) {
            Ok(lost) => {
                self.failing = false;
                self.stale = false;
                for n in lost {
                    log.say(
                        WARNING,
                        &format!("virgil-dante: receive channel {n}'s route has a name the routes file does not take; it is not kept across a restart"),
                    );
                }
            }
            Err(e) if !self.failing => {
                self.failing = true;
                log.say(
                    WARNING,
                    &format!(
                        "virgil-dante: cannot save the receive routes and latency in {}: {e}",
                        self.path()
                    ),
                );
            }
            Err(_) => {}
        }
    }
}

/// The receive routes kept by the last run, routed again: the device asks
/// for their flows as it would for a controller's.
fn restore_routes(device: &mut Device, routes: &[(u16, String, String)], path: &str, log: Log) {
    let mut restored = 0;
    for (n, channel, from) in routes {
        match device.set_route(*n, Some((channel, from))) {
            Ok(true) => restored += 1,
            Ok(false) => log.say(
                WARNING,
                &format!("virgil-dante: receive channel {n} no longer exists; its route to {channel}@{from} is dropped"),
            ),
            Err(e) => log.say(
                WARNING,
                &format!("virgil-dante: receive channel {n}'s route to {channel}@{from}: {e}"),
            ),
        }
    }
    if !routes.is_empty() {
        log.say(
            INFO,
            &format!("virgil-dante: {restored} receive route(s) restored from {path}"),
        );
    }
}

/// The multicast flows kept by the last run, made again.
fn restore_multicast(device: &mut Device, flows: &[saved::Multicast], path: &str, log: Log) {
    let mut restored = 0;
    for (flow, channels) in flows {
        match device.add_multicast(*flow, channels) {
            Ok(true) => restored += 1,
            Ok(false) => log.say(
                WARNING,
                &format!("virgil-dante: multicast flow {flow} of channels {channels:?} no longer fits this device; it is dropped"),
            ),
            Err(e) => log.say(
                WARNING,
                &format!("virgil-dante: multicast flow {flow}: {e}"),
            ),
        }
    }
    if !flows.is_empty() {
        log.say(
            INFO,
            &format!("virgil-dante: {restored} multicast flow(s) restored from {path}"),
        );
    }
}

/// The leader Virgil's clock follows and whether it has locked to it.
fn clock_lock() -> (Option<[u8; 6]>, bool) {
    let clock = lock(&CLOCK);
    (clock.lock.leader(), clock.lock.locked())
}

/// How long audio may stay muted before the log says so.
const MUTED_WARNING: Duration = Duration::from_secs(30);

fn drive(mut device: Device, live: &Live, mut kept: Option<Kept>, log: Log) {
    let mut clock = clock_lock();
    let mut muted = device.muted();
    let mut muted_since = std::time::Instant::now();
    let mut warned = false;
    let mut scheduling_told = false;
    while !live.stop.load(Ordering::Relaxed) {
        let now = clock_lock();
        if now != clock {
            device.set_clock_leader(now.0, now.1);
            clock = now;
        }
        if let Err(e) = device.run_for(SLICE, Some(&live.stop)) {
            log.say(ERROR, &format!("virgil-dante: the device stopped: {e}"));
            live.healthy.store(false, Ordering::Relaxed);
            break;
        }
        let (mut routed, mut latency, mut multicast, mut preferred) = (false, false, false, false);
        while let Some(event) = device.pop_event() {
            routed |= matches!(event, Event::Routed(_) | Event::Unrouted(_));
            if let Event::Multicast(flow) = event {
                multicast = true;
                log.say(INFO, &multicast_message(&device, flow));
            }
            if matches!(event, Event::Latency) {
                latency = true;
                log.say(INFO, &latency_message(&device));
            }
            if let Event::SampleRate(rate) = event {
                rate_asked(&device, rate, log);
            }
            if matches!(event, Event::Identify) {
                identify(log);
            }
            if let Event::PreferredLeader(ticked) = event {
                preferred = true;
                live.preferred_leader.store(ticked, Ordering::Relaxed);
                preferred_leader_set(ticked, log);
            }
            renamed(&mut device, live, event);
        }
        while let Some(refusal) = device.pop_refusal() {
            log.say(WARNING, &refusal_message(device.control.name(), &refusal));
        }
        if let Some(kept) = &mut kept {
            if latency {
                kept.latency = Some(Latency {
                    ns: device.control.rx_latency_ns,
                    replaced_ns: kept.own_ns,
                });
            }
            if preferred {
                kept.preferred_leader = device.preferred_leader();
            }
            if routed || latency || multicast || preferred {
                kept.save(&device, log);
            }
        }
        if device.muted() != muted {
            muted = device.muted();
            muted_since = std::time::Instant::now();
            warned = false;
            log.say(INFO, &mute_message(muted, clock.0));
        } else if muted && !warned && muted_since.elapsed() >= MUTED_WARNING {
            warned = true;
            log.say(
                WARNING,
                &format!(
                    "virgil-dante: audio still muted after {} s: Virgil's clock has not locked to a PTP leader",
                    MUTED_WARNING.as_secs()
                ),
            );
        }
        if !scheduling_told {
            if let Some(granted) = live.audio.realtime() {
                scheduling_told = true;
                if granted {
                    log.say(
                        INFO,
                        "virgil-dante: the audio thread runs with real-time scheduling",
                    );
                } else {
                    log.say(
                        WARNING,
                        "virgil-dante: the audio thread was refused real-time scheduling; packets may go out late while the computer is busy",
                    );
                }
            }
        }
        if !device.healthy() {
            live.healthy.store(false, Ordering::Relaxed);
        }
    }
    device.shutdown();
}

/// What the log says when a controller sets the latency.
/// Tells Virgil that Dante Controller asks the device to identify itself.
fn identify(log: Log) {
    log.say(
        INFO,
        "virgil-dante: Dante Controller asks this device to identify itself",
    );
    if let Some(callback) = *lock(&IDENTIFY) {
        // SAFETY: the callback takes nothing.
        unsafe { callback() };
    }
}

/// Tells Virgil that Dante Controller ticked or unticked Preferred Leader.
fn preferred_leader_set(ticked: bool, log: Log) {
    log.say(
        INFO,
        if ticked {
            "virgil-dante: Dante Controller made this device Preferred Leader"
        } else {
            "virgil-dante: Dante Controller took Preferred Leader off this device"
        },
    );
    if let Some(callback) = *lock(&PREFERRED) {
        // SAFETY: the callback takes 1 or 0.
        unsafe { callback(c_int::from(ticked)) };
    }
}

/// Tells Virgil that Dante Controller asked for `rate`.
fn rate_asked(device: &Device, rate: u32, log: Log) {
    log.say(
        INFO,
        &format!(
            "virgil-dante: Dante Controller asks for {rate} Hz (running at {} Hz)",
            device.control.format.sample_rate
        ),
    );
    if let Some(callback) = *lock(&RATE) {
        // SAFETY: the callback takes the rate in Hz.
        unsafe { callback(rate) };
    }
}

fn latency_message(device: &Device) -> String {
    format!(
        "virgil-dante: a controller set the latency to {} us: received audio now goes into Virgil's ring that long after its stamps ({} frames), and our channels ask their receivers for it",
        device.control.rx_latency_ns / 1000,
        device.rx_ring_offset()
    )
}

/// What the log says when a transmitter refuses a flow we asked for:
/// `name` is our device name, the one the transmitter checks.
fn refusal_message(name: &str, r: &Refusal) -> String {
    let [a, b, c, d] = r.address;
    let channels: Vec<String> = r.rx.iter().map(u16::to_string).collect();
    let why = match r.code {
        status::ACCESS_DENIED => format!(
            ": its access control does not allow {name} (in Dante Via: click Allow in its Access Control Request for {name}; if none appears, see Preferences > Privacy)"
        ),
        status::NO_CHANNEL => ": it has no such channel, or runs at another sample rate".to_string(),
        status::RESOURCE_UNAVAILABLE => ": it has no flow free, or does not take this format".to_string(),
        _ => String::new(),
    };
    format!(
        "virgil-dante: {} ({a}.{b}.{c}.{d}) refused to send to receive channel(s) {}, code {:#06x}{why}",
        r.device,
        channels.join(", "),
        r.code
    )
}

/// What the log says when a controller makes, moves or deletes multicast
/// flow `flow`.
fn multicast_message(device: &Device, flow: u16) -> String {
    match device.control.multicast().iter().find(|f| f.flow == flow) {
        Some(f) => {
            let [a, b, c, d] = f.group;
            format!(
                "virgil-dante: multicast flow {flow} sends transmit channel(s) {:?} to {a}.{b}.{c}.{d}:{}",
                f.channels, f.port
            )
        }
        None => format!("virgil-dante: multicast flow {flow} was deleted"),
    }
}

/// What the log says when audio mutes or unmutes.
fn mute_message(muted: bool, leader: Option<[u8; 6]>) -> String {
    let uuid = |l: [u8; 6]| {
        l.iter()
            .map(|b| format!("{b:02x}"))
            .collect::<Vec<_>>()
            .join(":")
    };
    match (muted, leader) {
        (true, None) => "virgil-dante: audio muted: Virgil's clock has no PTP leader".into(),
        (true, Some(l)) => format!(
            "virgil-dante: audio muted until Virgil's clock has locked to the PTP leader {}",
            uuid(l)
        ),
        (false, Some(l)) => format!(
            "virgil-dante: Virgil's clock is locked to the PTP leader {} (or leads): audio unmuted",
            uuid(l)
        ),
        (false, None) => "virgil-dante: audio unmuted".into(),
    }
}

fn renamed(device: &mut Device, live: &Live, event: Event) {
    let (tx, n) = match event {
        Event::TxName(n) => (true, n),
        Event::RxName(n) | Event::RxNameReset(n) => (false, n),
        _ => return,
    };
    let i = usize::from(n.saturating_sub(1));
    let slot = if tx {
        device
            .control
            .tx()
            .get(i)
            .map(|s| (s.name.clone(), s.default_name.clone()))
    } else {
        device
            .control
            .rx()
            .get(i)
            .map(|s| (s.name.clone(), s.default_name.clone()))
    };
    let Some((mut name, default)) = slot else {
        return;
    };
    // Reset to the Dante default (`01`): Virgil's default instead.
    if name == default {
        name = default_name(tx, i + 1);
        device.set_channel_name(tx, n, &name);
    }
    {
        let mut names = lock(&live.names);
        let list = if tx { &mut names.tx } else { &mut names.rx };
        if let Some(slot) = list.get_mut(i) {
            slot.clone_from(&name);
        }
    }
    let rename = lock(&RENAME);
    if let (Some(callback), Ok(name)) = (*rename, CString::new(name)) {
        // SAFETY: the callback takes is_tx, a 0-based index and a C string.
        unsafe { callback(c_int::from(tx), u32::from(n) - 1, name.as_ptr()) };
    }
}

/// Software version Dante Controller shows for the device (from the next
/// start on).
#[no_mangle]
pub extern "C" fn vg_dante_set_version(major: c_uint, minor: c_uint, patch: c_uint) {
    guard((), || {
        let clamp8 = |v: c_uint| u8::try_from(v).unwrap_or(u8::MAX);
        *lock(&VERSION) = Some((
            clamp8(major),
            clamp8(minor),
            u16::try_from(patch).unwrap_or(u16::MAX),
        ));
    });
}

/// Why the last `vg_dante_start` failed (NULL if unknown). Valid until the
/// next start.
#[no_mangle]
pub extern "C" fn vg_dante_last_error() -> *const c_char {
    guard(std::ptr::null(), || {
        lock(&LAST_ERROR)
            .as_ref()
            .map_or(std::ptr::null(), |e| e.as_ptr())
    })
}

/// Read-only view of the Dante network as JSON (see the header). NULL on an
/// invalid bind address.
///
/// # Safety
///
/// `bind_ip` is null or a NUL-terminated string.
#[no_mangle]
pub unsafe extern "C" fn vg_dante_network_scan(bind_ip: *const c_char) -> *mut c_char {
    guard(std::ptr::null_mut(), || {
        // SAFETY: as the caller promises.
        let Some(Ok(interface)) = (unsafe { text(bind_ip) }).map(|t| t.trim().parse::<Ipv4Addr>())
        else {
            return std::ptr::null_mut();
        };
        let json = scan::scan(interface).unwrap_or_else(|e| {
            let mut out = String::from("{\"devices\":[],\"error\":");
            scan_error(&mut out, &e);
            out.push('}');
            out
        });
        CString::new(json).map_or(std::ptr::null_mut(), CString::into_raw)
    })
}

fn scan_error(out: &mut String, e: &str) {
    out.push('"');
    for c in e.chars() {
        match c {
            '"' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            c if u32::from(c) < 0x20 => out.push(' '),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Frees a string `vg_dante_network_scan` returned.
///
/// # Safety
///
/// `s` is null or a string `vg_dante_network_scan` returned, not yet freed.
#[no_mangle]
pub unsafe extern "C" fn vg_dante_free_string(s: *mut c_char) {
    if !s.is_null() {
        // SAFETY: as the caller promises, it came from CString::into_raw.
        drop(unsafe { CString::from_raw(s) });
    }
}

/// Publishes the PTP clock: `ptp_ns = t + shift + (t - last_sync) *
/// freq_scale`, `t` being the config's `mono_ns()`.
#[no_mangle]
pub extern "C" fn vg_dante_set_clock(last_sync: i64, shift: i64, freq_scale: f64) {
    guard((), || {
        let mut clock = lock(&CLOCK);
        clock.estimate = freq_scale
            .is_finite()
            .then_some((last_sync, shift, freq_scale));
        if clock.estimate.is_some() {
            clock.lock.estimate(Clock {
                at: last_sync,
                shift,
                rate: freq_scale,
            });
        }
        clock.publish();
    });
}

/// The PTP clock leader's EUI-64 identity (8 bytes), or NULL when there is
/// none.
///
/// # Safety
///
/// `id` is null or points to 8 bytes.
#[no_mangle]
pub unsafe extern "C" fn vg_dante_set_clock_master(id: *const u8) {
    guard((), || {
        let leader = (!id.is_null()).then(|| {
            // SAFETY: as the caller promises.
            let id = unsafe { std::slice::from_raw_parts(id, 8) };
            uuid_of(id.try_into().unwrap_or([0; 8]))
        });
        lock(&CLOCK).lock.set_leader(leader);
    });
}

/// A PTPv1 uuid from the EUI-64 Virgil makes of it: bytes 3 and 4 are the
/// `ff:fe` it puts in the middle (`src/daemon/engine.cpp`,
/// `report_clock_master`).
fn uuid_of(id: [u8; 8]) -> [u8; 6] {
    [id[0], id[1], id[2], id[5], id[6], id[7]]
}

/// Called from the device thread when a channel is renamed from the
/// network: is_tx, 0-based index, new name. NULL removes it, after any call
/// in flight returns.
#[no_mangle]
pub extern "C" fn vg_dante_set_rename_callback(cb: Option<RenameFn>) {
    guard((), || *lock(&RENAME) = cb);
}

/// Called from the device thread when Dante Controller asks for another
/// sample rate (Device Config): the rate in Hz, one of 44100, 48000, 88200
/// and 96000. Set it before `vg_dante_start`: only then does Device Config
/// offer the rates. NULL removes it, after any call in flight returns.
#[no_mangle]
pub extern "C" fn vg_dante_set_rate_callback(cb: Option<RateFn>) {
    guard((), || *lock(&RATE) = cb);
}

/// Called from the device thread when Dante Controller ticks (1) or
/// unticks (0) Preferred Leader in its Clock Status. Virgil's PTP should
/// then lead, or stop insisting on it: a preferred leader wins before
/// stratum. The library keeps the setting across restarts
/// ([`vg_dante_preferred_leader`]). NULL removes it, after any call in
/// flight returns.
#[no_mangle]
pub extern "C" fn vg_dante_set_preferred_leader_callback(cb: Option<PreferredFn>) {
    guard((), || *lock(&PREFERRED) = cb);
}

/// Called from the device thread when Dante Controller's Identify is
/// clicked for this device: Virgil shows it (an AVIO blinks its lights).
/// The library has already answered. NULL removes it, after any call in
/// flight returns.
#[no_mangle]
pub extern "C" fn vg_dante_set_identify_callback(cb: Option<IdentifyFn>) {
    guard((), || *lock(&IDENTIFY) = cb);
}

/// 1 when the running device is Preferred Leader (as Dante Controller last
/// set it, also before a restart), else 0, and 0 without a device.
#[no_mangle]
pub extern "C" fn vg_dante_preferred_leader() -> c_int {
    guard(0, || {
        lock(&LIVE).as_ref().map_or(0, |live| {
            c_int::from(live.preferred_leader.load(Ordering::Relaxed))
        })
    })
}

/// Current name of a channel of the running device into `buf` (`len`
/// bytes, NUL-terminated, cut short to fit). 0 without a device or such a
/// channel.
///
/// # Safety
///
/// `buf` is null or has room for `len` bytes.
#[no_mangle]
pub unsafe extern "C" fn vg_dante_channel_name(
    is_tx: c_int,
    index: u32,
    buf: *mut c_char,
    len: u32,
) -> c_int {
    guard(0, || {
        if buf.is_null() || len == 0 {
            return 0;
        }
        let Some(live) = lock(&LIVE).clone() else {
            return 0;
        };
        let names = lock(&live.names);
        let list = if is_tx != 0 { &names.tx } else { &names.rx };
        let Some(name) = usize::try_from(index).ok().and_then(|i| list.get(i)) else {
            return 0;
        };
        let bytes = name.as_bytes();
        let n = bytes.len().min(len as usize - 1);
        // SAFETY: `buf` has room for `len` > n bytes.
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), buf.cast::<u8>(), n);
            *buf.add(n) = 0;
        }
        1
    })
}

/// Receive counters since the device started (`max_age_samples` resets
/// per call); zeros without a device.
///
/// # Safety
///
/// `out` is null or points to a `VgDanteRxStats`.
#[no_mangle]
pub unsafe extern "C" fn vg_dante_rx_stats(out: *mut VgDanteRxStats) {
    guard((), || {
        let stats = lock(&LIVE)
            .as_ref()
            .map_or_else(VgDanteRxStats::default, |live| {
                let s = &live.audio.stats;
                VgDanteRxStats {
                    packets: Stats::get(&s.rx_packets),
                    late_packets: Stats::get(&s.late_packets),
                    gaps: Stats::get(&s.gaps),
                    missing_samples: Stats::get(&s.missing_samples),
                    max_age_samples: s.take_max_age(),
                    // Packets stamped too far ahead to place in the ring
                    // are unusable too; the header has no field of their own.
                    recv_errors: Stats::get(&s.recv_errors)
                        .saturating_add(Stats::get(&s.early_packets)),
                }
            });
        // SAFETY: as the caller promises.
        if let Some(out) = unsafe { out.as_mut() } {
            *out = stats;
        }
    });
}

/// Transmit counters since the device started (`max_lag_samples` and
/// `max_wakeup_lag_samples` reset per call); zeros without a device.
///
/// # Safety
///
/// `out` is null or points to a `VgDanteTxStats`.
#[no_mangle]
pub unsafe extern "C" fn vg_dante_tx_stats(out: *mut VgDanteTxStats) {
    guard((), || {
        let stats = lock(&LIVE)
            .as_ref()
            .map_or_else(VgDanteTxStats::default, |live| {
                let s = &live.audio.stats;
                VgDanteTxStats {
                    late_wakeups: Stats::get(&s.late_wakeups),
                    dropped_samples: Stats::get(&s.dropped_samples),
                    max_lag_samples: s.take_max_late_lag(),
                    clock_jumps: Stats::get(&s.clock_jumps),
                    send_errors: Stats::get(&s.send_errors),
                    max_wakeup_lag_samples: s.take_max_wakeup_lag(),
                    lag_over_0_5ms: Stats::get(&s.lag_over[0]),
                    lag_over_1ms: Stats::get(&s.lag_over[1]),
                    lag_over_2ms: Stats::get(&s.lag_over[2]),
                    lag_over_4ms: Stats::get(&s.lag_over[3]),
                    running_wakeups: Stats::get(&s.running_wakeups),
                }
            });
        // SAFETY: as the caller promises.
        if let Some(out) = unsafe { out.as_mut() } {
            *out = stats;
        }
    });
}

/// 1 while running normally, 0 after any of its threads ended early.
///
/// # Safety
///
/// `handle` is null or a handle `vg_dante_start` returned, not yet stopped.
#[no_mangle]
pub unsafe extern "C" fn vg_dante_healthy(handle: *mut c_void) -> c_int {
    guard(0, || {
        // SAFETY: as the caller promises.
        let Some(handle) = (unsafe { handle.cast::<Handle>().as_ref() }) else {
            return 0;
        };
        let running = handle.thread.as_ref().is_some_and(|t| !t.is_finished());
        c_int::from(running && handle.live.healthy.load(Ordering::Relaxed))
    })
}

/// Stops the device and releases the rings: when it returns, its ports are
/// free and the rings are no longer touched.
///
/// # Safety
///
/// `handle` is null or a handle `vg_dante_start` returned, not yet stopped.
#[no_mangle]
pub unsafe extern "C" fn vg_dante_stop(handle: *mut c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: as the caller promises, it came from Box::into_raw.
    let mut handle = unsafe { Box::from_raw(handle.cast::<Handle>()) };
    guard((), || {
        handle.live.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = handle.thread.take() {
            let _ = thread.join();
        }
        let mut live = lock(&LIVE);
        if live.as_ref().is_some_and(|l| Arc::ptr_eq(l, &handle.live)) {
            *live = None;
            lock(&CLOCK).media = None;
        }
    });
}

#[cfg(test)]
mod tests;
