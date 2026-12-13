//! Sending reports to a device and matching up its replies.

use std::time::{Duration, Instant};

use crate::layout::{Command, DeviceProfile, LayoutError, Rule, Value};
use crate::log;

/// What a dongle echoes when it could not pass a command on to the mouse.
const NOT_FORWARDED: u8 = 0x40;
/// Sent by the mouse on its own when its DPI button is pressed.
const DPI_LEVEL_CHANGED: u8 = 0xad;
const REPLY_TIMEOUT: Duration = Duration::from_secs(1);
/// Replies can get lost over the air. Repeating a command does no harm, since
/// each one sets or reads a whole setting.
const ATTEMPTS: u32 = 3;
const RESET_DELAY: Duration = Duration::from_secs(2);
const COMMAND_GAP: Duration = Duration::from_millis(1);

#[derive(Debug, thiserror::Error)]
pub enum DeviceError {
    #[error("no supported mouse is connected")]
    NotFound,
    #[error("cannot open the mouse: {0}")]
    Open(String),
    #[error("USB error: {0}")]
    Io(String),
    #[error("the mouse did not answer; trying again ({0})")]
    NoReply(String),
    #[error("the mouse is asleep, switched off or out of range")]
    Unreachable,
    #[error("the mouse rejected {command} (error {code})")]
    Rejected { command: String, code: u8 },
    #[error("this mouse does not support {0}")]
    Unsupported(String),
    #[error("{command}: {source}")]
    Layout { command: String, source: LayoutError },
}

/// A raw connection. Reports include the report ID byte in both directions.
pub trait Transport {
    fn write(&mut self, report: &[u8]) -> Result<(), DeviceError>;
    /// `None` when nothing arrived in time.
    fn read(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>, DeviceError>;
}

/// A device and the profile describing how to talk to it.
pub struct Device<T> {
    pub profile: DeviceProfile,
    pub transport: T,
    /// The level picked with the DPI button, counted from 0, until someone takes it.
    pub new_dpi_level: Option<u8>,
}

impl<T: Transport> Device<T> {
    pub fn new(profile: DeviceProfile, transport: T) -> Self {
        Device { profile, transport, new_dpi_level: None }
    }

    /// Reads the next report that isn't about the DPI button.
    fn read(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>, DeviceError> {
        let deadline = Instant::now() + timeout;
        loop {
            let report = self.transport.read(deadline.saturating_duration_since(Instant::now()))?;
            match report.as_deref() {
                Some([_, DPI_LEVEL_CHANGED, _, level, ..]) => {
                    log::line(|| format!("mouse: {}", log::bytes(report.as_deref().unwrap_or_default())));
                    self.new_dpi_level = Some(*level);
                }
                _ => return Ok(report),
            }
        }
    }

    pub fn command(&self, name: &str) -> Result<&Command, DeviceError> {
        self.profile.commands.get(name).ok_or_else(|| DeviceError::Unsupported(name.into()))
    }

    /// Sends one command and returns the mouse's reply.
    pub fn send(&mut self, name: &str, values: &Value) -> Result<Vec<u8>, DeviceError> {
        let command = self.command(name)?.clone();
        let report = command.encode(values).map_err(|source| DeviceError::Layout { command: name.into(), source })?;
        // Nothing is waiting for these any more.
        while let Some(stale) = self.read(Duration::ZERO)? {
            log::line(|| format!("mouse: {}", log::bytes(&stale)));
        }
        // These are asked all the time and change nothing.
        if !matches!(name, "read_connection_status" | "read_battery_status") {
            log::line(|| format!("send {name}: {}", log::bytes(&report)));
        }
        let mut attempt = 1;
        let reply = loop {
            self.transport.write(&report)?;
            match self.wait_for_reply(name, &command, report[1]) {
                Err(DeviceError::NoReply(_)) if attempt < ATTEMPTS => {
                    log::line(|| format!("no answer to {name}, attempt {attempt}"));
                    attempt += 1;
                }
                result => break result?,
            }
        };

        let byte = |field: &str| Some(*reply.get(command.reply_byte(field)?.0)?);
        if let Some(code @ 1..) = byte("err_val") {
            return Err(DeviceError::Rejected { command: name.into(), code });
        }
        // Some firmware restarts after certain changes and says so.
        std::thread::sleep(if byte("will_reset") == Some(1) { RESET_DELAY } else { COMMAND_GAP });
        Ok(reply)
    }

    fn wait_for_reply(&mut self, name: &str, command: &Command, op: u8) -> Result<Vec<u8>, DeviceError> {
        // Replies repeat the command byte, except for a few that are all data.
        let echo = ["command_read_back", "command_readback"].iter().find_map(|n| command.reply_byte(n));
        let deadline = Instant::now() + REPLY_TIMEOUT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let Some(reply) = self.read(left)? else { return Err(DeviceError::NoReply(name.into())) };
            match (echo, reply.get(1)) {
                (_, Some(&NOT_FORWARDED)) => return Err(DeviceError::Unreachable),
                (Some((at, field)), _) => {
                    let expected = |b: u8| match &field.rule {
                        Rule::Any => b == op,
                        rule => rule.allows(b.into()),
                    };
                    if reply.get(at).is_some_and(|&b| expected(b)) {
                        return Ok(reply);
                    }
                    log::line(|| format!("mouse, unexpected: {}", log::bytes(&reply)));
                }
                (None, _) => return Ok(reply),
            }
            if left.is_zero() {
                return Err(DeviceError::NoReply(name.into()));
            }
        }
    }
}

/// Records reports instead of sending them, and pretends the mouse said yes.
#[derive(Default)]
pub struct DryRun {
    pub sent: Vec<Vec<u8>>,
    pending: Option<Vec<u8>>,
}

impl Transport for DryRun {
    fn write(&mut self, report: &[u8]) -> Result<(), DeviceError> {
        self.sent.push(report.to_vec());
        let mut reply = vec![0; report.len()];
        reply[1] = report[1];
        self.pending = Some(reply);
        Ok(())
    }

    fn read(&mut self, _: Duration) -> Result<Option<Vec<u8>>, DeviceError> {
        Ok(self.pending.take())
    }
}

#[cfg(any(target_os = "linux", windows))]
pub use usb::{Usb, open};

#[cfg(any(target_os = "linux", windows))]
mod usb {
    use super::*;
    use hidapi::{HidApi, HidDevice};

    pub struct Usb(HidDevice);

    impl Transport for Usb {
        fn write(&mut self, report: &[u8]) -> Result<(), DeviceError> {
            self.0.write(report).map(drop).map_err(|e| DeviceError::Io(e.to_string()))
        }

        fn read(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>, DeviceError> {
            // These interfaces don't number their reports, so the ID byte is absent.
            let mut buffer = [0; 1025];
            let len = self
                .0
                .read_timeout(&mut buffer[1..], timeout.as_millis() as i32)
                .map_err(|e| DeviceError::Io(e.to_string()))?;
            Ok((len > 0).then(|| buffer[..=len].to_vec()))
        }
    }

    /// Opens every connected device that has a profile, in profile order.
    pub fn open(profiles: &[DeviceProfile]) -> Result<Vec<Device<Usb>>, DeviceError> {
        let api = HidApi::new().map_err(|e| DeviceError::Open(e.to_string()))?;
        let mut devices = Vec::new();
        let mut failure = None;
        for profile in profiles {
            let found = api.device_list().find(|d| {
                (d.vendor_id(), d.product_id(), d.usage_page(), d.usage())
                    == (profile.vendor_id, profile.product_id, profile.usage_page, profile.usage)
            });
            match found.map(|info| info.open_device(&api)) {
                Some(Ok(device)) => devices.push(Device::new(profile.clone(), Usb(device))),
                Some(Err(e)) => failure = Some(DeviceError::Open(e.to_string())),
                None => {}
            }
        }
        match failure {
            Some(error) if devices.is_empty() => Err(error),
            _ if devices.is_empty() => Err(DeviceError::NotFound),
            _ => Ok(devices),
        }
    }
}
