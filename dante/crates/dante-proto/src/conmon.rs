//! Monitoring: the control-address answer on the cmc port, the heartbeat,
//! the change notices and the answers to status queries.
//!
//! Layouts are in `docs/protocol-facts.md` section 7. They follow what
//! released Virgil 0.8.7 sends [vcap], with field meanings from netaudio
//! where it has them [na]. Sans-IO: [`Monitor`] says what to send and when.

use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;

use crate::arc::Format;
use crate::control::{Control, Event};
use crate::wire::{u16_at, u32_at, Writer};
use crate::Error;

/// The cmc SRV port Virgil publishes (monitoring requests).
pub const CMC_PORT: u16 = 8800;
/// The port heartbeats and notices come from; the control address Virgil
/// gives in its 0x1001 answer.
pub const CONTROL_PORT: u16 = 8700;
/// Heartbeat group.
pub const HEARTBEAT_GROUP: [u8; 4] = [224, 0, 0, 233];
/// Heartbeat port.
pub const HEARTBEAT_PORT: u16 = 8708;
/// Notice (control-monitoring) group.
pub const NOTICE_GROUP: [u8; 4] = [224, 0, 0, 231];
/// Notice port.
pub const NOTICE_PORT: u16 = 8702;
/// How often a heartbeat goes out, ms.
pub const HEARTBEAT_INTERVAL: u64 = 1000;

/// Protocol id of monitoring requests.
pub const MONITORING: u16 = 0x1200;
/// Protocol id of a heartbeat.
pub const HEARTBEAT: u16 = 0xFFFE;
/// Protocol id of manufacturer messages (notices, status queries).
pub const MANUFACTURER: u16 = 0xFFFF;
/// The tag at offset 16 of heartbeats and manufacturer messages.
pub const TAG: &[u8; 8] = b"Audinate";
/// Monitoring opcode: control address.
pub const CONTROL_ADDRESS: u16 = 0x1001;

const MONITORING_HEADER: usize = 20;
const CONTROL_ADDRESS_LEN: usize = 32;
const HEARTBEAT_HEADER: usize = 32;
const NOTICE_LEN: usize = 35;
/// Receive flows Virgil reports latency for in each heartbeat [vcap].
const LATENCY_ENTRIES: u16 = 64;
/// "No signal" in a signal-presence record, as Virgil sends it [vcap].
const NO_SIGNAL: u8 = 0xFF;

/// The record version Virgil 0.8.7 writes in every 8702 message [vcap].
pub const RECORD_VERSION: u16 = 0x072A;
/// 8702 opcodes (`docs/protocol-facts.md` section 7).
pub mod opcode {
    /// Dante model: platform versions and model.
    pub const DANTE_MODEL: u16 = 0x0060;
    /// Make and model: manufacturer, product, firmware version.
    pub const MAKE_MODEL: u16 = 0x00C0;
    /// Change notice: a bitmap of receive channels.
    pub const NOTICE: u16 = 0x0102;
    /// Transmit flow notice: a bitmap of transmit flow ids made, changed or
    /// ended (`docs/protocol-facts.md`, "Flow notices").
    pub const TX_FLOW_NOTICE: u16 = 0x0104;
    /// Receive flow notice: a bitmap of the receive flow numbers 0x3200
    /// lists that changed.
    pub const RX_FLOW_NOTICE: u16 = 0x0105;
    /// Interface status: link speed, MAC and addresses.
    pub const INTERFACE: u16 = 0x0011;
    /// Clock status: PTP state, frequency offset, uuids.
    pub const CLOCK: u16 = 0x0020;
    /// Interface statistics: bytes per second and errors.
    pub const STATISTICS: u16 = 0x0040;
    /// Sample rate: current, configured and the choices.
    pub const SAMPLE_RATE: u16 = 0x0080;
    /// Encoding (bits per sample): current, configured and the choices.
    pub const ENCODING: u16 = 0x0082;
    /// The device has been asked to identify itself (the answer to 0x0063).
    pub const IDENTIFIED: u16 = 0x0062;
}

/// Bits of the Dante model answer's primary capabilities (packet offset
/// 52) [na] (`docs/protocol-facts.md` section 7, "Setting the sample
/// rate").
pub mod capability {
    /// The device can identify itself (0x0063): Dante Controller's Device
    /// View enables its Identify button.
    pub const IDENTIFY: u32 = 0x0000_0001;
    /// The sample rate can be read and set (0x0081): Dante Controller asks
    /// for it.
    pub const SAMPLE_RATE: u32 = 0x0000_0008;
    /// The encoding can be read and set (0x0083).
    pub const ENCODING: u32 = 0x0000_0010;
}

/// The sample rates an AVIO offered, the ones Device Config's menu showed
/// [cap] [hw]: what a device whose rate can be set offers.
pub const SAMPLE_RATES: [u32; 4] = [44_100, 48_000, 88_200, 96_000];
/// The record version the AVIOs wrote in their 0x0080 and 0x0082 [cap].
const AUDIO_VERSION: u16 = 0x0738;
/// The update mode of a value that can be set, as the AVIOs sent it; 0 is
/// fixed [cap] [na].
const SETTABLE: u16 = 2;
/// Where the choices start in a 0x0080 or 0x0082 message.
const CHOICES_AT: usize = 48;

/// The record version netaudio's endpoint writes in its status answers
/// [na]; ours uses it in the interface answer, which Virgil never sends.
pub const STATUS_VERSION: u16 = 0x073C;
/// How long after its query an interface answer goes out, ms, as netaudio's
/// endpoint waits [na].
pub const STATUS_DELAY: u64 = 100;
/// Clock answers published unasked, on a change, at most one per this many
/// ms (our choice: the AVIOs sent theirs as their PTP state changed, some
/// 40 ms apart, `docs/protocol-facts.md` section 7, "Past offset 44").
pub const CLOCK_PUBLISH_INTERVAL: u64 = 1000;
/// Answers waiting for their time; more queries than this are dropped.
const PENDING_LIMIT: usize = 16;
const INTERFACE_LEN: usize = 96;
/// DVS's clock answer, one PTP port: 224 bytes [cap]
/// (`docs/protocol-facts.md` section 7, "Past offset 44").
const CLOCK_LEN: usize = 224;
/// DVS's clock answer from body offset 44 to its end [cap], with its port
/// states (body 48 and 116) and EUI-64s (128, 136, 144) cleared: written
/// per answer.
const CLOCK_PORTS: [u8; 156] = [
    0x00, 0x01, 0x00, 0x34, 0x00, 0x00, 0x00, 0x00, 0x02, 0x34, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x06, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x60, 0x0c, 0x00, 0x00, 0x00, 0x00, 0x0c,
    0x00, 0x78, 0x00, 0x40, 0x00, 0x01, 0x00, 0x00, 0x00, 0x68, 0x10, 0x00, 0x00, 0x00, 0x00, 0x01,
    0x01, 0x02, 0x01, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x00, 0x00, 0x07, 0x00, 0x01, 0x00, 0x07,
    0x00, 0xb8, 0x00, 0x10, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x03, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x01, 0x01, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x41, 0x00, 0x00,
    0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
];
/// Our 0x0062 answer to Identify: the header and the operation, no record
/// (`docs/protocol-facts.md` section 7, "Our answer to Identify").
const IDENTIFIED_LEN: usize = 32;
/// netaudio's endpoint's statistics answer: 24 + 64 bytes [na].
const STATISTICS_LEN: usize = 88;
/// The heartbeat's 0x8000 record with one interface [na] [cap].
const TRAFFIC_LEN: usize = 36;
/// The stratum the shop's followers reported, AVIOs and released Virgil
/// alike [cap].
const FOLLOWER_STRATUM: u8 = 159;
/// netaudio's endpoint's stratum without a PTP data set [na].
const NO_STRATUM: u8 = 255;
/// The stratum released Virgil leads with [vcap].
const LEADER_STRATUM: u8 = 254;

/// What a status query on the control port asks for
/// (`docs/protocol-facts.md` section 7, "Status queries and their answers").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Query {
    /// 0x0061, answered with 0x0060.
    DanteModel,
    /// 0x00C1, answered with 0x00C0.
    MakeModel,
    /// 0x0013, answered with 0x0011.
    Interface,
    /// 0x0021, answered with 0x0020.
    Clock,
    /// 0x0041, answered with 0x0040.
    Statistics,
    /// 0x0081 with no value, answered with 0x0080.
    SampleRate,
    /// 0x0083 with no value, answered with 0x0082.
    Encoding,
}

/// A value Dante Controller sets on the control port: 0x0081 or 0x0083
/// with u32 1 at 32 and the value at 36 (`docs/protocol-facts.md` section
/// 7, "Setting the sample rate"), or a clock setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Setting {
    /// A sample rate, Hz.
    SampleRate(u32),
    /// An encoding, bits per sample.
    Encoding(u32),
    /// Clock Status's Preferred Leader or Enable Sync To External.
    Clock(ClockSetting),
    /// Device View's Identify: 0x0063 (`docs/protocol-facts.md` section 7,
    /// "Clock settings, identify and capability words").
    Identify,
}

/// What an 0x0021 with a mask sets: Dante Controller's Clock Status ticks
/// (`docs/protocol-facts.md` section 7, "Clock settings, identify and
/// capability words"). At least one is there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClockSetting {
    /// Preferred Leader ticked or not: mask bit 0x0002, u8 at 36.
    pub preferred_leader: Option<bool>,
    /// Enable Sync To External ticked or not: mask bit 0x0001, u16 at 34.
    pub sync_to_external: Option<bool>,
}

/// The clock setting mask's bits, at 32.
const CLOCK_SETS_EXTERNAL: u16 = 0x0001;
const CLOCK_SETS_PREFERRED: u16 = 0x0002;

/// The operation of an 8702-framed message to the control port: the
/// manufacturer id, the packet's own length and the tag.
fn operation(packet: &[u8]) -> Option<u16> {
    if packet.len() < 28
        || u16_at(packet, 0)? != MANUFACTURER
        || usize::from(u16_at(packet, 2)?) != packet.len()
        || &packet[16..24] != TAG
    {
        return None;
    }
    u16_at(packet, 26)
}

/// Whether a 0x0081 or 0x0083 message sets a value: u32 1 at 32.
fn sets(packet: &[u8]) -> bool {
    u32_at(packet, 32) == Some(1)
}

/// Whether a 0x0021 message sets something: a mask other than 0 at 32
/// (every clock query recorded had 0 there).
fn clock_sets(packet: &[u8]) -> bool {
    u16_at(packet, 32).is_some_and(|mask| mask != 0)
}

/// The status query in `packet`, of any revision: netaudio accepts 0x0731,
/// 0x073A and 0x073E, Dante software on the owner's shop PC asked with
/// 0x0734 and 0x0735, and released Virgil and the AVIOs there answered
/// those with their usual records (`docs/protocol-facts.md` section 7).
/// The body after the operation is not checked, except that a 0x0081,
/// 0x0083 or 0x0021 that sets something ([`parse_setting`]) is not a
/// query.
pub fn parse_query(packet: &[u8]) -> Option<Query> {
    match operation(packet)? {
        0x0061 => Some(Query::DanteModel),
        0x00C1 => Some(Query::MakeModel),
        0x0013 => Some(Query::Interface),
        0x0021 if !clock_sets(packet) => Some(Query::Clock),
        0x0041 => Some(Query::Statistics),
        0x0081 if !sets(packet) => Some(Query::SampleRate),
        0x0083 if !sets(packet) => Some(Query::Encoding),
        _ => None,
    }
}

/// The value a 0x0081 (sample rate) or 0x0083 (encoding) message sets, if
/// it sets one: u32 1 at 32 and a value other than 0 at 36. Or what a
/// 0x0021 with a mask at 32 sets ([`ClockSetting`]); a mask of other bits
/// alone sets nothing we know. Or an 0x0063, Identify, whatever its body.
pub fn parse_setting(packet: &[u8]) -> Option<Setting> {
    let op = operation(packet)?;
    if op == 0x0021 {
        return parse_clock_setting(packet).map(Setting::Clock);
    }
    if op == 0x0063 {
        return Some(Setting::Identify);
    }
    if !sets(packet) {
        return None;
    }
    let value = u32_at(packet, 36).filter(|&v| v != 0)?;
    match op {
        0x0081 => Some(Setting::SampleRate(value)),
        0x0083 => Some(Setting::Encoding(value)),
        _ => None,
    }
}

/// The clock setting of a 0x0021: only the bytes the mask names are read,
/// the others hold leftovers.
fn parse_clock_setting(packet: &[u8]) -> Option<ClockSetting> {
    let mask = u16_at(packet, 32)?;
    let preferred_leader = if mask & CLOCK_SETS_PREFERRED != 0 {
        Some(*packet.get(36)? != 0)
    } else {
        None
    };
    let sync_to_external = if mask & CLOCK_SETS_EXTERNAL != 0 {
        Some(u16_at(packet, 34)? != 0)
    } else {
        None
    };
    (preferred_leader.is_some() || sync_to_external.is_some()).then_some(ClockSetting {
        preferred_leader,
        sync_to_external,
    })
}

/// The network interface a device reports in its 0x0011 answer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Link {
    /// MAC address.
    pub mac: [u8; 6],
    /// IPv4 address.
    pub address: [u8; 4],
    /// Netmask.
    pub netmask: [u8; 4],
    /// DNS server, zero if unknown.
    pub dns: [u8; 4],
    /// Gateway, zero if unknown.
    pub gateway: [u8; 4],
    /// Link speed in Mbit/s, 0 if unknown.
    pub speed_mbps: u32,
}
const DANTE_MODEL_LEN: usize = 24 + 0xD0;
const MAKE_MODEL_LEN: usize = 24 + 0x158;
const NAME_FIELD: usize = 128;

/// The bitmap's length in a notice for receive channel (or flow) `n`:
/// enough bytes to reach channel `n`'s, one for 0 [vcap] [cap] (DVS,
/// `docs/protocol-facts.md`, "Change notices").
pub fn notice_bytes(n: u16) -> usize {
    usize::from(n.max(1) - 1) / 8 + 1
}

/// A version word: `major << 24 | minor << 16 | patch` [na].
pub const fn version(major: u8, minor: u8, patch: u16) -> u32 {
    (major as u32) << 24 | (minor as u32) << 16 | patch as u32
}

/// What a device says about itself at start-up (the 0x0060 and 0x00C0
/// messages).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    /// Platform software version and its fourth part.
    pub platform_software: (u32, u32),
    /// Platform hardware version and its fourth part.
    pub platform_hardware: (u32, u32),
    /// Platform model id.
    pub platform_model_id: [u8; 8],
    /// Platform model name.
    pub platform_model: String,
    /// Primary capabilities.
    pub capabilities: u32,
    /// ROM boot word.
    pub rom_boot: u32,
    /// Monitoring capabilities.
    pub monitoring_capabilities: u32,
    /// Manufacturer id.
    pub manufacturer_id: [u8; 8],
    /// Product id.
    pub product_id: [u8; 8],
    /// Manufacturer firmware version.
    pub firmware: u32,
    /// Manufacturer name.
    pub manufacturer: String,
    /// Product name.
    pub product: String,
}

impl Identity {
    /// virgil-dante's identity for a product named `product`: the platform
    /// versions and capability words released Virgil 0.8.7 sends (a device
    /// Dante Controller is known to show), with our own names and version,
    /// and the sample-rate and encoding capabilities added.
    pub fn virgil_dante(product: &str) -> Self {
        let id = *b"vdante\0\0";
        Identity {
            platform_software: (version(4, 1, 6), 2),
            platform_hardware: (version(4, 1, 3), 1),
            platform_model_id: id,
            platform_model: "virgil-dante".into(),
            // Released Virgil's word, the rate and encoding Dante
            // Controller reads and sets with 0x0081 and 0x0083, and
            // Identify (0x0063).
            capabilities: 0x0000_1000
                | capability::IDENTIFY
                | capability::SAMPLE_RATE
                | capability::ENCODING,
            rom_boot: 0x0100_0000,
            monitoring_capabilities: 0x0000_001F,
            manufacturer_id: id,
            product_id: id,
            firmware: version(
                parse_u8(env!("CARGO_PKG_VERSION_MAJOR")),
                parse_u8(env!("CARGO_PKG_VERSION_MINOR")),
                parse_u8(env!("CARGO_PKG_VERSION_PATCH")) as u16,
            ),
            manufacturer: "virgil-dante".into(),
            product: product.into(),
        }
    }
}

const fn parse_u8(text: &str) -> u8 {
    let bytes = text.as_bytes();
    let mut value: u8 = 0;
    let mut i = 0;
    while i < bytes.len() {
        value = value.wrapping_mul(10).wrapping_add(bytes[i] - b'0');
        i += 1;
    }
    value
}

/// Answers a monitoring request on the cmc port. Only the control address
/// (0x1001) is answered, as Virgil does; everything else gets `None`.
///
/// `id` and `process` identify this device; `address` and `port` are the
/// control address to give out.
pub fn answer_monitoring(
    datagram: &[u8],
    id: [u8; 8],
    process: u16,
    address: [u8; 4],
    port: u16,
    out: &mut [u8],
) -> Option<usize> {
    let protocol = u16_at(datagram, 0)?;
    let declared = usize::from(u16_at(datagram, 2)?);
    let sequence = u16_at(datagram, 4)?;
    let opcode = u16_at(datagram, 6)?;
    let result = u16_at(datagram, 8)?;
    if protocol != MONITORING
        || declared != datagram.len()
        || declared != MONITORING_HEADER
        || result != 0
        || opcode != CONTROL_ADDRESS
    {
        return None;
    }
    let mut w = Writer::new(out, CONTROL_ADDRESS_LEN).ok()?;
    w.put_u16(0, MONITORING).ok()?;
    w.put_u16(4, sequence).ok()?;
    w.put_u16(6, opcode).ok()?;
    w.put_u16(8, 1).ok()?;
    w.put_u16(10, process).ok()?;
    w.put_bytes(12, &id).ok()?;
    w.put_u16(20, 1).ok()?;
    w.put_bytes(24, &address).ok()?;
    w.put_u16(28, port).ok()?;
    w.finish().ok()
}

/// How far a device's PTP follower is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ClockState {
    /// No leader.
    #[default]
    Listening,
    /// Following a leader, not locked yet.
    Locking,
    /// Locked to its leader.
    Locked,
    /// Leading the domain itself.
    Leading,
}

/// What a device says about its clock: the 0x0020 answer and the
/// heartbeat's frequency offset (`docs/protocol-facts.md` section 7, "The
/// clock answer").
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClockStatus {
    /// How far its follower is.
    pub state: ClockState,
    /// Its own PTPv1 uuid.
    pub uuid: [u8; 6],
    /// The uuid of the clock it follows, zero without one.
    pub master: [u8; 6],
    /// The grandmaster's uuid, zero without one.
    pub grandmaster: [u8; 6],
    /// Frequency offset, ppb.
    pub frequency_ppb: i32,
}

/// What a device says about its network interface's traffic: in every
/// heartbeat (record 0x8000, which Dante Controller shows as Tx and Rx
/// Utilization) and in its 0x0040 answer (`docs/protocol-facts.md`
/// section 7).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Statistics {
    /// Bytes sent per second, as whole Ethernet frames (as an AVIO counts).
    pub tx_bytes_per_second: u32,
    /// Bytes received per second, as whole Ethernet frames.
    pub rx_bytes_per_second: u32,
    /// Send errors so far.
    pub tx_errors: u32,
    /// Receive errors so far.
    pub rx_errors: u32,
}

/// Where a [`Monitor`] packet goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    /// 224.0.0.233:8708.
    Heartbeat,
    /// 224.0.0.231:8702.
    Notice,
    /// 224.0.0.231:8702, an answer to a status query.
    Status,
}

/// Heartbeats, notices and status answers of one device.
#[derive(Clone, Debug)]
pub struct Monitor {
    id: [u8; 8],
    process: u16,
    identity: Identity,
    link: Option<Link>,
    clock: Option<ClockStatus>,
    statistics: Option<Statistics>,
    rate_settable: bool,
    requested_rate: Option<u32>,
    preferred_leader: bool,
    clock_changed: bool,
    next_clock_publish: u64,
    sequence: u16,
    started: bool,
    next_heartbeat: Option<u64>,
    pending: VecDeque<(u64, Query)>,
    out: VecDeque<(Group, Vec<u8>)>,
}

impl Monitor {
    /// A monitor for device `id` with [`Identity::virgil_dante`].
    pub fn new(id: [u8; 8], process: u16) -> Self {
        Self::with_identity(id, process, Identity::virgil_dante("virgil-dante"))
    }

    /// A monitor for device `id`. The first [`Monitor::poll`] sends the two
    /// start-up messages and the first heartbeat.
    pub fn with_identity(id: [u8; 8], process: u16, identity: Identity) -> Self {
        Monitor {
            id,
            process,
            identity,
            link: None,
            clock: None,
            statistics: None,
            rate_settable: false,
            requested_rate: None,
            preferred_leader: false,
            clock_changed: false,
            next_clock_publish: 0,
            sequence: 0,
            started: false,
            next_heartbeat: Some(0),
            pending: VecDeque::new(),
            out: VecDeque::new(),
        }
    }

    /// Sets the interface the 0x0011 answer reports. Without one, interface
    /// queries are not answered.
    pub fn set_link(&mut self, link: Link) {
        self.link = Some(link);
    }

    /// Sets the clock the 0x0020 answer and the heartbeat report. Without
    /// one, clock queries are not answered and the heartbeat says 0 ppb.
    /// When its state, uuid, master or grandmaster changes (not its
    /// frequency offset), the next [`Monitor::poll`] publishes the answer
    /// unasked, as an AVIO does, at most once per
    /// [`CLOCK_PUBLISH_INTERVAL`].
    pub fn set_clock(&mut self, clock: ClockStatus) {
        if let Some(old) = self.clock {
            let key = |c: &ClockStatus| (c.state, c.uuid, c.master, c.grandmaster);
            if key(&old) != key(&clock) {
                self.clock_changed = true;
            }
        }
        self.clock = Some(clock);
    }

    /// Sets whether the device is Preferred Leader, as the clock answer
    /// reports it: as a controller last set it, kept across restarts by the
    /// caller.
    pub fn set_preferred_leader(&mut self, preferred: bool) {
        self.preferred_leader = preferred;
    }

    /// Whether the device is Preferred Leader.
    pub fn preferred_leader(&self) -> bool {
        self.preferred_leader
    }

    /// Sets the traffic the heartbeat's 0x8000 record and the 0x0040 answer
    /// report. Without it, the heartbeat has no 0x8000 record (as released
    /// Virgil's) and statistics queries are not answered.
    pub fn set_statistics(&mut self, statistics: Statistics) {
        self.statistics = Some(statistics);
    }

    /// Whether the sample rate can be set: the 0x0080 answer then offers
    /// every rate in [`SAMPLE_RATES`] and [`Monitor::on_setting`] takes
    /// requests for them. Otherwise it offers the current rate alone, as a
    /// fixed value.
    pub fn set_rate_settable(&mut self, settable: bool) {
        self.rate_settable = settable;
    }

    /// The rate Dante Controller asked for, if it is not the current one.
    pub fn requested_rate(&self) -> Option<u32> {
        self.requested_rate
    }

    /// Takes a status query that came in at `now` and returns whether it
    /// will be answered: the Dante model and make-and-model at once, the
    /// interface, clock, statistics, sample rate and encoding
    /// [`STATUS_DELAY`] later (with the link, clock or statistics set by
    /// then). Nothing is answered after [`Monitor::stop`].
    pub fn on_query(&mut self, now: u64, query: Query) -> bool {
        if self.next_heartbeat.is_none() {
            return false;
        }
        let packet = match query {
            Query::DanteModel => self.dante_model(),
            Query::MakeModel => self.make_model(),
            _ => {
                let known = match query {
                    Query::Interface => self.link.is_some(),
                    Query::Clock => self.clock.is_some(),
                    Query::Statistics => self.statistics.is_some(),
                    _ => true,
                };
                return known && self.answer_later(now, query);
            }
        };
        self.out.push_back((Group::Status, packet));
        true
    }

    fn answer_later(&mut self, now: u64, query: Query) -> bool {
        if self.pending.len() >= PENDING_LIMIT {
            return false;
        }
        self.pending.push_back((now + STATUS_DELAY, query));
        true
    }

    /// Takes a setting that came in at `now`, for a device running at
    /// `control`'s format. Either way the 0x0080, 0x0082 or 0x0020 answer
    /// goes out [`STATUS_DELAY`] later, with the value now configured, as
    /// an AVIO publishes its own after a set (the 0x0020 only once there is
    /// a clock to report, [`Monitor::set_clock`]).
    ///
    /// Returns [`Event::SampleRate`] when the request is for a rate in
    /// [`SAMPLE_RATES`], the rate can be set, and it is not the rate already
    /// configured; going back to the current rate cancels an earlier
    /// request. The device keeps running at its rate: changing it is the
    /// caller's. Returns [`Event::PreferredLeader`] when Preferred Leader
    /// changes. The encoding and Enable Sync To External cannot be set.
    ///
    /// Identify is answered at once with an 0x0062 and returns
    /// [`Event::Identify`]: showing it is the caller's.
    pub fn on_setting(&mut self, now: u64, setting: Setting, control: &Control) -> Option<Event> {
        // Stopped: no answers, no changes.
        self.next_heartbeat?;
        let (query, change) = match setting {
            Setting::SampleRate(rate) => {
                let current = control.format.sample_rate;
                let configured = self.requested_rate.unwrap_or(current);
                let change =
                    self.rate_settable && SAMPLE_RATES.contains(&rate) && rate != configured;
                if change {
                    self.requested_rate = (rate != current).then_some(rate);
                }
                (Query::SampleRate, change.then_some(Event::SampleRate(rate)))
            }
            Setting::Encoding(_) => (Query::Encoding, None),
            Setting::Clock(clock) => {
                let change = clock
                    .preferred_leader
                    .filter(|&p| p != self.preferred_leader);
                if let Some(preferred) = change {
                    self.preferred_leader = preferred;
                }
                (Query::Clock, change.map(Event::PreferredLeader))
            }
            Setting::Identify => {
                let packet = self.message(IDENTIFIED_LEN, opcode::IDENTIFIED);
                self.out.push_back((Group::Status, packet));
                return Some(Event::Identify);
            }
        };
        self.answer_later(now, query);
        change
    }

    /// The sequence number of the last message.
    pub fn sequence(&self) -> u16 {
        self.sequence
    }

    /// Sets the sequence number the next message follows.
    pub fn set_sequence(&mut self, sequence: u16) {
        self.sequence = sequence;
    }

    fn next_sequence(&mut self) -> u16 {
        self.sequence = self.sequence.wrapping_add(1);
        self.sequence
    }

    /// When [`Monitor::poll`] next has something to do.
    pub fn next_timeout(&self) -> Option<u64> {
        let answer = self.pending.front().map(|&(at, _)| at);
        match (self.next_heartbeat, answer) {
            (Some(heartbeat), Some(answer)) => Some(heartbeat.min(answer)),
            (heartbeat, answer) => heartbeat.or(answer),
        }
    }

    /// Queues a heartbeat and the status answers that are due.
    pub fn poll(&mut self, now: u64, control: &Control) {
        if self.clock_changed && now >= self.next_clock_publish && self.next_heartbeat.is_some() {
            self.clock_changed = false;
            self.next_clock_publish = now + CLOCK_PUBLISH_INTERVAL;
            if let Some(clock) = self.clock {
                let packet = self.clock(&clock);
                self.out.push_back((Group::Status, packet));
            }
        }
        while let Some(&(at, query)) = self.pending.front() {
            if now < at {
                break;
            }
            self.pending.pop_front();
            let packet = match (query, self.link, self.clock, self.statistics) {
                (Query::Interface, Some(link), _, _) => self.interface(&link),
                (Query::Clock, _, Some(clock), _) => self.clock(&clock),
                (Query::Statistics, _, _, Some(s)) => self.statistics(&s),
                (Query::SampleRate, ..) => self.sample_rate(control.format),
                (Query::Encoding, ..) => self.encoding(control.format),
                _ => continue,
            };
            self.out.push_back((Group::Status, packet));
        }
        if !self.started && self.next_heartbeat.is_some() {
            self.started = true;
            let model = self.dante_model();
            self.out.push_back((Group::Notice, model));
            let make = self.make_model();
            self.out.push_back((Group::Notice, make));
        }
        if let Some(at) = self.next_heartbeat {
            if now >= at {
                if let Ok(packet) = self.heartbeat(control) {
                    self.out.push_back((Group::Heartbeat, packet));
                }
                // Keep the cadence; after a long pause, start again from now.
                let next = at + HEARTBEAT_INTERVAL;
                self.next_heartbeat = Some(if next <= now {
                    now + HEARTBEAT_INTERVAL
                } else {
                    next
                });
            }
        }
    }

    /// Queues the notices for a change a [`Control`] reported: the
    /// channel's bit, after a 0 for a new route, as Virgil sends them. None
    /// for transmit renames, device renames or latency; a multicast flow's
    /// 0x0104 comes from the flow's change ([`Monitor::on_tx_flows`]).
    pub fn on_event(&mut self, event: Event) {
        let n = match event {
            Event::RxName(n) | Event::RxNameReset(n) | Event::Unrouted(n) | Event::RxStatus(n) => n,
            Event::Routed(n) => {
                let packet = self.notice(0);
                self.out.push_back((Group::Notice, packet));
                n
            }
            Event::DeviceName
            | Event::TxName(_)
            | Event::Latency
            | Event::Multicast(_)
            | Event::SampleRate(_)
            | Event::PreferredLeader(_)
            | Event::Identify => return,
        };
        let packet = self.notice(n);
        self.out.push_back((Group::Notice, packet));
    }

    /// Queues a 0x0104 for the transmit flows `ids` that were made,
    /// changed or ended, as the AVIOs and DVS send it (one notice, a bit
    /// each); nothing when none is given.
    pub fn on_tx_flows(&mut self, ids: &[u16]) {
        self.flow_notice(opcode::TX_FLOW_NOTICE, ids);
    }

    /// Queues a 0x0105 for the receive flows (numbered as 0x3200 lists
    /// them) that changed; nothing when none is given.
    pub fn on_rx_flows(&mut self, flows: &[u16]) {
        self.flow_notice(opcode::RX_FLOW_NOTICE, flows);
    }

    fn flow_notice(&mut self, opcode: u16, ids: &[u16]) {
        if ids.iter().any(|&n| n != 0) {
            let packet = self.bitmap_notice(opcode, ids);
            self.out.push_back((Group::Notice, packet));
        }
    }

    /// The next packet to send.
    pub fn pop_transmit(&mut self) -> Option<(Group, Vec<u8>)> {
        self.out.pop_front()
    }

    /// Stops heartbeats and drops waiting answers (on shutdown).
    pub fn stop(&mut self) {
        self.next_heartbeat = None;
        self.pending.clear();
    }

    /// Builds the next heartbeat for `control`'s channels.
    pub fn heartbeat(&mut self, control: &Control) -> Result<Vec<u8>, Error> {
        let tx = u16::try_from(control.tx().len()).map_err(|_| Error::BadCount)?;
        let rx = u16::try_from(control.rx().len()).map_err(|_| Error::BadCount)?;
        let rate = control.format.sample_rate;
        let sequence = self.next_sequence();
        let levels = usize::from(tx) + usize::from(rx);
        let presence = 24 + levels.div_ceil(4) * 4;
        let latency = 24 + 4 * usize::from(LATENCY_ENTRIES);
        let traffic = if self.statistics.is_some() {
            TRAFFIC_LEN
        } else {
            0
        };
        let len = HEARTBEAT_HEADER + 16 + traffic + presence + latency;
        let mut buf = alloc::vec![0u8; len];
        let mut w = Writer::new(&mut buf, len)?;
        w.put_u16(0, HEARTBEAT)?;
        w.put_u16(4, sequence)?;
        w.put_u16(6, self.process)?;
        w.put_bytes(8, &self.id)?;
        w.put_bytes(16, TAG)?;
        w.put_u16(24, 0x0008)?;
        w.put_u16(26, 0x0001)?;
        w.put_u16(28, 0x1000)?;

        // Records: length, type, extension 4, payload length, then the
        // sequence and a zero word as the extension.
        let mut at = HEARTBEAT_HEADER;
        let mut record = |w: &mut Writer<'_>, kind: u16, size: usize| -> Result<usize, Error> {
            let start = at;
            w.put_u16(start, size as u16)?;
            w.put_u16(start + 2, kind)?;
            w.put_u16(start + 4, 4)?;
            w.put_u16(start + 6, (size - 12) as u16)?;
            w.put_u16(start + 8, sequence)?;
            at += size;
            Ok(start)
        };
        // 0x8001: clock frequency offset, ppb (0 without a clock).
        let start = record(&mut w, 0x8001, 16)?;
        let ppb = self.clock.map_or(0, |c| c.frequency_ppb);
        w.put_u32(start + 12, ppb as u32)?;
        // 0x8000: interface traffic, one interface, where an AVIO puts it.
        if let Some(s) = self.statistics {
            let start = record(&mut w, 0x8000, TRAFFIC_LEN)?;
            w.put_u16(start + 6, 4)?; // 4 here, not the length minus 12
            w.put_u16(start + 12, 0x0010)?;
            w.put_u16(start + 16, 1)?; // interfaces
            w.put_u16(start + 18, 16)?; // entry width
            w.put_u32(start + 20, s.tx_bytes_per_second)?;
            w.put_u32(start + 24, s.rx_bytes_per_second)?;
            w.put_u32(start + 28, s.tx_errors)?;
            w.put_u32(start + 32, s.rx_errors)?;
        }
        // 0x8002: signal presence, no signal on any channel.
        let start = record(&mut w, 0x8002, presence)?;
        w.put_u16(start + 12, tx)?;
        w.put_u16(start + 16, rx)?;
        w.put_u16(start + 20, 0x0018)?;
        for i in 0..levels {
            w.put_u8(start + 24 + i, NO_SIGNAL)?;
        }
        // 0x8003: flow latency, 0 samples on every receive flow.
        let start = record(&mut w, 0x8003, latency)?;
        w.put_u16(start + 12, LATENCY_ENTRIES)?;
        w.put_u16(start + 16, 0x0018)?;
        w.put_u32(start + 20, rate)?;
        let n = w.finish()?;
        buf.truncate(n);
        Ok(buf)
    }

    /// Builds the next change notice for receive channel `n`, or with an
    /// empty bitmap for 0: bit (n − 1) mod 8 of byte (n − 1) / 8, the
    /// bitmap's length in bytes at 32 [vcap] [cap] (DVS).
    pub fn notice(&mut self, n: u16) -> Vec<u8> {
        self.bitmap_notice(opcode::NOTICE, &[n])
    }

    /// Builds the next notice of `opcode` (0x0102, 0x0104 or 0x0105, laid
    /// out alike [cap]) with the bit of each of `ids`: bit (n − 1) mod 8 of
    /// byte (n − 1) / 8, the bitmap as long as the highest needs (one zero
    /// byte for none), its length in bytes at 32.
    pub fn bitmap_notice(&mut self, opcode: u16, ids: &[u16]) -> Vec<u8> {
        let bytes = notice_bytes(ids.iter().copied().max().unwrap_or(0));
        let mut buf = self.message(NOTICE_LEN - 1 + bytes, opcode);
        // At most 8192 bytes, so it fits.
        put(&mut buf, 32, &(bytes as u16).to_be_bytes());
        for i in ids.iter().filter_map(|&n| usize::from(n).checked_sub(1)) {
            // i / 8 < bytes: the bitmap reaches the highest id's byte.
            buf[34 + i / 8] |= 1 << (i % 8);
        }
        buf
    }

    /// The next 8702 message of `len` bytes: header and record version and
    /// opcode.
    fn message(&mut self, len: usize, opcode: u16) -> Vec<u8> {
        self.message_version(len, RECORD_VERSION, opcode)
    }

    fn message_version(&mut self, len: usize, version: u16, opcode: u16) -> Vec<u8> {
        let sequence = self.next_sequence();
        let mut buf = alloc::vec![0u8; len];
        put(&mut buf, 0, &MANUFACTURER.to_be_bytes());
        put(&mut buf, 2, &(len as u16).to_be_bytes());
        put(&mut buf, 4, &sequence.to_be_bytes());
        put(&mut buf, 6, &self.process.to_be_bytes());
        put(&mut buf, 8, &self.id);
        put(&mut buf, 16, TAG);
        put(&mut buf, 24, &version.to_be_bytes());
        put(&mut buf, 26, &opcode.to_be_bytes());
        buf
    }

    /// Builds the next 0x0011 (interface) message for one interface, as
    /// netaudio's endpoint sends it [na].
    pub fn interface(&mut self, link: &Link) -> Vec<u8> {
        let mut buf = self.message_version(INTERFACE_LEN, STATUS_VERSION, opcode::INTERFACE);
        put(&mut buf, 32, &1u16.to_be_bytes());
        put(&mut buf, 36, &link.speed_mbps.to_be_bytes());
        put(&mut buf, 40, &1u16.to_be_bytes());
        put(&mut buf, 42, &link.mac);
        put(&mut buf, 48, &link.address);
        put(&mut buf, 52, &link.netmask);
        put(&mut buf, 56, &link.dns);
        put(&mut buf, 60, &link.gateway);
        put(&mut buf, 64, &24u16.to_be_bytes());
        put(&mut buf, 66, &48u16.to_be_bytes());
        buf
    }

    /// Builds the next 0x0020 (clock) message: released Virgil's length and
    /// record version, with the uuids 6 bytes each as the AVIOs and
    /// netaudio's endpoint write them, and the states netaudio's endpoint
    /// writes (`docs/protocol-facts.md` section 7, "The clock answer").
    pub fn clock(&mut self, clock: &ClockStatus) -> Vec<u8> {
        let mut buf = self.message(CLOCK_LEN, opcode::CLOCK);
        let r = 24;
        // Clock state, servo state and stratum, as AVIO-DAI2 answered while
        // it listened, locked, was locked and led [cap]
        // (`docs/protocol-facts.md` section 7, "An AVIO's answers as it
        // locks and leads").
        let (clock_state, servo, stratum) = match clock.state {
            ClockState::Listening => (1u16, 6u16, NO_STRATUM),
            ClockState::Locking => (3, 2, NO_STRATUM),
            ClockState::Locked => (3, 3, FOLLOWER_STRATUM),
            ClockState::Leading => (2, 6, LEADER_STRATUM),
        };
        put(&mut buf, r + 8, &clock_state.to_be_bytes());
        put(&mut buf, r + 10, &servo.to_be_bytes());
        buf[r + 14] = u8::from(self.preferred_leader);
        buf[r + 15] = stratum;
        put(&mut buf, r + 16, &clock.frequency_ppb.to_be_bytes());
        // With no leader, the device names itself, as DVS and AVIO-DAI2 do
        // [cap] (`docs/protocol-facts.md` section 7, "DVS with no leader").
        let or_own = |mac: [u8; 6]| if mac == [0; 6] { clock.uuid } else { mac };
        let (master, grandmaster) = (or_own(clock.master), or_own(clock.grandmaster));
        put(&mut buf, r + 20, &clock.uuid);
        put(&mut buf, r + 28, &master);
        put(&mut buf, r + 36, &grandmaster);
        put(&mut buf, r + 44, &CLOCK_PORTS);
        // IEEE 1588 portState [std]: LISTENING, SLAVE or MASTER.
        let port_state: u16 = match clock.state {
            ClockState::Listening => 4,
            ClockState::Locking | ClockState::Locked => 9,
            ClockState::Leading => 6,
        };
        put(&mut buf, r + 48, &port_state.to_be_bytes());
        put(&mut buf, r + 116, &port_state.to_be_bytes());
        // Not locked yet, as the AVIO marks it.
        if matches!(clock.state, ClockState::Listening | ClockState::Locking) {
            buf[r + 81] = 0x08;
        }
        put(&mut buf, r + 128, &eui64(clock.uuid));
        put(&mut buf, r + 136, &eui64(master));
        put(&mut buf, r + 144, &eui64(grandmaster));
        buf
    }

    /// Builds the next 0x0040 (statistics) message for one interface, as
    /// netaudio's endpoint sends it [na]: one group of one record, both
    /// capabilities (utilization and errors).
    pub fn statistics(&mut self, s: &Statistics) -> Vec<u8> {
        let mut buf = self.message_version(STATISTICS_LEN, STATUS_VERSION, opcode::STATISTICS);
        let r = 24;
        put(&mut buf, r + 8, &1u16.to_be_bytes()); // groups
        put(&mut buf, r + 10, &36u16.to_be_bytes()); // the group
        put(&mut buf, r + 12, &16u16.to_be_bytes()); // the header record
        put(&mut buf, r + 16, &20u16.to_be_bytes());
        buf[r + 20] = 1;
        put(&mut buf, r + 32, &3u32.to_be_bytes()); // capabilities
        put(&mut buf, r + 36, &1u16.to_be_bytes()); // records in the group
        put(&mut buf, r + 38, &40u16.to_be_bytes()); // the record
        put(&mut buf, r + 40, &s.tx_bytes_per_second.to_be_bytes());
        put(&mut buf, r + 44, &s.rx_bytes_per_second.to_be_bytes());
        put(&mut buf, r + 48, &s.tx_errors.to_be_bytes());
        put(&mut buf, r + 52, &s.rx_errors.to_be_bytes());
        put(&mut buf, r + 58, &1u16.to_be_bytes()); // status
        buf
    }

    /// Builds the next 0x0080 (sample rate) message for a device running
    /// at `format`, in the AVIOs' layout [cap]: every rate in
    /// [`SAMPLE_RATES`] and the one requested when the rate can be set,
    /// else the current rate alone, fixed, as the AVIO USB-C sends its own
    /// (`docs/protocol-facts.md` section 7, "Setting the sample rate").
    pub fn sample_rate(&mut self, format: Format) -> Vec<u8> {
        let current = format.sample_rate;
        if self.rate_settable {
            let configured = self.requested_rate.unwrap_or(current);
            self.audio_value(
                opcode::SAMPLE_RATE,
                current,
                configured,
                SETTABLE,
                &SAMPLE_RATES,
            )
        } else {
            self.audio_value(opcode::SAMPLE_RATE, current, current, 0, &[current])
        }
    }

    /// Builds the next 0x0082 (encoding) message for a device running at
    /// `format`: its bits per sample alone, fixed.
    pub fn encoding(&mut self, format: Format) -> Vec<u8> {
        let bits = u32::from(format.bits);
        self.audio_value(opcode::ENCODING, bits, bits, 0, &[bits])
    }

    /// A 0x0080 or 0x0082 message: u16 24 and the count of choices at 32,
    /// the current value at 36, the configured value at 40, the update
    /// mode at 44 and the choices from 48.
    fn audio_value(
        &mut self,
        op: u16,
        current: u32,
        configured: u32,
        mode: u16,
        choices: &[u32],
    ) -> Vec<u8> {
        let mut buf = self.message_version(CHOICES_AT + 4 * choices.len(), AUDIO_VERSION, op);
        put(&mut buf, 32, &((CHOICES_AT - 24) as u16).to_be_bytes());
        put(&mut buf, 34, &(choices.len() as u16).to_be_bytes());
        put(&mut buf, 36, &current.to_be_bytes());
        put(&mut buf, 40, &configured.to_be_bytes());
        put(&mut buf, 44, &mode.to_be_bytes());
        for (i, choice) in choices.iter().enumerate() {
            put(&mut buf, CHOICES_AT + 4 * i, &choice.to_be_bytes());
        }
        buf
    }

    /// Builds the next 0x0060 (Dante model) message.
    pub fn dante_model(&mut self) -> Vec<u8> {
        let mut buf = self.message(DANTE_MODEL_LEN, opcode::DANTE_MODEL);
        let i = &self.identity;
        let r = 24;
        put(&mut buf, r + 0x08, &i.platform_software.0.to_be_bytes());
        put(&mut buf, r + 0x0C, &i.platform_hardware.0.to_be_bytes());
        put(&mut buf, r + 0x14, &i.platform_model_id);
        put(&mut buf, r + 0x1C, &i.capabilities.to_be_bytes());
        put(&mut buf, r + 0x28, &i.platform_software.1.to_be_bytes());
        put(&mut buf, r + 0x2C, &i.platform_hardware.1.to_be_bytes());
        put(&mut buf, r + 0x30, &i.rom_boot.to_be_bytes());
        put_name(&mut buf, r + 0x40, &i.platform_model);
        put(&mut buf, r + 0xC0, &i.monitoring_capabilities.to_be_bytes());
        buf
    }

    /// Builds the next 0x00C0 (make and model) message.
    pub fn make_model(&mut self) -> Vec<u8> {
        let mut buf = self.message(MAKE_MODEL_LEN, opcode::MAKE_MODEL);
        let i = &self.identity;
        let r = 24;
        put(&mut buf, r + 0x08, &i.manufacturer_id);
        put(&mut buf, r + 0x10, &i.product_id);
        put(&mut buf, r + 0x24, &i.firmware.to_be_bytes());
        put_name(&mut buf, r + 0x34, &i.manufacturer);
        put_name(&mut buf, r + 0xB4, &i.product);
        buf
    }
}

/// A MAC as an EUI-64 (`ff fe` in the middle), zeros for none.
fn eui64(mac: [u8; 6]) -> [u8; 8] {
    if mac == [0; 6] {
        return [0; 8];
    }
    [mac[0], mac[1], mac[2], 0xff, 0xfe, mac[3], mac[4], mac[5]]
}

fn put(buf: &mut [u8], at: usize, bytes: &[u8]) {
    buf[at..at + bytes.len()].copy_from_slice(bytes);
}

/// A NUL-padded 128-byte name field; a longer name is cut to 127 bytes.
fn put_name(buf: &mut [u8], at: usize, name: &str) {
    let bytes = &name.as_bytes()[..name.len().min(NAME_FIELD - 1)];
    put(buf, at, bytes);
}

/// A heartbeat's device id and sequence, if `packet` is a heartbeat.
pub fn parse_heartbeat(packet: &[u8]) -> Option<([u8; 8], u16)> {
    if packet.len() < HEARTBEAT_HEADER
        || u16_at(packet, 0)? != HEARTBEAT
        || usize::from(u16_at(packet, 2)?) != packet.len()
        || &packet[16..24] != TAG
    {
        return None;
    }
    Some((packet[8..16].try_into().ok()?, u16_at(packet, 4)?))
}

#[cfg(test)]
mod tests;
