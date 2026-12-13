//! Takes over the mouse's keyboard part to see signal keys, and types with a
//! virtual keyboard. Works under both X11 and Wayland.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use evdev::uinput::VirtualDevice;
use evdev::{AttributeSet, Device, EventSummary, EventType, InputEvent, KeyCode, RelativeAxisCode};

use super::{Event, Output};
use crate::keys::scan_code;
use crate::log;
use crate::macros::{Direction, Input, signal_button};

const STEELSERIES: u16 = 0x1038;
const LOOK_EVERY: Duration = Duration::from_secs(2);
const RELEASED: i32 = 0;
const REPEATED: i32 = 2;

/// Buttons whose signals belong to us, one bit each.
static CLAIMED: AtomicU32 = AtomicU32::new(0);

pub fn claim(buttons: u32) {
    CLAIMED.store(buttons, Relaxed);
}

/// The kernel's code for something macros can press.
fn key_code(input: Input) -> Option<KeyCode> {
    let code = match input {
        // The kernel numbers most keys by their scan code.
        Input::Key(0x48) => 119,
        Input::Key(0x53) => 69,
        Input::Key(key @ 0x68..=0x73) => 183 + u16::from(key - 0x68),
        Input::Key(key) => match scan_code(key)? {
            (code, false) => code.into(),
            (0x1c, _) => 96,
            (0x1d, _) => 97,
            (0x35, _) => 98,
            (0x37, _) => 99,
            (0x38, _) => 100,
            (0x47, _) => 102,
            (0x48, _) => 103,
            (0x49, _) => 104,
            (0x4b, _) => 105,
            (0x4d, _) => 106,
            (0x4f, _) => 107,
            (0x50, _) => 108,
            (0x51, _) => 109,
            (0x52, _) => 110,
            (0x53, _) => 111,
            (0x5b, _) => 125,
            (0x5c, _) => 126,
            (0x5d, _) => 127,
            _ => return None,
        },
        Input::Media(code) => match code {
            0xcd => 164,
            0xb5 => 163,
            0xb6 => 165,
            0xb7 => 166,
            0xe2 => 113,
            0xe9 => 115,
            0xea => 114,
            _ => return None,
        },
        Input::Button(n) => match n {
            1 => 0x110,
            2 => 0x111,
            3 => 0x112,
            4 => 0x113,
            5 => 0x114,
            _ => return None,
        },
    };
    Some(KeyCode(code))
}

fn signal(key: KeyCode) -> Option<usize> {
    let offset = key.0.checked_sub(KeyCode::KEY_F13.0)?;
    signal_button(u8::try_from(offset + 0x68).ok()?)
}

/// Starts watching for signals, also when the mouse is plugged in later.
/// Lasts until the program ends.
pub fn listen(events: Sender<Event>) -> Result<(), String> {
    if let Some(path) = unreadable() {
        return Err(format!("macros may not read {}; install the new packaging/60-squeak.rules", path.display()));
    }
    let taken = Arc::new(Mutex::new(HashSet::new()));
    std::thread::spawn(move || {
        let mut problem = None;
        loop {
            for path in signal_devices(&taken.lock().unwrap()) {
                let (events, taken) = (events.clone(), taken.clone());
                taken.lock().unwrap().insert(path.clone());
                std::thread::spawn(move || {
                    let end = Device::open(&path).and_then(|device| forward(device, &events));
                    log::line(|| format!("stopped watching {}: {end:?}", path.display()));
                    // Unplugged, most likely. Don't hurry to try again.
                    std::thread::sleep(LOOK_EVERY);
                    taken.lock().unwrap().remove(&path);
                });
            }
            let now = unreadable();
            if now != problem {
                log::line(|| format!("input devices we may not read: {now:?}"));
                problem = now;
            }
            std::thread::sleep(LOOK_EVERY);
        }
    });
    Ok(())
}

/// The parts of SteelSeries mice that can send signal keys.
fn signal_devices(taken: &HashSet<PathBuf>) -> Vec<PathBuf> {
    evdev::enumerate()
        .filter(|(path, device)| {
            device.input_id().vendor() == STEELSERIES
                && !taken.contains(path)
                && device.supported_keys().is_some_and(|keys| keys.contains(KeyCode::KEY_F24))
        })
        .map(|(path, _)| path)
        .collect()
}

/// A SteelSeries input device this user has no access to.
fn unreadable() -> Option<PathBuf> {
    std::fs::read_dir("/sys/class/input").ok()?.flatten().find_map(|entry| {
        let name = entry.file_name().into_string().ok().filter(|n| n.starts_with("event"))?;
        let vendor = std::fs::read_to_string(entry.path().join("device/id/vendor")).ok()?;
        let path = PathBuf::from("/dev/input").join(name);
        let ours = u16::from_str_radix(vendor.trim(), 16) == Ok(STEELSERIES);
        (ours && std::fs::File::open(&path).is_err()).then_some(path)
    })
}

/// Reads a device until it goes away. Nothing else gets its events, so the
/// ones that aren't signals are passed on through a copy of it.
fn forward(mut device: Device, events: &Sender<Event>) -> std::io::Result<()> {
    // Taking over while a key is down would leave it down for everyone else.
    while device.get_key_state()?.iter().next().is_some() {
        std::thread::sleep(Duration::from_millis(50));
    }
    let mut copy = VirtualDevice::builder()?.name("squeak passthrough");
    if let Some(keys) = device.supported_keys() {
        copy = copy.with_keys(keys)?;
    }
    if let Some(axes) = device.supported_relative_axes() {
        copy = copy.with_relative_axes(axes)?;
    }
    let mut copy = copy.build()?;
    device.grab()?;
    log::line(|| format!("watching {:?} for macro buttons", device.name()));
    let mut held = HashSet::new();
    loop {
        let batch: Vec<InputEvent> = device.fetch_events()?.collect();
        let mut others = Vec::new();
        for event in batch {
            if let EventSummary::Key(_, key, value) = event.destructure()
                && let Some(button) = signal(key)
                && (held.contains(&button) || CLAIMED.load(Relaxed) & 1 << button != 0)
            {
                if value == RELEASED {
                    held.remove(&button)
                } else {
                    held.insert(button)
                };
                if value != REPEATED && events.send(Event::Signal { button, pressed: value != RELEASED }).is_err() {
                    return Ok(());
                }
            } else if matches!(event.event_type(), EventType::KEY | EventType::RELATIVE) {
                others.push(event);
            }
        }
        if !others.is_empty() {
            copy.emit(&others)?;
        }
    }
}

pub struct Keyboard(VirtualDevice);

impl Keyboard {
    pub fn new() -> Result<Self, String> {
        let inputs = (0..=u8::MAX).flat_map(|n| [Input::Key(n), Input::Media(n), Input::Button(n)]);
        let keys: AttributeSet<KeyCode> = inputs.filter_map(key_code).collect();
        let axes: AttributeSet<RelativeAxisCode> = [
            // Without movement it wouldn't count as a mouse.
            RelativeAxisCode::REL_X,
            RelativeAxisCode::REL_Y,
            RelativeAxisCode::REL_WHEEL,
            RelativeAxisCode::REL_HWHEEL,
        ]
        .into_iter()
        .collect();
        VirtualDevice::builder()
            .and_then(|b| b.name("squeak macros").with_keys(&keys)?.with_relative_axes(&axes)?.build())
            .map(Keyboard)
            .map_err(|e| format!("macros can't type: {e} (/dev/uinput); install the new packaging/60-squeak.rules"))
    }

    fn emit(&mut self, kind: EventType, code: u16, value: i32) {
        if let Err(e) = self.0.emit(&[InputEvent::new(kind.0, code, value)]) {
            log::line(|| format!("macro input failed: {e}"));
        }
    }
}

impl Output for Keyboard {
    fn set(&mut self, input: Input, pressed: bool) {
        if let Some(key) = key_code(input) {
            self.emit(EventType::KEY, key.0, pressed.into());
        }
    }

    fn scroll(&mut self, direction: Direction) {
        let (axis, value) = match direction {
            Direction::Up => (RelativeAxisCode::REL_WHEEL, 1),
            Direction::Down => (RelativeAxisCode::REL_WHEEL, -1),
            Direction::Left => (RelativeAxisCode::REL_HWHEEL, -1),
            Direction::Right => (RelativeAxisCode::REL_HWHEEL, 1),
        };
        self.emit(EventType::RELATIVE, axis.0, value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_match_the_kernels_names() {
        let code = |name: &str| key_code(Input::parse(name).unwrap()).unwrap();
        let known = [
            ("a", KeyCode::KEY_A),
            ("0", KeyCode::KEY_0),
            ("/", KeyCode::KEY_SLASH),
            ("enter", KeyCode::KEY_ENTER),
            ("f12", KeyCode::KEY_F12),
            ("f24", KeyCode::KEY_F24),
            ("num_enter", KeyCode::KEY_KPENTER),
            ("num_period", KeyCode::KEY_KPDOT),
            ("num_lock", KeyCode::KEY_NUMLOCK),
            ("pause", KeyCode::KEY_PAUSE),
            ("iso_backslash", KeyCode::KEY_102ND),
            ("delete", KeyCode::KEY_DELETE),
            ("arrow_up", KeyCode::KEY_UP),
            ("right_alt", KeyCode::KEY_RIGHTALT),
            ("menu", KeyCode::KEY_COMPOSE),
            ("volume_up", KeyCode::KEY_VOLUMEUP),
            ("play_pause", KeyCode::KEY_PLAYPAUSE),
            ("forward_click", KeyCode::BTN_EXTRA),
        ];
        for (name, key) in known {
            assert_eq!(code(name), key, "{name}");
        }
        for name in crate::keys::all_keys() {
            code(&name);
        }
        assert_eq!((signal(KeyCode::KEY_F24), signal(KeyCode::KEY_F14)), (Some(0), Some(10)));
        assert_eq!((signal(KeyCode::KEY_F13), signal(KeyCode::KEY_A)), (None, None));
    }
}
