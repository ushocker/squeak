//! Checks against a real copy of GG, which can't be part of this repository.
//! Run with: SQUEAK_GG=/path/to/installer-or-folder cargo test

use std::path::Path;

use squeak_core::config::Config;
use squeak_core::hid::{Device, DryRun};
use squeak_core::mouse::Mouse;
use squeak_core::{extract, spec};

/// Expected reports after the report ID, without trailing zeros. Opcodes and
/// values agree with rivalcfg's independently reverse-engineered definitions
/// (github.com/flozz/rivalcfg, aerox5_wireless_wired.py).
const CABLE: [&[u8]; 10] = [
    &[0x2d, 5, 1, 0x04, 0x09, 0x0d, 0x1b, 0x26],
    &[
        0x2a, 1, 0, 0, 0, 0, 2, 0, 0, 0, 0, 3, 0, 0, 0, 0, 4, 0, 0, 0, 0, 5, 0, 0, 0, 0, 0x30, 0, 0, 0, 0, // 1-6
        0x51, 0xe0, 0x06, 0, 0, 0x51, 0xe0, 0x19, 0, 0, 0x61, 0xcd, 0, 0, 0, // 7-9
        0x31, 0, 0, 0, 0, 0x32,
    ],
    &[0x28],
    &[0x29, 0xe0, 0x93, 0x04],        // 300000 ms
    &[0x23, 15, 1, 1, 0, 0x30, 0x75], // 30000 ms
    &[0x27, 1],
    &[0x26],
    &[0x21, 3, 0, 255, 0, 0, 1, 0, 255, 0, 2, 0, 0, 255],
    &[0x2b],
    &[0x11],
];

#[test]
fn aerox_5_wireless_reports() {
    let Some(path) = std::env::var_os("SQUEAK_GG") else {
        eprintln!("skipped: SQUEAK_GG is not set");
        return;
    };
    let extract::Extracted { specs: sources, driver } = extract::load(Path::new(&path)).unwrap();
    assert_eq!(driver.len(), 3);
    assert!(driver["sshid.sys"].starts_with(b"MZ"));
    let inf = String::from_utf8_lossy(&driver["sshid.inf"]).to_uppercase();
    assert!(inf.contains("VID_1038&PID_1852") && inf.contains("VID_1038&PID_1854"));
    let config: Config = toml::from_str(include_str!("../../../example.toml")).unwrap();
    // The dongle passes a command on to the mouse when bit 0x40 is set.
    for (name, flag) in [("aerox_5_wireless_mouse", 0), ("aerox_5_wireless_dongle", 0x40)] {
        let profile = spec::compile(&sources, name).unwrap().remove(0);
        let mut mouse = Mouse(Device::new(profile, DryRun::default()));
        mouse.apply(&config, true).unwrap();
        let sent = &mouse.0.transport.sent;
        assert_eq!(sent.len(), CABLE.len());
        for (report, expected) in sent.iter().zip(CABLE) {
            let mut full = vec![0; 65];
            full[1..=expected.len()].copy_from_slice(expected);
            full[1] |= flag;
            assert_eq!(*report, full, "{name}");
        }
    }
}
