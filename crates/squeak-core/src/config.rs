//! The settings file. Every section and setting is optional: anything left out
//! is left alone on the mouse.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::keys::Action;
use crate::macros::Binding;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// 1000, 500, 250 or 125.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub polling_hz: Option<u32>,
    /// Minutes without use before the mouse sleeps. 0 means never.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sleep_minutes: Option<u32>,
    /// Trades some sensor performance for battery life.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sensor_power_saving: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dpi: Option<Dpi>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lighting: Option<Lighting>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tracking: Option<Tracking>,
    /// Keys are `button1`.., `scroll_up` and `scroll_down`. Buttons left out of
    /// this section go back to their factory action.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub buttons: Option<BTreeMap<String, Action>>,
    /// Buttons that play a macro instead of their action. Only works while squeak runs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub macros: Option<BTreeMap<String, Binding>>,
}

impl Config {
    /// A complete set of settings, matching the mouse out of the box.
    pub fn factory() -> Self {
        Config {
            polling_hz: Some(1000),
            sleep_minutes: Some(5),
            sensor_power_saving: Some(false),
            dpi: Some(Dpi { levels: vec![400, 800, 1200, 2400, 3200], active: 1 }),
            lighting: Some(Lighting {
                colors: Some(Colors::Effect(Effect::Rainbow)),
                reactive: Some(Reactive::Off(Off::Off)),
                startup_effect: Some(true),
                power: Some(LightingPower::default()),
            }),
            tracking: Some(Tracking::default()),
            buttons: Some(BTreeMap::new()),
            macros: Some(BTreeMap::new()),
        }
    }

    /// Fills in anything left out with the factory setting.
    pub fn completed(self) -> Self {
        let factory = Config::factory();
        let (lighting, base) = (self.lighting.unwrap_or_default(), factory.lighting.unwrap_or_default());
        Config {
            polling_hz: self.polling_hz.or(factory.polling_hz),
            sleep_minutes: self.sleep_minutes.or(factory.sleep_minutes),
            sensor_power_saving: self.sensor_power_saving.or(factory.sensor_power_saving),
            dpi: self.dpi.or(factory.dpi),
            lighting: Some(Lighting {
                colors: lighting.colors.or(base.colors),
                reactive: lighting.reactive.or(base.reactive),
                startup_effect: lighting.startup_effect.or(base.startup_effect),
                power: lighting.power.or(base.power),
            }),
            tracking: self.tracking.or(factory.tracking),
            buttons: self.buttons.or(factory.buttons),
            macros: self.macros.or(factory.macros),
        }
    }

    /// Follows the renaming of a macro. True if any button plays it.
    pub fn rename_macro(&mut self, from: &str, to: &str) -> bool {
        let mut found = false;
        for binding in self.macros.iter_mut().flat_map(BTreeMap::values_mut).filter(|b| b.name == from) {
            binding.name = to.to_owned();
            found = true;
        }
        found
    }

    /// Only the settings that differ from `old`.
    pub fn changes_since(&self, old: &Config) -> Config {
        fn diff<T: Clone + PartialEq>(new: &Option<T>, old: &Option<T>) -> Option<T> {
            if new == old { None } else { new.clone() }
        }
        let lighting = match (&self.lighting, &old.lighting) {
            (Some(new), Some(old)) => Some(Lighting {
                colors: diff(&new.colors, &old.colors),
                reactive: diff(&new.reactive, &old.reactive),
                startup_effect: diff(&new.startup_effect, &old.startup_effect),
                power: diff(&new.power, &old.power),
            }),
            (new, _) => new.clone(),
        };
        // The mouse takes these as one command.
        let remapped = self.buttons != old.buttons || self.macros != old.macros;
        Config {
            polling_hz: diff(&self.polling_hz, &old.polling_hz),
            sleep_minutes: diff(&self.sleep_minutes, &old.sleep_minutes),
            sensor_power_saving: diff(&self.sensor_power_saving, &old.sensor_power_saving),
            dpi: diff(&self.dpi, &old.dpi),
            lighting,
            tracking: diff(&self.tracking, &old.tracking),
            buttons: self.buttons.clone().filter(|_| remapped),
            macros: self.macros.clone().filter(|_| remapped),
        }
    }
}

/// Changes to the mouse's movement, each from 0 (off) to 10. They need Windows
/// and SteelSeries' driver; see [`crate::driver`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Tracking {
    /// Speeds up fast movements.
    pub acceleration: u32,
    /// Slows down slow movements.
    pub deceleration: u32,
    /// Straightens almost straight lines.
    pub angle_snapping: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dpi {
    pub levels: Vec<u32>,
    /// Which level to start on, counting from 1.
    #[serde(default = "first")]
    pub active: u32,
}

fn first() -> u32 {
    1
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Lighting {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub colors: Option<Colors>,
    /// Flash this colour on clicks, or `"off"`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reactive: Option<Reactive>,
    /// Whether the built-in effect plays when the mouse powers on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub startup_effect: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub power: Option<LightingPower>,
}

/// The mouse takes these as one command, so they are set together.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LightingPower {
    /// 0 to 15.
    pub brightness: u32,
    /// Brightness once idle, 0 to 15.
    pub idle_brightness: u32,
    pub idle_seconds: u32,
    /// Turn the lights off while the mouse is moving.
    pub off_while_moving: bool,
}

impl Default for LightingPower {
    fn default() -> Self {
        LightingPower { brightness: 15, idle_brightness: 1, idle_seconds: 30, off_while_moving: true }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Colors {
    /// One colour per zone, or a single colour for all of them.
    Zones(Vec<Color>),
    Effect(Effect),
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    /// The effect built into the mouse.
    Rainbow,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Reactive {
    Color(Color),
    Off(Off),
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Off {
    Off,
}

/// An RGB colour written as `"#ff8800"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Color(pub [u8; 3]);

impl TryFrom<String> for Color {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        let hex = text.strip_prefix('#').unwrap_or(&text);
        match u32::from_str_radix(hex, 16) {
            Ok(n) if hex.len() == 6 => Ok(Color([(n >> 16) as u8, (n >> 8) as u8, n as u8])),
            _ => Err(format!("\"{text}\" is not a colour like \"#ff8800\"")),
        }
    }
}

impl From<Color> for String {
    fn from(Color([r, g, b]): Color) -> Self {
        format!("#{r:02x}{g:02x}{b:02x}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_example_file_is_valid_and_round_trips() {
        let config: Config = toml::from_str(include_str!("../../../example.toml")).unwrap();
        assert_eq!(config.dpi.as_ref().unwrap().levels.len(), 5);
        let text = toml::to_string(&config).unwrap();
        assert_eq!(toml::from_str::<Config>(&text).unwrap(), config);
    }

    #[test]
    fn changes_only_list_differences() {
        let old = Config::factory();
        let mut new = old.clone();
        new.lighting.as_mut().unwrap().reactive = Some(Reactive::Color(Color([1, 2, 3])));
        let changes = new.changes_since(&old);
        assert_eq!(changes.dpi, None);
        let lighting = changes.lighting.unwrap();
        assert_eq!((lighting.colors, lighting.power), (None, None));
        assert!(lighting.reactive.is_some());
        assert_eq!(Config::default().completed(), old);
    }

    #[test]
    fn typos_are_errors() {
        for bad in [
            "poling_hz = 1",
            "[lighting]\ncolors = [\"#12345\"]",
            "[lighting]\ncolors = \"disco\"",
            "[buttons]\nbutton4 = \"wat\"",
        ] {
            assert!(toml::from_str::<Config>(bad).is_err(), "{bad}");
        }
    }
}
