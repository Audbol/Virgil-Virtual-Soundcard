//! The device's receive routes, and the latency, multicast flows and
//! Preferred Leader a controller set, kept across restarts. A Dante
//! receiver keeps its subscriptions and asks for them again by itself
//! (`docs/protocol-facts.md` section 7, Virgil check 4), and keeps its
//! latency; Virgil's interface has no place for these, so the library
//! keeps them, in a file per device name, in the format of
//! [`dante_net::dante_proto::routes`].
//!
//! The folder is `VIRGIL_DANTE_STATE_DIR` (set but empty: routes are not
//! kept); else `%ProgramData%\virgil-dante` on Windows,
//! `/Library/Application Support/virgil-dante` on macOS (beside Virgil's
//! own `/Library/Application Support/Virgil`, `docs/protocol-facts.md`
//! section 5) and, elsewhere, systemd's `$STATE_DIRECTORY`,
//! `$XDG_STATE_HOME/virgil-dante` or `~/.local/state/virgil-dante`. The
//! file is the device name and `.routes`.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use dante_net::dante_proto::control::RxSlot;
use dante_net::dante_proto::routes::{self, Latency, Route};

/// The routes file of one device, and what was last read or written.
#[derive(Debug)]
pub(crate) struct Saved {
    pub(crate) path: PathBuf,
    last: Option<String>,
}

impl Saved {
    /// The routes file of device `name`, or `None` when routes are not
    /// kept or there is no folder for them.
    pub(crate) fn for_device(name: &str) -> Option<Self> {
        Some(Self::at(
            folder(|v| std::env::var_os(v))?.join(file_name(name)),
        ))
    }

    pub(crate) fn at(path: PathBuf) -> Self {
        Self { path, last: None }
    }

    /// The routes in the file, (receive channel, transmit channel,
    /// transmit device), and its latency; nothing when there is no file
    /// yet.
    pub(crate) fn load(&mut self) -> io::Result<Loaded> {
        let text = match fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Loaded::default()),
            Err(e) => return Err(e),
        };
        let loaded = Loaded {
            routes: routes::parse(&text)
                .map(|r| (r.rx, r.channel.to_owned(), r.device.to_owned()))
                .collect(),
            latency: routes::latency(&text),
            multicast: routes::multicast(&text),
            preferred_leader: routes::preferred_leader(&text),
        };
        self.last = Some(text);
        Ok(loaded)
    }

    /// Writes the routes of `rx`, `latency`, the multicast flows
    /// `multicast` and Preferred Leader when they differ from the file's;
    /// returns the receive channels whose route cannot be kept (a name the
    /// format does not take).
    pub(crate) fn save(
        &mut self,
        rx: &[RxSlot],
        latency: Option<Latency>,
        multicast: &[Multicast],
        preferred_leader: bool,
    ) -> io::Result<Vec<u16>> {
        let (text, lost) = text_of(rx, latency, multicast, preferred_leader);
        if self.last.as_deref() != Some(text.as_str()) {
            write_whole(&self.path, &text)?;
            self.last = Some(text);
        }
        Ok(lost)
    }
}

/// What a routes file holds.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Loaded {
    /// (receive channel, transmit channel, transmit device).
    pub(crate) routes: Vec<(u16, String, String)>,
    /// The latency a controller set.
    pub(crate) latency: Option<Latency>,
    /// The multicast flows a controller made.
    pub(crate) multicast: Vec<Multicast>,
    /// Whether a controller made the device Preferred Leader.
    pub(crate) preferred_leader: bool,
}

/// A multicast flow: its number and the transmit channel of each slot.
pub(crate) type Multicast = (u16, Vec<u16>);

/// The file's text for the routes of `rx`, `latency`, `multicast` and
/// `preferred_leader`, and the receive channels left out.
pub(crate) fn text_of(
    rx: &[RxSlot],
    latency: Option<Latency>,
    multicast: &[Multicast],
    preferred_leader: bool,
) -> (String, Vec<u16>) {
    let all = rx.iter().zip(1u16..).filter_map(|(slot, n)| {
        let (channel, device) = slot.source.as_ref()?;
        Some(Route {
            rx: n,
            channel: channel.as_str(),
            device: device.as_str(),
        })
    });
    let lost = all.clone().filter(|r| !r.valid()).map(|r| r.rx).collect();
    let mut text = String::new();
    // Writing to a String does not fail.
    let _ = routes::write(&mut text, all, latency);
    let _ = routes::write_multicast(&mut text, multicast.iter().map(|(f, c)| (*f, c.as_slice())));
    let _ = routes::write_preferred_leader(&mut text, preferred_leader);
    (text, lost)
}

/// The folder for routes files, from the environment `var` reads.
pub(crate) fn folder(var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    if let Some(dir) = var("VIRGIL_DANTE_STATE_DIR") {
        return (!dir.is_empty()).then(|| PathBuf::from(dir));
    }
    let set = |name: &str| var(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    if cfg!(windows) {
        let data = set("ProgramData").unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
        return Some(data.join("virgil-dante"));
    }
    if cfg!(target_os = "macos") {
        return Some(PathBuf::from("/Library/Application Support/virgil-dante"));
    }
    // systemd's StateDirectory= may list several, separated by colons.
    let systemd = var("STATE_DIRECTORY").and_then(|v| {
        let first = v.to_str()?.split(':').next()?.to_owned();
        (!first.is_empty()).then(|| PathBuf::from(first))
    });
    systemd
        .or_else(|| set("XDG_STATE_HOME").map(|d| d.join("virgil-dante")))
        .or_else(|| set("HOME").map(|d| d.join(".local").join("state").join("virgil-dante")))
}

/// The routes file's name for device `name`: letters, digits, `-` and `_`
/// kept, anything else `_`.
pub(crate) fn file_name(name: &str) -> String {
    let mut stem: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if stem.is_empty() {
        stem.push_str("device");
    }
    stem + ".routes"
}

/// Replaces the file at `path` with `text`, never leaving half of it: a
/// new file beside it, then renamed over it.
fn write_whole(path: &Path, text: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut new = path.as_os_str().to_owned();
    new.push(".new");
    fs::write(&new, text)?;
    fs::rename(&new, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slot(n: usize, source: Option<(&str, &str)>) -> RxSlot {
        RxSlot {
            default_name: format!("{n:02}"),
            name: format!("RX {n}"),
            source: source.map(|(c, d)| (c.into(), d.into())),
            status: 0,
        }
    }

    fn env<'a>(vars: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<OsString> + 'a {
        move |name| {
            vars.iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| OsString::from(v))
        }
    }

    #[test]
    fn the_folder_comes_from_the_environment() {
        assert_eq!(
            folder(env(&[("VIRGIL_DANTE_STATE_DIR", "/tmp/x"), ("HOME", "/h")])),
            Some(PathBuf::from("/tmp/x"))
        );
        assert_eq!(
            folder(env(&[("VIRGIL_DANTE_STATE_DIR", ""), ("HOME", "/h")])),
            None
        );
        if cfg!(windows) {
            assert_eq!(
                folder(env(&[("ProgramData", r"D:\Data")])),
                Some(PathBuf::from(r"D:\Data\virgil-dante"))
            );
            assert_eq!(
                folder(env(&[])),
                Some(PathBuf::from(r"C:\ProgramData\virgil-dante"))
            );
        } else if cfg!(target_os = "macos") {
            let library = Some(PathBuf::from("/Library/Application Support/virgil-dante"));
            assert_eq!(folder(env(&[("HOME", "/h")])), library);
            assert_eq!(folder(env(&[])), library);
        } else {
            let home = PathBuf::from("/h/.local/state/virgil-dante");
            assert_eq!(folder(env(&[("HOME", "/h")])), Some(home.clone()));
            assert_eq!(
                folder(env(&[("XDG_STATE_HOME", "/s"), ("HOME", "/h")])),
                Some(PathBuf::from("/s/virgil-dante"))
            );
            assert_eq!(
                folder(env(&[
                    ("STATE_DIRECTORY", "/var/lib/v:/var/lib/w"),
                    ("HOME", "/h")
                ])),
                Some(PathBuf::from("/var/lib/v"))
            );
            assert_eq!(
                folder(env(&[("STATE_DIRECTORY", ""), ("HOME", "/h")])),
                Some(home)
            );
            assert_eq!(folder(env(&[])), None);
        }
    }

    #[test]
    fn file_names_keep_only_safe_characters() {
        assert_eq!(file_name("vd-virgil"), "vd-virgil.routes");
        assert_eq!(file_name("a/b\\c:d e"), "a_b_c_d_e.routes");
        assert_eq!(file_name(""), "device.routes");
    }

    #[test]
    fn routes_are_written_when_they_change_and_read_back() {
        let dir = std::env::temp_dir().join(format!("vd-routes-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("deeper").join(file_name("vd-virgil"));
        let mut saved = Saved::at(path.clone());
        assert_eq!(saved.load().unwrap(), Loaded::default());

        let mut rx = vec![
            slot(1, Some(("CH1", "AVIOAI2-61b6ac"))),
            slot(2, None),
            slot(3, Some(("Gr\u{fc}n", "dev"))),
            slot(4, Some(("TX 2", "vd-virgil"))),
        ];
        assert_eq!(saved.save(&rx, None, &[], false).unwrap(), [3]);
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(
            text,
            "# virgil-dante receive routes, version 1\n1\tCH1\tAVIOAI2-61b6ac\n4\tTX 2\tvd-virgil\n"
        );
        // Unchanged: not written again.
        fs::write(&path, "changed behind our back").unwrap();
        saved.save(&rx, None, &[], false).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "changed behind our back"
        );
        rx[0].source = None;
        let latency = Latency {
            ns: 10_000_000,
            replaced_ns: 4_000_000,
        };
        let flows = [(64, vec![1, 2]), (3, vec![5])];
        saved.save(&rx, Some(latency), &flows, true).unwrap();

        let mut again = Saved::at(path.clone());
        assert_eq!(
            again.load().unwrap(),
            Loaded {
                routes: vec![(4, "TX 2".to_owned(), "vd-virgil".to_owned())],
                latency: Some(latency),
                multicast: flows.to_vec(),
                preferred_leader: true,
            }
        );
        assert!(!dir.join("deeper").join("vd-virgil.routes.new").exists());
        fs::remove_dir_all(&dir).unwrap();
    }
}
