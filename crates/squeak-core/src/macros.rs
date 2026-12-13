//! Macros: recorded input that a mouse button plays.
//!
//! The mouse can't play macros. A button with one sends a spare key instead
//! (F14 to F24), and [`crate::player`] plays the macro when it sees that key.

use serde::{Deserialize, Serialize};

use crate::keys::{self, Action};

/// Something that can be pressed and released.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Input {
    /// A USB keyboard code.
    Key(u8),
    /// A USB consumer-control code.
    Media(u8),
    /// 1 to 5: left, right, middle, back, forward.
    Button(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}

/// Written as text such as `"press ctrl"`, `"wait 15"` or `"scroll up"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum Step {
    Press(Input),
    Release(Input),
    /// Milliseconds.
    Wait(u32),
    Scroll(Direction),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Macro {
    pub steps: Vec<Step>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Play {
    #[default]
    Once,
    /// As often as `times` says.
    Repeat,
    WhileHeld,
    /// Over and over until the button is pressed again.
    Toggle,
}

/// Which macro a button plays, and how.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub name: String,
    #[serde(default)]
    pub play: Play,
    #[serde(default = "one")]
    pub times: u32,
    /// Milliseconds between repeats.
    #[serde(default = "short")]
    pub pause: u32,
    /// Start when the button is released rather than pressed.
    #[serde(default)]
    pub on_release: bool,
}

fn one() -> u32 {
    1
}

fn short() -> u32 {
    15
}

impl Binding {
    pub fn new(name: &str) -> Self {
        Binding { name: name.to_owned(), play: Play::Once, times: one(), pause: short(), on_release: false }
    }
}

/// How many buttons can have a macro.
const SIGNALS: usize = 11;

/// The spare key a button sends to play its macro. Buttons count from 0 and
/// include the wheel.
pub fn signal_key(button: usize) -> Option<u8> {
    const F24: u8 = 0x73;
    (button < SIGNALS).then(|| F24 - button as u8)
}

/// The button that sends this key, if it is a spare one.
pub fn signal_button(key: u8) -> Option<usize> {
    (0..SIGNALS).find(|&button| signal_key(button) == Some(key))
}

impl Input {
    pub fn parse(name: &str) -> Result<Self, String> {
        let name = name.trim().to_ascii_lowercase();
        let button = |n| Ok(Input::Button(n));
        match name.as_str() {
            "left_click" => return button(1),
            "right_click" => return button(2),
            "middle_click" => return button(3),
            "back_click" => return button(4),
            "forward_click" => return button(5),
            _ => {}
        }
        if let Some(&(_, code)) = keys::MEDIA_KEYS.iter().find(|(n, _)| *n == name) {
            return Ok(Input::Media(code));
        }
        keys::key(&name).map(Input::Key).ok_or_else(|| format!("unknown key \"{name}\""))
    }

    pub fn name(self) -> String {
        let known = match self {
            Input::Key(code) => keys::key_name(code),
            Input::Media(code) => keys::MEDIA_KEYS.iter().find(|(_, c)| *c == code).map(|(n, _)| (*n).to_owned()),
            Input::Button(n) => ["left_click", "right_click", "middle_click", "back_click", "forward_click"]
                .get(usize::from(n).wrapping_sub(1))
                .map(|&n| n.to_owned()),
        };
        known.unwrap_or_else(|| "unknown".into())
    }
}

impl Direction {
    pub const ALL: [(Direction, &str); 4] =
        [(Direction::Up, "up"), (Direction::Down, "down"), (Direction::Left, "left"), (Direction::Right, "right")];

    pub fn name(self) -> &'static str {
        Self::ALL.iter().find(|(d, _)| *d == self).map_or("up", |(_, name)| name)
    }
}

impl From<Step> for String {
    fn from(step: Step) -> Self {
        match step {
            Step::Press(input) => format!("press {}", input.name()),
            Step::Release(input) => format!("release {}", input.name()),
            Step::Wait(ms) => format!("wait {ms}"),
            Step::Scroll(direction) => format!("scroll {}", direction.name()),
        }
    }
}

impl TryFrom<String> for Step {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        let problem = || format!("\"{text}\" is not a step; use press, release, wait or scroll");
        let (kind, what) = text.trim().split_once(' ').ok_or_else(problem)?;
        let what = what.trim();
        match kind {
            "press" => Input::parse(what).map(Step::Press),
            "release" => Input::parse(what).map(Step::Release),
            "wait" => what.parse().map(Step::Wait).map_err(|_| problem()),
            "scroll" => Direction::ALL
                .iter()
                .find(|(_, name)| *name == what)
                .map(|&(direction, _)| Step::Scroll(direction))
                .ok_or_else(problem),
            _ => Err(problem()),
        }
    }
}

impl Macro {
    /// Adds releases for anything still pressed at the end.
    pub fn close(&mut self) {
        let mut held: Vec<Input> = Vec::new();
        for step in &self.steps {
            match step {
                Step::Press(input) if !held.contains(input) => held.push(*input),
                Step::Release(input) => held.retain(|h| h != input),
                _ => {}
            }
        }
        self.steps.extend(held.into_iter().rev().map(Step::Release));
    }

    /// Removes a step, and with a press its release or the other way around.
    pub fn remove(&mut self, index: usize) {
        let other = match self.steps.get(index) {
            Some(Step::Press(input)) => {
                let after = self.steps[index..].iter().position(|s| *s == Step::Release(*input));
                after.map(|offset| index + offset)
            }
            Some(Step::Release(input)) => self.steps[..index].iter().rposition(|s| *s == Step::Press(*input)),
            Some(_) => None,
            None => return,
        };
        self.steps.remove(index.max(other.unwrap_or(index)));
        if let Some(other) = other {
            self.steps.remove(index.min(other));
        }
    }

    /// Replaces the waits with one of the same length between all other steps.
    pub fn set_waits(&mut self, ms: u32) {
        let others: Vec<Step> = self.steps.iter().copied().filter(|s| !matches!(s, Step::Wait(_))).collect();
        self.steps.clear();
        for (i, step) in others.into_iter().enumerate() {
            if i > 0 && ms > 0 {
                self.steps.push(Step::Wait(ms));
            }
            self.steps.push(step);
        }
    }

    /// How long playing it once takes.
    pub fn milliseconds(&self) -> u64 {
        self.steps.iter().map(|s| if let Step::Wait(ms) = s { u64::from(*ms) } else { 0 }).sum()
    }
}

/// What the mouse has to send for a button with a macro.
pub fn signal_action(button: usize) -> Option<Action> {
    Action::from_codes(Action::KEYBOARD, &[signal_key(button)?])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_survive_being_written_down() {
        let text = r#"steps = ["press ctrl", "press c", "wait 15", "release c", "release ctrl", "press left_click", "scroll down", "press play_pause"]"#;
        let parsed: Macro = toml::from_str(text).unwrap();
        assert_eq!(parsed.steps[..3], [Step::Press(Input::Key(0xe0)), Step::Press(Input::Key(6)), Step::Wait(15)]);
        assert_eq!(parsed.steps[5..7], [Step::Press(Input::Button(1)), Step::Scroll(Direction::Down)]);
        assert_eq!(toml::from_str::<Macro>(&toml::to_string(&parsed).unwrap()).unwrap(), parsed);
        for bad in ["press", "press warp", "wait long", "wait -1", "scroll away", "jump up", ""] {
            assert!(Step::try_from(bad.to_owned()).is_err(), "{bad}");
        }
    }

    #[test]
    fn nothing_stays_pressed() {
        let key = |n| Input::Key(n);
        let mut m = Macro { steps: vec![Step::Press(key(1)), Step::Press(key(2)), Step::Release(key(1))] };
        m.close();
        assert_eq!(m.steps[3..], [Step::Release(key(2))]);
        let before = m.clone();
        m.close();
        assert_eq!(m, before);
        m.set_waits(20);
        assert_eq!((m.steps.len(), m.milliseconds()), (7, 60));
        m.set_waits(0);
        assert_eq!(m, before);
    }

    #[test]
    fn a_press_goes_together_with_its_release() {
        let key = |n| Input::Key(n);
        let steps = vec![
            Step::Press(key(1)),
            Step::Press(key(2)),
            Step::Release(key(2)),
            Step::Release(key(1)),
            Step::Press(key(1)),
        ];
        let left = |index| {
            let mut m = Macro { steps: steps.clone() };
            m.remove(index);
            m.steps
        };
        assert_eq!(left(0), [steps[1], steps[2], steps[4]]);
        assert_eq!(left(3), left(0));
        assert_eq!(left(4), steps[..4], "it has no release");
        assert_eq!(left(9), steps);
    }

    #[test]
    fn every_button_has_its_own_signal() {
        for button in 0..11 {
            let action = signal_action(button).unwrap();
            assert_eq!(signal_button(action.keys[0]), Some(button));
        }
        assert_eq!(signal_action(0).unwrap().as_str(), "f24");
        assert_eq!(signal_action(10).unwrap().as_str(), "f14");
        assert!(signal_action(11).is_none());
    }
}
