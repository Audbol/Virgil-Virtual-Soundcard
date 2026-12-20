//! A device a controller can see and change: ARC requests answered on 4440,
//! the control address on the cmc port (8800), heartbeats, change notices
//! and answers to status queries sent from 8700, and the device published
//! over mDNS. It also sets up audio flows on 4455: it answers other
//! devices' flow requests for its transmit channels, asks transmitters for
//! the channels its receive channels are routed to (found over mDNS), sends
//! receivers' keepalives and hands the flows to the audio thread
//! ([`crate::audio`]).
//!
//! Not on the audio path: this runs on an ordinary thread. Each socket gets a
//! small receiving thread that hands datagrams to the one thread driving
//! `dante-proto`'s state machines.

use std::collections::VecDeque;
use std::io;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use dante_proto::arc;
use dante_proto::conmon::{self, ClockState, ClockStatus, Group, Link, Monitor, Statistics};
use dante_proto::control::{
    Control, Event, LatencyLimits, MulticastFlow, ReceivedFlow, MULTICAST_PORT,
};
use dante_proto::discovery::{self, BundInfo, Bundle, ChanInfo, TxChannel};
use dante_proto::dns;
use dante_proto::flow;
use dante_proto::mdns::{self, Browser, Endpoint, Responder};
use dante_proto::media::{self, Encoding};
use dante_proto::ptp::{self, Follower, Lead, PortId};
use dante_proto::receive::{self, Location, Multicast};
use dante_proto::transmit::{self, Transmitter};

use socket2::{Domain, Protocol, Socket, Type};

use crate::audio::{self, Audio, Plan, Ring, RxFlow, TxFlow};
use crate::clock::MediaClock;
use crate::mdns::MdnsSocket;
use crate::sys;

/// How long a receiving thread waits before it checks whether to stop.
const RECEIVE_SLICE: Duration = Duration::from_millis(200);
/// The manufacturer and model a device publishes.
const MAKER: &str = "virgil-dante";
/// How often a receiver sends keepalives, ms: released Virgil sends one
/// every 250 ms (`docs/protocol-facts.md` section 5).
const KEEPALIVE_INTERVAL: u64 = 250;
/// Most receive flows, hence receive sockets.
const MAX_RX_FLOWS: u16 = 64;
/// Multicast groups the device can receive from at once, one socket each.
const MAX_RX_GROUPS: u16 = 16;

/// How the audio runs.
#[derive(Clone, Debug)]
pub struct AudioSettings {
    /// Sample rate, Hz (48 000; what the device publishes).
    pub sample_rate: u32,
    /// Wake-up period of the audio thread, ns.
    pub tick_ns: i64,
    /// Frame `f` of the transmit ring goes out at media time `f` + this.
    /// The default, 0, sends a packet once its last frame's time has come,
    /// as an AVIO does: no packet reaches a receiver before its media time.
    /// An AVIO counts a packet that comes early as its latency setting plus
    /// how early it was, so Dante Controller shows such a flow's latency
    /// over the setting, red (`docs/protocol-facts.md` section 7, runs 6
    /// and 7). Negative values send ahead (released Virgil sends 1.3 to
    /// 1.5 ms ahead); then whoever fills the transmit ring must stay that
    /// far ahead of the media clock.
    pub send_delay_ns: i64,
    /// Frames in each ring (rounded up to a power of two).
    pub ring_frames: usize,
    /// Frames per packet at 44.1 and 48 kHz, twice that at 88.2 and 96
    /// kHz: what the chan TXT advertises and what is asked of transmitters
    /// that advertise none. 16, as the AVIO (released Virgil: 32 at every
    /// rate; `docs/protocol-facts.md` section 4).
    pub frames_per_packet: u16,
    /// Channels per flow asked of transmitters (released Virgil asks 8).
    pub flow_slots: u16,
    /// Most flows other devices may take from this one, unicast and
    /// multicast together: their numbers are 1 to this. 64, the count our
    /// 0x1000 answer reports as released Virgil's does; Dante Controller
    /// numbers a new multicast flow from the top of it
    /// (`docs/protocol-facts.md` section 3) [vcap].
    pub max_tx_flows: u16,
    /// Media time: PTP time once the device's follower (or the caller)
    /// publishes an estimate, TAI before.
    pub clock: Arc<MediaClock>,
    /// `SCHED_FIFO` priority for the audio thread, if allowed.
    pub realtime: Option<i32>,
    /// The transmit ring's frame `f` goes out stamped `f` + this many
    /// frames; 0 when the ring is indexed by the stamps. Virgil's rings are
    /// stamped its transmit latency ahead (`docs/protocol-facts.md`
    /// section 5, "Virgil's rings").
    pub tx_ring_offset: u64,
    /// A received frame stamped `w` goes into the receive ring at `w` +
    /// this many frames; 0 when the ring is indexed by the stamps (Virgil:
    /// its receive latency).
    pub rx_ring_offset: u64,
    /// Whether, instead of `rx_ring_offset`, the offset is the receive
    /// latency in frames, moved when a controller changes the latency:
    /// Virgil's rings, where a frame stamped `w` is played at `w` + the
    /// receive latency (`docs/protocol-facts.md` section 5).
    pub rx_ring_follows_latency: bool,
    /// The transmit ring to use instead of one of the device's own: the
    /// caller's memory ([`Ring::from_raw`]). It must have `tx` channels.
    pub tx_ring: Option<Arc<Ring>>,
    /// The receive ring to use instead of one of the device's own, with
    /// `rx` channels.
    pub rx_ring: Option<Arc<Ring>>,
    /// Windows: media through registered I/O (RIO, [`crate::rio`]) where
    /// the system has it, which takes a fifth less processor time than
    /// ordinary sockets and adds no latency (`docs/progress.md`, "RIO
    /// prototype on Windows"). Ignored elsewhere.
    pub registered_io: bool,
    /// Windows: how long before each wake-up the audio thread waits busy
    /// instead of sleeping, ns ([`crate::audio::Config::spin_ns`]); 0, none,
    /// by default (`docs/progress.md`, M11 "Steadier timing on Windows").
    pub spin_ns: i64,
}

impl Default for AudioSettings {
    fn default() -> Self {
        AudioSettings {
            sample_rate: 48_000,
            tick_ns: 1_000_000,
            send_delay_ns: 0,
            ring_frames: 16_384,
            frames_per_packet: 16,
            flow_slots: 8,
            max_tx_flows: 64,
            clock: Arc::new(MediaClock::new()),
            realtime: Some(60),
            tx_ring: None,
            rx_ring: None,
            tx_ring_offset: 0,
            rx_ring_offset: 0,
            rx_ring_follows_latency: false,
            registered_io: true,
            spin_ns: 0,
        }
    }
}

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
    /// Flow-control port (4455).
    pub flow_port: u16,
    /// Audio.
    pub audio: AudioSettings,
    /// Keeps every request received, for [`Device::pop_trace`].
    pub trace: bool,
    /// Follows the PTP leader on the network and publishes its time to
    /// [`AudioSettings::clock`] (`docs/protocol-facts.md` section 6). Turn
    /// it off when the caller publishes the clock itself.
    pub ptp: bool,
    /// Also leads the PTP domain, as released Virgil leads
    /// (`docs/protocol-facts.md` section 6), when no better leader (any
    /// AVIO) has been heard for [`PTP_LISTEN`]: our media clock's time goes
    /// out four times a second and Delay_Req are answered. With `ptp` only.
    pub ptp_lead: bool,
    /// Sends and takes in no audio until the clock is locked to a leader or
    /// leads, as a Dante device mutes (`docs/protocol-facts.md` section 6,
    /// "Muting until locked"); [`Device::muted`] says whether it is muted.
    /// The clock is our follower's with `ptp`, else the caller's
    /// ([`Device::set_clock_leader`]).
    pub mute_until_locked: bool,
    /// Preferred Leader, as a controller last set it (Dante Controller's
    /// Clock Status): the clock answer says so, and with `ptp_lead` our
    /// Syncs say grandmasterPreferred, which wins before stratum. A tick or
    /// untick comes out of [`Device::pop_event`] as
    /// [`Event::PreferredLeader`]; keep it across restarts here.
    pub preferred_leader: bool,
    /// Latency asked of the receivers of our flows, ns (Dante Controller
    /// may change it).
    pub tx_latency_ns: u32,
    /// Our receive latency, ns.
    pub rx_latency_ns: u32,
    /// The latencies a controller may set; `None`: any.
    pub latency_limits: Option<LatencyLimits>,
    /// What the make-and-model answer says: names and our version.
    pub identity: conmon::Identity,
    /// Offers every rate in [`conmon::SAMPLE_RATES`] in Device Config's
    /// sample-rate menu: a rate chosen there comes out of
    /// [`Device::pop_event`] as [`Event::SampleRate`] for the caller to
    /// restart the device at. Otherwise the menu shows the current rate,
    /// fixed.
    pub rate_settable: bool,
    /// Transmit channel names to start with, from channel 1; an empty or
    /// missing one keeps the default (`01`, `02`, ...).
    pub tx_names: Vec<String>,
    /// Receive channel names to start with, likewise.
    pub rx_names: Vec<String>,
}

/// Ethernet (14), IPv4 (20) and UDP (8) headers around a datagram's payload.
const ETHERNET_UDP_HEADERS: u64 = 42;

/// How long a device that may lead listens for a better leader first, and
/// how long a leader it follows may stay silent: the follower's timeout.
pub const PTP_LISTEN: Duration = Duration::from_secs(3);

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
            flow_port: flow::PORT,
            audio: AudioSettings::default(),
            trace: false,
            ptp: true,
            ptp_lead: false,
            mute_until_locked: false,
            preferred_leader: false,
            tx_latency_ns: 4_000_000,
            rx_latency_ns: 4_000_000,
            latency_limits: None,
            identity: conmon::Identity::virgil_dante("virgil-dante"),
            rate_settable: false,
            tx_names: Vec::new(),
            rx_names: Vec::new(),
        }
    }
}

impl Config {
    /// Sets the id to `mac` followed by `0001`, and the MAC the status
    /// answers report. Not `0000`: Dante's monitoring service on the same
    /// computer uses the MAC + `0000` itself and never reads a device with
    /// its own id (`docs/protocol-facts.md`, "Identity").
    pub fn with_mac(mut self, mac: [u8; 6]) -> Self {
        self.id = [mac[0], mac[1], mac[2], mac[3], mac[4], mac[5], 0, 1];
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
    /// Settings among them (a sample rate or encoding from Device Config).
    pub settings: u64,
    /// Answers to status queries sent.
    pub status_answers: u64,
    /// Heartbeats sent.
    pub heartbeats: u64,
    /// Notices sent.
    pub notices: u64,
    /// Flow requests other devices sent us.
    pub flow_requests_in: u64,
    /// Answers to them.
    pub flow_answers: u64,
    /// Flow requests we sent.
    pub flow_requests_out: u64,
    /// Replies to ours.
    pub flow_replies: u64,
    /// Keepalives sent for flows we receive.
    pub keepalives_sent: u64,
    /// Keepalives heard for flows we send.
    pub keepalives_heard: u64,
    /// mDNS name conflicts.
    pub conflicts: u64,
    /// Datagrams that could not be sent.
    pub send_errors: u64,
    /// Multicast groups that could not be joined.
    pub join_errors: u64,
}

/// A request the device received, kept when [`Config::trace`] is set.
#[derive(Clone, Debug)]
pub struct Trace {
    /// `"arc"`, `"cmc"`, `"control"`, `"flow"` or `"mdns"` (queries only).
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
    Flow(Vec<u8>, SocketAddr),
    Media(Vec<u8>, SocketAddr),
    /// A PTP message and the monotonic time it arrived.
    Ptp(Vec<u8>, i64),
}

/// The PTP follower and the socket its Delay_Req go out on.
struct Ptp {
    follower: Follower,
    /// Sends Sync and Delay_Req (UDP 319).
    socket: UdpSocket,
    /// Sends Follow_Up and Delay_Resp (UDP 320), as released Virgil does.
    general: UdpSocket,
    lead: Option<Lead>,
}

impl Ptp {
    /// Whether we lead now: we may, we have started, and no better leader
    /// is being followed.
    fn leading(&self) -> bool {
        self.follower.leader().is_none() && self.lead.as_ref().is_some_and(|l| l.stats().syncs > 0)
    }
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
    /// Multicast flows as last published (bund instances, group claims).
    published_bundles: Vec<MulticastFlow>,
    /// New multicast flows whose `b.<flow>` keys wait for their bund
    /// instance's first announcement.
    held_bundles: Vec<u16>,
    /// Multicast flows whose group another device claimed: they move to
    /// another group.
    group_conflicts: Vec<u16>,
    /// Groups a transmitter gave up (its address, the group) while we
    /// received from them: their channels go unicast at once rather than a
    /// second later, when the transmitter's chan records lose the flow
    /// (`docs/protocol-facts.md` section 2). Kept while a routed channel's
    /// records still point at the group.
    released_groups: Vec<([u8; 4], [u8; 4])>,
    mdns: MdnsSocket,
    arc: UdpSocket,
    cmc: UdpSocket,
    control_socket: UdpSocket,
    flow_socket: UdpSocket,
    transmitter: Transmitter,
    receiver: receive::Receiver,
    browser: Browser,
    audio: Audio,
    /// Clones of the receive sockets, to send keepalives from; none with
    /// RIO, whose sockets cannot be cloned: the audio thread sends them.
    rx_sockets: Vec<UdpSocket>,
    /// With RIO, how many keepalives the audio thread had taken from each
    /// transmit socket at the last look, and had sent.
    rio_heard: Option<(Vec<u64>, u64)>,
    rx_ports: Vec<u16>,
    /// Clones of the sockets multicast flows are received on, after the
    /// unicast ones in the audio thread's pool, and the group each has
    /// joined.
    group_sockets: Vec<(UdpSocket, Option<Ipv4Addr>)>,
    /// The transmit socket multicast flows are sent from.
    multicast_socket: usize,
    tx_ring: Arc<Ring>,
    rx_ring: Arc<Ring>,
    next_keepalive: u64,
    incoming: Receiver<Incoming>,
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
    events: VecDeque<Event>,
    traces: VecDeque<Trace>,
    ptp: Option<Ptp>,
    ptp_error: Option<String>,
    /// The PTP leader the caller follows when it runs PTP itself, and
    /// whether its clock has locked to it ([`Device::set_clock_leader`]).
    external_leader: Option<[u8; 6]>,
    external_locked: bool,
    /// [`Device::muted`].
    muted: bool,
    /// When the traffic was last counted ([`Device::now`] ms) and the
    /// Ethernet bytes of the media packets sent and received so far then.
    traffic: Option<(u64, u64, u64)>,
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

/// A socket multicast flows are received on: `port` on every address,
/// shared with the device's other such sockets (SO_REUSEADDR), each taking
/// only the group it joins (on Linux IP_MULTICAST_ALL off; Windows and the
/// BSDs deliver by membership).
fn group_receiver(port: u16) -> io::Result<UdpSocket> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_reuse_address(true)?;
    #[cfg(any(target_os = "macos", target_os = "freebsd"))]
    socket.set_reuse_port(true)?;
    #[cfg(target_os = "linux")]
    socket.set_multicast_all_v4(false)?;
    socket.bind(&SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port).into())?;
    let socket: UdpSocket = socket.into();
    socket.set_read_timeout(Some(RECEIVE_SLICE))?;
    Ok(socket)
}

/// Whether the device's media goes through RIO.
fn registered_io(settings: &AudioSettings) -> bool {
    #[cfg(windows)]
    return settings.registered_io && crate::rio::available();
    #[cfg(not(windows))]
    {
        let _ = settings;
        false
    }
}

/// A media socket on `interface`, any port; with `registered`, one for
/// RIO.
fn media_udp(what: &str, interface: Ipv4Addr, registered: bool) -> io::Result<UdpSocket> {
    #[cfg(windows)]
    if registered {
        let socket = crate::rio::socket()
            .and_then(|s| {
                s.bind(&SocketAddrV4::new(interface, 0).into())?;
                Ok(s)
            })
            .map_err(|e| io::Error::new(e.kind(), format!("{what} port on {interface}: {e}")))?;
        return Ok(socket.into());
    }
    let _ = registered;
    udp(what, interface, 0)
}

/// The socket multicast flows are sent from: on `interface`, IP TTL 32 and
/// DSCP 46 as the AVIO's multicast audio (`docs/protocol-facts.md`
/// section 5). Windows sets DSCP only by QoS policy and may ignore it.
fn multicast_sender(interface: Ipv4Addr, registered: bool) -> io::Result<UdpSocket> {
    let socket = media_udp("multicast media", interface, registered)?;
    let s = socket2::SockRef::from(&socket);
    s.set_multicast_if_v4(&interface)?;
    s.set_multicast_ttl_v4(32)?;
    let _ = s.set_tos(46 << 2);
    Ok(socket)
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

/// The two PTP sockets, event (319) and general (320): shared with any
/// other PTP program on this computer, joined to 224.0.1.129 on
/// `interface`.
fn ptp_sockets(interface: Ipv4Addr) -> io::Result<(UdpSocket, UdpSocket)> {
    let bind = |port: u16| -> io::Result<UdpSocket> {
        let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
        socket.set_reuse_address(true)?;
        #[cfg(all(unix, not(any(target_os = "solaris", target_os = "illumos"))))]
        socket.set_reuse_port(true)?;
        socket.bind(&SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port).into())?;
        socket.join_multicast_v4(&Ipv4Addr::from(ptp::ADDRESS), &interface)?;
        socket.set_multicast_if_v4(&interface)?;
        let socket: UdpSocket = socket.into();
        socket.set_read_timeout(Some(RECEIVE_SLICE))?;
        Ok(socket)
    };
    Ok((bind(ptp::EVENT_PORT)?, bind(ptp::GENERAL_PORT)?))
}

/// Our PTP uuid: the MAC, or "vd" and the address when it is not known.
fn ptp_uuid(config: &Config) -> [u8; 6] {
    if config.link.mac != [0; 6] {
        return config.link.mac;
    }
    let ip = config.interface.octets();
    [b'v', b'd', ip[0], ip[1], ip[2], ip[3]]
}

/// Forwards PTP messages with the monotonic time each arrived, taken as
/// soon as the receive returns.
fn ptp_in(socket: UdpSocket, to: Sender<Incoming>, stop: Arc<AtomicBool>) -> JoinHandle<()> {
    std::thread::spawn(move || {
        let mut buf = [0u8; 512];
        while !stop.load(Ordering::Relaxed) {
            match socket.recv_from(&mut buf) {
                Ok((n, _)) => {
                    let at = sys::mono_ns();
                    if to.send(Incoming::Ptp(buf[..n].to_vec(), at)).is_err() {
                        return;
                    }
                }
                Err(e) if timed_out(&e) => {}
                Err(_) => std::thread::sleep(Duration::from_millis(10)),
            }
        }
    })
}

/// Hands on what comes back to the transmit sockets (receivers'
/// keepalives). One thread looks at every socket each 50 ms rather than a
/// thread per socket; keepalives come every 250 ms.
fn keepalives_in(
    sockets: Vec<UdpSocket>,
    to: Sender<Incoming>,
    stop: Arc<AtomicBool>,
) -> io::Result<JoinHandle<()>> {
    for socket in &sockets {
        socket.set_nonblocking(true)?;
    }
    Ok(std::thread::spawn(move || {
        let mut buf = vec![0u8; 2048];
        while !stop.load(Ordering::Relaxed) {
            for socket in &sockets {
                // Windows reports an ICMP error for an earlier send as an
                // error here; the next datagram is still there.
                for _ in 0..64 {
                    match socket.recv_from(&mut buf) {
                        Ok((n, from)) => {
                            if to.send(Incoming::Media(buf[..n].to_vec(), from)).is_err() {
                                return;
                            }
                        }
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                        Err(_) => {}
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }))
}

/// The discovery record of `control`'s current state.
fn record<'a>(
    config: &Config,
    control: &'a Control,
    channels: &'a [TxChannel<'a>],
    bundles: &'a [Bundle<'a>],
) -> discovery::Device<'a> {
    let mut device = discovery::Device::new(control.name(), control.id(), MAKER, MAKER, channels);
    device.arc_port = config.arc_port;
    device.cmc_port = config.cmc_port;
    // The dbc SRV port, where subscribers send flow requests.
    device.dbc_port = config.flow_port;
    // The chan and bund TXT `rate` and the chan TXT `fpp`.
    device.rate = config.audio.sample_rate;
    device.fpp = discovery::Fpp {
        default: frames_per_packet(&config.audio),
        min: Some(2),
        max: None,
    };
    device.latency_ns = control.latency_ns();
    device.bundles = bundles;
    device
}

/// [`AudioSettings::frames_per_packet`] at the settings' rate.
fn frames_per_packet(settings: &AudioSettings) -> u16 {
    let fpp = settings.frames_per_packet.max(1);
    if settings.sample_rate > 48_000 {
        fpp.saturating_mul(2)
    } else {
        fpp
    }
}

/// The multicast flows `flows` as discovery publishes them.
fn bundles(flows: &[MulticastFlow]) -> Vec<Bundle<'_>> {
    flows
        .iter()
        .map(|f| Bundle {
            flow: f.flow,
            channels: &f.channels,
            group: f.group,
            port: f.port,
            frames_per_packet: f.frames_per_packet,
        })
        .collect()
}

/// Where received frames go in the receive ring, given the receive
/// latency (see [`AudioSettings::rx_ring_follows_latency`]), rounded to the
/// nearest frame as Virgil rounds.
fn rx_ring_offset(settings: &AudioSettings, rx_latency_ns: u32) -> u64 {
    if settings.rx_ring_follows_latency {
        (u64::from(rx_latency_ns) * u64::from(settings.sample_rate) + 500_000_000) / 1_000_000_000
    } else {
        settings.rx_ring_offset
    }
}

fn chan_label(channel: &str, device: &str) -> String {
    format!("{channel}@{device}")
}

impl Device {
    /// Binds every socket, publishes the device and starts the heartbeat.
    pub fn start(config: Config) -> io::Result<Self> {
        let invalid = |what: String| io::Error::new(io::ErrorKind::InvalidInput, what);
        let mut control = Control::new(&config.name, config.id, config.tx, config.rx)
            .map_err(|_| invalid(format!("bad device name {:?}", config.name)))?;
        let rate = config.audio.sample_rate;
        if !matches!(rate, 44_100 | 48_000 | 88_200 | 96_000) {
            return Err(invalid(format!(
                "sample rate {rate} Hz: 44100, 48000, 88200 or 96000"
            )));
        }
        // What controllers read in the channel pages.
        control.format.sample_rate = rate;
        for (n, name) in (1..).zip(&config.tx_names) {
            if !name.is_empty() && control.set_tx_name(n, name).is_err() {
                return Err(invalid(format!(
                    "bad name {name:?} for transmit channel {n}"
                )));
            }
        }
        for (n, name) in (1..).zip(&config.rx_names) {
            if !name.is_empty() && control.set_rx_name(n, name).is_err() {
                return Err(invalid(format!(
                    "bad name {name:?} for receive channel {n}"
                )));
            }
        }
        control.set_latency_ns(config.tx_latency_ns);
        if config.rx_latency_ns != 0 {
            control.rx_latency_ns = config.rx_latency_ns;
        }
        control.latency_limits = config.latency_limits;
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
        let flow_socket = udp("flow control", config.interface, config.flow_port)?;
        // Every flow gets a socket of its own each way: receivers tell flows
        // apart by their source port and send keepalives back to it
        // (`docs/protocol-facts.md` section 5). Transmit flow k uses
        // socket k - 1.
        let rio = registered_io(&config.audio);
        let mut tx_sockets = (0..config.audio.max_tx_flows)
            .map(|_| media_udp("media", config.interface, rio))
            .collect::<io::Result<Vec<_>>>()?;
        // Multicast flows share one more: receivers find them by group and
        // port, not by where they come from.
        let multicast_socket = tx_sockets.len();
        tx_sockets.push(multicast_sender(config.interface, rio)?);
        // RIO sockets cannot be cloned: then the audio thread takes the
        // keepalives and sends ours.
        let tx_clones = tx_sockets
            .iter()
            .filter(|_| !rio)
            .map(UdpSocket::try_clone)
            .collect::<io::Result<Vec<_>>>()?;
        let mut rx_sockets = Vec::new();
        let mut rx_ports = Vec::new();
        for _ in 0..config.rx.min(MAX_RX_FLOWS) {
            let socket = media_udp("media", config.interface, rio)?;
            rx_ports.push(socket.local_addr()?.port());
            rx_sockets.push(socket);
        }
        let rio_rx = rio.then_some(rx_sockets.len());
        let rx_clones = rx_sockets
            .iter()
            .filter(|_| !rio)
            .map(UdpSocket::try_clone)
            .collect::<io::Result<Vec<_>>>()?;
        // Without the port (another program holding it alone), multicast
        // flows are received by unicast.
        let mut group_sockets = Vec::new();
        for _ in 0..MAX_RX_GROUPS {
            let Ok(socket) = group_receiver(MULTICAST_PORT) else {
                break;
            };
            group_sockets.push((socket.try_clone()?, None));
            rx_sockets.push(socket);
        }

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
            to.clone(),
            stop.clone(),
            Incoming::Control,
        ));
        threads.push(forward(
            flow_socket.try_clone()?,
            to.clone(),
            stop.clone(),
            Incoming::Flow,
        ));
        let (ptp, ptp_error) = if config.ptp {
            match ptp_sockets(config.interface) {
                Ok((event, general)) => {
                    threads.push(ptp_in(event.try_clone()?, to.clone(), stop.clone()));
                    threads.push(ptp_in(general.try_clone()?, to.clone(), stop.clone()));
                    let me = PortId {
                        uuid: ptp_uuid(&config),
                        port: 1,
                    };
                    let mut follower = Follower::new(me);
                    let lead = config.ptp_lead.then(|| {
                        let first = sys::mono_ns() + PTP_LISTEN.as_nanos() as i64;
                        let mut lead = Lead::new(me, first);
                        lead.set_preferred(config.preferred_leader);
                        follower.set_own(Some(lead.leader()));
                        lead
                    });
                    (
                        Some(Ptp {
                            follower,
                            socket: event,
                            general,
                            lead,
                        }),
                        None,
                    )
                }
                Err(e) => (
                    None,
                    Some(format!(
                        "PTP ports 319 and 320 on {}: {e}",
                        config.interface
                    )),
                ),
            }
        } else {
            (None, None)
        };
        if !rio {
            threads.push(keepalives_in(tx_clones, to, stop.clone())?);
        }

        let settings = &config.audio;
        let ring = |lent: &Option<Arc<Ring>>, channels: u16| match lent {
            Some(ring) if ring.channels() == usize::from(channels) => Ok(ring.clone()),
            Some(ring) => Err(invalid(format!(
                "a ring of {} channels for {channels}",
                ring.channels()
            ))),
            None => Ok(Arc::new(Ring::new(
                usize::from(channels),
                settings.ring_frames,
            ))),
        };
        let tx_ring = ring(&settings.tx_ring, config.tx)?;
        let rx_ring = ring(&settings.rx_ring, config.rx)?;
        let audio = Audio::start(
            audio::Config {
                sample_rate: settings.sample_rate,
                encoding: Encoding::Pcm24,
                clock: settings.clock.clone(),
                tick_ns: settings.tick_ns,
                send_delay_ns: settings.send_delay_ns,
                tx: tx_ring.clone(),
                rx: rx_ring.clone(),
                realtime: settings.realtime,
                tx_ring_offset: settings.tx_ring_offset,
                rx_ring_offset: rx_ring_offset(settings, control.rx_latency_ns),
                registered_io: rio_rx,
                spin_ns: settings.spin_ns,
            },
            tx_sockets,
            rx_sockets,
        )?;
        let muted = config.mute_until_locked;
        audio.set_muted(muted);
        let transmitter = Transmitter::new(transmit::Config {
            channels: config.tx,
            sample_rate: settings.sample_rate,
            encoding: Encoding::Pcm24,
            max_flows: settings.max_tx_flows,
            max_slots: config.tx.max(1),
        });
        let receiver = receive::Receiver::new(receive::Config {
            channels: config.rx,
            host_name: config.name.clone(),
            address: config.interface.octets(),
            sample_rate: settings.sample_rate,
            encoding: Encoding::Pcm24,
            frames_per_packet: frames_per_packet(settings),
            slots: settings.flow_slots,
            ports: rx_ports.clone(),
            multicast_port: MULTICAST_PORT,
            multicast_groups: group_sockets.len() as u16,
        });

        let seed = u64::from(u32::from(config.interface)) ^ u64::from(std::process::id());
        let responder = Responder::new(control.name(), config.interface.octets(), seed)
            .map_err(|e| invalid(format!("mDNS name: {e}")))?;
        let mut monitor = Monitor::with_identity(config.id, 0, config.identity.clone());
        monitor.set_link(config.link);
        monitor.set_rate_settable(config.rate_settable);
        monitor.set_preferred_leader(config.preferred_leader);
        let mut device = Device {
            monitor,
            published: Vec::new(),
            published_latency: control.latency_ns(),
            published_bundles: Vec::new(),
            held_bundles: Vec::new(),
            group_conflicts: Vec::new(),
            released_groups: Vec::new(),
            control,
            stats: Stats::default(),
            config,
            responder,
            mdns,
            arc,
            cmc,
            control_socket,
            flow_socket,
            transmitter,
            receiver,
            browser: Browser::new(seed ^ 0x5EED),
            audio,
            rx_sockets: rx_clones,
            rio_heard: rio.then(|| (vec![0; multicast_socket + 1], 0)),
            rx_ports,
            group_sockets,
            multicast_socket,
            tx_ring,
            rx_ring,
            next_keepalive: 0,
            incoming,
            stop,
            threads,
            events: VecDeque::new(),
            traces: VecDeque::new(),
            ptp,
            ptp_error,
            external_leader: None,
            external_locked: false,
            muted,
            traffic: None,
            epoch: Instant::now(),
            seed,
        };
        device.publish(0)?;
        // Every multicast flow on the network, as it is announced: a
        // channel's `b.<flow>` key then finds its bund at once.
        device
            .browser
            .browse(&discovery::BUND, 0)
            .map_err(|e| invalid(format!("mDNS browse: {e}")))?;
        device.update_plan();
        Ok(device)
    }

    /// The samples this device sends, indexed by media frame: write frame
    /// `f` before media time `f` + the send delay.
    pub fn tx_ring(&self) -> &Arc<Ring> {
        &self.tx_ring
    }

    /// The samples this device receives, indexed by media frame.
    pub fn rx_ring(&self) -> &Arc<Ring> {
        &self.rx_ring
    }

    /// The audio thread's counters.
    pub fn audio_stats(&self) -> &audio::Stats {
        &self.audio.shared().stats
    }

    /// Whether every thread of the device still runs: false after one ended
    /// early, on an error or a panic.
    pub fn healthy(&self) -> bool {
        self.audio.running() && self.threads.iter().all(|t| !t.is_finished())
    }

    /// Whether media goes through RIO ([`AudioSettings::registered_io`]).
    pub fn registered_io(&self) -> bool {
        self.rio_heard.is_some()
    }

    /// The audio thread's counters and sources, to read from other threads.
    pub fn audio_shared(&self) -> Arc<audio::Shared> {
        self.audio.shared_handle()
    }

    /// Names transmit (`tx`) or receive channel `n` (1-based) here, as a
    /// configuration does; a controller is not told. False for a bad
    /// channel or name.
    pub fn set_channel_name(&mut self, tx: bool, n: u16, name: &str) -> bool {
        if tx {
            if self.control.set_tx_name(n, name).is_err() {
                return false;
            }
            let now = self.now();
            self.republish_channel(n, now);
            true
        } else {
            self.control.set_rx_name(n, name).is_ok()
        }
    }

    /// Routes receive channel `n` (1-based) to transmit channel `channel`
    /// of `device`, or clears its route, as a controller's subscribe does:
    /// the device finds the channel and asks for its flow, and
    /// [`Event::Routed`] or [`Event::Unrouted`] follows from
    /// [`Device::pop_event`]. False for a bad channel or name.
    pub fn set_route(&mut self, n: u16, source: Option<(&str, &str)>) -> io::Result<bool> {
        if self.control.set_route(n, source).is_err() {
            return Ok(false);
        }
        let now = self.now();
        self.on_events(now)?;
        Ok(true)
    }

    /// Makes multicast transmit flow `flow` of transmit channels `channels`
    /// (one per slot), as a controller's 0x2201 does: it gets a group,
    /// is published and sent, and [`Event::Multicast`] follows from
    /// [`Device::pop_event`]. False when the number is taken or out of
    /// range, or a channel does not exist.
    pub fn add_multicast(&mut self, flow: u16, channels: &[u16]) -> io::Result<bool> {
        if self.control.add_multicast(flow, channels).is_err() {
            return Ok(false);
        }
        let now = self.now();
        self.on_events(now)?;
        Ok(true)
    }

    /// The PTP leader's uuid when the caller runs PTP itself ([`Config::ptp`]
    /// off), as Virgil does through `vg_dante_set_clock_master`; `None`
    /// while there is none. And whether the caller's clock has locked to
    /// it. The monitor then reports the clock as locked to it, or locking
    /// (or as leading, when it is our own uuid), at the rate the caller
    /// publishes to [`AudioSettings::clock`].
    pub fn set_clock_leader(&mut self, leader: Option<[u8; 6]>, locked: bool) {
        self.external_leader = leader;
        self.external_locked = locked;
    }

    /// Whether audio is muted until the clock locks
    /// ([`Config::mute_until_locked`]).
    pub fn muted(&self) -> bool {
        self.muted
    }

    /// Mutes or unmutes by the clock's state, with
    /// [`Config::mute_until_locked`].
    fn update_mute(&mut self, state: Option<ClockState>) {
        let muted = self.config.mute_until_locked
            && !matches!(state, Some(ClockState::Locked | ClockState::Leading));
        if muted != self.muted {
            self.muted = muted;
            self.audio.set_muted(muted);
        }
    }

    fn external_clock_status(&self) -> Option<ClockStatus> {
        let leader = self.external_leader?;
        let uuid = ptp_uuid(&self.config);
        let rate = self.config.audio.clock.get().map_or(0.0, |c| c.rate);
        Some(ClockStatus {
            state: if leader == uuid {
                ClockState::Leading
            } else if self.external_locked {
                ClockState::Locked
            } else {
                ClockState::Locking
            },
            uuid,
            master: leader,
            grandmaster: leader,
            frequency_ppb: if leader == uuid {
                0
            } else {
                (rate * 1e9).round() as i32
            },
        })
    }

    /// Once a second, gives the monitor the bytes per second sent and
    /// received over the last second and the errors so far: the media
    /// packets as whole Ethernet frames, as an AVIO counts its traffic
    /// (`docs/protocol-facts.md` section 7, the heartbeat's 0x8000).
    fn count_traffic(&mut self, now: u64) {
        let s = self.audio_stats();
        let frames = |bytes: &AtomicU64, packets: &AtomicU64| {
            bytes.load(Ordering::Relaxed) + ETHERNET_UDP_HEADERS * packets.load(Ordering::Relaxed)
        };
        let tx = frames(&s.tx_bytes, &s.tx_packets);
        let rx = frames(&s.rx_bytes, &s.rx_packets);
        let tx_errors = s.send_errors.load(Ordering::Relaxed) + self.stats.send_errors;
        let rx_errors = s.recv_errors.load(Ordering::Relaxed);
        let (tx_rate, rx_rate) = match self.traffic {
            Some((at, ..)) if now < at + 1000 => return,
            Some((at, last_tx, last_rx)) => {
                let per_second = |now_bytes: u64, then: u64| {
                    let rate = now_bytes.saturating_sub(then) * 1000 / (now - at).max(1);
                    u32::try_from(rate).unwrap_or(u32::MAX)
                };
                (per_second(tx, last_tx), per_second(rx, last_rx))
            }
            None => (0, 0),
        };
        self.traffic = Some((now, tx, rx));
        let clamp = |n: u64| u32::try_from(n).unwrap_or(u32::MAX);
        self.monitor.set_statistics(Statistics {
            tx_bytes_per_second: tx_rate,
            rx_bytes_per_second: rx_rate,
            tx_errors: clamp(tx_errors),
            rx_errors: clamp(rx_errors),
        });
    }

    /// Frames go out at their media time + `ns` from now on (see
    /// [`AudioSettings::send_delay_ns`]); whoever fills the transmit ring
    /// must stay ahead of the earliest.
    pub fn set_send_delay_ns(&self, ns: i64) {
        self.audio.set_send_delay(ns);
    }

    /// The current send delay, ns.
    pub fn send_delay_ns(&self) -> i64 {
        self.audio.send_delay()
    }

    /// Where received frames go in the receive ring now, frames after
    /// their stamps.
    pub fn rx_ring_offset(&self) -> u64 {
        self.audio.rx_ring_offset()
    }

    /// Whether the audio thread is still running.
    pub fn audio_running(&self) -> bool {
        self.audio.is_running()
    }

    /// The flows other devices take from this one.
    pub fn tx_flows(&self) -> &[transmit::Flow] {
        self.transmitter.flows()
    }

    /// The flows this device asked for.
    pub fn rx_flows(&self) -> &[receive::Flow] {
        self.receiver.flows()
    }

    /// The next refusal of a flow this device asked for, for the log: once
    /// per flow and result code ([`receive::Receiver::pop_refusal`]).
    pub fn pop_refusal(&mut self) -> Option<receive::Refusal> {
        self.receiver.pop_refusal()
    }

    /// Hands the audio thread the current flows, and 0x3200 those
    /// running (released Virgil lists a flow once it runs [cap]).
    fn update_plan(&mut self) {
        let address = self.config.interface.octets();
        let received = self
            .receiver
            .flows()
            .iter()
            .filter(|f| {
                matches!(
                    f.state,
                    receive::State::Running(..) | receive::State::Joined
                )
            })
            .map(|f| ReceivedFlow {
                address,
                port: f.port,
                rx: f.rx.clone(),
            })
            .collect();
        let changed = self.control.set_received_flows(received);
        self.monitor.on_rx_flows(&changed);
        let tx = self
            .transmitter
            .flows()
            .iter()
            .map(|f| TxFlow {
                key: (f.id, f.generation),
                socket: if f.is_multicast() {
                    self.multicast_socket
                } else {
                    usize::from(f.id) - 1
                },
                destination: SocketAddrV4::new(f.destination.address.into(), f.destination.port),
                slots: f.slots.clone(),
                frames_per_packet: f.frames_per_packet,
            })
            .collect();
        let groups = self.rx_ports.len();
        let rx = self
            .receiver
            .flows()
            .iter()
            .filter_map(|f| {
                let socket = match f.group {
                    Some(g) => {
                        let g = Some(Ipv4Addr::from(g));
                        groups + self.group_sockets.iter().position(|s| s.1 == g)?
                    }
                    None => self.rx_ports.iter().position(|p| *p == f.port)?,
                };
                Some(RxFlow {
                    socket,
                    source: f.address.into(),
                    channels: f.rx.clone(),
                    frames_per_packet: f.frames_per_packet,
                })
            })
            .collect();
        self.audio.set_plan(Plan {
            tx,
            rx,
            tx_latency_ns: i64::from(self.control.latency_ns()),
            rx_latency_ns: i64::from(self.control.rx_latency_ns),
        });
    }

    /// Puts the multicast flows a controller made into the transmitter's
    /// table: drops those deleted or changed, adds the new ones. One whose
    /// number a unicast flow holds waits until that flow ends.
    fn sync_multicast(&mut self) {
        let wanted = self.control.multicast();
        let same = |f: &transmit::Flow, w: &MulticastFlow| {
            f.id == w.flow
                && f.destination == flow::Endpoint::ipv4(w.group, w.port)
                && f.slots == w.channels
                && f.frames_per_packet == w.frames_per_packet
        };
        let stale: Vec<u16> = self
            .transmitter
            .flows()
            .iter()
            .filter(|f| f.is_multicast() && !wanted.iter().any(|w| same(f, w)))
            .map(|f| f.id)
            .collect();
        for id in stale {
            self.transmitter.remove_multicast(id);
        }
        for w in wanted {
            if !self.transmitter.flows().iter().any(|f| same(f, w)) {
                self.transmitter.add_multicast(
                    w.flow,
                    flow::Endpoint::ipv4(w.group, w.port),
                    &w.channels,
                    w.frames_per_packet,
                    &w.name(),
                );
            }
        }
    }

    /// Where each routed transmit channel is, from what mDNS found; asks
    /// for the ones not found.
    fn refresh_locations(&mut self, now: u64) {
        let mut routed: Vec<(String, String)> = Vec::new();
        let mut released = Vec::new();
        for slot in self.control.rx() {
            if let Some((c, d)) = &slot.source {
                if !routed.iter().any(|(rc, rd)| rc == c && rd == d) {
                    routed.push((c.clone(), d.clone()));
                }
            }
        }
        for (channel, device) in routed {
            let label = chan_label(&channel, &device);
            let Ok(name) = mdns::local_name(&[&label, discovery::CHAN[0], discovery::CHAN[1]])
            else {
                continue;
            };
            let instance = self.browser.instance(&name);
            let info = instance.txt().map(|t| ChanInfo::parse(&t));
            let id = info.as_ref().and_then(|i| i.id);
            let multicast = info
                .as_ref()
                .and_then(|i| i.bundle)
                .and_then(|(flow, slot)| self.multicast_of(&device, flow, slot, now));
            let multicast = match (multicast, instance.address) {
                (Some(m), Some(address)) if self.released_groups.contains(&(address, m.group)) => {
                    released.push((address, m.group));
                    None
                }
                (multicast, _) => multicast,
            };
            let location = match (instance.address, instance.port, id) {
                (Some(address), Some(port), Some(channel)) => Some(Location {
                    address,
                    port,
                    channel,
                    frames_per_packet: info
                        .as_ref()
                        .and_then(|i| i.fpp.as_ref())
                        .map(|f| f.default),
                    sample_rate: info.as_ref().and_then(|i| i.rate),
                    multicast,
                }),
                _ => None,
            };
            if location.is_none() {
                let _ = self.browser.resolve(&name, now);
            }
            self.receiver.locate(&channel, &device, location);
        }
        self.released_groups.retain(|r| released.contains(r));
    }

    /// Notes the group claims in an mDNS message from `from`: a claim given
    /// up (TTL 0) by a transmitter we receive a multicast flow from on that
    /// group marks the group released; a claim announced again unmarks it.
    fn note_group_claims(&mut self, message: &dns::Message<'_>, from: [u8; 4]) {
        for (group, ttl) in discovery::group_claims(message) {
            if ttl > 0 {
                self.released_groups.retain(|&(_, g)| g != group);
            } else if !self.released_groups.contains(&(from, group))
                && self
                    .receiver
                    .flows()
                    .iter()
                    .any(|f| f.group == Some(group) && f.address == from)
            {
                self.released_groups.push((from, group));
            }
        }
    }

    /// Multicast flow `flow` of `device`, which carries a channel in
    /// `slot`, as its bund TXT gives it; asks for the bund when it is not
    /// known yet.
    fn multicast_of(&mut self, device: &str, flow: u16, slot: u16, now: u64) -> Option<Multicast> {
        let label = discovery::bund_label(flow, device);
        let name = mdns::local_name(&[&label, discovery::BUND[0], discovery::BUND[1]]).ok()?;
        let instance = self.browser.instance(&name);
        let Some(txt) = instance.txt() else {
            let _ = self.browser.resolve(&name, now);
            return None;
        };
        let bund = BundInfo::parse(&txt);
        Some(Multicast {
            flow,
            slot,
            slots: bund.nchan?,
            group: bund.group?,
            port: bund.port?,
            frames_per_packet: bund.fpp?,
            sample_rate: bund.rate?,
            bits: bund.encoding?,
        })
    }

    /// Moves the flows on: requests to send, statuses for the controller,
    /// a new plan for the audio thread when anything changed.
    fn flows(&mut self, now: u64) {
        self.transmitter.expire(now);
        self.sync_multicast();
        self.note_media(now);
        self.receiver.poll(now);
        while let Some((address, port, request)) = self.receiver.pop_transmit() {
            let to = SocketAddr::from((address, port));
            if Self::send(&self.flow_socket, &request, to, &mut self.stats.send_errors) {
                self.stats.flow_requests_out += 1;
            }
        }
        let tx_changes = self.transmitter.take_changes();
        let tx_changed = !tx_changes.is_empty();
        if tx_changed {
            let ids: Vec<u16> = tx_changes.iter().map(|c| c.id()).collect();
            self.monitor.on_tx_flows(&ids);
        }
        let rx_changed = self.receiver.take_changed();
        if rx_changed {
            self.sync_groups();
        }
        if rx_changed || tx_changed {
            self.update_plan();
        }
        for n in 1..=self.config.rx {
            self.control.set_rx_status(n, self.receiver.status(n));
        }
        while let Some(event) = self.control.pop_event() {
            self.monitor.on_event(event);
            self.events.push_back(event);
        }
        self.keepalives(now);
    }

    /// Joins the groups of the multicast flows received, one socket each,
    /// and leaves the others.
    fn sync_groups(&mut self) {
        let wanted: Vec<Ipv4Addr> = self
            .receiver
            .flows()
            .iter()
            .filter_map(|f| f.group)
            .map(Ipv4Addr::from)
            .collect();
        let interface = self.config.interface;
        for (socket, joined) in &mut self.group_sockets {
            if let Some(group) = *joined {
                if !wanted.contains(&group) {
                    let _ = socket.leave_multicast_v4(&group, &interface);
                    *joined = None;
                }
            }
        }
        for group in wanted {
            if self.group_sockets.iter().any(|s| s.1 == Some(group)) {
                continue;
            }
            let Some((socket, joined)) = self.group_sockets.iter_mut().find(|s| s.1.is_none())
            else {
                break;
            };
            match socket.join_multicast_v4(&group, &interface) {
                Ok(()) => *joined = Some(group),
                Err(_) => self.stats.join_errors += 1,
            }
        }
    }

    /// Tells the receiver how many packets each unicast receive socket has
    /// had, at the keepalives' pace, so it asks again for a flow whose media
    /// stopped (its transmitter restarted, say).
    fn note_media(&mut self, now: u64) {
        if now < self.next_keepalive {
            return;
        }
        let received = &self.audio.shared().received;
        for (i, &port) in self.rx_ports.iter().enumerate() {
            if let Some(count) = received.get(i) {
                self.receiver
                    .note_media(port, count.load(Ordering::Relaxed), now);
            }
        }
    }

    /// Sends each receive flow's keepalive to where its media comes from;
    /// with RIO, counts those the audio thread sent and hands on those it
    /// took.
    fn keepalives(&mut self, now: u64) {
        if now < self.next_keepalive {
            return;
        }
        self.next_keepalive = now + KEEPALIVE_INTERVAL;
        if let Some((seen, sent)) = &mut self.rio_heard {
            let shared = self.audio.shared();
            let total = shared.stats.keepalives_sent.load(Ordering::Relaxed);
            self.stats.keepalives_sent += total - *sent;
            *sent = total;
            for (k, seen) in seen.iter_mut().enumerate() {
                let count = shared.keepalives_heard[k].load(Ordering::Relaxed);
                if count == *seen {
                    continue;
                }
                let new = count - *seen;
                *seen = count;
                let Some(from) = audio::unpack(shared.keepalives[k].load(Ordering::Relaxed)) else {
                    continue;
                };
                if self.transmitter.heard(
                    now,
                    from.ip().octets(),
                    from.port(),
                    media::VIRGIL_KEEPALIVE,
                ) {
                    self.stats.keepalives_heard += new;
                }
            }
            return;
        }
        let sources = &self.audio.shared().sources;
        // Not to multicast flows: nobody set them up for us.
        for flow in self.receiver.flows().iter().filter(|f| f.group.is_none()) {
            let Some(i) = self.rx_ports.iter().position(|p| *p == flow.port) else {
                continue;
            };
            let source = audio::unpack(sources[i].load(Ordering::Relaxed));
            if let Some(source) = source {
                if Self::send(
                    &self.rx_sockets[i],
                    media::VIRGIL_KEEPALIVE,
                    source.into(),
                    &mut self.stats.send_errors,
                ) {
                    self.stats.keepalives_sent += 1;
                }
            }
        }
    }

    /// The PTP follower, when the device follows PTP.
    pub fn ptp(&self) -> Option<&Follower> {
        self.ptp.as_ref().map(|p| &p.follower)
    }

    /// Our PTP leader, when the device may lead.
    pub fn ptp_lead(&self) -> Option<&Lead> {
        self.ptp.as_ref()?.lead.as_ref()
    }

    /// Whether the device leads the PTP domain now.
    pub fn ptp_leading(&self) -> bool {
        self.ptp.as_ref().is_some_and(Ptp::leading)
    }

    /// Whether the device is Preferred Leader ([`Config::preferred_leader`]).
    pub fn preferred_leader(&self) -> bool {
        self.monitor.preferred_leader()
    }

    /// Makes the device Preferred Leader or not, as a controller's tick does
    /// but without an [`Event`]: the clock answer and our PTP leader's
    /// Syncs say so; a better leader followed until now is dropped when it
    /// no longer is better.
    pub fn set_preferred_leader(&mut self, preferred: bool) {
        self.monitor.set_preferred_leader(preferred);
        self.config.preferred_leader = preferred;
        if let Some(ptp) = self.ptp.as_mut() {
            if let Some(lead) = ptp.lead.as_mut() {
                lead.set_preferred(preferred);
                ptp.follower.set_own(Some(lead.leader()));
            }
        }
    }

    /// What the monitor reports about the clock: the follower's state, its
    /// leader and how much faster the leader runs; or that we lead.
    fn clock_status(&self) -> Option<ClockStatus> {
        let Some(p) = self.ptp.as_ref() else {
            return self.external_clock_status();
        };
        if p.leading() {
            let uuid = ptp_uuid(&self.config);
            return Some(ClockStatus {
                state: ClockState::Leading,
                uuid,
                master: uuid,
                grandmaster: uuid,
                frequency_ppb: 0,
            });
        }
        let f = &p.follower;
        let state = match f.state() {
            ptp::State::Listening => ClockState::Listening,
            ptp::State::Locking => ClockState::Locking,
            ptp::State::Locked => ClockState::Locked,
        };
        let leader = f.leader();
        Some(ClockStatus {
            state,
            uuid: ptp_uuid(&self.config),
            master: leader.map_or([0; 6], |l| l.source.uuid),
            grandmaster: leader.map_or([0; 6], |l| l.grandmaster.uuid),
            frequency_ppb: f.clock().map_or(0, |c| (c.rate * 1e9).round() as i32),
        })
    }

    /// Why the device does not follow PTP although it was asked to.
    pub fn ptp_error(&self) -> Option<&str> {
        self.ptp_error.as_deref()
    }

    /// The media clock the audio runs on.
    pub fn clock(&self) -> Arc<MediaClock> {
        self.config.audio.clock.clone()
    }

    /// Sends the follower's Delay_Req when one is due.
    fn ptp_poll(&mut self) {
        let Some(p) = &mut self.ptp else { return };
        let errors = &mut self.stats.send_errors;
        let event = SocketAddr::from((ptp::ADDRESS, ptp::EVENT_PORT));
        let general = SocketAddr::from((ptp::ADDRESS, ptp::GENERAL_PORT));
        let mut out = [0u8; ptp::SYNC_LEN];
        if let Some(n) = p.follower.poll_delay_req(sys::mono_ns(), &mut out) {
            Self::send(&p.socket, &out[..n], event, errors);
        }
        if p.follower.leader().is_some() {
            return;
        }
        let Some(lead) = &mut p.lead else { return };
        let clock = &self.config.audio.clock;
        if let Some(n) = lead.poll_sync(sys::mono_ns(), &mut out) {
            // Our time from now on: the estimate kept from a leader we
            // followed, or TAI pinned to the monotonic clock.
            let estimate = clock.get().unwrap_or_else(|| {
                let at = sys::mono_ns();
                let pinned = ptp::Clock {
                    at,
                    shift: sys::tai_ns() - at,
                    rate: 0.0,
                };
                clock.publish(pinned);
                pinned
            });
            let at = sys::mono_ns();
            Self::send(&p.socket, &out[..n], event, errors);
            if let Some(n) = lead.follow_up(estimate.ptp(at), &mut out) {
                Self::send(&p.general, &out[..n], general, errors);
            }
        }
        while let Some(n) = lead.poll_delay_resp(&mut out) {
            Self::send(&p.general, &out[..n], general, errors);
        }
    }

    /// When the follower's next Delay_Req or our next Sync is due, in
    /// [`Device::now`] ms.
    fn ptp_timeout(&self, now: u64) -> Option<u64> {
        let p = self.ptp.as_ref()?;
        let lead = p
            .lead
            .as_ref()
            .filter(|_| p.follower.leader().is_none())
            .map(Lead::next_timeout);
        let at = [p.follower.next_delay_req(), lead]
            .into_iter()
            .flatten()
            .min()?;
        let wait = at.saturating_sub(sys::mono_ns()).max(0) / 1_000_000;
        Some(now + wait as u64)
    }

    /// Milliseconds since [`Device::start`].
    pub fn now(&self) -> u64 {
        self.epoch.elapsed().as_millis() as u64
    }

    /// The configuration it started with.
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// The next change a controller made or asked for: for logging, for
    /// [`Event::SampleRate`], which only the caller can carry out, for
    /// [`Event::PreferredLeader`], which the caller keeps, and for
    /// [`Event::Identify`], which the caller shows.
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
        let bundles = bundles(self.control.multicast());
        record(&self.config, &self.control, &channels, &bundles)
            .publish(&mut responder, now)
            .map_err(fail)?;
        responder.start(now);
        self.responder.shutdown();
        self.flush();
        self.responder = responder;
        self.published = self.control.tx().iter().map(|t| t.name.clone()).collect();
        self.published_latency = self.control.latency_ns();
        self.published_bundles = self.control.multicast().to_vec();
        self.held_bundles.clear();
        Ok(())
    }

    /// Publishes the multicast flows that changed: withdraws the bund
    /// instance and group claim of each one gone or changed, publishes the
    /// new ones, and puts the `b.<flow>` keys in its channels' chan TXT.
    fn republish_multicast(&mut self, now: u64) {
        let device = self.control.name().to_owned();
        let old = std::mem::take(&mut self.published_bundles);
        let new = self.control.multicast().to_vec();
        let mut touched: Vec<u16> = Vec::new();
        for gone in old.iter().filter(|f| !new.contains(f)) {
            let _ = self
                .responder
                .remove_service(&discovery::bund_label(gone.flow, &device), &discovery::BUND);
            if let Ok(name) = discovery::group_name(gone.group) {
                self.responder.remove_alias(&name);
            }
            touched.extend(&gone.channels);
        }
        let channels = self.control.tx_channels();
        let all = bundles(&new);
        let record = record(&self.config, &self.control, &channels, &all);
        for (flow, bundle) in new.iter().zip(&all) {
            if old.contains(flow) {
                continue;
            }
            let added = record.bund_txt(bundle).is_ok_and(|txt| {
                self.responder
                    .add_service(
                        &discovery::bund_label(flow.flow, &device),
                        &discovery::BUND,
                        record.dbc_port,
                        &txt,
                        now,
                    )
                    .is_ok()
            });
            if let Ok(name) = discovery::group_name(flow.group) {
                let _ = self.responder.add_alias(&name, now);
            }
            if added {
                // Its channels get `b.<flow>` when the bund is announced.
                self.held_bundles.push(flow.flow);
            } else {
                touched.extend(&flow.channels);
            }
        }
        self.held_bundles
            .retain(|f| new.iter().any(|n| n.flow == *f));
        self.held_bundles.sort_unstable();
        self.held_bundles.dedup();
        touched.sort_unstable();
        touched.dedup();
        for n in touched {
            self.update_channel_txt(n, now);
        }
        self.published_bundles = new;
    }

    /// Puts the `b.<flow>` keys of each held multicast flow in its
    /// channels' chan TXT once its bund instance is announced, so receivers
    /// learn both at once, as from a Dante device. (At the shop, AVIOAO2
    /// made a unicast flow for a channel in the second between them.)
    fn release_bundles(&mut self, now: u64) {
        if self.held_bundles.is_empty() {
            return;
        }
        let device = self.control.name().to_owned();
        let ready: Vec<u16> = self
            .held_bundles
            .iter()
            .copied()
            .filter(|&f| {
                self.responder
                    .is_announced(&discovery::bund_label(f, &device), &discovery::BUND)
            })
            .collect();
        if ready.is_empty() {
            return;
        }
        self.held_bundles.retain(|f| !ready.contains(f));
        let mut touched: Vec<u16> = self
            .control
            .multicast()
            .iter()
            .filter(|f| ready.contains(&f.flow))
            .flat_map(|f| f.channels.iter().copied())
            .collect();
        touched.sort_unstable();
        touched.dedup();
        for n in touched {
            self.update_channel_txt(n, now);
        }
        // Their announcements go out with the bund's.
        self.responder.poll(now);
    }

    /// Moves each multicast flow whose group another device claimed to
    /// another group.
    fn move_conflicting_groups(&mut self, now: u64) -> io::Result<()> {
        if self.group_conflicts.is_empty() {
            return Ok(());
        }
        for flow in std::mem::take(&mut self.group_conflicts) {
            self.control.regroup_multicast(flow);
        }
        self.on_events(now)
    }

    /// Withdraws transmit channel `n`'s renamed instance and publishes the
    /// new one.
    fn republish_channel(&mut self, n: u16, now: u64) {
        let i = usize::from(n) - 1;
        let Some(slot) = self.control.tx().get(i) else {
            return;
        };
        let device = self.control.name().to_owned();
        let old = std::mem::replace(&mut self.published[i], slot.name.clone());
        let default = slot.default_name.clone();
        let new = slot.name.clone();
        if old != default {
            let _ = self
                .responder
                .remove_service(&chan_label(&old, &device), &discovery::CHAN);
        }
        let channels = self.control.tx_channels();
        let bundles = bundles(self.control.multicast());
        let record = record(&self.config, &self.control, &channels, &bundles);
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
        if new != default {
            add(&new, false);
        }
    }

    /// Puts transmit channel `n`'s current TXT data (its latency) in its
    /// published instances in place: they stay published, where withdrawing
    /// and probing them again took them away from controllers for a second.
    fn update_channel_txt(&mut self, n: u16, now: u64) {
        let i = usize::from(n) - 1;
        let Some(slot) = self.control.tx().get(i) else {
            return;
        };
        let device = self.control.name().to_owned();
        let default = slot.default_name.clone();
        let renamed = Some(self.published[i].clone()).filter(|p| *p != default);
        let channels = self.control.tx_channels();
        let shown: Vec<MulticastFlow> = self
            .control
            .multicast()
            .iter()
            .filter(|f| !self.held_bundles.contains(&f.flow))
            .cloned()
            .collect();
        let bundles = bundles(&shown);
        let record = record(&self.config, &self.control, &channels, &bundles);
        let instances = core::iter::once((default, true)).chain(renamed.map(|r| (r, false)));
        for (name, is_default) in instances {
            if let Ok(txt) = record.chan_txt(n, is_default) {
                let _ = self.responder.update_txt(
                    &chan_label(&name, &device),
                    &discovery::CHAN,
                    &txt,
                    now,
                );
            }
        }
    }

    /// Acts on what the last request changed.
    fn on_events(&mut self, now: u64) -> io::Result<()> {
        let (mut rename, mut routes, mut latency, mut multicast) = (false, false, false, false);
        while let Some(event) = self.control.pop_event() {
            self.monitor.on_event(event);
            match event {
                Event::DeviceName => rename = true,
                Event::TxName(n) if !rename => self.republish_channel(n, now),
                Event::Routed(n) | Event::Unrouted(n) => {
                    let source = self.control.rx()[usize::from(n) - 1].source.clone();
                    let source = source.as_ref().map(|(c, d)| (c.as_str(), d.as_str()));
                    self.receiver.set_route(n, source);
                    routes = true;
                }
                Event::Latency => latency = true,
                Event::Multicast(_) => multicast = true,
                _ => {}
            }
            self.events.push_back(event);
        }
        if routes {
            self.refresh_locations(now);
        }
        if routes || multicast {
            self.flows(now);
        }
        if latency {
            self.update_plan();
            let settings = &self.config.audio;
            self.audio
                .set_rx_ring_offset(rx_ring_offset(settings, self.control.rx_latency_ns));
        }
        if rename {
            self.publish(now)?;
            return Ok(());
        }
        if multicast {
            self.republish_multicast(now);
        }
        if self.control.latency_ns() != self.published_latency {
            self.published_latency = self.control.latency_ns();
            for n in 1..=self.control.tx().len() as u16 {
                self.update_channel_txt(n, now);
            }
            // The bund TXT carries the latency too.
            let device = self.control.name().to_owned();
            let channels = self.control.tx_channels();
            let all = bundles(&self.published_bundles);
            let record = record(&self.config, &self.control, &channels, &all);
            for bundle in &all {
                if let Ok(txt) = record.bund_txt(bundle) {
                    let _ = self.responder.update_txt(
                        &discovery::bund_label(bundle.flow, &device),
                        &discovery::BUND,
                        &txt,
                        now,
                    );
                }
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
        while let Some(transmit) = self.browser.pop_transmit() {
            if self.mdns.send(&transmit).is_err() {
                self.stats.send_errors += 1;
            }
        }
        while let Some(event) = self.responder.pop_event() {
            let mdns::Event::Conflict(name) = event;
            self.stats.conflicts += 1;
            for flow in self.control.multicast() {
                if discovery::group_name(flow.group).is_ok_and(|g| g == name) {
                    self.group_conflicts.push(flow.flow);
                }
            }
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
            Incoming::Ptp(packet, at) => {
                if let Some(p) = &mut self.ptp {
                    if p.follower.on_packet(at, &packet) {
                        if let Some(clock) = p.follower.clock() {
                            self.config.audio.clock.publish(clock);
                        }
                    }
                    if p.leading() {
                        if let (Some(lead), Some(clock)) =
                            (&mut p.lead, self.config.audio.clock.get())
                        {
                            lead.on_packet(clock.ptp(at), &packet);
                        }
                    }
                }
            }
            Incoming::Mdns(packet, from) => {
                self.responder.handle(now, &packet, from);
                self.browser.handle(now, &packet);
                let message = dns::Message::parse(&packet).ok();
                // Responses come from port 5353 (RFC 6762 section 6).
                if let Some(message) = message.as_ref().filter(|_| from.port == dns::PORT) {
                    self.note_group_claims(message, from.address);
                }
                if self.control.rx().iter().any(|s| s.source.is_some()) {
                    self.refresh_locations(now);
                    self.flows(now);
                }
                let query = message.is_some_and(|m| !m.is_response());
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
                } else if let Some(setting) = conmon::parse_setting(&packet) {
                    self.stats.settings += 1;
                    if let Some(event) = self.monitor.on_setting(now, setting, &self.control) {
                        if let Event::PreferredLeader(preferred) = event {
                            self.set_preferred_leader(preferred);
                        }
                        self.events.push_back(event);
                    }
                }
                self.trace("control", from, &packet, None);
            }
            Incoming::Flow(packet, from) => {
                let SocketAddr::V4(from4) = from else {
                    return Ok(());
                };
                let request = flow::parse_header(&packet).is_ok_and(|h| h.is_request());
                let mut answer = None;
                if request {
                    self.stats.flow_requests_in += 1;
                    let mut out = [0u8; flow::MAX_PACKET];
                    if let Some(n) = self.transmitter.answer(now, &packet, &mut out) {
                        if Self::send(
                            &self.flow_socket,
                            &out[..n],
                            from,
                            &mut self.stats.send_errors,
                        ) {
                            self.stats.flow_answers += 1;
                        }
                        answer = Some(out[..n].to_vec());
                    }
                } else if self.receiver.on_reply(now, from4.ip().octets(), &packet) {
                    self.stats.flow_replies += 1;
                }
                self.trace("flow", from, &packet, answer.as_deref());
                self.flows(now);
            }
            Incoming::Media(packet, from) => {
                if let SocketAddr::V4(from) = from {
                    if self
                        .transmitter
                        .heard(now, from.ip().octets(), from.port(), &packet)
                    {
                        self.stats.keepalives_heard += 1;
                    }
                }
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
            self.release_bundles(now);
            self.browser.poll(now);
            let clock = self.clock_status();
            if let Some(clock) = clock {
                self.monitor.set_clock(clock);
            }
            self.update_mute(clock.map(|c| c.state));
            self.count_traffic(now);
            self.monitor.poll(now, &self.control);
            self.flows(now);
            self.ptp_poll();
            self.flush();
            self.move_conflicting_groups(now)?;
            self.flush();
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() || stop.is_some_and(|s| s.load(Ordering::Relaxed)) {
                return Ok(());
            }
            let keepalive = (!self.receiver.flows().is_empty()).then_some(self.next_keepalive);
            let next = [
                self.responder.next_timeout(),
                self.browser.next_timeout(),
                self.monitor.next_timeout(),
                self.transmitter.next_timeout(),
                self.receiver.next_timeout(),
                keepalive,
                self.ptp_timeout(now),
            ]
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
        self.receiver.clear();
        while let Some((address, port, request)) = self.receiver.pop_transmit() {
            let to = SocketAddr::from((address, port));
            Self::send(&self.flow_socket, &request, to, &mut self.stats.send_errors);
        }
        self.transmitter.clear();
        self.audio.stop();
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_records_carry_the_devices_sample_rate_and_ports() {
        let mut config = Config::new(Ipv4Addr::LOCALHOST, "vd", 2, 2);
        config.audio.sample_rate = 96_000;
        // Virgil's other ports, when other Dante software holds 8800.
        (config.arc_port, config.cmc_port, config.flow_port) = (24_440, 24_441, 24_442);
        let control = Control::new("vd", config.id, 2, 2).unwrap();
        let record = record(&config, &control, &[], &[]);
        assert_eq!(record.rate, 96_000);
        assert_eq!(
            (record.arc_port, record.cmc_port, record.dbc_port),
            (24_440, 24_441, 24_442)
        );
        let txt = record.chan_txt(1, true).unwrap();
        assert!(txt.windows(10).any(|w| w == b"rate=96000"));
        // About a third of a millisecond a packet, as the AVIO.
        assert!(txt.windows(8).any(|w| w == b"fpp=32,2"));
        config.audio.sample_rate = 48_000;
        let txt = super::record(&config, &control, &[], &[])
            .chan_txt(1, true)
            .unwrap();
        assert!(txt.windows(8).any(|w| w == b"fpp=16,2"));
    }

    #[test]
    fn a_rate_dante_does_not_use_is_refused() {
        let mut config = Config::new(Ipv4Addr::LOCALHOST, "vd", 2, 2);
        config.audio.sample_rate = 22_050;
        let e = Device::start(config).err().unwrap();
        assert_eq!(e.kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn the_ring_offset_follows_the_latency_as_virgil_rounds() {
        let mut settings = AudioSettings {
            rx_ring_offset: 7,
            ..AudioSettings::default()
        };
        assert_eq!(rx_ring_offset(&settings, 4_000_000), 7);
        settings.rx_ring_follows_latency = true;
        assert_eq!(rx_ring_offset(&settings, 4_000_000), 192);
        assert_eq!(rx_ring_offset(&settings, 10_000_000), 480);
        settings.sample_rate = 44_100;
        // 6.615 frames: Virgil rounds to the nearest.
        assert_eq!(rx_ring_offset(&settings, 150_000), 7);
        assert_eq!(rx_ring_offset(&settings, 1_000_000), 44);
    }

    #[test]
    fn the_id_from_a_mac_is_not_the_one_dantes_own_service_takes() {
        let mac = [0xe0, 0xd5, 0x5e, 0xe2, 0x39, 0x1b];
        let config = Config::new(Ipv4Addr::new(192, 168, 1, 65), "vd", 2, 2).with_mac(mac);
        // The monitoring service on that PC is e0d55ee2391b0000.
        assert_eq!(config.id, [0xe0, 0xd5, 0x5e, 0xe2, 0x39, 0x1b, 0, 1]);
        assert_eq!(config.link.mac, mac);
    }
}
