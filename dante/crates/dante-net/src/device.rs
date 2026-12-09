//! A device a controller can see and change: ARC requests answered on 4440,
//! the control address on the cmc port (8800), heartbeats, change notices
//! and answers to status queries sent from 8700, and the device published
//! over mDNS.
//!
//! Not on the audio path: this runs on an ordinary thread. Each socket gets a
//! small receiving thread that hands datagrams to the one thread driving
//! `dante-proto`'s state machines.

use std::collections::VecDeque;
use std::io;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use dante_proto::arc;
use dante_proto::conmon::{self, Group, Link, Monitor};
use dante_proto::control::{Control, Event};
use dante_proto::discovery::{self, TxChannel};
use dante_proto::mdns::{self, Endpoint, Responder};

use socket2::{Domain, Protocol, Socket, Type};

use crate::mdns::MdnsSocket;

/// How long a receiving thread waits before it checks whether to stop.
const RECEIVE_SLICE: Duration = Duration::from_millis(200);
/// The manufacturer and model a device publishes.
const MAKER: &str = "virgil-dante";

/// What a device is and where it listens.
#[derive(Clone, Debug)]
pub struct Config {
    /// The interface's IPv4 address.
    pub interface: Ipv4Addr,
    /// Device name: 1 to 31 letters, digits and hyphens.
    pub name: String,
    /// Transmit channels.
    pub tx: u16,
    /// Receive channels.
    pub rx: u16,
    /// Device id: the interface's MAC followed by two zero bytes, as
    /// released Virgil uses. Dante Controller on the same computer appears
    /// to match it against the local adapters' MACs and refuses the setup
    /// when none matches (`docs/protocol-facts.md`, section 7).
    pub id: [u8; 8],
    /// ARC port (4440).
    pub arc_port: u16,
    /// cmc port (8800).
    pub cmc_port: u16,
    /// Where heartbeats and notices come from, and the control address the
    /// cmc port gives out (8700).
    pub control_port: u16,
    /// The interface the answer to a status query reports: MAC, address,
    /// netmask, link speed. [`Config::new`] fills in the address,
    /// [`Config::with_mac`] the MAC.
    pub link: Link,
    /// Keeps every request received, for [`Device::pop_trace`].
    pub trace: bool,
}

impl Config {
    /// The standard ports, and an id made of `vd`, two zero bytes and the
    /// interface address. Set the id from the interface's MAC with
    /// [`Config::with_mac`] wherever the MAC is known.
    pub fn new(interface: Ipv4Addr, name: &str, tx: u16, rx: u16) -> Self {
        let ip = interface.octets();
        Config {
            interface,
            name: name.into(),
            tx,
            rx,
            id: [b'v', b'd', 0, 0, ip[0], ip[1], ip[2], ip[3]],
            arc_port: arc::PORT,
            cmc_port: conmon::CMC_PORT,
            control_port: conmon::CONTROL_PORT,
            link: Link {
                address: ip,
                ..Link::default()
            },
            trace: false,
        }
    }
}

impl Config {
    /// Sets the id to `mac` followed by two zero bytes, and the MAC the
    /// status answers report.
    pub fn with_mac(mut self, mac: [u8; 6]) -> Self {
        self.id = [mac[0], mac[1], mac[2], mac[3], mac[4], mac[5], 0, 0];
        self.link.mac = mac;
        self
    }
}

/// Counters.
#[derive(Clone, Copy, Debug, Default)]
pub struct Stats {
    /// ARC datagrams received.
    pub arc_in: u64,
    /// ARC answers sent.
    pub arc_out: u64,
    /// cmc datagrams received.
    pub cmc_in: u64,
    /// cmc answers sent.
    pub cmc_out: u64,
    /// Datagrams received on the control port.
    pub control_in: u64,
    /// Status queries among them that the device answers.
    pub status_queries: u64,
    /// Answers to status queries sent.
    pub status_answers: u64,
    /// Heartbeats sent.
    pub heartbeats: u64,
    /// Notices sent.
    pub notices: u64,
    /// mDNS name conflicts.
    pub conflicts: u64,
    /// Datagrams that could not be sent.
    pub send_errors: u64,
}

/// A request the device received, kept when [`Config::trace`] is set.
#[derive(Clone, Debug)]
pub struct Trace {
    /// `"arc"`, `"cmc"`, `"control"` or `"mdns"` (queries only).
    pub socket: &'static str,
    /// Who sent it.
    pub from: SocketAddr,
    /// The datagram.
    pub request: Vec<u8>,
    /// The answer sent to the sender, if one was (never for mDNS, nor for
    /// status queries, whose answers go to 224.0.0.231:8702).
    pub answer: Option<Vec<u8>>,
}

enum Incoming {
    Mdns(Vec<u8>, Endpoint),
    Arc(Vec<u8>, SocketAddr),
    Cmc(Vec<u8>, SocketAddr),
    Control(Vec<u8>, SocketAddr),
}

/// A running device.
pub struct Device {
    /// The ARC state: names, routes, latency.
    pub control: Control,
    /// Counters.
    pub stats: Stats,
    config: Config,
    monitor: Monitor,
    responder: Responder,
    /// Transmit names as last published, to withdraw them after a rename.
    published: Vec<String>,
    published_latency: u32,
    mdns: MdnsSocket,
    arc: UdpSocket,
    cmc: UdpSocket,
    control_socket: UdpSocket,
    incoming: Receiver<Incoming>,
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
    events: VecDeque<Event>,
    traces: VecDeque<Trace>,
    epoch: Instant,
    seed: u64,
}

/// Requests kept for [`Device::pop_trace`] before new ones are dropped.
const MAX_TRACES: usize = 4096;

/// The ports released Virgil moves its control ports to on a computer where
/// other Dante software holds 8800 and 8700 (`docs/protocol-facts.md`,
/// section 3). Ours move there too, in this order, when theirs are taken.
const ALTERNATE_PORTS: core::ops::RangeInclusive<u16> = 24440..=24443;

/// Whether a bind failed because another socket holds the port. Windows
/// says "access denied" when a service of another user holds it.
fn port_taken(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::AddrInUse | io::ErrorKind::PermissionDenied
    )
}

/// Binds `address:port`, never shared: on Windows, sharing would let us bind
/// beside a running Virgil or Dante Controller's own services.
fn udp(what: &str, address: Ipv4Addr, port: u16) -> io::Result<UdpSocket> {
    let bind = || -> io::Result<UdpSocket> {
        let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
        socket.bind(&SocketAddrV4::new(address, port).into())?;
        let socket: UdpSocket = socket.into();
        socket.set_read_timeout(Some(RECEIVE_SLICE))?;
        Ok(socket)
    };
    bind().map_err(|e| {
        let hint = if port_taken(&e) {
            " Another program holds it: quit Virgil, Dante Virtual Soundcard or another Dante device on this computer."
        } else {
            ""
        };
        io::Error::new(e.kind(), format!("{what} port {port} on {address}: {e}.{hint}"))
    })
}

/// Binds `*port`, or when another program holds it, the first free port of
/// [`ALTERNATE_PORTS`], and sets `*port` to the one bound.
fn udp_or_alternate(what: &str, address: Ipv4Addr, port: &mut u16) -> io::Result<UdpSocket> {
    match udp(what, address, *port) {
        Err(e) if port_taken(&e) => {
            for alternate in ALTERNATE_PORTS {
                if let Ok(socket) = udp(what, address, alternate) {
                    *port = alternate;
                    return Ok(socket);
                }
            }
            Err(e)
        }
        bound => bound,
    }
}

fn timed_out(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    )
}

/// Forwards what `socket` receives to `to` until `stop` is set or the
/// device is gone.
fn forward(
    socket: UdpSocket,
    to: Sender<Incoming>,
    stop: Arc<AtomicBool>,
    wrap: fn(Vec<u8>, SocketAddr) -> Incoming,
) -> JoinHandle<()> {
    std::thread::spawn(move || {
        let mut buf = vec![0u8; 9000];
        while !stop.load(Ordering::Relaxed) {
            match socket.recv_from(&mut buf) {
                Ok((n, from)) => {
                    if to.send(wrap(buf[..n].to_vec(), from)).is_err() {
                        return;
                    }
                }
                Err(e) if timed_out(&e) => {}
                // Windows reports an ICMP port unreachable for an earlier
                // send as an error on the next receive; keep going.
                Err(_) => std::thread::sleep(Duration::from_millis(10)),
            }
        }
    })
}

/// The discovery record of `control`'s current state.
fn record<'a>(
    config: &Config,
    control: &'a Control,
    channels: &'a [TxChannel<'a>],
) -> discovery::Device<'a> {
    let mut device = discovery::Device::new(control.name(), control.id(), MAKER, MAKER, channels);
    device.arc_port = config.arc_port;
    device.cmc_port = config.cmc_port;
    device.latency_ns = control.latency_ns();
    device
}

fn chan_label(channel: &str, device: &str) -> String {
    format!("{channel}@{device}")
}

impl Device {
    /// Binds every socket, publishes the device and starts the heartbeat.
    pub fn start(config: Config) -> io::Result<Self> {
        let invalid = |what: String| io::Error::new(io::ErrorKind::InvalidInput, what);
        let control = Control::new(&config.name, config.id, config.tx, config.rx)
            .map_err(|_| invalid(format!("bad device name {:?}", config.name)))?;
        let mut config = config;
        let mdns = MdnsSocket::bind(config.interface).map_err(|e| {
            io::Error::new(
                e.kind(),
                format!("mDNS port 5353 on {}: {e}", config.interface),
            )
        })?;
        let arc = udp("ARC", config.interface, config.arc_port)?;
        // Dante Controller's monitoring service holds 8800 and 8700 on its
        // own computer. Our cmc port is published in its SRV record and our
        // control port in the 0x1001 answer, so other ones will do. Sharing
        // 8700 with that service instead made Dante Controller ignore us.
        let cmc = udp_or_alternate("cmc", config.interface, &mut config.cmc_port)?;
        let control_socket =
            udp_or_alternate("control", config.interface, &mut config.control_port)?;
        socket2::SockRef::from(&control_socket).set_multicast_if_v4(&config.interface)?;

        let (to, incoming) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let mut threads = Vec::new();
        let mdns_rx = mdns.try_clone()?;
        let (mdns_to, mdns_stop) = (to.clone(), stop.clone());
        threads.push(std::thread::spawn(move || {
            let mut buf = vec![0u8; 9000];
            while !mdns_stop.load(Ordering::Relaxed) {
                match mdns_rx.recv(&mut buf, RECEIVE_SLICE) {
                    Ok(Some((n, from))) => {
                        if mdns_to
                            .send(Incoming::Mdns(buf[..n].to_vec(), from))
                            .is_err()
                        {
                            return;
                        }
                    }
                    Ok(None) => {}
                    Err(_) => std::thread::sleep(Duration::from_millis(10)),
                }
            }
        }));
        threads.push(forward(
            arc.try_clone()?,
            to.clone(),
            stop.clone(),
            Incoming::Arc,
        ));
        threads.push(forward(
            cmc.try_clone()?,
            to.clone(),
            stop.clone(),
            Incoming::Cmc,
        ));
        threads.push(forward(
            control_socket.try_clone()?,
            to,
            stop.clone(),
            Incoming::Control,
        ));

        let seed = u64::from(u32::from(config.interface)) ^ u64::from(std::process::id());
        let responder = Responder::new(control.name(), config.interface.octets(), seed)
            .map_err(|e| invalid(format!("mDNS name: {e}")))?;
        let mut monitor = Monitor::new(config.id, 0);
        monitor.set_link(config.link);
        let mut device = Device {
            monitor,
            published: Vec::new(),
            published_latency: control.latency_ns(),
            control,
            stats: Stats::default(),
            config,
            responder,
            mdns,
            arc,
            cmc,
            control_socket,
            incoming,
            stop,
            threads,
            events: VecDeque::new(),
            traces: VecDeque::new(),
            epoch: Instant::now(),
            seed,
        };
        device.publish(0)?;
        Ok(device)
    }

    /// Milliseconds since [`Device::start`].
    pub fn now(&self) -> u64 {
        self.epoch.elapsed().as_millis() as u64
    }

    /// The configuration it started with.
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// The next change a controller made, for logging.
    pub fn pop_event(&mut self) -> Option<Event> {
        self.events.pop_front()
    }

    /// The next request received, when [`Config::trace`] is set.
    pub fn pop_trace(&mut self) -> Option<Trace> {
        self.traces.pop_front()
    }

    fn trace(
        &mut self,
        socket: &'static str,
        from: SocketAddr,
        request: &[u8],
        answer: Option<&[u8]>,
    ) {
        if self.config.trace && self.traces.len() < MAX_TRACES {
            self.traces.push_back(Trace {
                socket,
                from,
                request: request.to_vec(),
                answer: answer.map(<[u8]>::to_vec),
            });
        }
    }

    /// Publishes everything with a fresh responder (at start and after the
    /// device was renamed: every record's name changes).
    fn publish(&mut self, now: u64) -> io::Result<()> {
        let fail =
            |e: dante_proto::Error| io::Error::new(io::ErrorKind::InvalidData, e.to_string());
        let mut responder = Responder::new(
            self.control.name(),
            self.config.interface.octets(),
            self.seed ^ now,
        )
        .map_err(fail)?;
        let channels = self.control.tx_channels();
        record(&self.config, &self.control, &channels)
            .publish(&mut responder, now)
            .map_err(fail)?;
        responder.start(now);
        self.responder.shutdown();
        self.flush();
        self.responder = responder;
        self.published = self.control.tx().iter().map(|t| t.name.clone()).collect();
        self.published_latency = self.control.latency_ns();
        Ok(())
    }

    /// Withdraws and republishes transmit channel `n`'s renamed instance, or
    /// with `all` both of its instances (their TXT changed).
    fn republish_channel(&mut self, n: u16, all: bool, now: u64) {
        let i = usize::from(n) - 1;
        let Some(slot) = self.control.tx().get(i) else {
            return;
        };
        let device = self.control.name().to_owned();
        let old = std::mem::replace(&mut self.published[i], slot.name.clone());
        let default = slot.default_name.clone();
        let new = slot.name.clone();
        if all {
            let _ = self
                .responder
                .remove_service(&chan_label(&default, &device), &discovery::CHAN);
        }
        if old != default {
            let _ = self
                .responder
                .remove_service(&chan_label(&old, &device), &discovery::CHAN);
        }
        let channels = self.control.tx_channels();
        let record = record(&self.config, &self.control, &channels);
        let mut add = |name: &str, default: bool| {
            if let Ok(txt) = record.chan_txt(n, default) {
                let _ = self.responder.add_service(
                    &chan_label(name, &device),
                    &discovery::CHAN,
                    record.dbc_port,
                    &txt,
                    now,
                );
            }
        };
        if all {
            add(&default, true);
        }
        if new != default {
            add(&new, false);
        }
    }

    /// Acts on what the last request changed.
    fn on_events(&mut self, now: u64) -> io::Result<()> {
        let mut rename = false;
        while let Some(event) = self.control.pop_event() {
            self.monitor.on_event(event);
            match event {
                Event::DeviceName => rename = true,
                Event::TxName(n) if !rename => self.republish_channel(n, false, now),
                _ => {}
            }
            self.events.push_back(event);
        }
        if rename {
            self.publish(now)?;
        } else if self.control.latency_ns() != self.published_latency {
            self.published_latency = self.control.latency_ns();
            for n in 1..=self.control.tx().len() as u16 {
                self.republish_channel(n, true, now);
            }
        }
        Ok(())
    }

    fn send(socket: &UdpSocket, packet: &[u8], to: SocketAddr, errors: &mut u64) -> bool {
        let sent = socket.send_to(packet, to).is_ok();
        if !sent {
            *errors += 1;
        }
        sent
    }

    fn flush(&mut self) {
        while let Some(transmit) = self.responder.pop_transmit() {
            if self.mdns.send(&transmit).is_err() {
                self.stats.send_errors += 1;
            }
        }
        while let Some(event) = self.responder.pop_event() {
            let mdns::Event::Conflict(_) = event;
            self.stats.conflicts += 1;
        }
        while let Some((group, packet)) = self.monitor.pop_transmit() {
            let (address, port, count) = match group {
                Group::Heartbeat => (
                    conmon::HEARTBEAT_GROUP,
                    conmon::HEARTBEAT_PORT,
                    &mut self.stats.heartbeats,
                ),
                Group::Notice => (
                    conmon::NOTICE_GROUP,
                    conmon::NOTICE_PORT,
                    &mut self.stats.notices,
                ),
                Group::Status => (
                    conmon::NOTICE_GROUP,
                    conmon::NOTICE_PORT,
                    &mut self.stats.status_answers,
                ),
            };
            let to = SocketAddr::from((address, port));
            if Self::send(
                &self.control_socket,
                &packet,
                to,
                &mut self.stats.send_errors,
            ) {
                *count += 1;
            }
        }
    }

    fn handle(&mut self, incoming: Incoming, now: u64) -> io::Result<()> {
        let mut out = [0u8; arc::MAX_PACKET];
        match incoming {
            Incoming::Mdns(packet, from) => {
                self.responder.handle(now, &packet, from);
                let query =
                    dante_proto::dns::Message::parse(&packet).is_ok_and(|m| !m.is_response());
                if query {
                    let address = SocketAddr::from((from.address, from.port));
                    self.trace("mdns", address, &packet, None);
                }
            }
            Incoming::Arc(packet, from) => {
                self.stats.arc_in += 1;
                let answer = self.control.answer(&packet, &mut out);
                if let Some(n) = answer {
                    if Self::send(&self.arc, &out[..n], from, &mut self.stats.send_errors) {
                        self.stats.arc_out += 1;
                    }
                }
                self.trace("arc", from, &packet, answer.map(|n| &out[..n]));
                self.on_events(now)?;
            }
            Incoming::Cmc(packet, from) => {
                self.stats.cmc_in += 1;
                let answer = conmon::answer_monitoring(
                    &packet,
                    self.config.id,
                    0,
                    self.config.interface.octets(),
                    self.config.control_port,
                    &mut out,
                );
                if let Some(n) = answer {
                    if Self::send(&self.cmc, &out[..n], from, &mut self.stats.send_errors) {
                        self.stats.cmc_out += 1;
                    }
                }
                self.trace("cmc", from, &packet, answer.map(|n| &out[..n]));
            }
            Incoming::Control(packet, from) => {
                self.stats.control_in += 1;
                let query = conmon::parse_query(&packet);
                if query.is_some_and(|q| self.monitor.on_query(now, q)) {
                    self.stats.status_queries += 1;
                }
                self.trace("control", from, &packet, None);
            }
        }
        self.flush();
        Ok(())
    }

    /// Runs for `duration`, or until `stop` is set.
    pub fn run_for(&mut self, duration: Duration, stop: Option<&AtomicBool>) -> io::Result<()> {
        let end = Instant::now() + duration;
        loop {
            let now = self.now();
            self.responder.poll(now);
            self.monitor.poll(now, &self.control);
            self.flush();
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() || stop.is_some_and(|s| s.load(Ordering::Relaxed)) {
                return Ok(());
            }
            let next = [self.responder.next_timeout(), self.monitor.next_timeout()]
                .into_iter()
                .flatten()
                .min();
            let wait = next
                .map_or(left, |at| Duration::from_millis(at.saturating_sub(now)))
                .min(left)
                .min(RECEIVE_SLICE);
            match self.incoming.recv_timeout(wait) {
                Ok(incoming) => {
                    let now = self.now();
                    self.handle(incoming, now)?;
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(io::Error::new(
                        io::ErrorKind::BrokenPipe,
                        "receivers stopped",
                    ))
                }
            }
        }
    }

    /// Withdraws the device from mDNS, stops the heartbeat and the threads.
    pub fn shutdown(mut self) {
        self.close();
    }

    fn close(&mut self) {
        self.responder.shutdown();
        self.monitor.stop();
        self.flush();
        self.stop.store(true, Ordering::Relaxed);
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        self.close();
    }
}
