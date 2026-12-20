//! The few system calls the audio thread needs, with portable fallbacks:
//! clocks, an absolute sleep, real-time scheduling, and batched UDP send
//! and receive (`sendmmsg` and `recvmmsg` on Linux, one datagram per call
//! elsewhere). Linux, Windows and macOS each have their own clock, sleep
//! and scheduling; other systems get the standard library's.
//!
//! The batches own their buffers, allocated once; sending and receiving
//! allocate nothing.

use std::io;
use std::net::{SocketAddrV4, UdpSocket};

/// Bytes kept for each datagram: a media packet is at most 1481 bytes
/// (`docs/protocol-facts.md` section 4, 1472 + 9).
pub const DATAGRAM: usize = 1536;

/// Media time, ns: `CLOCK_TAI` on Linux (what released Virgil uses on the
/// bench), else the system clock plus 37 s.
pub fn tai_ns() -> i64 {
    #[cfg(target_os = "linux")]
    {
        clock_ns(libc::CLOCK_TAI)
    }
    #[cfg(not(target_os = "linux"))]
    {
        // TAI minus UTC, seconds (`docs/protocol-facts.md` section 5:
        // media time is TAI).
        const TAI_OFFSET: i64 = 37;
        let since = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        since.as_nanos() as i64 + TAI_OFFSET * 1_000_000_000
    }
}

/// A monotonic clock, ns from an arbitrary start: `CLOCK_MONOTONIC` on
/// Linux, on macOS `mach_absolute_time` in ns as Virgil's own
/// (`docs/protocol-facts.md` section 5, "Virgil's audio threads on macOS").
pub fn mono_ns() -> i64 {
    #[cfg(target_os = "linux")]
    {
        clock_ns(libc::CLOCK_MONOTONIC)
    }
    #[cfg(target_os = "macos")]
    {
        mac::mono_ns()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        use std::sync::OnceLock;
        static START: OnceLock<std::time::Instant> = OnceLock::new();
        START
            .get_or_init(std::time::Instant::now)
            .elapsed()
            .as_nanos() as i64
    }
}

#[cfg(target_os = "linux")]
fn clock_ns(clock: libc::clockid_t) -> i64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `ts` is a valid, writable timespec.
    unsafe { libc::clock_gettime(clock, &mut ts) };
    ts.tv_sec * 1_000_000_000 + ts.tv_nsec
}

/// Sleeps until [`mono_ns`] reaches `deadline`, or less if one of `fds`
/// has something to read: whether one had.
#[cfg(target_os = "linux")]
pub fn sleep_until_readable(deadline: i64, fds: &mut [libc::pollfd]) -> bool {
    let left = deadline - mono_ns();
    if left <= 0 {
        return false;
    }
    let ts = libc::timespec {
        tv_sec: (left / 1_000_000_000) as _,
        tv_nsec: (left % 1_000_000_000) as _,
    };
    // SAFETY: `fds` and `ts` are valid through the call; no signal mask.
    let n = unsafe {
        libc::ppoll(
            fds.as_mut_ptr(),
            fds.len() as libc::nfds_t,
            &ts,
            std::ptr::null(),
        )
    };
    n > 0
}

/// Sleeps until [`mono_ns`] reaches `deadline`, or less if `event` is
/// signalled: whether it was. The last `spin` ns it waits busy, watching
/// the event (see [`sleep_until_mono_spin`]).
#[cfg(windows)]
pub fn sleep_until_signalled(deadline: i64, event: *mut std::ffi::c_void, spin: i64) -> bool {
    win::sleep_or_event(deadline, event, spin)
}

/// Sleeps until [`mono_ns`] reaches `deadline`, on Windows the last `spin`
/// ns busy: its timers wake up to about half a millisecond late, so it
/// sleeps until `spin` before and waits the rest on the clock, using that
/// much of a CPU at most. Elsewhere `spin` is not needed and not used.
pub fn sleep_until_mono_spin(deadline: i64, spin: i64) {
    #[cfg(windows)]
    if spin > 0 {
        loop {
            let left = deadline - mono_ns();
            if left <= spin {
                break;
            }
            win::sleep_ns(left - spin);
        }
        while mono_ns() < deadline {
            core::hint::spin_loop();
        }
        return;
    }
    let _ = spin;
    sleep_until_mono(deadline)
}

/// Sleeps until [`mono_ns`] reaches `deadline`.
pub fn sleep_until_mono(deadline: i64) {
    #[cfg(target_os = "linux")]
    {
        let ts = libc::timespec {
            tv_sec: deadline.div_euclid(1_000_000_000),
            tv_nsec: deadline.rem_euclid(1_000_000_000),
        };
        // SAFETY: `ts` is a valid timespec; the remainder pointer may be
        // null with TIMER_ABSTIME. EINTR just ends the sleep early.
        unsafe {
            libc::clock_nanosleep(
                libc::CLOCK_MONOTONIC,
                libc::TIMER_ABSTIME,
                &ts,
                std::ptr::null_mut(),
            )
        };
    }
    #[cfg(windows)]
    {
        // Again if woken early: the timer may hold a signal from a wake-up
        // an event ended first (`sleep_until_signalled`).
        loop {
            let left = deadline - mono_ns();
            if left <= 20_000 {
                break;
            }
            win::sleep_ns(left);
        }
    }
    #[cfg(target_os = "macos")]
    {
        mac::sleep_until(deadline);
    }
    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    {
        let left = deadline - mono_ns();
        if left > 0 {
            std::thread::sleep(std::time::Duration::from_nanos(left as u64));
        }
    }
}

/// The real-time scheduling a thread asked for ([`make_realtime`]), kept
/// until dropped (on the same thread).
pub struct Realtime {
    granted: io::Result<()>,
    #[cfg(windows)]
    _win: win::Realtime,
    /// Not `Send`: it belongs to the thread that asked.
    _thread: core::marker::PhantomData<*const ()>,
}

impl Realtime {
    /// Whether it was granted, or why not (on Windows: whether MMCSS was).
    pub fn granted(&self) -> Result<(), &io::Error> {
        self.granted.as_ref().map(|_| ())
    }
}

/// Asks for real-time scheduling for the calling thread, which wakes every
/// `period_ns`: on Linux `SCHED_FIFO` at `priority` (with the right
/// privileges); on Windows, as Virgil's own audio threads, time-critical
/// thread priority and then MMCSS "Pro Audio" at critical priority (which
/// lifts the thread to 26), no power throttling and a 1 ms timer period;
/// on macOS, as Virgil's, the
/// time-constraint policy for `period_ns` (`docs/protocol-facts.md`
/// section 5, "Virgil's audio threads on Windows" and "on macOS"). Keep the
/// result for as long as the thread should keep it.
pub fn make_realtime(priority: i32, period_ns: i64) -> Realtime {
    #[cfg(not(target_os = "macos"))]
    let _ = period_ns;
    #[cfg(target_os = "linux")]
    {
        let param = libc::sched_param {
            sched_priority: priority,
        };
        // SAFETY: `param` is valid; pid 0 is the calling thread.
        let r = unsafe { libc::sched_setscheduler(0, libc::SCHED_FIFO, &param) };
        Realtime {
            granted: if r == 0 {
                Ok(())
            } else {
                Err(io::Error::last_os_error())
            },
            _thread: core::marker::PhantomData,
        }
    }
    #[cfg(windows)]
    {
        let _ = priority;
        let (win, granted) = win::Realtime::start();
        Realtime {
            granted,
            _win: win,
            _thread: core::marker::PhantomData,
        }
    }
    #[cfg(target_os = "macos")]
    {
        let _ = priority;
        Realtime {
            granted: mac::time_constraint(period_ns),
            _thread: core::marker::PhantomData,
        }
    }
    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    {
        let _ = priority;
        Realtime {
            granted: Err(io::ErrorKind::Unsupported.into()),
            _thread: core::marker::PhantomData,
        }
    }
}

/// The Windows calls: declared here, as the few the audio thread needs do
/// not warrant a bindings crate.
#[cfg(windows)]
mod win {
    use std::cell::Cell;
    use std::ffi::c_void;
    use std::io;

    type Handle = *mut c_void;

    const THREAD_PRIORITY_TIME_CRITICAL: i32 = 15;
    const AVRT_PRIORITY_CRITICAL: i32 = 2;
    const THREAD_POWER_THROTTLING: i32 = 3;
    const CREATE_WAITABLE_TIMER_HIGH_RESOLUTION: u32 = 0x2;
    const TIMER_ALL_ACCESS: u32 = 0x1F_0003;
    const INFINITE: u32 = 0xFFFF_FFFF;

    /// `THREAD_POWER_THROTTLING_STATE`.
    #[repr(C)]
    struct Throttling {
        version: u32,
        control_mask: u32,
        state_mask: u32,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentThread() -> Handle;
        fn SetThreadPriority(thread: Handle, priority: i32) -> i32;
        fn SetThreadInformation(thread: Handle, class: i32, info: *const c_void, size: u32) -> i32;
        fn CreateWaitableTimerExW(
            attributes: *const c_void,
            name: *const u16,
            flags: u32,
            access: u32,
        ) -> Handle;
        fn SetWaitableTimer(
            timer: Handle,
            due: *const i64,
            period: i32,
            routine: *const c_void,
            argument: *const c_void,
            resume: i32,
        ) -> i32;
        fn WaitForSingleObject(handle: Handle, ms: u32) -> u32;
        fn WaitForMultipleObjects(count: u32, handles: *const Handle, all: i32, ms: u32) -> u32;
        fn CancelWaitableTimer(timer: Handle) -> i32;
        fn CloseHandle(handle: Handle) -> i32;
    }

    #[link(name = "avrt")]
    extern "system" {
        fn AvSetMmThreadCharacteristicsW(task: *const u16, index: *mut u32) -> Handle;
        fn AvSetMmThreadPriority(handle: Handle, priority: i32) -> i32;
        fn AvRevertMmThreadCharacteristics(handle: Handle) -> i32;
    }

    #[link(name = "winmm")]
    extern "system" {
        fn timeBeginPeriod(ms: u32) -> u32;
        fn timeEndPeriod(ms: u32) -> u32;
    }

    /// The calling thread's current scheduling priority (1 to 31), for the
    /// tests: `NtQueryInformationThread`'s basic information.
    #[cfg(test)]
    pub fn current_priority() -> Option<i32> {
        #[repr(C)]
        struct Basic {
            exit_status: i32,
            teb: *mut c_void,
            client_id: [usize; 2],
            affinity: usize,
            priority: i32,
            base_priority: i32,
        }
        #[link(name = "ntdll")]
        extern "system" {
            fn NtQueryInformationThread(
                thread: Handle,
                class: u32,
                info: *mut c_void,
                size: u32,
                returned: *mut u32,
            ) -> i32;
        }
        let mut basic = Basic {
            exit_status: 0,
            teb: std::ptr::null_mut(),
            client_id: [0; 2],
            affinity: 0,
            priority: 0,
            base_priority: 0,
        };
        // SAFETY: class 0 (ThreadBasicInformation) fills `basic`, whose
        // size is passed; the pseudo-handle names the calling thread.
        let status = unsafe {
            NtQueryInformationThread(
                GetCurrentThread(),
                0,
                (&mut basic as *mut Basic).cast(),
                core::mem::size_of::<Basic>() as u32,
                std::ptr::null_mut(),
            )
        };
        (status == 0).then_some(basic.priority)
    }

    /// What [`Realtime::start`] was granted, undone when dropped.
    pub struct Realtime {
        mmcss: Handle,
        period: bool,
    }

    impl Realtime {
        /// Everything Virgil asks for its own audio threads; an error if
        /// MMCSS refused (the rest still applies).
        pub fn start() -> (Self, io::Result<()>) {
            // SAFETY: plain calls on the current thread with valid
            // arguments; the task name is NUL-terminated UTF-16.
            unsafe {
                let period = timeBeginPeriod(1) == 0;
                let thread = GetCurrentThread();
                // Before MMCSS, never after: a priority set after it undoes
                // its lift (26 for "Pro Audio" at critical, 15 after;
                // `docs/progress.md`, M11). Time-critical stays if MMCSS
                // refuses.
                SetThreadPriority(thread, THREAD_PRIORITY_TIME_CRITICAL);
                let task: Vec<u16> = "Pro Audio\0".encode_utf16().collect();
                let mut index = 0u32;
                let mmcss = AvSetMmThreadCharacteristicsW(task.as_ptr(), &mut index);
                let granted = if mmcss.is_null() {
                    Err(io::Error::last_os_error())
                } else {
                    AvSetMmThreadPriority(mmcss, AVRT_PRIORITY_CRITICAL);
                    Ok(())
                };
                // Never slowed down for power: EcoQoS runs a thread it
                // throttles on efficiency cores, which wakes it late.
                let never = Throttling {
                    version: 1,
                    control_mask: 1,
                    state_mask: 0,
                };
                SetThreadInformation(
                    thread,
                    THREAD_POWER_THROTTLING,
                    (&never as *const Throttling).cast(),
                    core::mem::size_of::<Throttling>() as u32,
                );
                (Realtime { mmcss, period }, granted)
            }
        }
    }

    impl Drop for Realtime {
        fn drop(&mut self) {
            // SAFETY: undoes what `start` got, on the same thread (the
            // owner is not `Send`).
            unsafe {
                if !self.mmcss.is_null() {
                    AvRevertMmThreadCharacteristics(self.mmcss);
                }
                if self.period {
                    timeEndPeriod(1);
                }
            }
        }
    }

    /// A high-resolution waitable timer, one per thread, closed when the
    /// thread ends; null where Windows has none (before 10 1803).
    struct Timer(Cell<Handle>);

    impl Drop for Timer {
        fn drop(&mut self) {
            let handle = self.0.get();
            if !handle.is_null() {
                // SAFETY: our own handle, closed once.
                unsafe { CloseHandle(handle) };
            }
        }
    }

    thread_local! {
        static TIMER: Timer = Timer(Cell::new(
            // SAFETY: no attributes, no name; a null result is handled.
            unsafe {
                CreateWaitableTimerExW(
                    core::ptr::null(),
                    core::ptr::null(),
                    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                    TIMER_ALL_ACCESS,
                )
            },
        ));
    }

    /// Sleeps until [`super::mono_ns`] reaches `deadline` on the thread's
    /// high-resolution timer, or less if `event` is signalled: whether it
    /// was; the last `spin` ns busy, watching the event. Without the timer,
    /// waits on the event alone, to the millisecond.
    pub fn sleep_or_event(deadline: i64, event: Handle, spin: i64) -> bool {
        let timer = TIMER
            .try_with(|t| t.0.get())
            .unwrap_or(core::ptr::null_mut());
        let spin = spin.max(0);
        loop {
            let left = deadline - super::mono_ns();
            if left <= spin.max(20_000) {
                break;
            }
            let due = -((left - spin) / 100).max(1);
            // SAFETY: our own timer, no completion routine; the caller's
            // event handle.
            let woke = unsafe {
                if timer.is_null()
                    || SetWaitableTimer(timer, &due, 0, core::ptr::null(), core::ptr::null(), 0)
                        == 0
                {
                    let ms = u32::try_from((left + 999_999) / 1_000_000).unwrap_or(INFINITE - 1);
                    return WaitForSingleObject(event, ms) == 0;
                }
                let handles = [event, timer];
                WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE)
            };
            match woke {
                0 => {
                    // SAFETY: our own timer. One that fired meanwhile keeps
                    // its signal: the sleeps here and in `sleep_until_mono`
                    // sleep again when woken early.
                    unsafe { CancelWaitableTimer(timer) };
                    return true;
                }
                // The timer: done, or an old signal of it (the loop says).
                1 => {}
                _ => return false,
            }
        }
        // Looking at the event is a system call, so the busy wait does it
        // every SPIN_POLL_NS only: 2 to 3 points of a core less than once
        // a turn, the packets' ages the same (`docs/progress.md`, M13).
        if spin == 0 {
            return false;
        }
        let mut poll_at = 0;
        loop {
            let now = super::mono_ns();
            if now >= deadline {
                return false;
            }
            if now >= poll_at {
                // SAFETY: the caller's event handle; a zero wait only polls.
                if unsafe { WaitForSingleObject(event, 0) } == 0 {
                    return true;
                }
                poll_at = now + SPIN_POLL_NS;
            }
            core::hint::spin_loop();
        }
    }

    /// How often the busy wait in [`sleep_or_event`] looks at the event.
    const SPIN_POLL_NS: i64 = 20_000;

    /// Sleeps `ns` (more than 0) on the thread's high-resolution timer,
    /// which wakes within a fraction of a millisecond; else as the
    /// standard library does.
    pub fn sleep_ns(ns: i64) {
        let slept = TIMER
            .try_with(|timer| {
                let handle = timer.0.get();
                if handle.is_null() {
                    return false;
                }
                // Relative, in 100 ns units.
                let due = -(ns / 100).max(1);
                // SAFETY: our own timer; no completion routine.
                unsafe {
                    SetWaitableTimer(handle, &due, 0, core::ptr::null(), core::ptr::null(), 0) != 0
                        && WaitForSingleObject(handle, INFINITE) == 0
                }
            })
            .unwrap_or(false);
        if !slept {
            std::thread::sleep(std::time::Duration::from_nanos(ns as u64));
        }
    }
}

/// The macOS calls, declared here as on Windows: the `libc` crate marks its
/// Mach clock functions deprecated and has no `mach_wait_until`. Values as
/// in Apple's `mach/thread_policy.h` (and the `libc` crate's bindings).
#[cfg(target_os = "macos")]
mod mac {
    use std::ffi::c_void;
    use std::io;
    use std::sync::OnceLock;

    /// `THREAD_TIME_CONSTRAINT_POLICY`.
    const TIME_CONSTRAINT_POLICY: u32 = 2;
    /// `THREAD_TIME_CONSTRAINT_POLICY_COUNT`: the policy's size in 32-bit
    /// words.
    const TIME_CONSTRAINT_COUNT: u32 = 4;
    /// The smallest computation Virgil asks for, ns: the kernel refuses
    /// one under its real-time quantum.
    const MIN_COMPUTATION_NS: i64 = 100_000;

    /// `thread_time_constraint_policy`, in Mach time units.
    #[repr(C)]
    struct TimeConstraint {
        period: u32,
        computation: u32,
        constraint: u32,
        preemptible: u32,
    }

    /// `mach_timebase_info_data_t`: Mach time units times `numer / denom`
    /// are ns.
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Timebase {
        numer: u32,
        denom: u32,
    }

    extern "C" {
        fn mach_absolute_time() -> u64;
        fn mach_timebase_info(info: *mut Timebase) -> i32;
        fn mach_wait_until(deadline: u64) -> i32;
        fn pthread_self() -> *mut c_void;
        fn pthread_mach_thread_np(thread: *mut c_void) -> u32;
        fn thread_policy_set(thread: u32, flavor: u32, info: *mut i32, count: u32) -> i32;
    }

    fn timebase() -> Timebase {
        static TIMEBASE: OnceLock<Timebase> = OnceLock::new();
        *TIMEBASE.get_or_init(|| {
            let mut t = Timebase { numer: 0, denom: 0 };
            // SAFETY: `t` is a valid, writable timebase.
            let ok = unsafe { mach_timebase_info(&mut t) } == 0;
            if ok && t.numer != 0 && t.denom != 0 {
                t
            } else {
                Timebase { numer: 1, denom: 1 }
            }
        })
    }

    /// Mach absolute time, ns.
    pub fn mono_ns() -> i64 {
        let t = timebase();
        // SAFETY: no arguments, no preconditions.
        let ticks = unsafe { mach_absolute_time() };
        (u128::from(ticks) * u128::from(t.numer) / u128::from(t.denom)) as i64
    }

    /// `ns` (0 or more) in Mach time units.
    fn ticks(ns: i64) -> u64 {
        let t = timebase();
        (u128::from(ns.max(0) as u64) * u128::from(t.denom) / u128::from(t.numer)) as u64
    }

    /// Sleeps until [`mono_ns`] reaches `deadline`; at once if it has.
    pub fn sleep_until(deadline: i64) {
        // SAFETY: a plain call; an interrupted wait only ends early.
        unsafe { mach_wait_until(ticks(deadline)) };
    }

    /// The time-constraint policy Virgil gives its audio threads, for a
    /// thread that wakes every `period_ns`: computation a quarter of the
    /// period and at least 100 µs, constraint half of it and not below the
    /// computation, preemptible.
    pub fn time_constraint(period_ns: i64) -> io::Result<()> {
        let computation = (period_ns / 4).max(MIN_COMPUTATION_NS);
        let constraint = (period_ns / 2).max(computation);
        let units = |ns: i64| ticks(ns).min(u64::from(u32::MAX)) as u32;
        let mut policy = TimeConstraint {
            period: units(period_ns),
            computation: units(computation),
            constraint: units(constraint),
            preemptible: 1,
        };
        // SAFETY: the calling thread's own port (no reference to release);
        // `policy` is the structure the flavor names, `TIME_CONSTRAINT_COUNT`
        // words long, alive for the call.
        let r = unsafe {
            thread_policy_set(
                pthread_mach_thread_np(pthread_self()),
                TIME_CONSTRAINT_POLICY,
                (&mut policy as *mut TimeConstraint).cast(),
                TIME_CONSTRAINT_COUNT,
            )
        };
        if r == 0 {
            Ok(())
        } else {
            Err(io::Error::other(format!("thread_policy_set refused: {r}")))
        }
    }
}

/// Datagrams waiting to be sent, in one buffer allocated up front.
pub struct Outbox {
    data: Box<[u8]>,
    lens: Vec<usize>,
    to: Vec<SocketAddrV4>,
    #[cfg(target_os = "linux")]
    raw: Raw,
}

/// The `mmsghdr`, `iovec` and `sockaddr_in` arrays of a batch, filled in
/// just before each call so that nothing points into moved memory.
#[cfg(target_os = "linux")]
struct Raw {
    headers: Vec<libc::mmsghdr>,
    iovecs: Vec<libc::iovec>,
    names: Vec<libc::sockaddr_in>,
}

// SAFETY: the pointers in a `Raw` only ever point into buffers of the
// `Outbox` or `Inbox` that owns it, and are rewritten before every call;
// moving the whole batch to another thread moves those buffers with it.
#[cfg(target_os = "linux")]
unsafe impl Send for Raw {}

#[cfg(target_os = "linux")]
impl Raw {
    fn new(capacity: usize) -> Self {
        // SAFETY: these are plain C structs for which all zeros is valid.
        let zero_header: libc::mmsghdr = unsafe { std::mem::zeroed() };
        let zero_name: libc::sockaddr_in = unsafe { std::mem::zeroed() };
        Raw {
            headers: vec![zero_header; capacity],
            iovecs: vec![
                libc::iovec {
                    iov_base: std::ptr::null_mut(),
                    iov_len: 0,
                };
                capacity
            ],
            names: vec![zero_name; capacity],
        }
    }

    /// Points header `i` at `buf` and name `i`.
    /// Points header `i` at `buf`, with an address unless `named` is false
    /// (a send on a connected socket).
    fn set(&mut self, i: usize, buf: *mut u8, len: usize, named: bool) {
        self.iovecs[i] = libc::iovec {
            iov_base: buf.cast(),
            iov_len: len,
        };
        let header = &mut self.headers[i];
        if named {
            header.msg_hdr.msg_name = (&mut self.names[i] as *mut libc::sockaddr_in).cast();
            header.msg_hdr.msg_namelen = std::mem::size_of::<libc::sockaddr_in>() as u32;
        } else {
            header.msg_hdr.msg_name = std::ptr::null_mut();
            header.msg_hdr.msg_namelen = 0;
        }
        header.msg_hdr.msg_iov = &mut self.iovecs[i];
        header.msg_hdr.msg_iovlen = 1;
        header.msg_hdr.msg_control = std::ptr::null_mut();
        header.msg_hdr.msg_controllen = 0;
        header.msg_hdr.msg_flags = 0;
        header.msg_len = 0;
    }
}

#[cfg(target_os = "linux")]
fn sockaddr(to: SocketAddrV4) -> libc::sockaddr_in {
    // SAFETY: all zeros is a valid sockaddr_in.
    let mut name: libc::sockaddr_in = unsafe { std::mem::zeroed() };
    name.sin_family = libc::AF_INET as libc::sa_family_t;
    name.sin_port = to.port().to_be();
    name.sin_addr.s_addr = u32::from(*to.ip()).to_be();
    name
}

#[cfg(target_os = "linux")]
fn fd(socket: &UdpSocket) -> i32 {
    use std::os::fd::AsRawFd;
    socket.as_raw_fd()
}

impl Outbox {
    /// Room for `capacity` datagrams.
    pub fn new(capacity: usize) -> Self {
        Outbox {
            data: vec![0u8; capacity * DATAGRAM].into_boxed_slice(),
            lens: Vec::with_capacity(capacity),
            to: Vec::with_capacity(capacity),
            #[cfg(target_os = "linux")]
            raw: Raw::new(capacity),
        }
    }

    /// Datagrams queued.
    pub fn len(&self) -> usize {
        self.lens.len()
    }

    /// Whether nothing is queued.
    pub fn is_empty(&self) -> bool {
        self.lens.is_empty()
    }

    /// The buffer for the next datagram, if there is room.
    pub fn slot(&mut self) -> Option<&mut [u8]> {
        let i = self.lens.len();
        if i * DATAGRAM >= self.data.len() {
            return None;
        }
        Some(&mut self.data[i * DATAGRAM..(i + 1) * DATAGRAM])
    }

    /// Queues the first `len` bytes of the buffer [`Outbox::slot`] gave.
    pub fn push(&mut self, len: usize, to: SocketAddrV4) {
        if (self.lens.len() + 1) * DATAGRAM <= self.data.len() {
            self.lens.push(len.min(DATAGRAM));
            self.to.push(to);
        }
    }

    /// Sends everything queued without blocking and empties the queue.
    /// Returns how many datagrams went out; the rest are dropped.
    pub fn send(&mut self, socket: &UdpSocket) -> usize {
        let count = self.lens.len();
        let sent = self.send_all(socket, count, true);
        self.lens.clear();
        self.to.clear();
        sent
    }

    /// [`Outbox::send`] on a socket connected to where everything queued
    /// goes: no address per datagram, so the kernel looks the route up once
    /// at `connect` rather than for every datagram.
    pub fn send_connected(&mut self, socket: &UdpSocket) -> usize {
        let count = self.lens.len();
        let sent = self.send_all(socket, count, false);
        self.lens.clear();
        self.to.clear();
        sent
    }

    #[cfg(target_os = "linux")]
    fn send_all(&mut self, socket: &UdpSocket, count: usize, named: bool) -> usize {
        for i in 0..count {
            self.raw.names[i] = sockaddr(self.to[i]);
            let buf = self.data[i * DATAGRAM..].as_mut_ptr();
            self.raw.set(i, buf, self.lens[i], named);
        }
        let mut done = 0;
        while done < count {
            // SAFETY: headers[done..count] point at live iovecs, names and
            // buffers owned by `self`, which outlives the call.
            let r = unsafe {
                libc::sendmmsg(
                    fd(socket),
                    self.raw.headers[done..].as_mut_ptr(),
                    (count - done) as u32,
                    libc::MSG_DONTWAIT,
                )
            };
            if r <= 0 {
                // Skip the datagram that failed (an unreachable peer, a
                // full buffer) and go on with the rest.
                done += 1;
                continue;
            }
            done += r as usize;
        }
        // Count what the kernel took.
        self.raw.headers[..count]
            .iter()
            .filter(|h| h.msg_len > 0)
            .count()
    }

    #[cfg(not(target_os = "linux"))]
    fn send_all(&mut self, socket: &UdpSocket, count: usize, named: bool) -> usize {
        (0..count)
            .filter(|&i| {
                let datagram = &self.data[i * DATAGRAM..i * DATAGRAM + self.lens[i]];
                if named {
                    socket.send_to(datagram, self.to[i]).is_ok()
                } else {
                    socket.send(datagram).is_ok()
                }
            })
            .count()
    }
}

/// Datagrams received in one batch, in one buffer allocated up front.
pub struct Inbox {
    data: Box<[u8]>,
    lens: Vec<usize>,
    from: Vec<SocketAddrV4>,
    #[cfg(target_os = "linux")]
    raw: Raw,
}

impl Inbox {
    /// Room for `capacity` datagrams.
    pub fn new(capacity: usize) -> Self {
        Inbox {
            data: vec![0u8; capacity * DATAGRAM].into_boxed_slice(),
            lens: Vec::with_capacity(capacity),
            from: Vec::with_capacity(capacity),
            #[cfg(target_os = "linux")]
            raw: Raw::new(capacity),
        }
    }

    fn capacity(&self) -> usize {
        self.data.len() / DATAGRAM
    }

    /// Datagrams from the last [`Inbox::receive`].
    pub fn len(&self) -> usize {
        self.lens.len()
    }

    /// Whether the last [`Inbox::receive`] got nothing.
    pub fn is_empty(&self) -> bool {
        self.lens.is_empty()
    }

    /// Datagram `i` and its sender.
    pub fn get(&self, i: usize) -> (&[u8], SocketAddrV4) {
        (
            &self.data[i * DATAGRAM..i * DATAGRAM + self.lens[i]],
            self.from[i],
        )
    }

    /// Takes what is waiting on `socket` without blocking, up to the
    /// capacity. Returns how many datagrams came; errors (an ICMP error
    /// reported on the socket) count as none.
    pub fn receive(&mut self, socket: &UdpSocket) -> usize {
        self.lens.clear();
        self.from.clear();
        self.receive_all(socket);
        self.lens.len()
    }

    #[cfg(target_os = "linux")]
    fn receive_all(&mut self, socket: &UdpSocket) {
        let capacity = self.capacity();
        for i in 0..capacity {
            let buf = self.data[i * DATAGRAM..].as_mut_ptr();
            self.raw.set(i, buf, DATAGRAM, true);
        }
        // SAFETY: every header points at a live iovec, name and buffer of
        // DATAGRAM bytes owned by `self`; the timeout may be null.
        let r = unsafe {
            libc::recvmmsg(
                fd(socket),
                self.raw.headers.as_mut_ptr(),
                capacity as u32,
                libc::MSG_DONTWAIT,
                std::ptr::null_mut(),
            )
        };
        for i in 0..r.max(0) as usize {
            let name = &self.raw.names[i];
            let address = std::net::Ipv4Addr::from(u32::from_be(name.sin_addr.s_addr));
            self.lens.push(self.raw.headers[i].msg_len as usize);
            self.from
                .push(SocketAddrV4::new(address, u16::from_be(name.sin_port)));
        }
    }

    #[cfg(not(target_os = "linux"))]
    fn receive_all(&mut self, socket: &UdpSocket) {
        let capacity = self.capacity();
        for i in 0..capacity {
            let buf = &mut self.data[i * DATAGRAM..(i + 1) * DATAGRAM];
            match socket.recv_from(buf) {
                Ok((n, std::net::SocketAddr::V4(from))) => {
                    self.lens.push(n);
                    self.from.push(from);
                }
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                // Windows reports an ICMP error for an earlier send here.
                Err(_) => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    #[test]
    fn batches_go_out_and_come_back() {
        let a = UdpSocket::bind("127.0.0.1:0").unwrap();
        let b = UdpSocket::bind("127.0.0.1:0").unwrap();
        b.set_nonblocking(true).unwrap();
        let std::net::SocketAddr::V4(to) = b.local_addr().unwrap() else {
            panic!("IPv4");
        };
        let mut out = Outbox::new(4);
        for i in 0..5u8 {
            if let Some(buf) = out.slot() {
                buf[..3].copy_from_slice(&[i, i, i]);
                out.push(3, to);
            }
        }
        assert_eq!(out.len(), 4);
        assert_eq!(out.send(&a), 4);
        assert!(out.is_empty());
        let mut inbox = Inbox::new(8);
        let mut got = Vec::new();
        let end = mono_ns() + 1_000_000_000;
        while got.len() < 4 && mono_ns() < end {
            inbox.receive(&b);
            for i in 0..inbox.len() {
                let (datagram, from) = inbox.get(i);
                assert_eq!(from.ip(), &Ipv4Addr::LOCALHOST);
                got.push(datagram.to_vec());
            }
        }
        assert_eq!(got, (0..4u8).map(|i| vec![i; 3]).collect::<Vec<_>>());
        assert_eq!(inbox.receive(&b), 0);
    }

    #[test]
    fn clocks_move() {
        let (t, m) = (tai_ns(), mono_ns());
        sleep_until_mono(m + 2_000_000);
        assert!(mono_ns() >= m + 2_000_000);
        assert!(tai_ns() > t);
        // TAI is past 2024 and ahead of UTC.
        assert!(t > 1_700_000_000 * 1_000_000_000);
    }

    #[test]
    fn real_time_threads_sleep_to_the_deadline() {
        // Asked for and given back on a thread of its own; granted or not
        // (Linux needs privileges), sleeps still end at their deadline.
        std::thread::spawn(|| {
            let realtime = make_realtime(10, 1_000_000);
            if cfg!(any(windows, target_os = "macos")) {
                // MMCSS and the time-constraint policy answer ordinary
                // users.
                assert!(realtime.granted().is_ok(), "{:?}", realtime.granted());
            }
            for step in [300_000, 1_000_000, 2_500_000] {
                let start = mono_ns();
                sleep_until_mono(start + step);
                let late = mono_ns() - start - step;
                assert!(late >= 0, "woke {late} ns early");
            }
            drop(realtime);
            let start = mono_ns();
            sleep_until_mono(start + 1_000_000);
            assert!(mono_ns() >= start + 1_000_000);
        })
        .join()
        .unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn mmcss_lifts_the_audio_thread_into_the_real_time_priorities() {
        // A priority set after MMCSS undoes its lift: the audio thread ran
        // at 15 that way, below Dante Via's 31 (M11). Not on CI, whose
        // Windows Server may answer MMCSS without lifting.
        std::thread::spawn(|| {
            let before = win::current_priority();
            let realtime = make_realtime(10, 1_000_000);
            let after = win::current_priority();
            if realtime.granted().is_ok() && std::env::var_os("CI").is_none() {
                assert!(after >= Some(16), "{before:?} to {after:?}");
            }
            drop(realtime);
        })
        .join()
        .unwrap();
    }
}
