//! The audio thread: one thread on the media clock, waking when the next
//! transmit packet is due, when a datagram arrives (Linux, and Windows
//! with RIO), and at the latest a tick after its last wake-up.
//! Each wake-up it sends every transmit flow's due packets, one batch per
//! flow, and drains every receive flow's socket, moving samples between
//! the network and two rings shared with the caller. Each flow has a
//! socket of its own both ways: receivers tell flows apart by their source
//! port (`docs/protocol-facts.md` section 5).
//!
//! The rings are indexed by media frame (`frame & (frames - 1)`), as in
//! `include/virgil_dante.h`: frame `f` of the transmit ring goes out at
//! media time `f + send delay`; a packet stamped `f` is written to frame `f`
//! of the receive ring. One that arrives after the receive latency is
//! counted late but still written, as the caller may not have read those
//! frames yet (Virgil copies a frame two to three of its ticks after its
//! place in the ring, and counts and clears what comes after that itself);
//! only one more than half a ring late is dropped, as it would land on
//! frames already cleared for later.
//!
//! The thread allocates nothing and takes no locks in a tick: flows change
//! by handing it a new [`Plan`] through a channel, and the old one goes
//! back to the control thread to be freed. Keepalives are the control thread's job, so
//! they keep going whatever happens here.

use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicI64, AtomicU64, AtomicU8, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;

use dante_proto::media::{self, Encoding, MediaHeader};

use crate::clock::MediaClock;
use crate::sys::{self, Inbox, Outbox, DATAGRAM};

const NS: i64 = 1_000_000_000;

/// Interleaved 32-bit samples indexed by media frame, shared between the
/// audio thread and the caller without locks: in memory of its own
/// ([`Ring::new`]) or lent by the caller ([`Ring::from_raw`], as Virgil
/// lends its rings through the C interface).
pub struct Ring {
    channels: usize,
    mask: u64,
    /// `len` samples from here, in `_owned` or in the caller's memory.
    samples: NonNull<AtomicI32>,
    len: usize,
    _owned: Option<Box<[AtomicI32]>>,
}

impl core::fmt::Debug for Ring {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Ring")
            .field("channels", &self.channels)
            .field("frames", &self.frames())
            .field("lent", &self._owned.is_none())
            .finish()
    }
}

// SAFETY: the samples are only touched as atomics, and the memory stays
// valid as long as the ring (`Ring::new` owns it; `Ring::from_raw`'s caller
// promises it).
unsafe impl Send for Ring {}
// SAFETY: as for Send.
unsafe impl Sync for Ring {}

impl Ring {
    /// A silent ring of `frames` (rounded up to a power of two) frames.
    pub fn new(channels: usize, frames: usize) -> Self {
        let frames = frames.max(1).next_power_of_two();
        let mut owned: Box<[AtomicI32]> =
            (0..channels * frames).map(|_| AtomicI32::new(0)).collect();
        Ring {
            channels,
            mask: frames as u64 - 1,
            samples: NonNull::new(owned.as_mut_ptr()).unwrap_or(NonNull::dangling()),
            len: owned.len(),
            _owned: Some(owned),
        }
    }

    /// A ring over the caller's `frames` × `channels` interleaved samples,
    /// or `None` when `frames` is not a power of two or `samples` is null.
    ///
    /// # Safety
    ///
    /// `samples` must point to `frames * channels` `i32`s, aligned for
    /// `i32`, that stay valid until the ring is dropped. Others may read
    /// and write them meanwhile, one whole aligned `i32` at a time.
    pub unsafe fn from_raw(samples: *mut i32, channels: usize, frames: usize) -> Option<Self> {
        if !frames.is_power_of_two() {
            return None;
        }
        Some(Ring {
            channels,
            mask: frames as u64 - 1,
            samples: NonNull::new(samples.cast::<AtomicI32>())?,
            len: channels.checked_mul(frames)?,
            _owned: None,
        })
    }

    /// Channels per frame.
    pub fn channels(&self) -> usize {
        self.channels
    }

    /// Frames in the ring.
    pub fn frames(&self) -> u64 {
        self.mask + 1
    }

    fn at(&self, frame: u64, channel: usize) -> &AtomicI32 {
        let i = (frame & self.mask) as usize * self.channels + channel;
        assert!(i < self.len, "sample {i} of a ring of {}", self.len);
        // SAFETY: `i` is in the ring, whose samples are valid atomics.
        unsafe { &*self.samples.as_ptr().add(i) }
    }

    /// The sample of `channel` (0-based) at media frame `frame`.
    pub fn get(&self, frame: u64, channel: usize) -> i32 {
        self.at(frame, channel).load(Ordering::Relaxed)
    }

    /// Sets the sample of `channel` (0-based) at media frame `frame`.
    pub fn set(&self, frame: u64, channel: usize, sample: i32) {
        self.at(frame, channel).store(sample, Ordering::Relaxed);
    }

    fn clear(&self, from: u64, to: u64) {
        for frame in from..to {
            for channel in 0..self.channels {
                self.set(frame, channel, 0);
            }
        }
    }
}

/// A flow this device sends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TxFlow {
    /// The flow's id and generation: a new pair is a new flow.
    pub key: (u16, u32),
    /// Index of the socket it is sent from, in the transmit pool.
    pub socket: usize,
    /// Where the packets go.
    pub destination: SocketAddrV4,
    /// The transmit channel (1-based) in each slot; 0 is silence.
    pub slots: Vec<u16>,
    /// Frames per packet.
    pub frames_per_packet: u16,
}

/// A flow this device receives, on one of the receive sockets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RxFlow {
    /// Index of its socket in the pool.
    pub socket: usize,
    /// The transmitter; packets from elsewhere are ignored.
    pub source: Ipv4Addr,
    /// The receive channel (1-based) for each slot; 0 drops the slot.
    pub channels: Vec<u16>,
    /// Frames per packet asked for (the transmitter's advertised number
    /// when it has one); packets of another size are someone else's (a
    /// stale flow still arriving on this port) and are dropped.
    pub frames_per_packet: u16,
}

/// What the audio thread sends and receives.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// Flows sent.
    pub tx: Vec<TxFlow>,
    /// Flows received.
    pub rx: Vec<RxFlow>,
    /// What receivers of our flows allow, ns; a wake-up later than this
    /// drops the audio it was late for.
    pub tx_latency_ns: i64,
    /// Our receive latency, ns: later packets are dropped.
    pub rx_latency_ns: i64,
}

/// How the audio thread runs.
#[derive(Clone)]
pub struct Config {
    /// Sample rate, Hz.
    pub sample_rate: u32,
    /// Sample width on the wire.
    pub encoding: Encoding,
    /// Media time: PTP time once an estimate is published, TAI before.
    pub clock: Arc<MediaClock>,
    /// Longest time between wake-ups, ns: the thread also wakes when a
    /// transmit packet is due, if that comes first.
    pub tick_ns: i64,
    /// Frame `f` is sent at media time `f` + this (may be negative).
    pub send_delay_ns: i64,
    /// Samples to send.
    pub tx: Arc<Ring>,
    /// Samples received.
    pub rx: Arc<Ring>,
    /// `SCHED_FIFO` priority to ask for, if any.
    pub realtime: Option<i32>,
    /// The transmit ring's frame `f` goes out stamped `f` + this many
    /// frames; 0 when the ring is indexed by the stamps. Virgil's rings are
    /// stamped its transmit latency ahead (`docs/protocol-facts.md`
    /// section 5, "Virgil's rings").
    pub tx_ring_offset: u64,
    /// A received frame stamped `w` goes into the receive ring at `w` +
    /// this many frames; 0 when the ring is indexed by the stamps (Virgil:
    /// its receive latency). [`Audio::set_rx_ring_offset`] changes it.
    pub rx_ring_offset: u64,
    /// Windows: send and receive through RIO ([`crate::rio`]) on every
    /// transmit socket and on the first this many receive sockets, all made
    /// by `rio::socket`; the other receive sockets (the multicast groups')
    /// ordinarily. Nothing else can use RIO sockets, so the thread then
    /// also sends the receive flows' keepalives and takes those that come
    /// back to the transmit sockets ([`Shared::keepalives`]). `None` for
    /// ordinary sockets only.
    pub registered_io: Option<usize>,
    /// How long before each wake-up the thread stops sleeping and waits
    /// busy, ns: on Windows, whose timers wake up to about half a
    /// millisecond late, packets then go closer to when they are due, for
    /// up to that much CPU a wake-up. 0: none. Elsewhere not used.
    pub spin_ns: i64,
}

/// Counters, as `VgDanteRxStats` and `VgDanteTxStats` have them, updated
/// once per tick.
#[derive(Default)]
pub struct Stats {
    /// Keepalives this thread sent ([`Config::registered_io`] only).
    pub keepalives_sent: AtomicU64,
    /// Media packets received and used.
    pub rx_packets: AtomicU64,
    /// Packets that came after the receive latency: still written, unless
    /// more than half a ring late.
    pub late_packets: AtomicU64,
    /// Media packets received while muted ([`Audio::set_muted`]), dropped
    /// and counted nowhere else.
    pub muted_packets: AtomicU64,
    /// Packets stamped so far ahead of the media time that they would wrap
    /// round the receive ring onto frames still to be played: dropped.
    pub early_packets: AtomicU64,
    /// Holes in a stream.
    pub gaps: AtomicU64,
    /// Frames that never came, per channel.
    pub missing_samples: AtomicU64,
    /// Oldest packet on arrival, frames (since [`Stats::take_max_age`]).
    pub max_age_samples: AtomicU64,
    /// Short, malformed or stray datagrams on the receive sockets.
    pub recv_errors: AtomicU64,
    /// Media packets sent.
    pub tx_packets: AtomicU64,
    /// Their UDP payload bytes.
    pub tx_bytes: AtomicU64,
    /// UDP payload bytes of the media packets received and used.
    pub rx_bytes: AtomicU64,
    /// Wake-ups later than the transmit latency.
    pub late_wakeups: AtomicU64,
    /// Frames skipped by those.
    pub dropped_samples: AtomicU64,
    /// Media clock jumps a running flow saw.
    pub clock_jumps: AtomicU64,
    /// Packets that could not be sent.
    pub send_errors: AtomicU64,
    /// Worst wake-up lag, frames (since [`Stats::take_max_wakeup_lag`]).
    pub max_wakeup_lag_samples: AtomicU64,
    /// Worst lag of a wake-up too late to send in time, frames (since
    /// [`Stats::take_max_late_lag`]).
    pub max_late_lag_samples: AtomicU64,
    /// Frames from each packet's being due (its last frame's send time) to
    /// its going, summed over the packets sent: over `tx_packets`, the mean.
    pub send_lag_samples: AtomicU64,
    /// Worst of those, frames (since [`Stats::take_max_send_lag`]).
    pub max_send_lag_samples: AtomicU64,
    /// Wake-ups later than 0.5, 1, 2 and 4 ms.
    pub lag_over: [AtomicU64; 4],
    /// Wake-ups with a transmit flow running.
    pub running_wakeups: AtomicU64,
    /// Wake-ups.
    pub wakeups: AtomicU64,
    /// How late those were, ns, summed: over `wakeups`, the mean.
    pub wakeup_lag_ns: AtomicU64,
    /// Wake-ups for a datagram that arrived before the next one due, not
    /// counted in `wakeups`.
    pub arrivals: AtomicU64,
}

impl Stats {
    /// The worst packet age since the last call, frames.
    pub fn take_max_age(&self) -> u64 {
        self.max_age_samples.swap(0, Ordering::Relaxed)
    }

    /// The worst wake-up lag since the last call, frames.
    pub fn take_max_wakeup_lag(&self) -> u64 {
        self.max_wakeup_lag_samples.swap(0, Ordering::Relaxed)
    }

    /// The worst lag of a late wake-up since the last call, frames.
    pub fn take_max_late_lag(&self) -> u64 {
        self.max_late_lag_samples.swap(0, Ordering::Relaxed)
    }

    /// The worst send lag since the last call, frames.
    pub fn take_max_send_lag(&self) -> u64 {
        self.max_send_lag_samples.swap(0, Ordering::Relaxed)
    }

    /// A counter's value.
    pub fn get(counter: &AtomicU64) -> u64 {
        counter.load(Ordering::Relaxed)
    }
}

/// Packs a source for [`Shared::sources`]: address and port, 0 = none.
pub fn pack(address: SocketAddrV4) -> u64 {
    u64::from(u32::from(*address.ip())) << 16 | u64::from(address.port())
}

/// Unpacks [`pack`].
pub fn unpack(packed: u64) -> Option<SocketAddrV4> {
    (packed != 0).then(|| {
        SocketAddrV4::new(
            Ipv4Addr::from((packed >> 16) as u32),
            (packed & 0xFFFF) as u16,
        )
    })
}

/// What the audio thread shares with the control thread.
pub struct Shared {
    /// Counters.
    pub stats: Stats,
    /// For each receive socket, where its media last came from (see
    /// [`pack`]), so the control thread can send keepalives there.
    pub sources: Box<[AtomicU64]>,
    /// For each receive socket, how many packets of its flow it has had,
    /// so the control thread can tell a flow whose media stopped.
    pub received: Box<[AtomicU64]>,
    /// With [`Config::registered_io`], for each transmit socket: where the
    /// last keepalive that came back to it came from (see [`pack`]), and
    /// how many came.
    pub keepalives: Box<[AtomicU64]>,
    pub keepalives_heard: Box<[AtomicU64]>,
    /// [`Config::send_delay_ns`], changeable while running.
    send_delay_ns: AtomicI64,
    /// [`Config::rx_ring_offset`], changeable while running.
    rx_ring_offset: AtomicU64,
    /// [`Audio::set_muted`].
    muted: AtomicBool,
    /// [`Audio::realtime`]: 0 not asked (yet), 1 granted, 2 refused.
    realtime: AtomicU8,
    stop: AtomicBool,
}

impl Shared {
    /// See [`Audio::realtime`].
    pub fn realtime(&self) -> Option<bool> {
        match self.realtime.load(Ordering::Relaxed) {
            1 => Some(true),
            2 => Some(false),
            _ => None,
        }
    }
}

/// The running audio thread.
pub struct Audio {
    shared: Arc<Shared>,
    plans: Sender<Box<Plan>>,
    retired: Receiver<Box<Plan>>,
    thread: Option<JoinHandle<()>>,
}

impl Audio {
    /// Starts the thread. It sends from `tx_sockets` and receives on
    /// `rx_sockets` (one per flow each); both stay usable elsewhere through
    /// clones, for keepalives.
    pub fn start(
        config: Config,
        tx_sockets: Vec<UdpSocket>,
        rx_sockets: Vec<UdpSocket>,
    ) -> std::io::Result<Self> {
        let rio_rx = config.registered_io.map(|n| n.min(rx_sockets.len()));
        for (i, socket) in rx_sockets.iter().enumerate() {
            // RIO sockets refuse the switch and need none.
            if rio_rx.map_or(true, |n| i >= n) {
                socket.set_nonblocking(true)?;
            }
        }
        #[cfg(windows)]
        let rio = rio_rx
            .map(|n| RioState::new(&tx_sockets, &rx_sockets[..n]))
            .transpose()?;
        #[cfg(not(windows))]
        if rio_rx.is_some() {
            return Err(std::io::Error::other(
                "registered I/O (RIO) is Windows only",
            ));
        }
        let shared = Arc::new(Shared {
            stats: Stats::default(),
            sources: rx_sockets.iter().map(|_| AtomicU64::new(0)).collect(),
            received: rx_sockets.iter().map(|_| AtomicU64::new(0)).collect(),
            keepalives: tx_sockets.iter().map(|_| AtomicU64::new(0)).collect(),
            keepalives_heard: tx_sockets.iter().map(|_| AtomicU64::new(0)).collect(),
            send_delay_ns: AtomicI64::new(config.send_delay_ns),
            rx_ring_offset: AtomicU64::new(config.rx_ring_offset),
            muted: AtomicBool::new(false),
            realtime: AtomicU8::new(0),
            stop: AtomicBool::new(false),
        });
        let (plans, plan_rx) = std::sync::mpsc::channel();
        let (retire, retired) = std::sync::mpsc::channel();
        #[allow(unused_mut)]
        let mut state = State::new(
            config,
            shared.clone(),
            tx_sockets,
            rx_sockets,
            plan_rx,
            retire,
        );
        #[cfg(windows)]
        {
            state.rio = rio;
        }
        let thread = std::thread::Builder::new()
            .name("dante-audio".into())
            .spawn(move || state.run())?;
        Ok(Audio {
            shared,
            plans,
            retired,
            thread: Some(thread),
        })
    }

    /// Counters and sources.
    pub fn shared(&self) -> &Shared {
        &self.shared
    }

    /// Whether the audio thread runs (false once stopped, or after it ended
    /// early).
    pub fn running(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }

    /// The counters and sources, to read from other threads.
    pub fn shared_handle(&self) -> Arc<Shared> {
        self.shared.clone()
    }

    /// Frames go out at their media time + `ns` from the next tick on.
    pub fn set_send_delay(&self, ns: i64) {
        self.shared.send_delay_ns.store(ns, Ordering::Relaxed);
    }

    /// See [`Audio::set_send_delay`].
    pub fn send_delay(&self) -> i64 {
        self.shared.send_delay_ns.load(Ordering::Relaxed)
    }

    /// Received frames stamped `w` go into the receive ring at `w` +
    /// `frames` from the next tick on (see [`Config::rx_ring_offset`]).
    /// Moving it later leaves that many frames silent once; moving it
    /// sooner skips that many frames of audio once (newer audio is written
    /// over them), as when a Dante receiver's latency changes.
    pub fn set_rx_ring_offset(&self, frames: u64) {
        self.shared.rx_ring_offset.store(frames, Ordering::Relaxed);
    }

    /// See [`Audio::set_rx_ring_offset`].
    pub fn rx_ring_offset(&self) -> u64 {
        self.shared.rx_ring_offset.load(Ordering::Relaxed)
    }

    /// Mutes from the next tick on, as a Dante device mutes while its clock
    /// is not locked (`docs/protocol-facts.md` section 6, "Muting until
    /// locked"): nothing is sent, and received media is dropped (counted in
    /// [`Stats::muted_packets`] only) while its source is still kept for
    /// keepalives. Flows start afresh from the media time when unmuted.
    pub fn set_muted(&self, muted: bool) {
        self.shared.muted.store(muted, Ordering::Relaxed);
    }

    /// See [`Audio::set_muted`].
    pub fn muted(&self) -> bool {
        self.shared.muted.load(Ordering::Relaxed)
    }

    /// Whether the thread got the real-time scheduling
    /// [`Config::realtime`] asks for ([`sys::make_realtime`]); `None` when
    /// it was not asked for, or not yet.
    pub fn realtime(&self) -> Option<bool> {
        self.shared.realtime()
    }

    /// Hands the thread a new set of flows; frees plans it gave back.
    pub fn set_plan(&self, plan: Plan) {
        while self.retired.try_recv().is_ok() {}
        let _ = self.plans.send(Box::new(plan));
    }

    /// Whether the thread is still running.
    pub fn is_running(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }

    /// Stops the thread.
    pub fn stop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Where a sending flow is.
#[derive(Clone, Copy, Default)]
struct TxState {
    key: (u16, u32),
    next: Option<u64>,
}

/// Where a receiving flow is.
#[derive(Clone, Copy, Default)]
struct RxState {
    expected: Option<u64>,
}

/// Most flows each way the thread keeps state for: 64 transmit flows
/// (`AudioSettings::max_tx_flows`), and 64 unicast receive flows plus 16
/// multicast groups.
const MAX_FLOWS: usize = 128;
/// Most packets one flow sends in one tick.
const MAX_BURST: usize = 16;
/// How often receive flows get a keepalive when this thread sends them
/// ([`Config::registered_io`]), ns: as the device sends them otherwise,
/// and as released Virgil does (`docs/protocol-facts.md` section 4).
#[cfg(windows)]
const KEEPALIVE_NS: i64 = 250_000_000;
/// RIO receive buffers of each receive socket. A datagram that comes while
/// none is posted is lost ([`crate::rio`]), and they are posted again in
/// batches of a sixth, so at least 40 wait: 26 ms of a flow of 1500
/// packets a second, for a thread that wakes late.
#[cfg(windows)]
const RIO_RECEIVES: usize = 48;
/// RIO send buffers of the last transmit socket, which a device's
/// multicast flows share.
#[cfg(windows)]
const RIO_SHARED_SENDS: usize = 256;

/// The thread's RIO queues ([`Config::registered_io`]).
#[cfg(windows)]
struct RioState {
    queues: crate::rio::Queues,
    /// Receive sockets 0 to `rx` - 1 have queues 0 to `rx` - 1; transmit
    /// socket k has queue `rx` + k.
    rx: usize,
    next_keepalive: i64,
}

#[cfg(windows)]
impl RioState {
    fn new(tx: &[UdpSocket], rx: &[UdpSocket]) -> std::io::Result<Self> {
        use crate::rio::{Depth, Queues};
        // Receive sockets send only keepalives; transmit sockets receive
        // only keepalives.
        let receiving = Depth {
            receive: RIO_RECEIVES,
            send: 2,
        };
        let sending = Depth {
            receive: 8,
            send: MAX_BURST + 4,
        };
        let shared = Depth {
            receive: 8,
            send: RIO_SHARED_SENDS,
        };
        let last = tx.len().saturating_sub(1);
        let sockets: Vec<(&UdpSocket, Depth)> = rx
            .iter()
            .map(|s| (s, receiving))
            .chain(
                tx.iter()
                    .enumerate()
                    .map(|(k, s)| (s, if k == last { shared } else { sending })),
            )
            .collect();
        Ok(RioState {
            queues: Queues::new(&sockets)?,
            rx: rx.len(),
            next_keepalive: 0,
        })
    }
}

/// What receiving needs for one tick, worked out once.
struct RxTick<'a> {
    rate: u32,
    encoding: Encoding,
    now_frame: u64,
    /// The receive latency, frames.
    latency: u64,
    /// The last frame a packet may fill.
    horizon: u64,
    /// The receive ring's offset, frames.
    offset: u64,
    muted: bool,
    ring: &'a Ring,
}

/// Takes a datagram that came on `flow`'s socket from `from`: into the
/// ring, or counted where it is not used. Returns whether it was the
/// flow's media (from its source, a media packet of its frames per
/// packet), used or not.
fn take(
    t: &RxTick,
    flow: &RxFlow,
    state: &mut RxState,
    local: &mut Local,
    scratch: &mut [i32],
    datagram: &[u8],
    from: SocketAddrV4,
) -> bool {
    if *from.ip() != flow.source {
        local.recv_errors += 1;
        return false;
    }
    let Ok((header, payload)) = media::parse(datagram) else {
        local.recv_errors += 1;
        return false;
    };
    let slots = flow.channels.len();
    let (Ok(frames), Some(first)) = (
        media::frames(payload, t.encoding, slots),
        header.frame(t.rate),
    ) else {
        local.recv_errors += 1;
        return false;
    };
    if frames != usize::from(flow.frames_per_packet) {
        local.recv_errors += 1;
        return false;
    }
    if t.muted {
        // Nothing plays, and nothing counts against the stream: its stamps
        // may be on another timeline.
        local.muted_packets += 1;
        state.expected = None;
        return true;
    }
    let age = t.now_frame.saturating_sub(first);
    local.max_age = local.max_age.max(age);
    if age > t.latency {
        local.late_packets += 1;
        // Still written while the caller may not have read its frames. Half
        // a ring late, it would land on frames already cleared for later
        // (`horizon` is half a ring ahead): dropped.
        if age >= t.horizon - t.now_frame {
            return true;
        }
    }
    let end = first.saturating_add(frames as u64);
    if end > t.horizon {
        // Past the frames just cleared: it would land on frames that are
        // cleared again before they play, or wrap onto frames still to be
        // played.
        local.early_packets += 1;
        return true;
    }
    match state.expected {
        Some(expected) if first > expected => {
            local.gaps += 1;
            local.missing += first - expected;
        }
        _ => {}
    }
    state.expected = Some(state.expected.map_or(end, |e| e.max(end)));
    let samples = frames * slots;
    let Some(scratch) = scratch.get_mut(..samples) else {
        local.recv_errors += 1;
        return true;
    };
    media::decode_samples(
        t.encoding,
        &payload[..samples * t.encoding.bytes()],
        scratch,
    );
    for (k, frame) in scratch.chunks_exact(slots).enumerate() {
        for (s, &channel) in flow.channels.iter().enumerate() {
            if channel != 0 && usize::from(channel) <= t.ring.channels() {
                t.ring.set(
                    first + t.offset + k as u64,
                    usize::from(channel) - 1,
                    frame[s],
                );
            }
        }
    }
    local.rx_packets += 1;
    local.rx_bytes += datagram.len() as u64;
    true
}

/// Where one flow's packets of a tick go: the ordinary batch and its
/// socket, or a RIO queue.
enum Out<'a> {
    Plain(&'a mut Outbox, &'a UdpSocket),
    #[cfg(windows)]
    Rio(&'a mut crate::rio::Queues, usize),
}

impl Out<'_> {
    fn slot(&mut self) -> Option<&mut [u8]> {
        match self {
            Out::Plain(outbox, _) => outbox.slot(),
            #[cfg(windows)]
            Out::Rio(queues, q) => queues.slot(*q),
        }
    }

    /// Queues the slot's first `len` bytes for `to` (where a `connected`
    /// socket sends anyway). Returns whether it was queued.
    fn push(&mut self, len: usize, to: SocketAddrV4, connected: bool) -> bool {
        match self {
            Out::Plain(outbox, _) => {
                let _ = connected;
                outbox.push(len, to);
                true
            }
            #[cfg(windows)]
            Out::Rio(queues, q) => queues.push(*q, len, (!connected).then_some(to)),
        }
    }

    /// Sends what was queued; returns how many went.
    fn send(&mut self, connected: bool) -> usize {
        match self {
            Out::Plain(outbox, socket) if connected => outbox.send_connected(socket),
            Out::Plain(outbox, socket) => outbox.send(socket),
            #[cfg(windows)]
            Out::Rio(queues, q) => {
                let _ = connected;
                queues.commit(*q)
            }
        }
    }
}

struct State {
    config: Config,
    shared: Arc<Shared>,
    tx_sockets: Vec<UdpSocket>,
    /// Where each transmit socket is connected, if it is.
    tx_peers: Vec<Option<SocketAddrV4>>,
    rx_sockets: Vec<UdpSocket>,
    plans: Receiver<Box<Plan>>,
    retire: Sender<Box<Plan>>,
    plan: Box<Plan>,
    tx_state: Vec<TxState>,
    rx_state: Vec<RxState>,
    outbox: Outbox,
    inbox: Inbox,
    scratch: Vec<i32>,
    cleared: u64,
    /// [`Audio::set_muted`], read once a tick.
    muted: bool,
    /// When the next packet of any transmit flow is due, media time: the
    /// thread wakes then if that comes before its tick.
    next_send: Option<i64>,
    /// Whether to wake when a datagram arrives: not again before the next
    /// timed wake-up once such a wake-up found nothing to read, so the
    /// thread never spins on a socket it does not drain.
    listen: bool,
    /// Whether the last [`State::receive`] read a datagram.
    read_any: bool,
    local: Local,
    /// Last, so that the sockets close first ([`crate::rio`]).
    #[cfg(windows)]
    rio: Option<RioState>,
}

/// Counters kept on the thread and published once per tick.
#[derive(Default)]
struct Local {
    keepalives_sent: u64,
    rx_packets: u64,
    late_packets: u64,
    muted_packets: u64,
    early_packets: u64,
    gaps: u64,
    missing: u64,
    max_age: u64,
    recv_errors: u64,
    tx_packets: u64,
    tx_bytes: u64,
    rx_bytes: u64,
    late_wakeups: u64,
    dropped: u64,
    clock_jumps: u64,
    send_errors: u64,
    max_lag: u64,
    max_late_lag: u64,
    send_lag: u64,
    max_send_lag: u64,
    lag_over: [u64; 4],
    running: u64,
    wakeups: u64,
    wakeup_lag_ns: u64,
    arrivals: u64,
}

/// The deadline of the next tick and how long to sleep for it, given the
/// deadline set after the last tick and the media time now. The clock may
/// have jumped since that deadline was set (Virgil steps it by decades when
/// it locks to a Dante leader): then the ticks start again from now. No
/// sleep is longer than two ticks, whatever the clock does.
fn next_sleep(deadline: i64, media: i64, tick: i64) -> (i64, i64) {
    let ahead = deadline.saturating_sub(media);
    let deadline = if !(-NS..=NS).contains(&ahead) {
        media / tick * tick + tick
    } else {
        deadline
    };
    (deadline, deadline.saturating_sub(media).clamp(0, 2 * tick))
}

/// How many frames past their send time frames may still go out: receivers
/// play them at their media time plus `latency_ns` (what our channels
/// advertise), and they are due `send_delay_ns` after their media time, so
/// the latency less the send delay; more when frames go out ahead of their
/// media time, as Virgil's do.
fn late_limit(latency_ns: i64, send_delay_ns: i64, rate: u32) -> u64 {
    frame_of(latency_ns.saturating_sub(send_delay_ns), rate).max(1)
}

/// Media time `ns` in frames at `rate`.
pub fn frame_of(ns: i64, rate: u32) -> u64 {
    let ns = ns.max(0) as u64;
    let rate = u64::from(rate);
    ns / NS as u64 * rate + ns % NS as u64 * rate / NS as u64
}

/// When frame `frame` begins at `rate`, media time, rounded up: so
/// [`frame_of`] of it is `frame`.
pub fn ns_of(frame: u64, rate: u32) -> i64 {
    let rate = u64::from(rate.max(1));
    let ns = (frame / rate)
        .saturating_mul(NS as u64)
        .saturating_add((frame % rate * NS as u64).div_ceil(rate));
    i64::try_from(ns).unwrap_or(i64::MAX)
}

impl State {
    fn new(
        config: Config,
        shared: Arc<Shared>,
        tx_sockets: Vec<UdpSocket>,
        rx_sockets: Vec<UdpSocket>,
        plans: Receiver<Box<Plan>>,
        retire: Sender<Box<Plan>>,
    ) -> Self {
        let channels = config.tx.channels().max(config.rx.channels()).max(1);
        State {
            config,
            shared,
            tx_peers: vec![None; tx_sockets.len()],
            tx_sockets,
            rx_sockets,
            plans,
            retire,
            plan: Box::default(),
            tx_state: Vec::with_capacity(MAX_FLOWS),
            rx_state: Vec::with_capacity(MAX_FLOWS),
            outbox: Outbox::new(MAX_BURST),
            inbox: Inbox::new(64),
            scratch: vec![0; DATAGRAM.max(channels * 64)],
            cleared: 0,
            muted: false,
            next_send: None,
            listen: true,
            read_any: false,
            local: Local::default(),
            #[cfg(windows)]
            rio: None,
        }
    }

    fn run(mut self) {
        let tick = self.config.tick_ns.max(100_000);
        // Kept until the thread ends.
        let _realtime = self.config.realtime.map(|priority| {
            let realtime = sys::make_realtime(priority, tick);
            let state = if realtime.granted().is_ok() { 1 } else { 2 };
            self.shared.realtime.store(state, Ordering::Relaxed);
            realtime
        });
        let mut deadline = self.config.clock.now() / tick * tick + tick;
        while !self.shared.stop.load(Ordering::Relaxed) {
            // Sleep on the monotonic clock until the media clock reaches
            // the deadline.
            let (media, mono) = (self.config.clock.now(), sys::mono_ns());
            let sleep;
            (deadline, sleep) = next_sleep(deadline, media, tick);
            // A packet due before the tick is sent when due, not up to a
            // tick later.
            let target = match self.next_send {
                Some(at) if at < deadline => at,
                _ => deadline,
            };
            let arrived = self.wait(mono + target.saturating_sub(media).clamp(0, sleep));
            let now = self.config.clock.now();
            // Woken by a datagram before the time it slept for.
            let early = arrived && now < target;
            self.muted = self.shared.muted.load(Ordering::Relaxed);
            if early {
                self.local.arrivals += 1;
            } else {
                self.note_wakeup(now - target);
                self.listen = true;
            }
            self.take_plan();
            self.receive(now);
            if early && !self.read_any {
                self.listen = false;
            }
            self.send(now);
            #[cfg(windows)]
            self.keepalives();
            self.publish();
            // At the latest a tick after this wake-up, so packets due more
            // often than ticks add no wake-ups of their own. A datagram's
            // wake-up leaves the time slept for as it was.
            if !early {
                deadline = target + tick;
            }
            if now - deadline > NS || deadline - now > NS {
                // The clock jumped: start again from now.
                deadline = now / tick * tick + tick;
            } else if deadline <= now {
                // Woke more than a tick late: skip the missed ticks.
                deadline = now / tick * tick + tick;
            }
        }
    }

    /// Sleeps until `deadline` on the monotonic clock, or less if a
    /// receive flow's socket has a datagram (Linux, and Windows with RIO):
    /// whether one had.
    fn wait(&mut self, deadline: i64) -> bool {
        #[cfg(windows)]
        if self.listen && !self.plan.rx.is_empty() {
            if let Some(event) = self.rio.as_mut().and_then(|r| r.queues.arm()) {
                return sys::sleep_until_signalled(deadline, event, self.config.spin_ns);
            }
        }
        #[cfg(target_os = "linux")]
        if self.listen && !self.plan.rx.is_empty() {
            use std::os::fd::AsRawFd;
            let none = libc::pollfd {
                fd: -1,
                events: 0,
                revents: 0,
            };
            let mut fds = [none; MAX_FLOWS];
            let mut n = 0;
            for flow in self.plan.rx.iter().take(MAX_FLOWS) {
                if let Some(socket) = self.rx_sockets.get(flow.socket) {
                    fds[n] = libc::pollfd {
                        fd: socket.as_raw_fd(),
                        events: libc::POLLIN,
                        revents: 0,
                    };
                    n += 1;
                }
            }
            if n > 0 {
                return sys::sleep_until_readable(deadline, &mut fds[..n]);
            }
        }
        sys::sleep_until_mono_spin(deadline, self.config.spin_ns);
        false
    }

    fn note_wakeup(&mut self, lag_ns: i64) {
        let l = &mut self.local;
        l.wakeups += 1;
        l.wakeup_lag_ns += lag_ns.max(0) as u64;
        let lag = frame_of(lag_ns, self.config.sample_rate);
        l.max_lag = l.max_lag.max(lag);
        for (i, limit) in [500_000, 1_000_000, 2_000_000, 4_000_000]
            .iter()
            .enumerate()
        {
            if lag_ns > *limit {
                l.lag_over[i] += 1;
            }
        }
        if !self.plan.tx.is_empty() && !self.muted {
            l.running += 1;
        }
    }

    /// Takes the newest plan, keeping the state of flows it still has.
    fn take_plan(&mut self) {
        let mut newest = None;
        while let Ok(plan) = self.plans.try_recv() {
            if let Some(old) = newest.replace(plan) {
                let _ = self.retire.send(old);
            }
        }
        let Some(plan) = newest else {
            return;
        };
        let mut tx = [TxState::default(); MAX_FLOWS];
        for (i, flow) in plan.tx.iter().take(MAX_FLOWS).enumerate() {
            tx[i] = self
                .tx_state
                .iter()
                .find(|s| s.key == flow.key)
                .copied()
                .unwrap_or(TxState {
                    key: flow.key,
                    next: None,
                });
        }
        self.tx_state.clear();
        self.tx_state
            .extend_from_slice(&tx[..plan.tx.len().min(MAX_FLOWS)]);
        let mut rx = [RxState::default(); MAX_FLOWS];
        for (i, flow) in plan.rx.iter().take(MAX_FLOWS).enumerate() {
            let kept = self
                .plan
                .rx
                .iter()
                .zip(&self.rx_state)
                .find(|(old, _)| *old == flow)
                .map(|(_, s)| *s);
            rx[i] = kept.unwrap_or_default();
            if kept.is_none() {
                if let Some(source) = self.shared.sources.get(flow.socket) {
                    source.store(0, Ordering::Relaxed);
                }
            }
        }
        self.rx_state.clear();
        self.rx_state
            .extend_from_slice(&rx[..plan.rx.len().min(MAX_FLOWS)]);
        let old = std::mem::replace(&mut self.plan, plan);
        let _ = self.retire.send(old);
        self.connect();
    }

    /// Connects each transmit flow's socket to the flow's destination, on
    /// Linux, where a connected socket saves a route lookup per datagram
    /// (64 channels one way on the WSL bench: sender 8.0–8.1 % CPU
    /// unconnected, 7.7 % connected). Keepalives still arrive: they come
    /// from the destination.
    fn connect(&mut self) {
        if !cfg!(target_os = "linux") {
            return;
        }
        // Multicast flows share a socket: they are sent with addresses.
        for flow in self
            .plan
            .tx
            .iter()
            .take(MAX_FLOWS)
            .filter(|f| !f.destination.ip().is_multicast())
        {
            let (Some(socket), Some(peer)) = (
                self.tx_sockets.get(flow.socket),
                self.tx_peers.get_mut(flow.socket),
            ) else {
                continue;
            };
            if *peer != Some(flow.destination) {
                *peer = socket
                    .connect(flow.destination)
                    .ok()
                    .map(|()| flow.destination);
            }
        }
    }

    fn receive(&mut self, now: i64) {
        self.read_any = false;
        let rate = self.config.sample_rate;
        let now_frame = frame_of(now, rate);
        let latency = frame_of(self.plan.rx_latency_ns, rate);
        let ring = self.config.rx.clone();
        // Silence the frames half a ring ahead, so a frame no packet
        // filled plays as silence rather than old audio.
        let offset = self.shared.rx_ring_offset.load(Ordering::Relaxed);
        let horizon = now_frame + ring.frames() / 2;
        let ahead = horizon.saturating_add(offset);
        if self.cleared == 0 || ahead < self.cleared || ahead - self.cleared > ring.frames() {
            self.cleared = ahead;
        }
        ring.clear(self.cleared, ahead);
        self.cleared = ahead;

        let t = RxTick {
            rate,
            encoding: self.config.encoding,
            now_frame,
            latency,
            horizon,
            offset,
            muted: self.muted,
            ring: &ring,
        };
        #[cfg(windows)]
        if let Some(rio) = &mut self.rio {
            let (send_errors, receive_errors) = rio.queues.collect();
            self.local.send_errors += send_errors;
            self.local.recv_errors += receive_errors;
        }
        for f in 0..self.plan.rx.len().min(MAX_FLOWS) {
            let flow = &self.plan.rx[f];
            let (state, local, scratch) = (
                &mut self.rx_state[f],
                &mut self.local,
                &mut self.scratch[..],
            );
            let (mut heard, mut source) = (0u64, None);
            let mut on = |datagram: &[u8], from: SocketAddrV4| {
                if take(&t, flow, state, local, scratch, datagram, from) {
                    heard += 1;
                    source = Some(from);
                }
            };
            #[allow(unused_mut, unused_assignments)]
            let mut done = false;
            #[cfg(windows)]
            if let Some(rio) = self.rio.as_mut().filter(|r| flow.socket < r.rx) {
                while let Some((datagram, from)) = rio.queues.next(flow.socket) {
                    on(datagram, from);
                    self.read_any = true;
                }
                done = true;
            }
            if !done {
                let Some(socket) = self.rx_sockets.get(flow.socket) else {
                    continue;
                };
                loop {
                    let n = self.inbox.receive(socket);
                    self.read_any |= n > 0;
                    for i in 0..n {
                        let (datagram, from) = self.inbox.get(i);
                        on(datagram, from);
                    }
                    if n < 64 {
                        break;
                    }
                }
            }
            // At most one store each per socket and tick; only this thread
            // writes them.
            if let (Some(from), Some(last)) = (source, self.shared.sources.get(flow.socket)) {
                let packed = pack(from);
                if last.load(Ordering::Relaxed) != packed {
                    last.store(packed, Ordering::Relaxed);
                }
            }
            if let Some(count) = self.shared.received.get(flow.socket) {
                if heard != 0 {
                    count.store(count.load(Ordering::Relaxed) + heard, Ordering::Relaxed);
                }
            }
        }
        #[cfg(windows)]
        if let Some(rio) = &mut self.rio {
            // What came back to the transmit sockets: keepalives.
            for k in 0..self.tx_sockets.len() {
                let (mut heard, mut source) = (0u64, None);
                while let Some((datagram, from)) = rio.queues.next(rio.rx + k) {
                    if media::is_keepalive(datagram) {
                        heard += 1;
                        source = Some(from);
                    }
                }
                if let Some(from) = source {
                    self.shared.keepalives[k].store(pack(from), Ordering::Relaxed);
                    let count = &self.shared.keepalives_heard[k];
                    count.store(count.load(Ordering::Relaxed) + heard, Ordering::Relaxed);
                }
            }
            self.local.recv_errors += rio.queues.recycle();
        }
    }

    /// With RIO, the receive flows' keepalives, which nothing else can send
    /// on these sockets: every [`KEEPALIVE_NS`], from each unicast flow's
    /// socket to where its media comes from, as the device sends them
    /// otherwise.
    #[cfg(windows)]
    fn keepalives(&mut self) {
        let Some(rio) = self.rio.as_mut() else {
            return;
        };
        let now = sys::mono_ns();
        if now < rio.next_keepalive {
            return;
        }
        rio.next_keepalive = now + KEEPALIVE_NS;
        let keepalive = &media::VIRGIL_KEEPALIVE[..];
        for flow in self.plan.rx.iter().take(MAX_FLOWS) {
            if flow.socket >= rio.rx {
                continue;
            }
            let source = self.shared.sources.get(flow.socket);
            let Some(to) = source.and_then(|s| unpack(s.load(Ordering::Relaxed))) else {
                continue;
            };
            let Some(buf) = rio.queues.slot(flow.socket) else {
                self.local.send_errors += 1;
                continue;
            };
            buf[..keepalive.len()].copy_from_slice(keepalive);
            if rio.queues.push(flow.socket, keepalive.len(), Some(to))
                && rio.queues.commit(flow.socket) == 1
            {
                self.local.keepalives_sent += 1;
            } else {
                self.local.send_errors += 1;
            }
        }
    }

    fn send(&mut self, now: i64) {
        self.next_send = None;
        if self.muted {
            // Start afresh from the media time when unmuted.
            for state in &mut self.tx_state {
                state.next = None;
            }
            return;
        }
        let rate = self.config.sample_rate;
        // Every frame up to `due` may go out.
        let send_delay = self.shared.send_delay_ns.load(Ordering::Relaxed);
        let due = frame_of(now - send_delay, rate);
        let max_lag = late_limit(self.plan.tx_latency_ns, send_delay, rate);
        let ring = self.config.tx.clone();
        let encoding = self.config.encoding;
        for f in 0..self.plan.tx.len().min(MAX_FLOWS) {
            let flow = &self.plan.tx[f];
            let fpp = u64::from(flow.frames_per_packet.max(1));
            let state = &mut self.tx_state[f];
            let next = match state.next {
                Some(next) if next > due + rate as u64 || due > next + rate as u64 => {
                    self.local.clock_jumps += 1;
                    due / fpp * fpp
                }
                Some(next) if due > next + max_lag => {
                    // Woke too late for these frames to be of use.
                    self.local.late_wakeups += 1;
                    self.local.max_late_lag = self.local.max_late_lag.max(due - next);
                    let skip = (due - next) / fpp * fpp;
                    self.local.dropped += skip;
                    next + skip
                }
                Some(next) => next,
                None => due / fpp * fpp,
            };
            let mut next = next;
            let slots = flow.slots.len();
            let samples = fpp as usize * slots;
            let connected = self.tx_peers.get(flow.socket) == Some(&Some(flow.destination));
            let Some(socket) = self.tx_sockets.get(flow.socket) else {
                continue;
            };
            if slots == 0
                || samples > self.scratch.len()
                || media::HEADER_LEN + samples * encoding.bytes() > DATAGRAM
            {
                continue;
            }
            #[cfg(windows)]
            let mut out = match self.rio.as_mut() {
                Some(rio) => Out::Rio(&mut rio.queues, rio.rx + flow.socket),
                None => Out::Plain(&mut self.outbox, socket),
            };
            #[cfg(not(windows))]
            let mut out = Out::Plain(&mut self.outbox, socket);
            let (mut burst, mut len, mut queued, mut refused) = (0, 0, 0u64, 0u64);
            while next + fpp <= due && burst < MAX_BURST {
                let Some(buf) = out.slot() else {
                    break;
                };
                let Some(header) = MediaHeader::from_frame(next, rate) else {
                    break;
                };
                let Ok(at) = header.write(buf) else {
                    break;
                };
                let scratch = &mut self.scratch[..samples];
                for (k, frame) in scratch.chunks_exact_mut(slots).enumerate() {
                    for (s, &channel) in flow.slots.iter().enumerate() {
                        frame[s] = if channel != 0 && usize::from(channel) <= ring.channels() {
                            ring.get(
                                (next + k as u64).wrapping_sub(self.config.tx_ring_offset),
                                usize::from(channel) - 1,
                            )
                        } else {
                            0
                        };
                    }
                }
                let n = media::encode_samples(encoding, scratch, &mut buf[at..]);
                len = at + n * encoding.bytes();
                if out.push(len, flow.destination, connected) {
                    queued += 1;
                } else {
                    refused += 1;
                }
                let lag = due - (next + fpp);
                self.local.send_lag += lag;
                self.local.max_send_lag = self.local.max_send_lag.max(lag);
                next += fpp;
                burst += 1;
            }
            self.tx_state[f].next = Some(next);
            // When the next packet is due; one already due (a full burst or
            // queue) waits for the tick rather than spin.
            let at = ns_of(next + fpp, rate).saturating_add(send_delay);
            if at > now {
                self.next_send = Some(self.next_send.map_or(at, |t| t.min(at)));
            }
            let sent = out.send(connected) as u64;
            self.local.tx_packets += sent;
            // Every packet of a flow has the same length.
            self.local.tx_bytes += sent * len as u64;
            self.local.send_errors += queued.saturating_sub(sent) + refused;
        }
    }

    fn publish(&mut self) {
        let s = &self.shared.stats;
        let l = &mut self.local;
        let add = |counter: &AtomicU64, value: &mut u64| {
            if *value != 0 {
                counter.fetch_add(*value, Ordering::Relaxed);
                *value = 0;
            }
        };
        add(&s.rx_packets, &mut l.rx_packets);
        add(&s.keepalives_sent, &mut l.keepalives_sent);
        add(&s.late_packets, &mut l.late_packets);
        add(&s.muted_packets, &mut l.muted_packets);
        add(&s.early_packets, &mut l.early_packets);
        add(&s.gaps, &mut l.gaps);
        add(&s.missing_samples, &mut l.missing);
        add(&s.recv_errors, &mut l.recv_errors);
        add(&s.tx_packets, &mut l.tx_packets);
        add(&s.tx_bytes, &mut l.tx_bytes);
        add(&s.rx_bytes, &mut l.rx_bytes);
        add(&s.late_wakeups, &mut l.late_wakeups);
        add(&s.dropped_samples, &mut l.dropped);
        add(&s.clock_jumps, &mut l.clock_jumps);
        add(&s.send_errors, &mut l.send_errors);
        add(&s.running_wakeups, &mut l.running);
        add(&s.wakeups, &mut l.wakeups);
        add(&s.wakeup_lag_ns, &mut l.wakeup_lag_ns);
        add(&s.arrivals, &mut l.arrivals);
        add(&s.send_lag_samples, &mut l.send_lag);
        for i in 0..4 {
            add(&s.lag_over[i], &mut l.lag_over[i]);
        }
        s.max_age_samples.fetch_max(l.max_age, Ordering::Relaxed);
        s.max_wakeup_lag_samples
            .fetch_max(l.max_lag, Ordering::Relaxed);
        s.max_late_lag_samples
            .fetch_max(l.max_late_lag, Ordering::Relaxed);
        l.max_age = 0;
        l.max_lag = 0;
        s.max_send_lag_samples
            .fetch_max(l.max_send_lag, Ordering::Relaxed);
        l.max_late_lag = 0;
        l.max_send_lag = 0;
    }
}

#[cfg(test)]
mod tests;
