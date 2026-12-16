//! The device side of ARC: a controller's requests answered from the
//! device's own state.
//!
//! Sans-IO. [`Control::answer`] takes a request datagram and writes the
//! answer, if any; what a request changed comes out as [`Event`]s, so the
//! caller can republish names or start and stop subscriptions. Each event
//! says what happened, so it can be handled at any time after. The answers
//! follow released Virgil where it answers (`docs/protocol-facts.md`
//! section 3, [vcap]) and netaudio's responder elsewhere.

use alloc::collections::VecDeque;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::arc::{
    self, opcode, property, protocol, status, DeviceInfo, Format, Header, PropertyRequest,
    PropertyValue, RangeRequest, RenameRequest, RxChannelsPageWriter, RxRecord, SubscribeRequest,
    TxChannelsPageWriter, TxNamesPageWriter,
};
use crate::discovery;
use crate::Error;

mod multicast;
pub use multicast::{
    multicast_frames_per_packet, multicast_group, MulticastFlow, MULTICAST_FPP, MULTICAST_PORT,
    REFUSED_FLOW, TX_FLOW_NUMBERS,
};

/// Longest device or channel name, in characters.
pub const MAX_NAME: usize = 31;
/// Flags of a transmit record in Virgil's pages [vcap].
pub const TX_FLAGS: u16 = 0x0007;
/// Flags of a receive record in Virgil's pages [vcap].
pub const RX_FLAGS: u16 = 0x0006;
/// Result Virgil sends for a rename it refuses [vcap].
pub const REFUSED: u16 = 0xFFFF;
/// Subscription status of a route not (yet) resolved: netaudio's
/// `UNRESOLVED` with rx status 0.
pub const UNRESOLVED: u16 = 0x0001;
/// Subscription status of a receive channel getting audio (netaudio's
/// `DYNAMIC`); its record then shows one interface available and in use
/// [vcap], as it does receiving multicast (`STATIC`, as an AVIO shows it,
/// `docs/protocol-facts.md` section 3).
pub const RECEIVING: u16 = crate::receive::subscription::DYNAMIC;
/// Whether a receive channel with subscription status `status` is getting
/// audio, unicast or multicast.
fn receiving(status: u16) -> bool {
    matches!(status, RECEIVING | crate::receive::subscription::STATIC)
}

/// Flow slots a 0x2200 / 0x3200 answer reserves, as Virgil's.
const FLOW_SLOTS: u8 = 16;
/// Receive records per page. Virgil fills at most 7 [vcap]; netaudio's
/// responder up to 16. Pages also stop when the packet is full.
const RX_PAGE: u16 = arc::RX_PER_PAGE as u16;
const TX_PAGE: u16 = arc::TX_PER_PAGE as u16;

/// Whether `name` may be a device name: 1 to 31 ASCII letters, digits and
/// hyphens, not starting or ending with a hyphen.
pub fn valid_device_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && !name.starts_with('-')
        && !name.ends_with('-')
}

/// Whether `name` may be a channel name: 1 to 31 printable ASCII
/// characters or spaces.
pub fn valid_channel_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= MAX_NAME && name.bytes().all(|b| (0x20..0x7F).contains(&b))
}

/// A transmit channel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TxSlot {
    /// The default name, such as `01`.
    pub default_name: String,
    /// The current name (the default until renamed).
    pub name: String,
}

/// A receive channel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RxSlot {
    /// The default name.
    pub default_name: String,
    /// The current name.
    pub name: String,
    /// The route: (transmit channel, transmit device), or `None`.
    pub source: Option<(String, String)>,
    /// Subscription status, as a 0x3000 page shows it.
    pub status: u16,
}

/// A flow this device receives, as 0x3200 lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReceivedFlow {
    /// Where it arrives: our address.
    pub address: [u8; 4],
    /// The port it arrives on.
    pub port: u16,
    /// The receive channel (1-based) each slot feeds; 0 for none.
    pub rx: Vec<u16>,
}

/// Something a request changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// The device name changed.
    DeviceName,
    /// A transmit channel's name changed.
    TxName(u16),
    /// A receive channel was given a name other than its default.
    RxName(u16),
    /// A receive channel's name went back to its default.
    RxNameReset(u16),
    /// A receive channel was routed (subscribed) to a source.
    Routed(u16),
    /// A receive channel's route was cleared.
    Unrouted(u16),
    /// A receive channel's subscription status changed
    /// ([`Control::set_rx_status`]).
    RxStatus(u16),
    /// The latency changed.
    Latency,
    /// Multicast transmit flow `n` was made, deleted or moved to another
    /// group ([`Control::multicast`]).
    Multicast(u16),
    /// A controller asked for this sample rate, Hz
    /// ([`crate::conmon::Monitor::on_setting`]). The device keeps running at
    /// its rate until the caller restarts it at this one.
    SampleRate(u32),
    /// A controller ticked (true) or unticked Preferred Leader
    /// ([`crate::conmon::Monitor::on_setting`]): the device's clock answer
    /// says so; the caller keeps it across restarts and uses it in its
    /// leader's choice.
    PreferredLeader(bool),
    /// A controller asked the device to identify itself (Dante Controller's
    /// Identify, [`crate::conmon::Monitor::on_setting`]): showing it, as an
    /// AVIO blinks its lights, is the caller's.
    Identify,
}

/// Frames per packet a device offers: (default, smallest, largest).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FramesPerPacket {
    /// Default.
    pub default: u16,
    /// Smallest.
    pub min: u16,
    /// Largest.
    pub max: u16,
}

/// A device's ARC state.
#[derive(Clone, Debug)]
pub struct Control {
    name: String,
    default_name: String,
    id: [u8; 8],
    /// 0x1003 model code.
    pub model_code: String,
    /// 0x1003 port string, if any.
    pub port: Option<String>,
    /// The display name is `<product>-<device id>`.
    pub product: String,
    /// The format pages show.
    pub format: Format,
    /// Frames per packet, as properties show them.
    pub fpp: FramesPerPacket,
    latency_ns: u32,
    /// Receive latency, ns, as properties show it.
    pub rx_latency_ns: u32,
    /// The latencies a controller may set; `None`: any.
    pub latency_limits: Option<LatencyLimits>,
    tx: Vec<TxSlot>,
    rx: Vec<RxSlot>,
    multicast: Vec<MulticastFlow>,
    received: Vec<ReceivedFlow>,
    events: VecDeque<Event>,
}

/// The latencies a controller may set with 0x1101, shown in the properties
/// (0x8306, 0x8302). Dante Controller offers a latency menu only when it has
/// them (`docs/protocol-facts.md`, 0x1100).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LatencyLimits {
    /// Smallest, ns.
    pub min_ns: u32,
    /// Largest, ns.
    pub max_ns: u32,
}

impl LatencyLimits {
    /// Whether a controller may set `ns`.
    pub fn allows(&self, ns: u32) -> bool {
        (self.min_ns..=self.max_ns).contains(&ns)
    }
}

/// Default name of channel `n`: two digits at least, as Virgil's `01`.
fn numbered(n: usize) -> String {
    format!("{n:02}")
}

impl Control {
    /// A device named `name` with `tx` and `rx` channels named `01`, `02`
    /// and so on, 48 kHz 24-bit, `fpp` 32 (2 to 32), 4 ms latency.
    pub fn new(name: &str, id: [u8; 8], tx: u16, rx: u16) -> Result<Self, Error> {
        if !valid_device_name(name) {
            return Err(Error::BadValue);
        }
        let tx = (1..=usize::from(tx))
            .map(|n| TxSlot {
                default_name: numbered(n),
                name: numbered(n),
            })
            .collect();
        let rx = (1..=usize::from(rx))
            .map(|n| RxSlot {
                default_name: numbered(n),
                name: numbered(n),
                source: None,
                status: 0,
            })
            .collect();
        Ok(Control {
            name: name.into(),
            default_name: name.into(),
            id,
            model_code: "virgil-dante".into(),
            port: None,
            product: "virgil-dante".into(),
            format: Format {
                sample_rate: 48_000,
                bits: 24,
            },
            fpp: FramesPerPacket {
                default: 32,
                min: 2,
                max: 32,
            },
            latency_ns: 4_000_000,
            rx_latency_ns: 4_000_000,
            latency_limits: None,
            tx,
            rx,
            multicast: Vec::new(),
            received: Vec::new(),
            events: VecDeque::new(),
        })
    }

    /// The device name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The device id.
    pub fn id(&self) -> [u8; 8] {
        self.id
    }

    /// The transmit channels.
    pub fn tx(&self) -> &[TxSlot] {
        &self.tx
    }

    /// The receive channels.
    pub fn rx(&self) -> &[RxSlot] {
        &self.rx
    }

    /// The (unicast) latency, ns.
    pub fn latency_ns(&self) -> u32 {
        self.latency_ns
    }

    /// The transmit channels as discovery publishes them.
    pub fn tx_channels(&self) -> Vec<discovery::TxChannel<'_>> {
        self.tx
            .iter()
            .map(|t| discovery::TxChannel {
                default_name: &t.default_name,
                name: &t.name,
            })
            .collect()
    }

    /// Sets the latency asked of receivers of our flows, ns (4 ms at first;
    /// Dante Controller changes it with [`Event::Latency`]); no event.
    pub fn set_latency_ns(&mut self, ns: u32) {
        if ns != 0 {
            self.latency_ns = ns;
        }
    }

    /// Renames transmit channel `n` (1-based) locally; no event.
    pub fn set_tx_name(&mut self, n: u16, name: &str) -> Result<(), Error> {
        let slot = self.tx_slot(n).ok_or(Error::BadValue)?;
        if !valid_channel_name(name) {
            return Err(Error::BadValue);
        }
        slot.name = name.into();
        Ok(())
    }

    /// Renames receive channel `n` (1-based) locally; no event.
    pub fn set_rx_name(&mut self, n: u16, name: &str) -> Result<(), Error> {
        let slot = self.rx_slot(n).ok_or(Error::BadValue)?;
        if !valid_channel_name(name) {
            return Err(Error::BadValue);
        }
        slot.name = name.into();
        Ok(())
    }

    /// Routes receive channel `n` (1-based) to transmit channel `channel`
    /// of `device`, or clears its route, as a subscribe request does (a
    /// route restored after a restart): queues [`Event::Routed`] or
    /// [`Event::Unrouted`].
    pub fn set_route(&mut self, n: u16, source: Option<(&str, &str)>) -> Result<(), Error> {
        if source.is_some_and(|(c, d)| !valid_channel_name(c) || !valid_device_name(d)) {
            return Err(Error::BadValue);
        }
        let slot = self.rx_slot(n).ok_or(Error::BadValue)?;
        slot.source = source.map(|(c, d)| (String::from(c), String::from(d)));
        slot.status = if source.is_some() { UNRESOLVED } else { 0 };
        self.events.push_back(if source.is_some() {
            Event::Routed(n)
        } else {
            Event::Unrouted(n)
        });
        Ok(())
    }

    /// Sets the flows this device receives, which 0x3200 lists numbered
    /// from 1 in this order (released Virgil numbers its one flow 1).
    /// Returns the numbers whose flow was added, changed or removed, for
    /// the 0x0105 notice ([`crate::conmon::Monitor::on_rx_flows`]).
    pub fn set_received_flows(&mut self, flows: Vec<ReceivedFlow>) -> Vec<u16> {
        let longest = self.received.len().max(flows.len());
        let changed = (0..longest)
            .filter(|&i| self.received.get(i) != flows.get(i))
            .map_while(|i| u16::try_from(i + 1).ok())
            .collect();
        self.received = flows;
        changed
    }

    /// The flows [`Control::set_received_flows`] gave.
    pub fn received_flows(&self) -> &[ReceivedFlow] {
        &self.received
    }

    /// Sets receive channel `n`'s subscription status, as the subscription
    /// progresses. Queues [`Event::RxStatus`] when it changes.
    pub fn set_rx_status(&mut self, n: u16, status: u16) {
        if let Some(slot) = self.rx_slot(n) {
            if slot.status != status {
                slot.status = status;
                self.events.push_back(Event::RxStatus(n));
            }
        }
    }

    /// The next change a request made.
    pub fn pop_event(&mut self) -> Option<Event> {
        self.events.pop_front()
    }

    fn tx_slot(&mut self, n: u16) -> Option<&mut TxSlot> {
        self.tx.get_mut(usize::from(n).checked_sub(1)?)
    }

    fn rx_slot(&mut self, n: u16) -> Option<&mut RxSlot> {
        self.rx.get_mut(usize::from(n).checked_sub(1)?)
    }

    /// The 0x1003 strings.
    pub fn display_name(&self) -> String {
        let mut id = String::with_capacity(16);
        for b in self.id {
            id.push_str(&format!("{b:02x}"));
        }
        format!("{}-{}", self.product, id)
    }

    /// Answers one request datagram into `out` (at least
    /// [`arc::MAX_PACKET`] bytes). Returns the answer's length, or `None`
    /// when the datagram gets no answer: not a request, or malformed beyond
    /// what a status can say.
    pub fn answer(&mut self, datagram: &[u8], out: &mut [u8]) -> Option<usize> {
        let (header, packet) = Header::parse(datagram).ok()?;
        if !header.is_request() {
            return None;
        }
        let known = [
            protocol::ARC,
            protocol::ARC_2729,
            protocol::ARC_2801,
            protocol::ARC_2809,
            protocol::ARC_280C,
            protocol::ARC_280F,
        ];
        if !known.contains(&header.protocol) {
            return reply(out, &header, status::UNSUPPORTED_REVISION);
        }
        let bare = packet.len() == arc::HEADER_LEN;
        match header.opcode {
            opcode::CHANNEL_COUNTS if bare => arc::encode_counts_as_virgil(
                out,
                &header,
                self.tx.len() as u16,
                self.rx.len() as u16,
            )
            .ok(),
            opcode::DEVICE_NAME if bare => arc::encode_device_name(out, &header, &self.name).ok(),
            opcode::DEVICE_INFO if bare => {
                let display = self.display_name();
                let info = DeviceInfo {
                    model_code: &self.model_code,
                    port: self.port.as_deref(),
                    model_name: &self.name,
                    display_name: &display,
                };
                arc::encode_device_info(out, &header, &info).ok()
            }
            opcode::PROPERTY_DIRECTORY if bare => self.property_directory(out, &header),
            opcode::CHANNEL_COUNTS
            | opcode::DEVICE_NAME
            | opcode::DEVICE_INFO
            | opcode::PROPERTY_DIRECTORY => reply(out, &header, status::TOO_LONG),
            opcode::PROPERTIES => self.properties(datagram, &header, out),
            opcode::SET_PROPERTIES => self.set_latency(datagram, &header, out),
            opcode::SET_DEVICE_NAME => self.set_device_name(datagram, &header, out),
            opcode::TX_CHANNELS | opcode::TX_NAMES | opcode::RX_CHANNELS => {
                self.page(datagram, &header, out)
            }
            opcode::TX_FLOWS => self.tx_flows(datagram, &header, out),
            opcode::CREATE_TX_FLOW => self.create_flow(datagram, &header, out),
            opcode::DELETE_TX_FLOW => self.delete_flow(datagram, &header, out),
            opcode::RX_FLOWS => self.rx_flows(datagram, &header, out),
            opcode::SET_TX_NAME | opcode::SET_RX_NAME => self.rename(datagram, &header, out),
            opcode::SUBSCRIBE => self.subscribe(datagram, &header, out),
            opcode::CLEAR_RECEIVER => self.clear(datagram, &header, out),
            _ => reply(out, &header, status::FRONTEND_UNAVAILABLE),
        }
    }

    /// 0x3200: the flows this device receives from the first flow number
    /// asked for, a page of up to [`FLOW_SLOTS`] or what fits.
    fn rx_flows(&self, datagram: &[u8], header: &Header, out: &mut [u8]) -> Option<usize> {
        let request = match range_request(datagram) {
            Ok(request) => request,
            Err(code) => return reply(out, header, code),
        };
        let from = request.first().map_or(1, |(first, _)| first.max(1));
        let records: Vec<arc::flows::RxFlow<'_>> = self
            .received
            .iter()
            .zip(1u16..)
            .filter(|(_, n)| *n >= from)
            .map(|(f, flow)| arc::flows::RxFlow {
                flow,
                sample_rate: self.format.sample_rate,
                bits: self.format.bits,
                address: f.address,
                port: f.port,
                rx: &f.rx,
                latency_ns: self.rx_latency_ns,
            })
            .collect();
        let channels = u16::try_from(self.rx.len()).unwrap_or(u16::MAX);
        arc::flows::encode_rx_flows(out, header, FLOW_SLOTS, &records, channels)
            .ok()
            .map(|(n, _)| n)
    }

    /// The properties [`Control::properties`] answers, the latencies
    /// settable: Dante Controller sends 0x1101 only when they are
    /// (`docs/protocol-facts.md`, 0x1102).
    fn property_directory(&self, out: &mut [u8], header: &Header) -> Option<usize> {
        use arc::access::{READ, SET};
        const ENTRIES: [(u16, u16); 9] = [
            (property::UNICAST_LATENCY, SET),
            (property::DEFAULT_FPP, READ),
            (property::UNICAST_FPP, READ),
            (property::MIN_FPP, READ),
            (property::MAX_FPP, READ),
            (property::RX_LATENCY, SET),
            (property::RX_FPP, READ),
            // Answered only with limits.
            (property::MIN_LATENCY, READ),
            (property::MAX_LATENCY, READ),
        ];
        let n = if self.latency_limits.is_some() { 9 } else { 7 };
        arc::encode_property_directory(out, header, &ENTRIES[..n]).ok()
    }

    fn properties(&self, datagram: &[u8], header: &Header, out: &mut [u8]) -> Option<usize> {
        if datagram.len() == arc::HEADER_LEN {
            return arc::encode_bare_properties(out, header).ok();
        }
        let request = match PropertyRequest::parse(datagram) {
            Ok(request) => request,
            Err(Error::BadLength) => return reply(out, header, status::TOO_LONG),
            Err(_) => return reply(out, header, status::TOO_SHORT),
        };
        let rows: Vec<(u16, Option<PropertyValue>)> = request
            .ids()
            .map(|id| {
                let value = match id {
                    property::DEFAULT_FPP | property::UNICAST_FPP | property::RX_FPP => {
                        Some(PropertyValue::Word(self.fpp.default))
                    }
                    property::MIN_FPP => Some(PropertyValue::Word(self.fpp.min)),
                    property::MAX_FPP => Some(PropertyValue::Word(self.fpp.max)),
                    property::UNICAST_LATENCY => Some(PropertyValue::Long(self.latency_ns)),
                    property::RX_LATENCY => Some(PropertyValue::Long(self.rx_latency_ns)),
                    property::MIN_LATENCY => {
                        self.latency_limits.map(|l| PropertyValue::Long(l.min_ns))
                    }
                    property::MAX_LATENCY => {
                        self.latency_limits.map(|l| PropertyValue::Long(l.max_ns))
                    }
                    _ => None,
                };
                (id, value)
            })
            .collect();
        arc::encode_properties(out, header, &rows).ok()
    }

    fn set_latency(&mut self, datagram: &[u8], header: &Header, out: &mut [u8]) -> Option<usize> {
        let Ok((_, latency, _)) = arc::parse_set_latency(datagram) else {
            return reply(out, header, status::FRONTEND_UNAVAILABLE);
        };
        if latency == 0 || self.latency_limits.is_some_and(|l| !l.allows(latency)) {
            return reply(out, header, REFUSED);
        }
        if latency != self.latency_ns {
            self.latency_ns = latency;
            self.rx_latency_ns = latency;
            self.events.push_back(Event::Latency);
        }
        arc::encode_set_latency_reply(out, header, self.latency_ns, self.rx_latency_ns).ok()
    }

    fn set_device_name(
        &mut self,
        datagram: &[u8],
        header: &Header,
        out: &mut [u8],
    ) -> Option<usize> {
        let name = match arc::parse_set_device_name(datagram) {
            Ok((_, Some(name))) if valid_device_name(name) => String::from(name),
            Ok((_, None)) => self.default_name.clone(),
            _ => return reply(out, header, REFUSED),
        };
        if name != self.name {
            self.name = name;
            self.events.push_back(Event::DeviceName);
        }
        reply(out, header, status::SUCCESS)
    }

    fn rename(&mut self, datagram: &[u8], header: &Header, out: &mut [u8]) -> Option<usize> {
        let Ok(request) = RenameRequest::parse(datagram) else {
            return reply(out, header, REFUSED);
        };
        let answer = |out: &mut [u8], code| arc::encode_rename_reply(out, &request, code).ok();
        if request.name.is_some_and(|n| !valid_channel_name(n)) {
            return answer(out, REFUSED);
        }
        let n = request.channel;
        let event = if request.transmit {
            let Some(slot) = self.tx_slot(n) else {
                return answer(out, REFUSED);
            };
            let name = String::from(request.name.unwrap_or(&slot.default_name));
            (core::mem::replace(&mut slot.name, name.clone()) != name).then_some(Event::TxName(n))
        } else {
            let Some(slot) = self.rx_slot(n) else {
                return answer(out, REFUSED);
            };
            let name = String::from(request.name.unwrap_or(&slot.default_name));
            let event = if name == slot.default_name {
                Event::RxNameReset(n)
            } else {
                Event::RxName(n)
            };
            (core::mem::replace(&mut slot.name, name.clone()) != name).then_some(event)
        };
        self.events.extend(event);
        answer(out, status::SUCCESS)
    }

    fn subscribe(&mut self, datagram: &[u8], header: &Header, out: &mut [u8]) -> Option<usize> {
        let request = match SubscribeRequest::parse(datagram) {
            Ok(request) => request,
            Err(Error::Truncated) if datagram.len() < 12 => {
                return reply(out, header, status::TOO_SHORT)
            }
            Err(_) => return None,
        };
        let mut result = status::SUCCESS;
        for route in request.iter() {
            let n = route.rx_channel;
            let Some(slot) = self.rx_slot(n) else {
                result = status::UNKNOWN_RECEIVER;
                continue;
            };
            let source = route
                .source
                .map(|(c, d)| (String::from(c), String::from(d)));
            let event = if source.is_some() {
                Event::Routed(n)
            } else {
                Event::Unrouted(n)
            };
            slot.status = if source.is_some() { UNRESOLVED } else { 0 };
            slot.source = source;
            self.events.push_back(event);
        }
        reply(out, header, result)
    }

    fn clear(&mut self, datagram: &[u8], header: &Header, out: &mut [u8]) -> Option<usize> {
        let n = match arc::parse_clear(datagram) {
            Ok((_, n)) => n,
            Err(Error::Truncated) => return reply(out, header, status::TOO_SHORT),
            Err(Error::BadLength) => return reply(out, header, status::TOO_LONG),
            Err(_) => return None,
        };
        let Some(slot) = self.rx_slot(n) else {
            return reply(out, header, status::UNKNOWN_RECEIVER);
        };
        slot.source = None;
        slot.status = 0;
        self.events.push_back(Event::Unrouted(n));
        reply(out, header, status::SUCCESS)
    }

    /// 0x2000, 0x2010 and 0x3000: the channels the ranges select, in order,
    /// as many as fit one page.
    fn page(&self, datagram: &[u8], header: &Header, out: &mut [u8]) -> Option<usize> {
        let request = match range_request(datagram) {
            Ok(request) => request,
            Err(code) => return reply(out, header, code),
        };
        let (count, per_page) = match header.opcode {
            opcode::RX_CHANNELS => (self.rx.len() as u16, RX_PAGE),
            _ => (self.tx.len() as u16, TX_PAGE),
        };
        let mut selected: Vec<u16> = Vec::new();
        for (first, last) in request.ranges() {
            if let Some((first, last)) = arc::resolve_range(first, last, count) {
                for n in first..=last {
                    if !selected.contains(&n) {
                        selected.push(n);
                    }
                }
            }
        }
        let capacity = (count.min(per_page)) as u8;
        let mut more = false;
        let fill = |push: &mut dyn FnMut(u16) -> Result<(), Error>, more: &mut bool| {
            for (i, &n) in selected.iter().enumerate() {
                if i >= usize::from(capacity) || push(n).is_err() {
                    *more = true;
                    break;
                }
            }
        };
        match header.opcode {
            opcode::TX_CHANNELS => {
                let mut page =
                    TxChannelsPageWriter::new(out, header, capacity, self.format).ok()?;
                fill(
                    &mut |n| {
                        let slot = &self.tx[usize::from(n) - 1];
                        page.push(n, TX_FLAGS, &slot.default_name)
                    },
                    &mut more,
                );
                page.finish(more).ok()
            }
            opcode::TX_NAMES => {
                let mut page = TxNamesPageWriter::new(out, header, capacity).ok()?;
                fill(
                    &mut |n| page.push(n, &self.tx[usize::from(n) - 1].name),
                    &mut more,
                );
                page.finish(more).ok()
            }
            _ => {
                let mut page =
                    RxChannelsPageWriter::new(out, header, capacity, self.format).ok()?;
                fill(
                    &mut |n| {
                        let slot = &self.rx[usize::from(n) - 1];
                        page.push(&RxRecord {
                            number: n,
                            flags: RX_FLAGS,
                            subscription: slot
                                .source
                                .as_ref()
                                .map(|(c, d)| (c.as_str(), d.as_str())),
                            name: &slot.name,
                            // One interface, in use, while receiving [vcap],
                            // unicast or multicast [cap].
                            available_interfaces: u8::from(receiving(slot.status)),
                            asserted_interfaces: u8::from(receiving(slot.status)),
                            subscription_status: slot.status,
                        })
                    },
                    &mut more,
                );
                page.finish(more).ok()
            }
        }
    }
}

/// A header-only answer with `code`.
fn reply(out: &mut [u8], header: &Header, code: u16) -> Option<usize> {
    arc::encode_header(out, header.reply(code)).ok()
}

/// Parses a range request, or gives the status for a bad length: 0x0022
/// when shorter than its ranges, 0x0023 when longer.
fn range_request(datagram: &[u8]) -> Result<RangeRequest<'_>, u16> {
    RangeRequest::parse(datagram).map_err(|_| {
        let count = datagram.get(11).map_or(0, |&c| usize::from(c));
        let declared = datagram
            .get(2..4)
            .map_or(0, |l| usize::from(u16::from_be_bytes([l[0], l[1]])));
        if declared < 12 + 4 * count {
            status::TOO_SHORT
        } else {
            status::TOO_LONG
        }
    })
}

#[cfg(test)]
mod tests;
