//! Windows' Registered I/O (RIO) for the audio thread's sockets: one
//! registered buffer, two completion queues read without a system call
//! (receives, which can signal an event when one completes, and sends),
//! and a request queue per socket. Each socket's sends are committed with
//! one call a tick; used receive buffers are posted again in batches and
//! committed once a sixth of them are waiting. Measured with the `rio`
//! example against a call per packet: 17 to 21 % less CPU for the socket
//! work, and no added latency (`docs/progress.md`, M8).
//!
//! A socket must be made by [`socket`]. Such sockets cannot be cloned,
//! send nothing ordinarily (`send_to` is refused) and refuse the
//! non-blocking switch (they need none), but take `connect`, options and
//! group membership (the tests below). A datagram that comes while none of a socket's receive buffers
//! is posted is lost, where an ordinary socket would hold it: queues must
//! be deep enough for the longest stall.
//!
//! The kernel writes received datagrams into the registered buffer until a
//! socket is closed: close the sockets before dropping their [`Queues`].
//!
//! Calls, structures and constants: the Windows SDK's `mswsock.h`,
//! `mswsockdef.h`, `winsock2.h`, `ws2def.h` and `ws2ipdef.h`
//! (10.0.26100.0).

use core::ffi::c_void;
use core::ptr::{null, null_mut};
use std::collections::VecDeque;
use std::io;
use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::os::windows::io::{AsRawSocket, FromRawSocket};
use std::sync::{Once, OnceLock};

use crate::sys::DATAGRAM;

type RawSocket = usize;
type Cq = *mut c_void;
type Rq = *mut c_void;
type BufferId = *mut c_void;

const AF_INET: u16 = 2;
const SOCK_DGRAM: i32 = 2;
const IPPROTO_UDP: i32 = 17;
const INVALID_SOCKET: RawSocket = !0;
/// `winsock2.h`.
const WSA_FLAG_OVERLAPPED: u32 = 0x01;
const WSA_FLAG_NO_HANDLE_INHERIT: u32 = 0x80;
const WSA_FLAG_REGISTERED_IO: u32 = 0x100;
/// `_WSAIORW(IOC_WS2, 36)`, `ws2def.h`: IOC_IN | IOC_OUT | IOC_WS2 | 36.
const SIO_GET_MULTIPLE_EXTENSION_FUNCTION_POINTER: u32 = 0xC800_0024;
/// `mswsockdef.h`.
const RIO_MSG_DEFER: u32 = 0x02;
const RIO_MSG_COMMIT_ONLY: u32 = 0x08;
const RIO_INVALID_BUFFERID: usize = 0xFFFF_FFFF;
const RIO_CORRUPT_CQ: u32 = 0xFFFF_FFFF;
/// `RIO_NOTIFICATION_COMPLETION_TYPE`, `MSWSock.h`.
const RIO_EVENT_COMPLETION: i32 = 1;
/// `winerror.h`: `RIONotify` while the queue's notification is still armed.
const WSAEALREADY: i32 = 10037;

/// Room for a SOCKADDR_INET (28 bytes, `ws2ipdef.h`).
const ADDRESS: usize = 32;
/// A send's request context has this bit; the socket is in bits 32 to 62,
/// the buffer in bits 0 to 31.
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

/// `RIO_NOTIFICATION_COMPLETION` for an event (`MSWSock.h`): its type,
/// then the union's event member (the handle, then `NotifyReset`), padded
/// to the union's size, its IOCP member's three pointers.
#[repr(C)]
struct EventNotification {
    kind: i32,
    event: *mut c_void,
    notify_reset: i32,
    _iocp_overlapped: *mut c_void,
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

/// `RIOReceive` and `RIOSend`.
type PostFn = unsafe extern "system" fn(Rq, *const Buf, u32, u32, *mut c_void) -> i32;
/// `RIOReceiveEx` and `RIOSendEx`: data, count, local address, remote
/// address, control, flags buffer, flags, context.
type PostExFn = unsafe extern "system" fn(
    Rq,
    *const Buf,
    u32,
    *const Buf,
    *const Buf,
    *const Buf,
    *const Buf,
    u32,
    *mut c_void,
) -> i32;
type CloseCqFn = unsafe extern "system" fn(Cq);
type CreateCqFn = unsafe extern "system" fn(u32, *mut c_void) -> Cq;
type CreateRqFn =
    unsafe extern "system" fn(RawSocket, u32, u32, u32, u32, Cq, Cq, *mut c_void) -> Rq;
type DequeueFn = unsafe extern "system" fn(Cq, *mut Completion, u32) -> u32;
type DeregisterFn = unsafe extern "system" fn(BufferId);
type NotifyFn = unsafe extern "system" fn(Cq) -> i32;
type RegisterFn = unsafe extern "system" fn(*mut u8, u32) -> BufferId;
type UnusedFn = unsafe extern "system" fn();

/// `RIO_EXTENSION_FUNCTION_TABLE`, every field in its order for the
/// layout, though not all are used.
#[repr(C)]
#[allow(dead_code)]
struct Table {
    size: u32,
    receive: Option<PostFn>,
    receive_ex: Option<PostExFn>,
    send: Option<PostFn>,
    send_ex: Option<PostExFn>,
    close_completion_queue: Option<CloseCqFn>,
    create_completion_queue: Option<CreateCqFn>,
    create_request_queue: Option<CreateRqFn>,
    dequeue_completion: Option<DequeueFn>,
    deregister_buffer: Option<DeregisterFn>,
    notify: Option<NotifyFn>,
    register_buffer: Option<RegisterFn>,
    resize_completion_queue: Option<UnusedFn>,
    resize_request_queue: Option<UnusedFn>,
}

/// The calls used, all present.
#[derive(Clone, Copy)]
struct Calls {
    receive: PostFn,
    receive_ex: PostExFn,
    send: PostFn,
    send_ex: PostExFn,
    close_completion_queue: CloseCqFn,
    create_completion_queue: CreateCqFn,
    create_request_queue: CreateRqFn,
    dequeue_completion: DequeueFn,
    deregister_buffer: DeregisterFn,
    notify: NotifyFn,
    register_buffer: RegisterFn,
}

#[link(name = "ws2_32")]
extern "system" {
    fn WSASocketW(
        af: i32,
        ty: i32,
        protocol: i32,
        info: *mut c_void,
        group: u32,
        flags: u32,
    ) -> RawSocket;
    fn WSAIoctl(
        s: RawSocket,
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

#[link(name = "kernel32")]
extern "system" {
    fn CreateEventW(
        attributes: *const c_void,
        manual_reset: i32,
        initial_state: i32,
        name: *const u16,
    ) -> *mut c_void;
    fn CloseHandle(handle: *mut c_void) -> i32;
}

/// A new UDP socket RIO can use, not bound.
fn raw() -> io::Result<UdpSocket> {
    // The standard library starts Winsock with its first socket.
    static START: Once = Once::new();
    START.call_once(|| drop(UdpSocket::bind("127.0.0.1:0")));
    // SAFETY: plain arguments, no protocol info.
    let raw = unsafe {
        WSASocketW(
            i32::from(AF_INET),
            SOCK_DGRAM,
            IPPROTO_UDP,
            null_mut(),
            0,
            WSA_FLAG_OVERLAPPED | WSA_FLAG_NO_HANDLE_INHERIT | WSA_FLAG_REGISTERED_IO,
        )
    };
    if raw == INVALID_SOCKET {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a socket just made and owned by nothing else.
    Ok(unsafe { UdpSocket::from_raw_socket(raw as u64) })
}

/// RIO's calls, asked of Winsock once.
fn calls() -> Option<Calls> {
    static CALLS: OnceLock<Option<Calls>> = OnceLock::new();
    *CALLS.get_or_init(|| {
        let probe = raw().ok()?;
        // SAFETY: all zeros is a table with no functions.
        let mut table: Table = unsafe { core::mem::zeroed() };
        table.size = core::mem::size_of::<Table>() as u32;
        let mut returned = 0u32;
        // SAFETY: the GUID and table live through the call, with their
        // sizes; no overlapped I/O.
        let r = unsafe {
            WSAIoctl(
                probe.as_raw_socket() as RawSocket,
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
            send_ex: table.send_ex?,
            close_completion_queue: table.close_completion_queue?,
            create_completion_queue: table.create_completion_queue?,
            create_request_queue: table.create_request_queue?,
            dequeue_completion: table.dequeue_completion?,
            deregister_buffer: table.deregister_buffer?,
            notify: table.notify?,
            register_buffer: table.register_buffer?,
        })
    })
}

/// Whether this system offers RIO.
pub fn available() -> bool {
    calls().is_some()
}

/// A new IPv4 UDP socket that RIO can use, not bound. Its non-blocking
/// switch is refused.
pub fn socket() -> io::Result<socket2::Socket> {
    Ok(raw()?.into())
}

/// How many buffers a socket gets each way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Depth {
    /// Receive buffers: datagrams that can arrive between two ticks.
    pub receive: usize,
    /// Send buffers: datagrams one tick can send, until their sends are
    /// done (by the next tick).
    pub send: usize,
}

/// One socket's request queue and its buffers.
struct Queue {
    rq: Rq,
    depth: Depth,
    /// Receives handed to RIO and not completed, and how many of them were
    /// posted since this socket's last receive commit. A send commit may
    /// commit them too: then the next receive commit just finds none.
    outstanding: usize,
    deferred: usize,
    /// Datagrams received and not taken: buffer, length, sender.
    arrived: VecDeque<(u32, u32, SocketAddrV4)>,
    /// The buffer [`Queues::next`] handed out last, to post again.
    taken: Option<u32>,
    /// Send buffers free, and sends posted but not committed.
    free: Vec<u32>,
    pending: usize,
}

/// Request queues for a set of sockets, sharing a registered buffer and a
/// completion queue. Sockets are numbered in the order given to
/// [`Queues::new`].
pub struct Queues {
    calls: Calls,
    /// Sends' completions.
    cq: Cq,
    /// Receives' completions, signalling `event` once armed
    /// ([`Queues::arm`]).
    rcq: Cq,
    /// Null if the system gave none: then `rcq` is only polled.
    event: *mut c_void,
    id: BufferId,
    buffer: Box<[u8]>,
    /// Buffers of DATAGRAM bytes, each with ADDRESS bytes for its address
    /// after all the data.
    buffers: usize,
    queues: Vec<Queue>,
    results: Vec<Completion>,
}

// SAFETY: the queues and the buffer are only used through `&mut self`, by
// one thread at a time.
unsafe impl Send for Queues {}

impl Queues {
    /// Request queues for `sockets`, each made by [`socket`] and bound,
    /// with every receive buffer posted.
    pub fn new(sockets: &[(&UdpSocket, Depth)]) -> io::Result<Self> {
        let calls = calls().ok_or_else(|| io::Error::other("RIO is not available"))?;
        let buffers: usize = sockets.iter().map(|(_, d)| d.receive + d.send).sum();
        let size = buffers * (DATAGRAM + ADDRESS);
        let length = u32::try_from(size).map_err(|_| io::Error::other("RIO buffer too large"))?;
        let mut buffer = vec![0u8; size].into_boxed_slice();
        // SAFETY: the buffer lives as long as `Queues`, which deregisters it
        // before freeing it.
        let id = unsafe { (calls.register_buffer)(buffer.as_mut_ptr(), length) };
        if id as usize == RIO_INVALID_BUFFERID {
            return Err(failed("RIORegisterBuffer"));
        }
        // Room for everything every request queue may have in flight.
        let receives: usize = sockets.iter().map(|(_, d)| d.receive.max(1)).sum();
        let sends: usize = sockets.iter().map(|(_, d)| d.send.max(1)).sum();
        // Manual reset, reset by each `RIONotify` (NotifyReset).
        // SAFETY: no attributes, no name; a null result is handled.
        let event = unsafe { CreateEventW(null(), 1, 0, null()) };
        let mut notification = EventNotification {
            kind: RIO_EVENT_COMPLETION,
            event,
            notify_reset: 1,
            _iocp_overlapped: null_mut(),
        };
        let notify: *mut c_void = if event.is_null() {
            null_mut()
        } else {
            (&mut notification as *mut EventNotification).cast()
        };
        // SAFETY: the notification lives through the call, which copies it.
        let rcq = unsafe { (calls.create_completion_queue)(receives as u32, notify) };
        // SAFETY: polled: no notification.
        let cq = unsafe { (calls.create_completion_queue)(sends as u32, null_mut()) };
        if rcq.is_null() || cq.is_null() {
            let e = failed("RIOCreateCompletionQueue");
            // SAFETY: made above, used by nothing.
            unsafe {
                for q in [rcq, cq] {
                    if !q.is_null() {
                        (calls.close_completion_queue)(q);
                    }
                }
                if !event.is_null() {
                    CloseHandle(event);
                }
                (calls.deregister_buffer)(id);
            }
            return Err(e);
        }
        let entries = receives.max(sends);
        let mut queues = Queues {
            calls,
            cq,
            rcq,
            event,
            id,
            buffer,
            buffers,
            queues: Vec::with_capacity(sockets.len()),
            results: vec![Completion::default(); entries],
        };
        let mut next = 0u32;
        for (socket, depth) in sockets {
            // SAFETY: a socket made by `socket` and our completion queue.
            let rq = unsafe {
                (calls.create_request_queue)(
                    socket.as_raw_socket() as RawSocket,
                    depth.receive.max(1) as u32,
                    1,
                    depth.send.max(1) as u32,
                    1,
                    rcq,
                    cq,
                    null_mut(),
                )
            };
            if rq.is_null() {
                // Nothing is posted yet: dropping `queues` is safe.
                return Err(failed("RIOCreateRequestQueue"));
            }
            let receives = next..next + depth.receive as u32;
            next += depth.receive as u32;
            let free = (next..next + depth.send as u32).rev().collect();
            next += depth.send as u32;
            queues.queues.push(Queue {
                rq,
                depth: *depth,
                outstanding: 0,
                deferred: 0,
                arrived: VecDeque::with_capacity(depth.receive),
                taken: None,
                free,
                pending: 0,
            });
            let s = queues.queues.len() - 1;
            for buffer in receives {
                if let Err(e) = queues.post(s, buffer) {
                    queues.leak();
                    return Err(e);
                }
            }
            if let Err(e) = queues.commit_receives(s) {
                queues.leak();
                return Err(e);
            }
        }
        Ok(queues)
    }

    /// Gives up the buffer and completion queues for good: receives are
    /// posted on sockets the caller still holds.
    fn leak(self) {
        let queues = core::mem::ManuallyDrop::new(self);
        let buffer = core::ptr::addr_of!(queues.buffer);
        // SAFETY: read once from a value that is never dropped.
        Box::leak(unsafe { buffer.read() });
    }

    fn data(&self, buffer: u32) -> usize {
        buffer as usize * DATAGRAM
    }

    fn address(&self, buffer: u32) -> usize {
        self.buffers * DATAGRAM + buffer as usize * ADDRESS
    }

    fn buf(&self, offset: usize, length: usize) -> Buf {
        Buf {
            id: self.id,
            offset: offset as u32,
            length: length as u32,
        }
    }

    /// Posts receive buffer `buffer` of socket `s`, deferred.
    fn post(&mut self, s: usize, buffer: u32) -> io::Result<()> {
        let data = self.buf(self.data(buffer), DATAGRAM);
        let from = self.buf(self.address(buffer), ADDRESS);
        let context = ((s as u64) << 32) | u64::from(buffer);
        // SAFETY: both pieces lie in the registered buffer; the context is
        // a number.
        let ok = unsafe {
            (self.calls.receive_ex)(
                self.queues[s].rq,
                &data,
                1,
                null(),
                &from,
                null(),
                null(),
                RIO_MSG_DEFER,
                context as *mut c_void,
            )
        };
        if ok == 0 {
            return Err(failed("RIOReceiveEx"));
        }
        let q = &mut self.queues[s];
        q.outstanding += 1;
        q.deferred += 1;
        Ok(())
    }

    fn commit_receives(&mut self, s: usize) -> io::Result<()> {
        // SAFETY: commit only: no buffers, no context.
        let ok = unsafe {
            (self.calls.receive)(
                self.queues[s].rq,
                null(),
                0,
                RIO_MSG_COMMIT_ONLY,
                null_mut(),
            )
        };
        if ok == 0 {
            return Err(failed("RIOReceive"));
        }
        self.queues[s].deferred = 0;
        Ok(())
    }

    /// Takes what has completed: sends done free their buffers; datagrams
    /// received wait for [`Queues::next`]. Returns the sends and receives
    /// that failed.
    pub fn collect(&mut self) -> (u64, u64) {
        let (mut send_errors, mut receive_errors) = (0, 0);
        for cq in [self.rcq, self.cq] {
            let (s, r) = self.collect_from(cq);
            send_errors += s;
            receive_errors += r;
        }
        (send_errors, receive_errors)
    }

    /// Arms the receives' event for the next completion: the event to wait
    /// on, if the system gave one. A datagram that completed after the last
    /// [`Queues::collect`] may wait for the next timed wake-up.
    pub fn arm(&mut self) -> Option<*mut c_void> {
        if self.event.is_null() {
            return None;
        }
        // SAFETY: our completion queue, made with the event.
        let r = unsafe { (self.calls.notify)(self.rcq) };
        (r == 0 || r == WSAEALREADY).then_some(self.event)
    }

    fn collect_from(&mut self, cq: Cq) -> (u64, u64) {
        let (mut send_errors, mut receive_errors) = (0, 0);
        loop {
            // SAFETY: room for `results.len()` results.
            let n = unsafe {
                (self.calls.dequeue_completion)(
                    cq,
                    self.results.as_mut_ptr(),
                    self.results.len() as u32,
                )
            };
            if n == RIO_CORRUPT_CQ {
                return (send_errors, receive_errors + 1);
            }
            for i in 0..n as usize {
                let r = self.results[i];
                let s = ((r.request_context & !SEND) >> 32) as usize;
                let buffer = r.request_context as u32;
                if s >= self.queues.len() {
                    continue;
                }
                if r.request_context & SEND != 0 {
                    self.queues[s].free.push(buffer);
                    if r.status != 0 {
                        send_errors += 1;
                    }
                    continue;
                }
                let q = &mut self.queues[s];
                q.outstanding = q.outstanding.saturating_sub(1);
                if r.status == 0 {
                    let from = self.sender(buffer);
                    self.queues[s].arrived.push_back((buffer, r.bytes, from));
                } else {
                    receive_errors += 1;
                    if self.post(s, buffer).is_err() {
                        receive_errors += 1;
                    }
                }
            }
            if (n as usize) < self.results.len() {
                return (send_errors, receive_errors);
            }
        }
    }

    /// Where the datagram in receive buffer `buffer` came from (a
    /// SOCKADDR_IN: family, port, address); 0.0.0.0:0 if not IPv4.
    fn sender(&self, buffer: u32) -> SocketAddrV4 {
        let at = self.address(buffer);
        let a = &self.buffer[at..at + 8];
        if u16::from_le_bytes([a[0], a[1]]) != AF_INET {
            return SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0);
        }
        SocketAddrV4::new(
            Ipv4Addr::new(a[4], a[5], a[6], a[7]),
            u16::from_be_bytes([a[2], a[3]]),
        )
    }

    /// The next datagram socket `s` received, and its sender. The buffer
    /// of the one handed out before is posted again.
    pub fn next(&mut self, s: usize) -> Option<(&[u8], SocketAddrV4)> {
        if let Some(buffer) = self.queues.get_mut(s)?.taken.take() {
            // A buffer that cannot be posted again is lost to this socket.
            let _ = self.post(s, buffer);
        }
        let (buffer, length, from) = self.queues[s].arrived.pop_front()?;
        self.queues[s].taken = Some(buffer);
        let at = self.data(buffer);
        Some((&self.buffer[at..at + length as usize], from))
    }

    /// Posts again every buffer whose datagram was taken or not wanted,
    /// and commits them once a sixth of a socket's receive buffers wait for
    /// it, so at least five sixths are always posted.
    /// Returns the receives that could not be posted.
    pub fn recycle(&mut self) -> u64 {
        let mut errors = 0;
        for s in 0..self.queues.len() {
            let q = &mut self.queues[s];
            let mut done = q.taken.take();
            loop {
                if let Some(buffer) = done {
                    if self.post(s, buffer).is_err() {
                        errors += 1;
                    }
                }
                done = match self.queues[s].arrived.pop_front() {
                    Some((buffer, _, _)) => Some(buffer),
                    None => break,
                };
            }
            let q = &self.queues[s];
            if q.deferred > 0
                && q.deferred >= (q.depth.receive / 6).max(1)
                && self.commit_receives(s).is_err()
            {
                errors += 1;
            }
        }
        errors
    }

    /// A free send buffer of socket `s`, of DATAGRAM bytes, for
    /// [`Queues::push`]; none while all are in flight.
    pub fn slot(&mut self, s: usize) -> Option<&mut [u8]> {
        let buffer = *self.queues.get(s)?.free.last()?;
        let at = self.data(buffer);
        Some(&mut self.buffer[at..at + DATAGRAM])
    }

    /// Sends the first `len` bytes of the buffer [`Queues::slot`] gave, on
    /// [`Queues::commit`]: to `to`, or where the socket is connected.
    /// Returns whether it was queued.
    pub fn push(&mut self, s: usize, len: usize, to: Option<SocketAddrV4>) -> bool {
        let Some(buffer) = self.queues.get_mut(s).and_then(|q| q.free.pop()) else {
            return false;
        };
        let data = self.buf(self.data(buffer), len.min(DATAGRAM));
        let context = (SEND | ((s as u64) << 32) | u64::from(buffer)) as *mut c_void;
        let rq = self.queues[s].rq;
        let ok = match to {
            // SAFETY: the data lies in the registered buffer; the socket is
            // connected.
            None => unsafe { (self.calls.send)(rq, &data, 1, RIO_MSG_DEFER, context) },
            Some(to) => {
                let at = self.address(buffer);
                let a = &mut self.buffer[at..at + ADDRESS];
                a.fill(0);
                a[..2].copy_from_slice(&AF_INET.to_le_bytes());
                a[2..4].copy_from_slice(&to.port().to_be_bytes());
                a[4..8].copy_from_slice(&to.ip().octets());
                let remote = self.buf(at, ADDRESS);
                // SAFETY: the data and address lie in the registered buffer.
                unsafe {
                    (self.calls.send_ex)(
                        rq,
                        &data,
                        1,
                        null(),
                        &remote,
                        null(),
                        null(),
                        RIO_MSG_DEFER,
                        context,
                    )
                }
            }
        };
        if ok == 0 {
            self.queues[s].free.push(buffer);
            return false;
        }
        self.queues[s].pending += 1;
        true
    }

    /// Hands socket `s`'s queued sends to the kernel with one call.
    /// Returns how many it took.
    pub fn commit(&mut self, s: usize) -> usize {
        let Some(q) = self.queues.get_mut(s) else {
            return 0;
        };
        let pending = core::mem::take(&mut q.pending);
        if pending == 0 {
            return 0;
        }
        // SAFETY: commit only: no buffers, no context.
        let ok = unsafe { (self.calls.send)(q.rq, null(), 0, RIO_MSG_COMMIT_ONLY, null_mut()) };
        if ok == 0 {
            0
        } else {
            pending
        }
    }
}

impl Drop for Queues {
    fn drop(&mut self) {
        // SAFETY: the owner closed the sockets (see the module's notes), so
        // nothing completes into the queue or writes into the buffer.
        unsafe {
            (self.calls.close_completion_queue)(self.cq);
            (self.calls.close_completion_queue)(self.rcq);
            (self.calls.deregister_buffer)(self.id);
            if !self.event.is_null() {
                CloseHandle(self.event);
            }
        }
    }
}

/// The last Winsock error, saying which call failed.
fn failed(call: &str) -> io::Error {
    let e = io::Error::last_os_error();
    io::Error::new(e.kind(), format!("{call}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn bound() -> UdpSocket {
        let s = socket().unwrap();
        s.bind(&SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0).into())
            .unwrap();
        s.into()
    }

    fn address(s: &UdpSocket) -> SocketAddrV4 {
        match s.local_addr().unwrap() {
            std::net::SocketAddr::V4(a) => a,
            _ => panic!("IPv4"),
        }
    }

    /// What socket `s` receives within a second, until `n` came.
    fn wait(q: &mut Queues, s: usize, n: usize) -> Vec<(Vec<u8>, SocketAddrV4)> {
        let mut got = Vec::new();
        let start = Instant::now();
        while got.len() < n && start.elapsed() < Duration::from_secs(1) {
            let (send_errors, receive_errors) = q.collect();
            assert_eq!((send_errors, receive_errors), (0, 0));
            while let Some((datagram, from)) = q.next(s) {
                got.push((datagram.to_vec(), from));
            }
            assert_eq!(q.recycle(), 0);
            std::thread::sleep(Duration::from_millis(1));
        }
        got
    }

    #[test]
    fn sockets_send_receive_and_take_ordinary_calls() {
        if !available() {
            return;
        }
        let (a, b, c, m) = (bound(), bound(), bound(), bound());
        let depth = Depth {
            receive: 4,
            send: 4,
        };
        let mut q = Queues::new(&[(&a, depth), (&b, depth), (&c, depth), (&m, depth)]).unwrap();

        // Connected once the queues exist, as the audio thread does.
        a.connect(address(&b)).unwrap();
        for i in 0..3u8 {
            q.slot(0).unwrap()[..2].copy_from_slice(&[i, i]);
            assert!(q.push(0, 2, None));
        }
        assert_eq!(q.commit(0), 3);
        let got = wait(&mut q, 1, 3);
        let data: Vec<_> = got.iter().map(|g| g.0.clone()).collect();
        assert_eq!(data, [[0, 0], [1, 1], [2, 2]]);
        assert!(got.iter().all(|g| g.1 == address(&a)));

        // Connected elsewhere: a new plan.
        a.connect(address(&c)).unwrap();
        q.slot(0).unwrap()[0] = 7;
        assert!(q.push(0, 1, None));
        assert_eq!(q.commit(0), 1);
        assert_eq!(wait(&mut q, 2, 1), [(vec![7], address(&a))]);

        // An address per datagram, as the multicast sender.
        q.slot(3).unwrap()[0] = 9;
        assert!(q.push(3, 1, Some(address(&b))));
        assert_eq!(q.commit(3), 1);
        assert_eq!(wait(&mut q, 1, 1), [(vec![9], address(&m))]);

        // A RIO socket cannot be cloned, nor send ordinarily: keepalives
        // go through RIO too.
        assert!(b.try_clone().is_err());
        assert!(b.send_to(b"KEEPALIVE\0", address(&m)).is_err());
        q.slot(1).unwrap()[..10].copy_from_slice(b"KEEPALIVE\0");
        assert!(q.push(1, 10, Some(address(&m))));
        assert_eq!(q.commit(1), 1);
        assert_eq!(wait(&mut q, 3, 1), [(b"KEEPALIVE\0".to_vec(), address(&b))]);

        // Options and group membership.
        let group = Ipv4Addr::new(239, 255, 77, 1);
        let r = socket2::SockRef::from(&b);
        r.join_multicast_v4(&group, &Ipv4Addr::LOCALHOST).unwrap();
        r.leave_multicast_v4(&group, &Ipv4Addr::LOCALHOST).unwrap();
        let r = socket2::SockRef::from(&m);
        r.set_multicast_ttl_v4(32).unwrap();
        r.set_multicast_if_v4(&Ipv4Addr::LOCALHOST).unwrap();
        m.set_read_timeout(Some(Duration::from_millis(5))).unwrap();
        // The non-blocking switch is refused, as noted.
        assert!(m.set_nonblocking(true).is_err());

        // Every send buffer came back.
        for s in [0, 3] {
            for _ in 0..depth.send {
                assert!(q.slot(s).is_some());
                assert!(q.push(s, 1, Some(address(&c))));
            }
            assert!(q.slot(s).is_none());
            assert_eq!(q.commit(s), depth.send);
            // As many as c has receive buffers.
            assert_eq!(wait(&mut q, 2, depth.send).len(), depth.send);
        }

        drop((a, b, c, m));
        drop(q);
    }

    /// A datagram that comes while no receive buffer is posted is lost, as
    /// it would not be on an ordinary socket: receive queues must be deep.
    #[test]
    fn datagrams_beyond_the_posted_buffers_are_lost() {
        if !available() {
            return;
        }
        let b = bound();
        let mut q = Queues::new(&[(
            &b,
            Depth {
                receive: 2,
                send: 1,
            },
        )])
        .unwrap();
        let a = UdpSocket::bind("127.0.0.1:0").unwrap();
        for i in 0..6u8 {
            a.send_to(&[i], address(&b)).unwrap();
        }
        std::thread::sleep(Duration::from_millis(20));
        let got: Vec<_> = wait(&mut q, 0, 6).into_iter().map(|g| g.0[0]).collect();
        assert_eq!(got, [0, 1]);
        drop(b);
        drop(q);
    }
}
