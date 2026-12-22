use super::*;

#[test]
fn the_callers_clock_estimate_reads_the_same_on_ours() {
    // Theirs reads `offset` more than ours.
    let offset = 1_234_567_890_123;
    let estimate = (5_000_000_000_000, -4_000_000_000, 12e-6);
    let theirs = |t: i64| {
        let (last, shift, rate) = estimate;
        t + shift + ((t - last) as f64 * rate) as i64
    };
    let ours = to_ours(estimate, offset);
    for t in [
        5_000_000_000_000 - offset,
        5_000_000_000_000,
        7_000_000_000_000,
    ] {
        assert!((ours.ptp(t) - theirs(t + offset)).abs() <= 1, "at {t}");
    }
}

#[test]
fn the_offset_between_the_clocks_is_measured() {
    let offset = offset_of(|| sys::mono_ns() + 7_000_000_000);
    assert!((offset - 7_000_000_000).abs() < 1_000_000, "{offset}");
}

#[test]
fn the_leader_uuid_drops_the_ff_fe_virgil_adds() {
    assert_eq!(
        uuid_of([0x00, 0x1d, 0xc1, 0xff, 0xfe, 0x12, 0x34, 0x56]),
        [0x00, 0x1d, 0xc1, 0x12, 0x34, 0x56]
    );
}

#[test]
fn missing_and_bad_names_are_virgils_defaults() {
    let good = CString::new("Kick").unwrap();
    let bad = CString::new("x".repeat(40)).unwrap();
    let empty = CString::new("").unwrap();
    let list = [
        good.as_ptr(),
        std::ptr::null(),
        bad.as_ptr(),
        empty.as_ptr(),
    ];
    // SAFETY: four pointers, each null or to a string.
    let names = unsafe { names(list.as_ptr(), 4, true, Log(None)) };
    assert_eq!(names, ["Kick", "TX 2", "TX 3", "TX 4"]);
    // SAFETY: null is allowed.
    let names = unsafe { super::names(std::ptr::null(), 2, false, Log(None)) };
    assert_eq!(names, ["RX 1", "RX 2"]);
}

fn config(name: &CStr, ip: &CStr, ring: &mut [i32], frames: u32) -> VgDanteConfig {
    VgDanteConfig {
        name: name.as_ptr(),
        bind_ip: ip.as_ptr(),
        sample_rate: 48_000,
        tx_channels: 2,
        rx_channels: 0,
        tx_latency_ns: 0,
        rx_latency_ns: 0,
        tx_send_delay_ns: 0,
        tx_ring: ring.as_mut_ptr(),
        tx_ring_frames: frames,
        rx_ring: std::ptr::null_mut(),
        rx_ring_frames: 0,
        mono_ns: None,
        log: None,
        tx_names: std::ptr::null(),
        rx_names: std::ptr::null(),
        alt_port: 0,
    }
}

fn last_error() -> String {
    let e = vg_dante_last_error();
    assert!(!e.is_null());
    // SAFETY: a C string of ours.
    unsafe { CStr::from_ptr(e) }.to_string_lossy().into_owned()
}

#[test]
fn a_start_with_a_bad_config_says_why() {
    let name = CString::new("vd-test").unwrap();
    let mut ring = vec![0i32; 2 * 48];
    // SAFETY: null is allowed.
    assert!(unsafe { vg_dante_start(std::ptr::null()) }.is_null());
    assert_eq!(last_error(), "no config");

    let ip = CString::new("10.0.0.300").unwrap();
    let c = config(&name, &ip, &mut ring, 32);
    // SAFETY: a valid config.
    assert!(unsafe { vg_dante_start(&c) }.is_null());
    assert!(
        last_error().contains("bad bind address"),
        "{}",
        last_error()
    );

    let ip = CString::new("127.0.0.1").unwrap();
    let c = config(&name, &ip, &mut ring, 48);
    // SAFETY: a valid config.
    assert!(unsafe { vg_dante_start(&c) }.is_null());
    assert!(last_error().contains("power-of-two"), "{}", last_error());

    let mut c = config(&name, &ip, &mut ring, 32);
    c.tx_ring = std::ptr::null_mut();
    // SAFETY: a valid config.
    assert!(unsafe { vg_dante_start(&c) }.is_null());
    assert!(last_error().contains("transmit ring"), "{}", last_error());

    let mut c = config(&name, &ip, &mut ring, 32);
    c.alt_port = 65_534;
    // SAFETY: a valid config.
    assert!(unsafe { vg_dante_start(&c) }.is_null());
    assert!(last_error().contains("too high"), "{}", last_error());
}

#[test]
fn without_a_device_the_calls_answer_nothing() {
    let mut buf = [b'x' as c_char; 8];
    // SAFETY: 8 bytes.
    assert_eq!(
        unsafe { vg_dante_channel_name(1, 0, buf.as_mut_ptr(), 8) },
        0
    );
    let mut rx = VgDanteRxStats {
        packets: 9,
        ..Default::default()
    };
    // SAFETY: a VgDanteRxStats.
    unsafe { vg_dante_rx_stats(&mut rx) };
    assert_eq!(rx, VgDanteRxStats::default());
    // SAFETY: null is allowed.
    unsafe {
        vg_dante_tx_stats(std::ptr::null_mut());
        vg_dante_stop(std::ptr::null_mut());
        vg_dante_free_string(std::ptr::null_mut());
        assert_eq!(vg_dante_healthy(std::ptr::null_mut()), 0);
        assert!(vg_dante_network_scan(std::ptr::null()).is_null());
    }
    let bad = CString::new("not an address").unwrap();
    // SAFETY: a C string.
    assert!(unsafe { vg_dante_network_scan(bad.as_ptr()) }.is_null());
}

#[test]
fn the_scan_error_is_a_json_string() {
    let mut out = String::new();
    scan_error(&mut out, "mDNS \"on\" 1.2.3.4:\n\\x");
    assert_eq!(out, r#""mDNS \"on\" 1.2.3.4: \\x""#);
}

#[test]
fn latencies_in_frames_round_as_virgil_rounds() {
    assert_eq!(frames(4_000_000, 48_000), 192);
    assert_eq!(frames(1_000_000, 44_100), 44);
    assert_eq!(frames(10_000, 44_100), 0);
    assert_eq!(frames(u32::MAX, 192_000), 824_634);
}

#[test]
fn a_latency_a_controller_set_is_kept_while_virgils_own_stays() {
    let dir = std::env::temp_dir().join(format!("vd-kept-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join(saved::file_name("vd-virgil"));
    let set = Latency {
        ns: 10_000_000,
        replaced_ns: 4_000_000,
    };
    let mut saved = Saved::at(path.clone());
    saved.save(&[], Some(set), &[], false).unwrap();

    // Virgil still starts with 4 ms: the controller's 10 ms applies.
    let (kept, routes) = Kept::load(Saved::at(path.clone()), 4_000_000, Log(None));
    assert_eq!(kept.latency, Some(set));
    assert!(!kept.stale);
    assert!(routes.is_empty());

    // Virgil's own setting changed since (2 ms): that wins, and the file
    // is to lose the old latency.
    let (kept, _) = Kept::load(Saved::at(path.clone()), 2_000_000, Log(None));
    assert_eq!(kept.latency, None);
    assert!(kept.stale);

    // No file: nothing kept.
    let (kept, _) = Kept::load(Saved::at(dir.join("none.routes")), 4_000_000, Log(None));
    assert_eq!((kept.latency, kept.stale), (None, false));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn preferred_leader_is_kept() {
    let dir = std::env::temp_dir().join(format!("vd-preferred-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join(saved::file_name("vd-virgil"));
    let (kept, _) = Kept::load(Saved::at(path.clone()), 4_000_000, Log(None));
    assert!(!kept.preferred_leader);
    Saved::at(path.clone()).save(&[], None, &[], true).unwrap();
    let (kept, _) = Kept::load(Saved::at(path.clone()), 4_000_000, Log(None));
    assert!(kept.preferred_leader);
    // Without a running device: 0.
    assert_eq!(vg_dante_preferred_leader(), 0);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_audio_thread_spins_only_at_low_transmit_latencies() {
    // Virgil's send delays (`tx_send_delay_for`) at a 1 ms tick: 6 ms ->
    // 3.5 ms (its Windows default), 4 ms -> 2.5 ms, 3.5 ms -> 2.5 ms.
    assert_eq!(spin_ns(6_000_000, 3_500_000, None), 0);
    assert_eq!(spin_ns(4_000_000, 2_500_000, None), LOW_LATENCY_SPIN_NS);
    assert_eq!(spin_ns(3_500_000, 2_500_000, None), LOW_LATENCY_SPIN_NS);
    // At a 0.5 ms tick: 2.5 ms -> 1.5 ms, 4 ms -> 2.25 ms; no busy wait.
    assert_eq!(spin_ns(2_500_000, 1_500_000, None), 0);
    assert_eq!(spin_ns(4_000_000, 2_250_000, None), 0);
    // VIRGIL_DANTE_SPIN_US wins; out of range or not a number, ignored.
    assert_eq!(spin_ns(2_500_000, 1_500_000, Some("0")), 0);
    assert_eq!(spin_ns(2_500_000, 1_500_000, Some("250")), 250_000);
    assert_eq!(spin_ns(6_000_000, 3_500_000, Some(" 400 ")), 400_000);
    assert_eq!(spin_ns(6_000_000, 3_500_000, Some("5000")), 0);
    assert_eq!(
        spin_ns(4_000_000, 2_500_000, Some("x")),
        LOW_LATENCY_SPIN_NS
    );
}

#[test]
fn a_refusal_says_who_refused_and_why() {
    let via = Refusal {
        device: "Elite1".into(),
        address: [192, 168, 8, 227],
        rx: vec![1, 2],
        code: status::ACCESS_DENIED,
    };
    assert_eq!(
        refusal_message("Virgil-Pi", &via),
        "virgil-dante: Elite1 (192.168.8.227) refused to send to receive channel(s) 1, 2, code 0x0341: its access control does not allow Virgil-Pi (in Dante Via: click Allow in its Access Control Request for Virgil-Pi; if none appears, see Preferences > Privacy)"
    );
    let other = Refusal {
        rx: vec![3],
        code: 0x0314,
        ..via
    };
    assert_eq!(
        refusal_message("Virgil-Pi", &other),
        "virgil-dante: Elite1 (192.168.8.227) refused to send to receive channel(s) 3, code 0x0314"
    );
}
