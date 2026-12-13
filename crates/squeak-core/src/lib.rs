//! Configure SteelSeries mice without SteelSeries GG.
//!
//! No vendor files, keys or device definitions are part of this crate. Device
//! definitions are generated on the user's machine from their own copy of GG:
//!
//! 1. [`extract`] opens a GG installer or install folder and decrypts the specs.
//! 2. [`spec`] compiles one spec into a [`layout::DeviceProfile`].
//! 3. [`mouse::Mouse`] uses that profile to build and send HID reports.

pub mod backup;
pub mod config;
pub mod driver;
pub mod extract;
pub mod gg;
pub mod gg_profiles;
pub mod hid;
pub mod keeper;
pub mod keys;
pub mod layout;
pub mod log;
pub mod macros;
pub mod mouse;
#[cfg(any(target_os = "linux", windows))]
pub mod player;
pub mod spec;
pub mod startup;
pub mod store;
