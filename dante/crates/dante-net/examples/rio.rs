//! rio: whether Windows' Registered I/O (RIO) cuts what the audio path pays
//! per packet. Two threads in this process, A and B, send each other FLOWS
//! flows on 127.0.0.1 in a device's unicast shape (as `load`): each flow on
//! its own socket each way, 777-byte packets (32 frames of 8 channels,
//! 24-bit, after the 9-byte header), 1500 a second a flow, a 1 ms tick and
//! real-time scheduling. Only the socket work runs, no audio.
//!
//!     cargo run --release -p dante-net --example rio -- [FLOWS] [SECS] [--plain | --poll] [--no-send | --latency]
//!
//! `--plain` sends and receives as the audio thread does now, with the
//! `sys` Outbox and Inbox: a call per packet on Windows, `sendmmsg` and
//! `recvmmsg` on Linux. The default, Windows only, goes through RIO: one
//! registered buffer and one polled completion queue a thread, a request
//! queue per socket; each socket's sends are committed with one call a
//! tick, and used receive buffers are posted again in batches, committed
//! once fewer than half are waiting. `--poll`, Windows only, is `--plain`
//! with one `WSAPoll` over the receive sockets a tick, so only those with
//! something waiting are read. FLOWS defaults to 8 (64 channels) and
//! SECS to 20. `--no-send` sends nothing: what waiting on the empty sockets
//! costs. `--latency`: only A sends, and B, instead of ticking, takes
//! packets as fast as it can and notes when each appears; each packet
//! carries the time just before its send call, so this is the one-way time
//! through the stack and the receive call, to a few µs. It prints the CPU time of the whole process (both ends'
//! kernel work on loopback included), the packets each way, that time per
//! packet sent or received, and how long A's sends took each tick.
//!
//! RIO's and `WSAPoll`'s calls, structures and constants: the Windows SDK's
//! `mswsock.h`, `mswsockdef.h`, `winsock2.h` and `ws2def.h` (10.0.26100.0).

#[path = "common/cpu.rs"]
mod cpu;

use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use dante_net::sys::{self, Inbox, Outbox};

/// A packet: the media header and 32 frames of 8 channels, 24-bit.
const PACKET: usize = 9 + 32 * 8 * 3;
const TICK_NS: i64 = 1_000_000;
const SETTLE: Duration = Duration::from_secs(2);

/// What one thread counts.
#[derive(Default)]
struct Counts {
    sent: AtomicU64,
    received: AtomicU64,
    errors: AtomicU64,
}

/// One end's sockets: one per flow each way.
struct Sockets {
    tx: Vec<UdpSocket>,
    rx: Vec<UdpSocket>,
}

/// How one end sends and receives.
trait Io: Send {
    /// Sends `packets` packets on each flow; returns how many went.
    fn send(&mut self, packets: usize) -> u64;
    /// Takes what came, handing each good packet to `seen`; returns the
    /// packets from the right place and the rest.
    fn receive(&mut self, seen: &mut dyn FnMut(&[u8])) -> (u64, u64);
}

/// The audio thread's way now.
struct Plain {
    sockets: Sockets,
    peers: Vec<std::net::SocketAddrV4>,
    outbox: Outbox,
    inbox: Inbox,
}

impl Plain {
    fn new(sockets: Sockets) -> Self {
        let peers = sockets
            .tx
            .iter()
            .map(|s| match s.peer_addr() {
                Ok(SocketAddr::V4(a)) => a,
                _ => panic!("connected IPv4 sockets"),
            })
            .collect();
        Plain {
            sockets,
            peers,
            outbox: Outbox::new(8),
            inbox: Inbox::new(64),
        }
    }
}

impl Io for Plain {
    fn send(&mut self, packets: usize) -> u64 {
        let mut sent = 0;
        for (socket, &peer) in self.sockets.tx.iter().zip(&self.peers) {
            for _ in 0..packets {
                if let Some(buf) = self.outbox.slot() {
                    buf[..8].copy_from_slice(&sys::mono_ns().to_be_bytes());
                    self.outbox.push(PACKET, peer);
                }
            }
            sent += self.outbox.send_connected(socket) as u64;
        }
        sent
    }

    fn receive(&mut self, seen: &mut dyn FnMut(&[u8])) -> (u64, u64) {
        let mut counts = (0, 0);
        for k in 0..self.sockets.rx.len() {
            self.drain(k, &mut counts, seen);
        }
        counts
    }
}

impl Plain {
    /// Takes what waits on receive socket `k`, as the audio thread does.
    fn drain(&mut self, k: usize, (good, bad): &mut (u64, u64), seen: &mut dyn FnMut(&[u8])) {
        loop {
            let n = self.inbox.receive(&self.sockets.rx[k]);
            for i in 0..n {
                let (datagram, from) = self.inbox.get(i);
                if datagram.len() == PACKET && from.ip().is_loopback() {
                    seen(datagram);
                    *good += 1;
                } else {
                    *bad += 1;
                }
            }
            if n < 64 {
                break;
            }
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let poll = args.iter().any(|a| a == "--poll");
    let plain = poll || args.iter().any(|a| a == "--plain");
    let no_send = args.iter().any(|a| a == "--no-send");
    let latency = args.iter().any(|a| a == "--latency");
    let numbers: Vec<u64> = args.iter().filter_map(|a| a.parse().ok()).collect();
    let flows = numbers.first().copied().unwrap_or(8).clamp(1, 64) as usize;
    let secs = numbers.get(1).copied().unwrap_or(20).max(1);

    let [a, b] = pair(flows, !plain);
    let (io_a, io_b): (Box<dyn Io>, Box<dyn Io>) = if poll {
        (polled(Plain::new(a)), polled(Plain::new(b)))
    } else if plain {
        (Box::new(Plain::new(a)), Box::new(Plain::new(b)))
    } else {
        match (rio_io(a), rio_io(b)) {
            (Ok(a), Ok(b)) => (a, b),
            (Err(e), _) | (_, Err(e)) => {
                eprintln!("rio: {e}");
                std::process::exit(1);
            }
        }
    };

    let stop = Arc::new(AtomicBool::new(false));
    let counts = [Arc::new(Counts::default()), Arc::new(Counts::default())];
    let threads: Vec<_> = [io_a, io_b]
        .into_iter()
        .zip(counts.iter().cloned())
        .enumerate()
        .map(|(end, (io, counts))| {
            let stop = stop.clone();
            thread::spawn(move || match (latency, end) {
                (true, 1) => spin(io, &counts, &stop),
                _ => run(io, &counts, &stop, !no_send),
            })
        })
        .collect();

    thread::sleep(SETTLE);
    let read = || {
        let one = |c: &Counts| [&c.sent, &c.received, &c.errors].map(|v| v.load(Ordering::Relaxed));
        [one(&counts[0]), one(&counts[1])]
    };
    let (c0, n0) = (cpu::now(), read());
    thread::sleep(Duration::from_secs(secs));
    let (c1, n1) = (cpu::now(), read());
    stop.store(true, Ordering::Relaxed);
    let times: Vec<Histogram> = threads
        .into_iter()
        .map(|t| t.join().expect("thread"))
        .collect();

    let delta = |end: usize, k: usize| n1[end][k] - n0[end][k];
    let packets = (0..2).map(|e| delta(e, 0) + delta(e, 1)).sum::<u64>();
    let mode = match (poll, plain) {
        (true, _) => "poll",
        (_, true) => "plain",
        _ => "rio",
    };
    println!(
        "{mode}: {flows} flows each way ({} ch), {secs} s",
        flows * 8
    );
    for (end, name) in ["A", "B"].iter().enumerate() {
        println!(
            "  {name}: sent {}/s, received {}/s, errors {}",
            delta(end, 0) / secs,
            delta(end, 1) / secs,
            delta(end, 2)
        );
    }
    println!("  A's sends a tick: {}", times[0].describe());
    if latency {
        println!("  stamp to seen at B: {}", times[1].describe());
        return;
    }
    match cpu::percent(c0, c1) {
        Some(p) => {
            let per_packet = p / 100.0 * secs as f64 * 1e6 / packets.max(1) as f64;
            print!("  cpu {p:.1} % of one core (process)");
            if packets > 0 {
                print!(", {per_packet:.2} us a packet sent or received");
            }
            match cpu::sampled_percent(c0, c1, secs as f64) {
                Some(s) => println!(" (sampled {s:.1} %)"),
                None => println!(),
            }
        }
        None => println!("  cpu: not counted on this system"),
    }
}

/// Two ends on 127.0.0.1, each end's transmit sockets connected to the
/// other's receive sockets; sockets RIO can use, or ordinary ones.
fn pair(flows: usize, rio: bool) -> [Sockets; 2] {
    let make = || -> Sockets {
        Sockets {
            tx: (0..flows).map(|_| socket(rio)).collect(),
            rx: (0..flows).map(|_| socket(rio)).collect(),
        }
    };
    let (a, b) = (make(), make());
    for (from, to) in [(&a, &b), (&b, &a)] {
        for (tx, rx) in from.tx.iter().zip(&to.rx) {
            tx.connect(rx.local_addr().expect("bound"))
                .expect("connect");
        }
    }
    // RIO's calls never block, and its sockets refuse the switch.
    if !rio {
        for s in a.rx.iter().chain(&b.rx) {
            s.set_nonblocking(true).expect("nonblocking");
        }
    }
    [a, b]
}

/// A UDP socket on 127.0.0.1, made for RIO when `rio` (Windows only).
fn socket(rio: bool) -> UdpSocket {
    #[cfg(windows)]
    if rio {
        return rio::socket().expect("a RIO socket");
    }
    #[cfg(not(windows))]
    let _ = rio;
    UdpSocket::bind("127.0.0.1:0").expect("bind")
}

/// Times in µs: a count per µs up to 10 ms, and the largest.
struct Histogram {
    counts: Vec<u64>,
    max_ns: i64,
}

impl Histogram {
    fn new() -> Self {
        Histogram {
            counts: vec![0; 10_001],
            max_ns: 0,
        }
    }

    fn add(&mut self, ns: i64) {
        let us = (ns.max(0) / 1_000).min(10_000) as usize;
        self.counts[us] += 1;
        self.max_ns = self.max_ns.max(ns);
    }

    fn total(&self) -> u64 {
        self.counts.iter().sum()
    }

    /// The time `p` (0 to 1) of the counts are at or below, µs.
    fn quantile(&self, p: f64) -> usize {
        let wanted = (p * self.total() as f64).ceil() as u64;
        let mut sum = 0;
        for (us, &c) in self.counts.iter().enumerate() {
            sum += c;
            if sum >= wanted.max(1) {
                return us;
            }
        }
        self.counts.len() - 1
    }

    fn describe(&self) -> String {
        format!(
            "median {} us, 99 % {} us, 99.9 % {} us, max {:.0} us ({} counted)",
            self.quantile(0.5),
            self.quantile(0.99),
            self.quantile(0.999),
            self.max_ns as f64 / 1e3,
            self.total()
        )
    }
}

/// Ticks: sends `send` says, takes what came. Returns how long the sends
/// took each tick that had any, once settled.
fn run(mut io: Box<dyn Io>, counts: &Counts, stop: &AtomicBool, send: bool) -> Histogram {
    let realtime = sys::make_realtime(60, TICK_NS);
    if let Err(e) = realtime.granted() {
        eprintln!("no real-time scheduling: {e}");
    }
    let mut sends = Histogram::new();
    let settled = sys::mono_ns() + SETTLE.as_nanos() as i64;
    let mut next = sys::mono_ns() + TICK_NS;
    // 48 frames a tick, 32 a packet: 1.5 packets a tick a flow.
    let mut frames = 0;
    while !stop.load(Ordering::Relaxed) {
        sys::sleep_until_mono(next);
        next += TICK_NS;
        frames += 48;
        let packets = if send { frames / 32 } else { 0 };
        frames %= 32;
        let before = sys::mono_ns();
        let sent = io.send(packets);
        let after = sys::mono_ns();
        if packets > 0 && before > settled {
            sends.add(after - before);
        }
        counts.sent.fetch_add(sent, Ordering::Relaxed);
        let (good, bad) = io.receive(&mut |_| {});
        counts.received.fetch_add(good, Ordering::Relaxed);
        counts.errors.fetch_add(bad, Ordering::Relaxed);
    }
    sends
}

/// Takes packets as fast as it can, sending none. Returns, once settled,
/// the time from each packet's stamp (just before its send call) to here.
fn spin(mut io: Box<dyn Io>, counts: &Counts, stop: &AtomicBool) -> Histogram {
    let realtime = sys::make_realtime(60, TICK_NS);
    if let Err(e) = realtime.granted() {
        eprintln!("no real-time scheduling: {e}");
    }
    let mut delays = Histogram::new();
    let settled = sys::mono_ns() + SETTLE.as_nanos() as i64;
    while !stop.load(Ordering::Relaxed) {
        let (good, bad) = io.receive(&mut |packet| {
            let now = sys::mono_ns();
            let mut stamp = [0u8; 8];
            stamp.copy_from_slice(&packet[..8]);
            let stamp = i64::from_be_bytes(stamp);
            if stamp > settled {
                delays.add(now - stamp);
            }
        });
        counts.received.fetch_add(good, Ordering::Relaxed);
        counts.errors.fetch_add(bad, Ordering::Relaxed);
    }
    delays
}

#[cfg(windows)]
fn polled(plain: Plain) -> Box<dyn Io> {
    Box::new(poll::Polled::new(plain))
}

#[cfg(not(windows))]
fn polled(_: Plain) -> Box<dyn Io> {
    eprintln!("--poll is Windows only");
    std::process::exit(1);
}

/// `--plain` with one `WSAPoll` a tick over the receive sockets.
#[cfg(windows)]
mod poll {
    use std::os::windows::io::AsRawSocket;

    use super::{Io, Plain};

    /// `WSAPOLLFD`.
    #[repr(C)]
    struct PollFd {
        fd: usize,
        events: i16,
        revents: i16,
    }

    /// `winsock2.h`.
    const POLLRDNORM: i16 = 0x0100;
    const POLLERR: i16 = 0x0001;

    #[link(name = "ws2_32")]
    extern "system" {
        fn WSAPoll(fds: *mut PollFd, count: u32, timeout: i32) -> i32;
    }

    pub struct Polled {
        plain: Plain,
        fds: Vec<PollFd>,
    }

    impl Polled {
        pub fn new(plain: Plain) -> Self {
            let fds = plain
                .sockets
                .rx
                .iter()
                .map(|s| PollFd {
                    fd: s.as_raw_socket() as usize,
                    events: POLLRDNORM,
                    revents: 0,
                })
                .collect();
            Polled { plain, fds }
        }
    }

    impl Io for Polled {
        fn send(&mut self, packets: usize) -> u64 {
            self.plain.send(packets)
        }

        fn receive(&mut self, seen: &mut dyn FnMut(&[u8])) -> (u64, u64) {
            let mut counts = (0, 0);
            // SAFETY: `fds` holds our open sockets; no waiting.
            let ready = unsafe { WSAPoll(self.fds.as_mut_ptr(), self.fds.len() as u32, 0) };
            if ready <= 0 {
                return counts;
            }
            for k in 0..self.fds.len() {
                if self.fds[k].revents & (POLLRDNORM | POLLERR) != 0 {
                    self.plain.drain(k, &mut counts, seen);
                }
            }
            counts
        }
    }
}

#[cfg(windows)]
fn rio_io(sockets: Sockets) -> std::io::Result<Box<dyn Io>> {
    Ok(Box::new(rio::Rio::new(sockets)?))
}

#[cfg(not(windows))]
fn rio_io(_: Sockets) -> std::io::Result<Box<dyn Io>> {
    Err(std::io::Error::other("RIO is Windows only; try --plain"))
}

#[cfg(windows)]
mod rio {
    use core::ffi::c_void;
    use core::ptr::{null, null_mut};
    use std::io;
    use std::net::{Ipv4Addr, UdpSocket};
    use std::os::windows::io::{AsRawSocket, FromRawSocket};
    use std::sync::OnceLock;

    use super::{Io, Sockets, PACKET};
    use dante_net::sys::{self, DATAGRAM};

    type Socket = usize;
    type Cq = *mut c_void;
    type Rq = *mut c_void;
    type BufferId = *mut c_void;

    const AF_INET: i32 = 2;
    const SOCK_DGRAM: i32 = 2;
    const IPPROTO_UDP: i32 = 17;
    const INVALID_SOCKET: Socket = !0;
    /// `winsock2.h`.
    const WSA_FLAG_OVERLAPPED: u32 = 0x01;
    const WSA_FLAG_REGISTERED_IO: u32 = 0x100;
    /// `_WSAIORW(IOC_WS2, 36)`, `ws2def.h`: IOC_IN | IOC_OUT | IOC_WS2 | 36.
    const SIO_GET_MULTIPLE_EXTENSION_FUNCTION_POINTER: u32 = 0xC800_0024;
    /// `mswsockdef.h`.
    const RIO_MSG_DEFER: u32 = 0x02;
    const RIO_MSG_COMMIT_ONLY: u32 = 0x08;
    const RIO_INVALID_BUFFERID: usize = 0xFFFF_FFFF;
    const RIO_CORRUPT_CQ: u32 = 0xFFFF_FFFF;

    /// Receive buffers per socket, and sends in flight per socket.
    const RX_DEPTH: usize = 16;
    const TX_DEPTH: usize = 8;
    /// Room for a SOCKADDR_INET (28 bytes).
    const ADDRESS: usize = 32;
    /// A send's request context has this bit.
    const SEND: u64 = 1 << 63;

    #[repr(C)]
    struct Guid(u32, u16, u16, [u8; 8]);

    /// `WSAID_MULTIPLE_RIO`, `mswsock.h`.
    const WSAID_MULTIPLE_RIO: Guid = Guid(
        0x8509_e081,
        0x96dd,
        0x4005,
        [0xb1, 0x65, 0x9e, 0x2e, 0xe8, 0xc7, 0x9e, 0x3f],
    );

    /// `RIO_BUF`.
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Buf {
        id: BufferId,
        offset: u32,
        length: u32,
    }

    /// `RIORESULT`.
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Completion {
        status: i32,
        bytes: u32,
        socket_context: u64,
        request_context: u64,
    }

    /// `RIO_EXTENSION_FUNCTION_TABLE`, every field in its order for the
    /// layout, though not all are used.
    #[repr(C)]
    #[allow(dead_code)]
    struct Table {
        size: u32,
        receive: Option<unsafe extern "system" fn(Rq, *const Buf, u32, u32, *mut c_void) -> i32>,
        receive_ex: Option<
            unsafe extern "system" fn(
                Rq,
                *const Buf,
                u32,
                *const Buf,
                *const Buf,
                *const Buf,
                *const Buf,
                u32,
                *mut c_void,
            ) -> i32,
        >,
        send: Option<unsafe extern "system" fn(Rq, *const Buf, u32, u32, *mut c_void) -> i32>,
        send_ex: Option<unsafe extern "system" fn()>,
        close_completion_queue: Option<unsafe extern "system" fn(Cq)>,
        create_completion_queue: Option<unsafe extern "system" fn(u32, *mut c_void) -> Cq>,
        create_request_queue: Option<
            unsafe extern "system" fn(Socket, u32, u32, u32, u32, Cq, Cq, *mut c_void) -> Rq,
        >,
        dequeue_completion: Option<unsafe extern "system" fn(Cq, *mut Completion, u32) -> u32>,
        deregister_buffer: Option<unsafe extern "system" fn(BufferId)>,
        notify: Option<unsafe extern "system" fn(Cq) -> i32>,
        register_buffer: Option<unsafe extern "system" fn(*mut u8, u32) -> BufferId>,
        resize_completion_queue: Option<unsafe extern "system" fn()>,
        resize_request_queue: Option<unsafe extern "system" fn()>,
    }

    /// The function pointers, all present.
    #[derive(Clone, Copy)]
    struct Calls {
        receive: unsafe extern "system" fn(Rq, *const Buf, u32, u32, *mut c_void) -> i32,
        receive_ex: unsafe extern "system" fn(
            Rq,
            *const Buf,
            u32,
            *const Buf,
            *const Buf,
            *const Buf,
            *const Buf,
            u32,
            *mut c_void,
        ) -> i32,
        send: unsafe extern "system" fn(Rq, *const Buf, u32, u32, *mut c_void) -> i32,
        close_completion_queue: unsafe extern "system" fn(Cq),
        create_completion_queue: unsafe extern "system" fn(u32, *mut c_void) -> Cq,
        create_request_queue:
            unsafe extern "system" fn(Socket, u32, u32, u32, u32, Cq, Cq, *mut c_void) -> Rq,
        dequeue_completion: unsafe extern "system" fn(Cq, *mut Completion, u32) -> u32,
        deregister_buffer: unsafe extern "system" fn(BufferId),
        register_buffer: unsafe extern "system" fn(*mut u8, u32) -> BufferId,
    }

    #[link(name = "ws2_32")]
    extern "system" {
        fn WSASocketW(
            af: i32,
            ty: i32,
            protocol: i32,
            info: *mut c_void,
            g: u32,
            flags: u32,
        ) -> Socket;
        fn WSAIoctl(
            s: Socket,
            code: u32,
            input: *const c_void,
            input_len: u32,
            output: *mut c_void,
            output_len: u32,
            returned: *mut u32,
            overlapped: *mut c_void,
            routine: *mut c_void,
        ) -> i32;
    }

    /// The last Winsock error, saying which call failed.
    fn failed(call: &str) -> io::Error {
        let e = io::Error::last_os_error();
        io::Error::new(e.kind(), format!("{call}: {e}"))
    }

    /// A UDP socket bound to 127.0.0.1 that RIO can use.
    pub fn socket() -> io::Result<UdpSocket> {
        // Starts Winsock (the standard library does it on its first socket).
        drop(UdpSocket::bind("127.0.0.1:0")?);
        // SAFETY: plain arguments; no protocol info.
        let raw = unsafe {
            WSASocketW(
                AF_INET,
                SOCK_DGRAM,
                IPPROTO_UDP,
                null_mut(),
                0,
                WSA_FLAG_OVERLAPPED | WSA_FLAG_REGISTERED_IO,
            )
        };
        if raw == INVALID_SOCKET {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a socket just created and owned by nothing else.
        let socket = unsafe { UdpSocket::from_raw_socket(raw as u64) };
        let socket2 = socket2::SockRef::from(&socket);
        socket2.bind(&std::net::SocketAddr::from((Ipv4Addr::LOCALHOST, 0)).into())?;
        Ok(socket)
    }

    fn calls(socket: &UdpSocket) -> io::Result<Calls> {
        static CALLS: OnceLock<Option<Calls>> = OnceLock::new();
        let found = CALLS.get_or_init(|| {
            // SAFETY: all zeros is a valid table: no functions.
            let mut table: Table = unsafe { core::mem::zeroed() };
            table.size = core::mem::size_of::<Table>() as u32;
            let mut returned = 0u32;
            // SAFETY: the GUID and table are live for the call, with their
            // sizes; no overlapped I/O.
            let r = unsafe {
                WSAIoctl(
                    socket.as_raw_socket() as Socket,
                    SIO_GET_MULTIPLE_EXTENSION_FUNCTION_POINTER,
                    (&WSAID_MULTIPLE_RIO as *const Guid).cast(),
                    core::mem::size_of::<Guid>() as u32,
                    (&mut table as *mut Table).cast(),
                    core::mem::size_of::<Table>() as u32,
                    &mut returned,
                    null_mut(),
                    null_mut(),
                )
            };
            if r != 0 {
                return None;
            }
            Some(Calls {
                receive: table.receive?,
                receive_ex: table.receive_ex?,
                send: table.send?,
                close_completion_queue: table.close_completion_queue?,
                create_completion_queue: table.create_completion_queue?,
                create_request_queue: table.create_request_queue?,
                dequeue_completion: table.dequeue_completion?,
                deregister_buffer: table.deregister_buffer?,
                register_buffer: table.register_buffer?,
            })
        });
        found.ok_or_else(|| io::Error::other("no RIO function table"))
    }

    /// One socket's request queue and what is in flight on it.
    struct Queue {
        rq: Rq,
        /// Receives the kernel has, and those posted but not committed.
        posted: usize,
        deferred: usize,
        /// Sends not completed yet, and the next send slot.
        in_flight: usize,
        next: usize,
    }

    /// One end through RIO.
    pub struct Rio {
        calls: Calls,
        cq: Cq,
        id: BufferId,
        /// Receive data, receive addresses, send data.
        buffer: Box<[u8]>,
        sockets: Sockets,
        rx: Vec<Queue>,
        tx: Vec<Queue>,
        results: Vec<Completion>,
    }

    // SAFETY: the queues and buffer are used by one thread at a time.
    unsafe impl Send for Rio {}

    impl Rio {
        pub fn new(sockets: Sockets) -> io::Result<Self> {
            let calls = calls(&sockets.rx[0])?;
            let flows = sockets.rx.len();
            let size = flows * (RX_DEPTH * (DATAGRAM + ADDRESS) + TX_DEPTH * DATAGRAM);
            let mut buffer = vec![0u8; size].into_boxed_slice();
            // SAFETY: the buffer lives as long as `Rio`, which deregisters
            // it before freeing it.
            let id = unsafe { (calls.register_buffer)(buffer.as_mut_ptr(), size as u32) };
            if id as usize == RIO_INVALID_BUFFERID {
                return Err(failed("RIORegisterBuffer"));
            }
            // Room for everything every request queue may have in flight:
            // its receives and its sends (at least one of each).
            let depth = (flows * (RX_DEPTH + 1 + 1 + TX_DEPTH)) as u32;
            // SAFETY: polled: no notification.
            let cq = unsafe { (calls.create_completion_queue)(depth, null_mut()) };
            if cq.is_null() {
                return Err(failed("RIOCreateCompletionQueue"));
            }
            let mut rio = Rio {
                calls,
                cq,
                id,
                buffer,
                sockets,
                rx: Vec::new(),
                tx: Vec::new(),
                results: vec![Completion::default(); depth as usize],
            };
            for k in 0..flows {
                let rq = rio.queue(k, true)?;
                rio.rx.push(rq);
                let rq = rio.queue(k, false)?;
                rio.tx.push(rq);
            }
            for f in 0..flows {
                for slot in 0..RX_DEPTH {
                    rio.post(f, slot)?;
                }
                rio.commit_receives(f)?;
            }
            Ok(rio)
        }

        fn queue(&self, k: usize, receive: bool) -> io::Result<Queue> {
            let socket = if receive {
                &self.sockets.rx[k]
            } else {
                &self.sockets.tx[k]
            };
            let (rx, tx) = if receive {
                (RX_DEPTH, 1)
            } else {
                (1, TX_DEPTH)
            };
            // SAFETY: a RIO socket of ours and our completion queue.
            let rq = unsafe {
                (self.calls.create_request_queue)(
                    socket.as_raw_socket() as Socket,
                    rx as u32,
                    1,
                    tx as u32,
                    1,
                    self.cq,
                    self.cq,
                    null_mut(),
                )
            };
            if rq.is_null() {
                return Err(failed("RIOCreateRequestQueue"));
            }
            Ok(Queue {
                rq,
                posted: 0,
                deferred: 0,
                in_flight: 0,
                next: 0,
            })
        }

        fn rx_data(&self, f: usize, slot: usize) -> usize {
            (f * RX_DEPTH + slot) * DATAGRAM
        }

        fn rx_address(&self, f: usize, slot: usize) -> usize {
            self.sockets.rx.len() * RX_DEPTH * DATAGRAM + (f * RX_DEPTH + slot) * ADDRESS
        }

        fn tx_data(&self, f: usize, slot: usize) -> usize {
            let flows = self.sockets.rx.len();
            flows * RX_DEPTH * (DATAGRAM + ADDRESS) + (f * TX_DEPTH + slot) * DATAGRAM
        }

        fn buf(&self, offset: usize, length: usize) -> Buf {
            Buf {
                id: self.id,
                offset: offset as u32,
                length: length as u32,
            }
        }

        /// Posts receive buffer `slot` of flow `f`, deferred.
        fn post(&mut self, f: usize, slot: usize) -> io::Result<()> {
            let data = self.buf(self.rx_data(f, slot), DATAGRAM);
            let from = self.buf(self.rx_address(f, slot), ADDRESS);
            let context = (((f as u64) << 16) | slot as u64) as *mut c_void;
            // SAFETY: both buffers lie in the registered buffer; the
            // context is a number.
            let ok = unsafe {
                (self.calls.receive_ex)(
                    self.rx[f].rq,
                    &data,
                    1,
                    null(),
                    &from,
                    null(),
                    null(),
                    RIO_MSG_DEFER,
                    context,
                )
            };
            if ok == 0 {
                return Err(failed("RIOReceiveEx"));
            }
            self.rx[f].deferred += 1;
            Ok(())
        }

        fn commit_receives(&mut self, f: usize) -> io::Result<()> {
            // SAFETY: commit only: no buffers.
            let ok = unsafe {
                (self.calls.receive)(self.rx[f].rq, null(), 0, RIO_MSG_COMMIT_ONLY, null_mut())
            };
            if ok == 0 {
                return Err(failed("RIOReceive (commit)"));
            }
            let q = &mut self.rx[f];
            q.posted += q.deferred;
            q.deferred = 0;
            Ok(())
        }
    }

    impl Io for Rio {
        fn send(&mut self, packets: usize) -> u64 {
            let mut sent = 0;
            for f in 0..self.tx.len() {
                let count = packets.min(TX_DEPTH - self.tx[f].in_flight);
                for p in 0..count {
                    let slot = self.tx[f].next;
                    self.tx[f].next = (slot + 1) % TX_DEPTH;
                    let at = self.tx_data(f, slot);
                    self.buffer[at..at + 8].copy_from_slice(&sys::mono_ns().to_be_bytes());
                    let data = self.buf(at, PACKET);
                    let flags = if p + 1 < count { RIO_MSG_DEFER } else { 0 };
                    let context = (SEND | ((f as u64) << 16) | slot as u64) as *mut c_void;
                    // SAFETY: the data lies in the registered buffer; the
                    // socket is connected.
                    let ok = unsafe { (self.calls.send)(self.tx[f].rq, &data, 1, flags, context) };
                    if ok != 0 {
                        self.tx[f].in_flight += 1;
                        sent += 1;
                    }
                }
            }
            sent
        }

        fn receive(&mut self, seen: &mut dyn FnMut(&[u8])) -> (u64, u64) {
            let (mut good, mut bad) = (0, 0);
            // SAFETY: room for `len` results.
            let n = unsafe {
                (self.calls.dequeue_completion)(
                    self.cq,
                    self.results.as_mut_ptr(),
                    self.results.len() as u32,
                )
            };
            if n == RIO_CORRUPT_CQ {
                return (0, 1);
            }
            for i in 0..n as usize {
                let r = self.results[i];
                let f = ((r.request_context >> 16) & 0xFFFF) as usize;
                let slot = (r.request_context & 0xFFFF) as usize;
                if r.request_context & SEND != 0 {
                    self.tx[f].in_flight -= 1;
                    continue;
                }
                self.rx[f].posted -= 1;
                let at = self.rx_address(f, slot);
                // A SOCKADDR_IN: family, port, then the address.
                let a = &self.buffer[at + 4..at + 8];
                let from = Ipv4Addr::new(a[0], a[1], a[2], a[3]);
                if r.status == 0 && r.bytes as usize == PACKET && from.is_loopback() {
                    let at = self.rx_data(f, slot);
                    seen(&self.buffer[at..at + PACKET]);
                    good += 1;
                } else {
                    bad += 1;
                }
                if self.post(f, slot).is_err() {
                    bad += 1;
                }
            }
            for f in 0..self.rx.len() {
                if self.rx[f].deferred > 0
                    && self.rx[f].posted < RX_DEPTH / 2
                    && self.commit_receives(f).is_err()
                {
                    bad += 1;
                }
            }
            (good, bad)
        }
    }

    impl Drop for Rio {
        fn drop(&mut self) {
            // Close the sockets (and with them their request queues), then
            // the completion queue, then free the buffer.
            self.sockets.tx.clear();
            self.sockets.rx.clear();
            // SAFETY: nothing uses the queue or buffer any more.
            unsafe {
                (self.calls.close_completion_queue)(self.cq);
                (self.calls.deregister_buffer)(self.id);
            }
        }
    }
}
