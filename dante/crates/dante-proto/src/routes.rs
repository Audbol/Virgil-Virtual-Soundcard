//! The receive routes a device keeps across restarts, as text: our own
//! format, read by nothing but this library (a Dante receiver keeps its
//! subscriptions and asks for them again by itself: `docs/protocol-facts.md`
//! section 7, Virgil check 4).
//!
//! A first line [`HEADER`], then one line per routed receive channel:
//! its number (from 1), a tab, the transmit channel's name, a tab, the
//! transmit device's name. Names are those [`valid_channel_name`] and
//! [`valid_device_name`] accept, so neither holds a tab or a line break.
//! Lines may end in CR LF. Blank lines and lines starting with `#` are
//! ignored, and so is any line that is not a valid route.

use core::fmt::{self, Write};

use crate::control::{valid_channel_name, valid_device_name};

/// The first line of a routes file.
pub const HEADER: &str = "# virgil-dante receive routes, version 1";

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

/// Writes [`HEADER`] and the routes that are [`Route::valid`], one per
/// line; returns how many were left out as not valid.
pub fn write<'a>(
    out: &mut impl Write,
    routes: impl IntoIterator<Item = Route<'a>>,
) -> Result<usize, fmt::Error> {
    writeln!(out, "{HEADER}")?;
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

/// The valid routes in `text`, in order.
pub fn parse(text: &str) -> impl Iterator<Item = Route<'_>> {
    text.split('\n').filter_map(|line| {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.starts_with('#') {
            return None;
        }
        let mut fields = line.split('\t');
        let rx = fields.next()?;
        let channel = fields.next()?;
        let device = fields.next()?;
        if fields.next().is_some() || rx.is_empty() || !rx.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let route = Route {
            rx: rx.parse().ok()?,
            channel,
            device,
        };
        route.valid().then_some(route)
    })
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
        assert_eq!(write(&mut text, routes), Ok(0));
        assert_eq!(
            text,
            "# virgil-dante receive routes, version 1\n1\tCH1\tAVIOAI2-61b6ac\n2\tTX 1\tvd-virgil\n64\ta channel, with = and @\tDev-2\n"
        );
        assert!(parse(&text).eq(routes));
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
        assert_eq!(write(&mut text, routes), Ok(5));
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
}
