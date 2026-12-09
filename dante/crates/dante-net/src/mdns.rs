//! The mDNS socket, and a loop that drives `dante-proto`'s responder and
//! browser with it. Discovery is not on the audio path: this runs on an
//! ordinary thread.

use std::io;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::time::{Duration, Instant};

use dante_proto::dns;
use dante_proto::mdns::{Browser, Destination, Endpoint, Responder, Transmit};
use socket2::{Domain, Protocol, Socket, Type};

/// The IP TTL of every mDNS packet ([std] RFC 6762 §11).
const IP_TTL: u32 = 255;

/// A UDP socket on port 5353, in the mDNS group on one interface.
pub struct MdnsSocket {
    socket: UdpSocket,
    group: SocketAddrV4,
}

impl MdnsSocket {
    /// Binds 0.0.0.0:5353, shared with any other responder on the host, and
    /// joins 224.0.0.251 on the interface with address `interface`, which
    /// also carries what we multicast.
    pub fn bind(interface: Ipv4Addr) -> io::Result<Self> {
        let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
        socket.set_reuse_address(true)?;
        #[cfg(all(unix, not(any(target_os = "solaris", target_os = "illumos"))))]
        socket.set_reuse_port(true)?;
        socket.bind(&SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, dns::PORT).into())?;
        let group = Ipv4Addr::from(dns::GROUP);
        socket.join_multicast_v4(&group, &interface)?;
        socket.set_multicast_if_v4(&interface)?;
        socket.set_multicast_ttl_v4(IP_TTL)?;
        socket.set_ttl(IP_TTL)?;
        socket.set_multicast_loop_v4(true)?;
        Ok(MdnsSocket {
            socket: socket.into(),
            group: SocketAddrV4::new(group, dns::PORT),
        })
    }

    /// A second handle on the same socket, for a receiving thread.
    pub fn try_clone(&self) -> io::Result<Self> {
        Ok(MdnsSocket {
            socket: self.socket.try_clone()?,
            group: self.group,
        })
    }

    /// Sends one datagram.
    pub fn send(&self, transmit: &Transmit) -> io::Result<()> {
        let to = match transmit.to {
            Destination::Multicast => self.group,
            Destination::Unicast(e) => SocketAddrV4::new(Ipv4Addr::from(e.address), e.port),
        };
        self.socket.send_to(&transmit.packet, to).map(|_| ())
    }

    /// Waits up to `timeout` for a datagram. IPv6 senders are ignored.
    pub fn recv(&self, buf: &mut [u8], timeout: Duration) -> io::Result<Option<(usize, Endpoint)>> {
        self.socket
            .set_read_timeout(Some(timeout.max(Duration::from_millis(1))))?;
        match self.socket.recv_from(buf) {
            Ok((n, SocketAddr::V4(from))) => Ok(Some((
                n,
                Endpoint {
                    address: from.ip().octets(),
                    port: from.port(),
                },
            ))),
            Ok(_) => Ok(None),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }
}

/// A responder (optional) and a browser sharing one socket.
pub struct Discovery {
    pub socket: MdnsSocket,
    pub responder: Option<Responder>,
    pub browser: Browser,
    epoch: Instant,
    /// Datagrams that could not be sent.
    pub send_errors: u64,
}

impl Discovery {
    /// Starts the clock at 0 ms and the responder's probing with it. Records
    /// added to the responder before this should use time 0.
    pub fn new(socket: MdnsSocket, mut responder: Option<Responder>, browser: Browser) -> Self {
        if let Some(r) = responder.as_mut() {
            r.start(0);
        }
        Discovery {
            socket,
            responder,
            browser,
            epoch: Instant::now(),
            send_errors: 0,
        }
    }

    /// Milliseconds since [`Discovery::new`]: the clock the state machines
    /// run on.
    pub fn now(&self) -> u64 {
        self.epoch.elapsed().as_millis() as u64
    }

    fn flush(&mut self) {
        let mut out = Vec::new();
        if let Some(r) = self.responder.as_mut() {
            out.extend(core::iter::from_fn(|| r.pop_transmit()));
        }
        out.extend(core::iter::from_fn(|| self.browser.pop_transmit()));
        for transmit in &out {
            if self.socket.send(transmit).is_err() {
                self.send_errors += 1;
            }
        }
    }

    fn next_timeout(&self) -> Option<u64> {
        let responder = self.responder.as_ref().and_then(|r| r.next_timeout());
        let browser = self.browser.next_timeout();
        responder.into_iter().chain(browser).min()
    }

    /// Runs for `duration`: answers, asks, and keeps the cache current.
    pub fn run_for(&mut self, duration: Duration) -> io::Result<()> {
        let end = Instant::now() + duration;
        let mut buf = [0u8; 9000];
        loop {
            let now = self.now();
            if let Some(r) = self.responder.as_mut() {
                r.poll(now);
            }
            self.browser.poll(now);
            self.flush();
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(());
            }
            let wait = self
                .next_timeout()
                .map_or(left, |at| Duration::from_millis(at.saturating_sub(now)))
                .min(left);
            if let Some((n, from)) = self.socket.recv(&mut buf, wait)? {
                let now = self.now();
                if let Some(r) = self.responder.as_mut() {
                    r.handle(now, &buf[..n], from);
                }
                self.browser.handle(now, &buf[..n]);
                self.flush();
            }
        }
    }

    /// Withdraws everything the responder published.
    pub fn shutdown(&mut self) {
        if let Some(r) = self.responder.as_mut() {
            r.shutdown();
        }
        self.flush();
    }
}
