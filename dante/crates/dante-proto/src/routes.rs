//! The receive routes a device keeps across restarts, and the latency a
//! controller set, as text: our own format, read by nothing but this
//! library (a Dante receiver keeps its subscriptions and asks for them
//! again by itself: `docs/protocol-facts.md` section 7, Virgil check 4; and
//! keeps its latency).
//!
//! A first line [`HEADER`]; then, if a controller set the latency, a line
//! [`LATENCY`], a tab, that latency in ns, a tab, the device's own setting
//! it replaced in ns (both decimal, from 1); then one line per routed
//! receive channel: its number (from 1), a tab, the transmit channel's
//! name, a tab, the transmit device's name. Names are those
//! [`valid_channel_name`] and [`valid_device_name`] accept, so neither holds
//! a tab or a line break. Lines may end in CR LF. Blank lines and lines
//! starting with `#` are ignored, and so is any line that is not a valid
//! route or latency; a reader of routes alone skips the latency line.
//!
//! Multicast transmit flows a controller made follow the routes, a line
//! each: [`MULTICAST`], a tab, the flow's number (from 1), a tab, the
//! transmit channel of each slot (from 1), separated by commas. Readers
//! from before they existed skip these lines too.
//!
//! A line [`PREFERRED_LEADER`] alone says a controller made the device
//! Preferred Leader; without it, it is not. Other readers skip it.

use alloc::vec::Vec;
use core::fmt::{self, Write};

use crate::control::{valid_channel_name, valid_device_name};

/// The first line of a routes file.
pub const HEADER: &str = "# virgil-dante receive routes, version 1";

/// The first word of the latency line.
pub const LATENCY: &str = "latency";

/// The first word of a multicast flow's line.
pub const MULTICAST: &str = "multicast";

/// The line that says the device is Preferred Leader.
pub const PREFERRED_LEADER: &str = "preferred-leader";

/// The latency a controller set (Dante Controller's 0x1101), with the
/// device's own setting at the time. Restore it only while the device's
/// own setting is still `replaced_ns`: a later change there wins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Latency {
    /// The latency the controller set, ns.
    pub ns: u32,
    /// The device's own setting it replaced, ns.
    pub replaced_ns: u32,
}

impl Latency {
    /// Whether it can be written and read back.
    pub fn valid(&self) -> bool {
        self.ns != 0 && self.replaced_ns != 0
    }
}

/// One saved route: receive channel `rx` takes `channel` of `device`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Route<'a> {
    /// Receive channel, from 1.
    pub rx: u16,
    /// The transmit channel's name.
    pub channel: &'a str,
    /// The transmit device's name.
    pub device: &'a str,
}

impl Route<'_> {
    /// Whether the route can be written and read back.
    pub fn valid(&self) -> bool {
        self.rx != 0 && valid_channel_name(self.channel) && valid_device_name(self.device)
    }
}

/// Writes [`HEADER`], the latency if it is [`Latency::valid`], and the
/// routes that are [`Route::valid`], one per line; returns how many routes
/// were left out as not valid.
pub fn write<'a>(
    out: &mut impl Write,
    routes: impl IntoIterator<Item = Route<'a>>,
    latency: Option<Latency>,
) -> Result<usize, fmt::Error> {
    writeln!(out, "{HEADER}")?;
    if let Some(latency) = latency.filter(Latency::valid) {
        writeln!(out, "{LATENCY}\t{}\t{}", latency.ns, latency.replaced_ns)?;
    }
    let mut skipped = 0;
    for route in routes {
        if route.valid() {
            writeln!(out, "{}\t{}\t{}", route.rx, route.channel, route.device)?;
        } else {
            skipped += 1;
        }
    }
    Ok(skipped)
}

/// The lines of `text` that are not comments, each split at its tabs into
/// exactly three fields.
fn fields(text: &str) -> impl Iterator<Item = [&str; 3]> {
    text.split('\n').filter_map(|line| {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.starts_with('#') {
            return None;
        }
        let mut fields = line.split('\t');
        let three = [fields.next()?, fields.next()?, fields.next()?];
        fields.next().is_none().then_some(three)
    })
}

/// A decimal number of plain digits.
fn number<T: core::str::FromStr>(text: &str) -> Option<T> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

/// The valid routes in `text`, in order.
pub fn parse(text: &str) -> impl Iterator<Item = Route<'_>> {
    fields(text).filter_map(|[rx, channel, device]| {
        let route = Route {
            rx: number(rx)?,
            channel,
            device,
        };
        route.valid().then_some(route)
    })
}

/// Writes a line per multicast flow, (number, transmit channel of each
/// slot), after what [`write`] wrote. Returns how many were left out: a
/// flow numbered 0, with no slots or with a channel 0.
pub fn write_multicast<'a>(
    out: &mut impl Write,
    flows: impl IntoIterator<Item = (u16, &'a [u16])>,
) -> Result<usize, fmt::Error> {
    let mut skipped = 0;
    for (flow, channels) in flows {
        if flow == 0 || channels.is_empty() || channels.contains(&0) {
            skipped += 1;
            continue;
        }
        write!(out, "{MULTICAST}\t{flow}\t")?;
        for (i, channel) in channels.iter().enumerate() {
            if i > 0 {
                out.write_char(',')?;
            }
            write!(out, "{channel}")?;
        }
        out.write_char('\n')?;
    }
    Ok(skipped)
}

/// The multicast flows in `text`, (number, transmit channel of each slot),
/// each valid line's in order; a later line for the same number wins.
pub fn multicast(text: &str) -> Vec<(u16, Vec<u16>)> {
    let mut flows: Vec<(u16, Vec<u16>)> = Vec::new();
    for [word, flow, channels] in fields(text) {
        if word != MULTICAST {
            continue;
        }
        let Some(flow) = number::<u16>(flow).filter(|&f| f != 0) else {
            continue;
        };
        let Some(channels) = channels
            .split(',')
            .map(|c| number::<u16>(c).filter(|&c| c != 0))
            .collect::<Option<Vec<u16>>>()
        else {
            continue;
        };
        flows.retain(|(f, _)| *f != flow);
        flows.push((flow, channels));
    }
    flows
}

/// Writes the [`PREFERRED_LEADER`] line when `preferred`, after what
/// [`write`] wrote.
pub fn write_preferred_leader(out: &mut impl Write, preferred: bool) -> fmt::Result {
    if preferred {
        writeln!(out, "{PREFERRED_LEADER}")?;
    }
    Ok(())
}

/// Whether `text` has the [`PREFERRED_LEADER`] line.
pub fn preferred_leader(text: &str) -> bool {
    text.split('\n')
        .any(|line| line.strip_suffix('\r').unwrap_or(line) == PREFERRED_LEADER)
}

/// The latency in `text`: the last valid latency line's, if any.
pub fn latency(text: &str) -> Option<Latency> {
    fields(text)
        .filter_map(|[word, ns, replaced]| {
            let latency = Latency {
                ns: number(ns)?,
                replaced_ns: number(replaced)?,
            };
            (word == LATENCY && latency.valid()).then_some(latency)
        })
        .last()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route<'a>(rx: u16, channel: &'a str, device: &'a str) -> Route<'a> {
        Route {
            rx,
            channel,
            device,
        }
    }

    #[test]
    fn writes_and_reads_back() {
        let routes = [
            route(1, "CH1", "AVIOAI2-61b6ac"),
            route(2, "TX 1", "vd-virgil"),
            route(64, "a channel, with = and @", "Dev-2"),
        ];
        let mut text = String::new();
        assert_eq!(write(&mut text, routes, None), Ok(0));
        assert_eq!(
            text,
            "# virgil-dante receive routes, version 1\n1\tCH1\tAVIOAI2-61b6ac\n2\tTX 1\tvd-virgil\n64\ta channel, with = and @\tDev-2\n"
        );
        assert!(parse(&text).eq(routes));
        assert_eq!(latency(&text), None);
    }

    #[test]
    fn keeps_the_latency_a_controller_set() {
        let set = Latency {
            ns: 10_000_000,
            replaced_ns: 4_000_000,
        };
        let mut text = String::new();
        assert_eq!(write(&mut text, [route(1, "CH1", "dev")], Some(set)), Ok(0));
        assert_eq!(
            text,
            "# virgil-dante receive routes, version 1\nlatency\t10000000\t4000000\n1\tCH1\tdev\n"
        );
        assert_eq!(latency(&text), Some(set));
        // A reader of routes alone skips it.
        assert!(parse(&text).eq([route(1, "CH1", "dev")]));
        // One that cannot be read back is not written.
        let mut text = String::new();
        let zero = Latency { ns: 0, ..set };
        assert_eq!(write(&mut text, [], Some(zero)), Ok(0));
        assert_eq!(text, "# virgil-dante receive routes, version 1\n");
    }

    #[test]
    fn keeps_multicast_flows() {
        let mut text = String::new();
        write(&mut text, [route(1, "CH1", "dev")], None).unwrap();
        let flows: [(u16, &[u16]); 4] = [(64, &[1, 2]), (3, &[7]), (0, &[1]), (5, &[1, 0])];
        assert_eq!(write_multicast(&mut text, flows), Ok(2));
        assert_eq!(
            text,
            "# virgil-dante receive routes, version 1\n1\tCH1\tdev\nmulticast\t64\t1,2\nmulticast\t3\t7\n"
        );
        assert_eq!(multicast(&text), [(64, vec![1, 2]), (3, vec![7])]);
        // Routes and latency readers skip them.
        assert!(parse(&text).eq([route(1, "CH1", "dev")]));
        assert_eq!(latency(&text), None);
        // Damaged lines are skipped; a later line for a flow wins.
        let damaged = "multicast\t0\t1\nmulticast\t2\t\nmulticast\t2\t1,,2\n\
                       multicast\t2\t1,x\nmulticast\t+2\t1\nMulticast\t2\t1\n\
                       multicast\t2\t1\textra\nmulticast\t2\t65536\n\
                       multicast\t9\t1\r\nmulticast\t9\t3,4\n";
        assert_eq!(multicast(damaged), [(9, vec![3, 4])]);
    }

    #[test]
    fn reads_the_last_valid_latency() {
        let text = "latency\t1000000\t4000000\r\n\
                    latency\t2000000\t4000000\textra\n\
                    latency\t0\t4000000\n\
                    latency\t+3\t4000000\n\
                    latency\t5000000\t4294967296\n\
                    Latency\t6000000\t4000000\n\
                    # latency\t7000000\t4000000\n\
                    1\tCH1\tdev";
        let first = Latency {
            ns: 1_000_000,
            replaced_ns: 4_000_000,
        };
        assert_eq!(latency(text), Some(first));
        assert_eq!(
            latency("latency\t1\t1\nlatency\t2\t3"),
            Some(Latency {
                ns: 2,
                replaced_ns: 3
            })
        );
        assert_eq!(latency(""), None);
    }

    #[test]
    fn leaves_out_what_cannot_be_read_back() {
        let mut text = String::new();
        let routes = [
            route(0, "CH1", "dev"),
            route(1, "tab\there", "dev"),
            route(2, "CH1", "under_score"),
            route(3, "", "dev"),
            route(4, "CH1", "dev"),
            route(5, "Gr\u{fc}n", "dev"),
        ];
        assert_eq!(write(&mut text, routes, None), Ok(5));
        assert!(parse(&text).eq([route(4, "CH1", "dev")]));
    }

    #[test]
    fn skips_lines_that_are_not_routes() {
        let text = "# virgil-dante receive routes, version 1\r\n\
                    3\tCH2\tAVIOAI2-61b6ac\r\n\
                    \r\n\
                    # a comment\n\
                    x\tCH1\tdev\n\
                    +5\tCH1\tdev\n\
                    70000\tCH1\tdev\n\
                    0\tCH1\tdev\n\
                    6\tCH1\n\
                    7\tCH1\tdev\textra\n\
                    8\tCH1\t-dev\n\
                    9\t\tdev\n\
                    10\tCH 3\tdev";
        assert!(parse(text).eq([route(3, "CH2", "AVIOAI2-61b6ac"), route(10, "CH 3", "dev")]));
        assert_eq!(parse("").count(), 0);
        assert_eq!(parse("\n\n\t\t\n").count(), 0);
    }

    #[test]
    fn a_later_line_for_the_same_channel_comes_later() {
        let routes: Vec<_> = parse("1\ta\tdev\n1\tb\tdev\n").collect();
        assert_eq!(routes, [route(1, "a", "dev"), route(1, "b", "dev")]);
    }

    #[test]
    fn keeps_preferred_leader() {
        let mut text = String::new();
        write(&mut text, [route(1, "CH1", "dev")], None).unwrap();
        write_preferred_leader(&mut text, false).unwrap();
        assert!(!preferred_leader(&text));
        write_preferred_leader(&mut text, true).unwrap();
        assert_eq!(
            text,
            "# virgil-dante receive routes, version 1\n1\tCH1\tdev\npreferred-leader\n"
        );
        assert!(preferred_leader(&text));
        assert!(preferred_leader(&text.replace('\n', "\r\n")));
        // The other readers skip it.
        assert!(parse(&text).eq([route(1, "CH1", "dev")]));
        assert_eq!((latency(&text), multicast(&text)), (None, Vec::new()));
        // Only the line alone counts.
        for other in [
            "# preferred-leader\n",
            " preferred-leader\n",
            "preferred-leader\t1\n",
            "preferred-leaders\n",
        ] {
            assert!(!preferred_leader(other), "{other:?}");
        }
    }
}
