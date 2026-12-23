//! The network adapter's link speed, which Dante Controller shows in Device
//! Info (0 shows as "Unavailable": `docs/protocol-facts.md` section 7).
//! Asked of the operating system once, when the device starts.

/// The speed of the adapter `name` (`index` to the system) in Mbit/s; `None`
/// if the system does not know it, as for most Wi-Fi on Linux.
pub(crate) fn speed_mbps(name: &str, index: u32) -> Option<u32> {
    os::speed_mbps(name, index).filter(|&speed| speed > 0)
}

/// Whole Mbit/s of a speed in bit/s; `None` for the "unknown" of all ones.
#[cfg(any(windows, target_os = "macos", test))]
fn from_bits(bits_per_s: u64) -> Option<u32> {
    (bits_per_s != u64::MAX)
        .then(|| u32::try_from(bits_per_s / 1_000_000).ok())
        .flatten()
}

/// The text of `/sys/class/net/NAME/speed`: Mbit/s, -1 if unknown.
#[cfg(any(target_os = "linux", test))]
fn from_sysfs(text: &str) -> Option<u32> {
    text.trim().parse().ok()
}

#[cfg(target_os = "linux")]
mod os {
    pub(super) fn speed_mbps(name: &str, _index: u32) -> Option<u32> {
        let text = std::fs::read_to_string(format!("/sys/class/net/{name}/speed")).ok()?;
        super::from_sysfs(&text)
    }
}

#[cfg(windows)]
mod os {
    /// `MIB_IF_ROW2` (`netioapi.h`), the fields not used here as bytes.
    #[repr(C)]
    struct Row {
        luid: u64,
        index: u32,
        /// `InterfaceGuid` to `NetworkGuid` and `ConnectionType`.
        between: [u8; 1176],
        transmit_link_speed: u64,
        receive_link_speed: u64,
        counters: [u64; 18],
    }
    const _: () = assert!(core::mem::size_of::<Row>() == 1352);
    const _: () = assert!(core::mem::offset_of!(Row, transmit_link_speed) == 1192);

    #[link(name = "iphlpapi")]
    extern "system" {
        fn GetIfEntry2(row: *mut Row) -> u32;
    }

    pub(super) fn speed_mbps(_name: &str, index: u32) -> Option<u32> {
        let mut row = Row {
            luid: 0,
            index,
            between: [0; 1176],
            transmit_link_speed: 0,
            receive_link_speed: 0,
            counters: [0; 18],
        };
        // SAFETY: `row` is a whole, writable MIB_IF_ROW2 naming the adapter
        // by its index.
        let error = unsafe { GetIfEntry2(&mut row) };
        (error == 0)
            .then_some(row.transmit_link_speed)
            .and_then(super::from_bits)
    }
}

#[cfg(target_os = "macos")]
mod os {
    use std::ffi::CStr;

    /// Where `ifi_baudrate` (32 bits, bit/s) is in `struct if_data`
    /// (`net/if_var.h`): after eight single bytes, the MTU and the metric.
    const BAUDRATE: usize = 16;

    pub(super) fn speed_mbps(name: &str, _index: u32) -> Option<u32> {
        let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
        // SAFETY: `list` is a valid place for the list's address.
        if unsafe { libc::getifaddrs(&mut list) } != 0 {
            return None;
        }
        let mut speed = None;
        let mut next = list;
        // SAFETY: `next` is null or an entry of the list, freed only below;
        // an AF_LINK entry's data is a `struct if_data`.
        while let Some(entry) = unsafe { next.as_ref() } {
            next = entry.ifa_next;
            if entry.ifa_addr.is_null() || entry.ifa_data.is_null() {
                continue;
            }
            let link = unsafe { (*entry.ifa_addr).sa_family } == libc::AF_LINK as u8;
            if link && unsafe { CStr::from_ptr(entry.ifa_name) }.to_bytes() == name.as_bytes() {
                let data = entry.ifa_data.cast::<u8>();
                let bits = unsafe { data.add(BAUDRATE).cast::<u32>().read_unaligned() };
                speed = super::from_bits(u64::from(bits));
                break;
            }
        }
        // SAFETY: the list getifaddrs returned, not used after this.
        unsafe { libc::freeifaddrs(list) };
        speed
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
mod os {
    pub(super) fn speed_mbps(_name: &str, _index: u32) -> Option<u32> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_megabits() {
        assert_eq!(from_bits(1_000_000_000), Some(1000));
        assert_eq!(from_bits(10_000_000_000), Some(10_000));
        assert_eq!(from_bits(u64::MAX), None);
    }

    #[test]
    fn sysfs_text() {
        assert_eq!(from_sysfs("1000\n"), Some(1000));
        assert_eq!(from_sysfs("-1\n"), None);
        assert_eq!(from_sysfs(""), None);
    }

    #[test]
    fn an_adapter_that_is_not_there() {
        assert_eq!(speed_mbps("no-such-adapter", u32::MAX), None);
    }
}
