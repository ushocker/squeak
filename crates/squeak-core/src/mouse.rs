//! Turns settings into commands and reads the mouse's status.

use std::collections::BTreeMap;

use crate::config::{Colors, Config, Lighting, Reactive};
use crate::hid::{Device, DeviceError, Transport};
use crate::keys::Action;
use crate::layout::{DeviceProfile, Field, Kind, Rule, Value};
use crate::macros;

pub const POLLING_HZ: [u32; 4] = [1000, 500, 250, 125];
pub const MAX_SLEEP_MINUTES: u32 = 20;
pub const MAX_IDLE_SECONDS: u32 = 1200;
pub const MAX_TRACKING: u32 = 10;

#[derive(Debug, thiserror::Error)]
pub enum MouseError {
    #[error(transparent)]
    Device(#[from] DeviceError),
    #[error("{0}")]
    Invalid(String),
}

fn invalid<T>(message: impl Into<String>) -> Result<T, MouseError> {
    Err(MouseError::Invalid(message.into()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Battery {
    pub percent: u8,
    pub charging: bool,
}

/// One step of a plan: command name and its data.
type Step = (&'static str, Value);

pub struct Mouse<T>(pub Device<T>);

impl<T: Transport> Mouse<T> {
    /// Applies the settings. With `save`, they also survive a power cycle,
    /// as far as the mouse's own memory allows.
    pub fn apply(&mut self, config: &Config, save: bool) -> Result<(), MouseError> {
        let mut steps = plan(&self.0.profile, config)?;
        if save {
            steps.push(("save_to_flash", Value::map([])));
        }
        // Catch bad values before changing anything on the mouse.
        for (name, values) in &steps {
            let source = match self.0.command(name)?.encode(values) {
                Ok(_) => continue,
                Err(e) => e,
            };
            return Err(DeviceError::Layout { command: (*name).into(), source }.into());
        }
        for (name, values) in &steps {
            self.0.send(name, values)?;
        }
        Ok(())
    }

    pub fn battery(&mut self) -> Result<Battery, MouseError> {
        let reply = self.0.send("read_battery_status", &Value::map([]))?;
        let Some((at, _)) = self.0.command("read_battery_status")?.reply_byte("status") else {
            return Err(DeviceError::Unsupported("battery status".into()).into());
        };
        Ok(parse_battery(reply.get(at).copied().unwrap_or(0)))
    }

    /// Whether commands go through a wireless dongle rather than a cable.
    pub fn is_wireless(&self) -> bool {
        self.0.profile.commands.contains_key("fw_version_dongle")
    }

    /// Whether the mouse itself is reachable. A dongle answers this on its own,
    /// so asking doesn't keep the mouse awake.
    pub fn connected(&mut self) -> Result<bool, MouseError> {
        const NAME: &str = "read_connection_status";
        if !self.is_wireless() {
            return self.battery().map(|_| true);
        }
        let reply = self.0.send(NAME, &Value::map([]))?;
        let at = self.0.command(NAME)?.reply_byte("status").map(|(at, _)| at);
        Ok(at.and_then(|at| reply.get(at)) == Some(&1))
    }
}

/// Level counts up from 1 in steps of 5%; the top bit means charging.
fn parse_battery(status: u8) -> Battery {
    let level = (status & 0x7f).saturating_sub(1);
    Battery { percent: level.saturating_mul(5).min(100), charging: status & 0x80 != 0 }
}

/// Works out the commands for a set of settings, without sending anything.
pub fn plan(profile: &DeviceProfile, config: &Config) -> Result<Vec<Step>, MouseError> {
    let mut steps = Vec::new();
    if let Some(t) = &config.tracking
        && [t.acceleration, t.deceleration, t.angle_snapping].iter().any(|&level| level > MAX_TRACKING)
    {
        return invalid(format!("tracking settings can be at most {MAX_TRACKING}"));
    }
    if let Some(dpi) = &config.dpi {
        steps.push(("batch_resolution", dpi_levels(profile, &dpi.levels, dpi.active)?));
    }
    if config.buttons.is_some() || config.macros.is_some() {
        let mut buttons = config.buttons.clone().unwrap_or_default();
        for name in config.macros.iter().flat_map(BTreeMap::keys) {
            let Some(signal) = button_index(profile, name).and_then(macros::signal_action) else {
                return invalid(format!("\"{name}\" can't have a macro on this mouse"));
            };
            buttons.insert(name.clone(), signal);
        }
        steps.push(("button_mappings", button_map(profile, &buttons)?));
    }
    if let Some(on) = config.sensor_power_saving {
        steps.push(("low_power_gaming_mode_sensor", Value::map([("lpgm_mode_on", u32::from(on).into())])));
    }
    if let Some(minutes) = config.sleep_minutes {
        if minutes > MAX_SLEEP_MINUTES {
            return invalid(format!("sleep_minutes can be at most {MAX_SLEEP_MINUTES}"));
        }
        steps.push(("power_saving_timeout", Value::map([("timeout", (minutes * 60_000).into())])));
    }
    if let Some(lighting) = &config.lighting {
        plan_lighting(profile, lighting, &mut steps)?;
    }
    // Last, because changing it can briefly restart the mouse.
    if let Some(hz) = config.polling_hz {
        steps.push(("polling_rate", polling_rate(profile, hz)?));
    }
    Ok(steps)
}

fn request_fields<'a>(profile: &'a DeviceProfile, command: &str) -> Result<&'a [Field], MouseError> {
    match profile.commands.get(command) {
        Some(c) => Ok(&c.request),
        None => Err(DeviceError::Unsupported(command.into()).into()),
    }
}

fn dpi_levels(profile: &DeviceProfile, levels: &[u32], active: u32) -> Result<Value, MouseError> {
    let slots =
        request_fields(profile, "batch_resolution")?.iter().filter(|f| f.name.starts_with("resolution_")).count();
    if levels.is_empty() || levels.len() > slots {
        return invalid(format!("dpi.levels needs 1 to {slots} values"));
    }
    if active == 0 || active as usize > levels.len() {
        return invalid(format!("dpi.active must be between 1 and {}", levels.len()));
    }
    let mut map = BTreeMap::from([
        ("num_cpi_levels".to_owned(), Value::Int(levels.len() as u32)),
        ("active_level_index".to_owned(), Value::Int(active - 1)),
    ]);
    for slot in 0..slots {
        // Unused slots repeat the last level.
        let dpi = levels[slot.min(levels.len() - 1)];
        let Some(&raw) = profile.dpi_table.get(&dpi) else {
            let (low, high) = (profile.dpi_table.keys().next(), profile.dpi_table.keys().last());
            return match (low, high) {
                (Some(low), Some(high)) => {
                    invalid(format!("{dpi} DPI is not supported; use a multiple of 100 from {low} to {high}"))
                }
                _ => Err(DeviceError::Unsupported("DPI levels".into()).into()),
            };
        };
        map.insert(format!("resolution_{}", slot + 1), Value::Int(raw));
    }
    Ok(Value::Map(map))
}

/// The setting's field and its code for each rate in [`POLLING_HZ`].
fn polling_codes(profile: &DeviceProfile) -> Result<(&str, &[u32]), MouseError> {
    let unsupported = || MouseError::from(DeviceError::Unsupported("polling rate".into()));
    let field = request_fields(profile, "polling_rate")?
        .iter()
        .find(|f| !matches!(f.rule, Rule::Constant(_)))
        .ok_or_else(unsupported)?;
    // Models number the rates from 0 or 1, but always fastest first.
    let Rule::OneOf(codes) = &field.rule else { return Err(unsupported()) };
    if codes.len() != POLLING_HZ.len() || !codes.is_sorted() {
        return Err(unsupported());
    }
    Ok((&field.name, codes))
}

/// The polling rate a code from GG stands for.
pub(crate) fn polling_hz(profile: &DeviceProfile, code: u32) -> Option<u32> {
    let (_, codes) = polling_codes(profile).ok()?;
    codes.iter().position(|&c| c == code).map(|i| POLLING_HZ[i])
}

fn polling_rate(profile: &DeviceProfile, hz: u32) -> Result<Value, MouseError> {
    let (field, codes) = polling_codes(profile)?;
    match POLLING_HZ.iter().position(|&rate| rate == hz) {
        Some(i) => Ok(Value::map([(field, codes[i].into())])),
        None => invalid(format!("polling_hz must be one of {POLLING_HZ:?}")),
    }
}

/// How many buttons can be mapped, not counting the scroll wheel.
pub fn button_count(profile: &DeviceProfile) -> usize {
    let fields = request_fields(profile, "button_mappings").unwrap_or_default();
    // The last two entries are always the wheel.
    fields.iter().find(|f| f.name == "buttons").map_or(0, |f| f.repeat.saturating_sub(2))
}

/// Button names in the order the mouse has them, the wheel last.
pub fn button_names(profile: &DeviceProfile) -> Vec<String> {
    let buttons = (1..=button_count(profile)).map(|n| format!("button{n}"));
    buttons.chain(["scroll_up".into(), "scroll_down".into()]).collect()
}

pub(crate) fn button_index(profile: &DeviceProfile, name: &str) -> Option<usize> {
    button_names(profile).iter().position(|n| n == name)
}

fn button_map(profile: &DeviceProfile, buttons: &BTreeMap<String, Action>) -> Result<Value, MouseError> {
    let count = button_count(profile);
    if count == 0 {
        return Err(DeviceError::Unsupported("button mapping".into()).into());
    }
    let wheel = |name: &str| Action::try_from(name.to_owned()).expect("built-in names are valid");
    let names = button_names(profile);
    let mut actions: Vec<Action> = (1..=count).map(Action::factory).collect();
    actions.extend([wheel("scroll_up"), wheel("scroll_down")]);

    for (name, action) in buttons {
        match names.iter().position(|n| n == name) {
            Some(i) => actions[i] = action.clone(),
            None => return invalid(format!("this mouse has no \"{name}\"; it has {}", names.join(", "))),
        }
    }
    if !actions.iter().any(|a| a.function == Action::LEFT_CLICK) {
        return invalid("no button is set to \"left\", so you could not click anything");
    }
    let entries = actions
        .into_iter()
        .map(|a| Value::map([("function", u32::from(a.function).into()), ("key_codes", Value::Bytes(a.keys))]))
        .collect();
    Ok(Value::map([("buttons", Value::List(entries))]))
}

fn plan_lighting(profile: &DeviceProfile, lighting: &Lighting, steps: &mut Vec<Step>) -> Result<(), MouseError> {
    if let Some(power) = &lighting.power {
        if power.idle_seconds > MAX_IDLE_SECONDS {
            return invalid(format!("idle_seconds can be at most {MAX_IDLE_SECONDS}"));
        }
        steps.push((
            "lighting_settings",
            Value::map([
                ("brightness", power.brightness.into()),
                ("idle_brightness", power.idle_brightness.into()),
                ("smart_lighting", u32::from(power.off_while_moving).into()),
                ("idle_timeout", (power.idle_seconds * 1000).into()),
            ]),
        ));
    }
    if let Some(on) = lighting.startup_effect {
        steps.push(("default_lighting_enabled", Value::map([("default_lighting_enabled", u32::from(on).into())])));
    }
    if let Some(reactive) = &lighting.reactive {
        let (on, rgb) = match reactive {
            Reactive::Color(color) => (1, color.0),
            Reactive::Off(_) => (0, [0; 3]),
        };
        steps.push((
            "reactive_lighting",
            Value::map([
                ("enable_custom_reactive", on.into()),
                ("enable_random_color", 0.into()),
                ("color", rgb_value(["r", "g", "b"], rgb)),
            ]),
        ));
    }
    match &lighting.colors {
        Some(Colors::Effect(_)) => steps.push(("reset_all_illumination_leave_sequences", Value::map([]))),
        Some(Colors::Zones(colors)) => {
            let zones = request_fields(profile, "direct_write")?
                .iter()
                .find(|f| matches!(f.kind, Kind::Struct(_)))
                .map_or(0, |f| f.repeat);
            if colors.len() != 1 && colors.len() != zones {
                return invalid(format!("lighting.colors needs 1 or {zones} colours"));
            }
            let blocks = (0..zones)
                .map(|zone| {
                    let Value::Map(mut block) = rgb_value(["red", "green", "blue"], colors[zone % colors.len()].0)
                    else {
                        unreachable!()
                    };
                    block.insert("zone".into(), Value::Int(zone as u32));
                    Value::Map(block)
                })
                .collect();
            steps.push((
                "direct_write",
                Value::map([("length", (zones as u32).into()), ("zones", Value::List(blocks))]),
            ));
        }
        None => {}
    }
    Ok(())
}

fn rgb_value(names: [&str; 3], [r, g, b]: [u8; 3]) -> Value {
    Value::map([(names[0], u32::from(r).into()), (names[1], u32::from(g).into()), (names[2], u32::from(b).into())])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn battery_levels() {
        assert_eq!(parse_battery(21), Battery { percent: 100, charging: false });
        assert_eq!(parse_battery(0x80 | 11), Battery { percent: 50, charging: true });
        assert_eq!(parse_battery(0), Battery { percent: 0, charging: false });
    }
}
