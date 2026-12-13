//! Copies mouse profiles and macros out of SteelSeries GG's database.
//!
//! GG keeps profiles ("configurations") as JSON inside an SQLite database. We
//! read a temporary copy, so GG's own file is never opened for writing.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use rusqlite::types::Value;
use rusqlite::{Connection, OpenFlags};
use serde_json::Value as Json;

use crate::config::{Color, Colors, Config, Dpi, Effect, Lighting, LightingPower, Off, Reactive, Tracking};
use crate::keys::Action;
use crate::layout::DeviceProfile;
use crate::macros::{Binding, Direction, Input, Macro, Play, Step};
use crate::mouse;
use crate::store::{Store, StoreError};

const DATABASE: &str = "database.db";

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("GG's {DATABASE} was not found{}; point to it or to GG's data folder", .0.as_ref().map(|p| format!(" in {}", p.display())).unwrap_or_default())]
    NotFound(Option<PathBuf>),
    #[error("import device definitions from GG first")]
    NoDevices,
    #[error("no profiles for a supported mouse in GG's database")]
    NoProfiles,
    #[error("cannot copy GG's database: {0}")]
    Copy(io::Error),
    #[error("cannot read GG's database: {0}")]
    Database(#[from] rusqlite::Error),
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// A profile converted from GG.
#[derive(Debug)]
pub struct Imported {
    pub name: String,
    pub config: Config,
    /// Things that could not be carried over, in plain words.
    pub notes: Vec<String>,
}

/// What [`import`] brought in.
#[derive(Debug)]
pub struct Import {
    pub profiles: Vec<Imported>,
    pub macros: Vec<ImportedMacro>,
}

#[derive(Debug)]
pub struct ImportedMacro {
    pub name: String,
    pub content: Macro,
    pub notes: Vec<String>,
}

/// The mouse that a device definition is for, whether by cable or dongle.
fn family(device: &str) -> &str {
    device.strip_suffix("_mouse").or_else(|| device.strip_suffix("_dongle")).unwrap_or(device)
}

/// Converts the profiles GG shows for one mouse, and all macros, and saves them. `mouse` is the
/// name of a device definition. GG may also know other mice and other users.
///
/// Existing profiles are never replaced. One with the same settings is reused,
/// so importing twice doesn't create duplicates. Profiles from before tracking
/// settings or macros were supported only get those added.
pub fn import(store: &Store, mouse: &str, source: Option<&Path>) -> Result<Import, ImportError> {
    let database = match source {
        Some(path) => find(path),
        None => default_folder().and_then(|folder| find(&folder)),
    }
    .ok_or_else(|| ImportError::NotFound(source.map(Path::to_owned)))?;
    let mut devices = store.devices()?;
    devices.retain(|d| family(&d.name) == family(mouse));
    if devices.is_empty() {
        return Err(ImportError::NoDevices);
    }
    let (_dir, db) = open_copy(&database)?;
    let mut macros = read_macros(&db)?;
    for (_, found) in &mut macros {
        let base = store.clean_name(&found.name, "Macro");
        let same = |n: &String| n.starts_with(&base) && store.load_macro(n).is_ok_and(|m| m == found.content);
        found.name = match store.macros()?.into_iter().find(same) {
            Some(existing) => existing,
            None => {
                let name = store.free_macro_name(&base)?;
                store.save_macro(&name, &found.content)?;
                name
            }
        };
    }
    let mut profiles = read(&db, &devices, &macros)?;
    if profiles.is_empty() && macros.is_empty() {
        return Err(ImportError::NoProfiles);
    }
    for profile in &mut profiles {
        let base = store.clean_name(&profile.name, "Profile");
        let same = |n: &String| {
            let older = |config: Config| Config {
                tracking: config.tracking.or(profile.config.tracking),
                macros: config.macros.filter(|m| !m.is_empty()).or_else(|| profile.config.macros.clone()),
                ..config
            };
            n.starts_with(&base) && store.load(n).is_ok_and(|config| older(config) == profile.config)
        };
        profile.name = match store.profiles()?.into_iter().find(same) {
            Some(existing) => {
                store.save(&existing, &profile.config)?;
                existing
            }
            None => {
                let name = store.free_name(&base)?;
                store.save(&name, &profile.config)?;
                name
            }
        };
    }
    Ok(Import { profiles, macros: macros.into_iter().map(|(_, found)| found).collect() })
}

fn default_folder() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("PROGRAMDATA")?).join("SteelSeries"))
}

/// The most recently used database at or below a path.
fn find(path: &Path) -> Option<PathBuf> {
    fn visit(dir: &Path, depth: u32, found: &mut Vec<PathBuf>) {
        // Folders we can't open can't hold a database we could read.
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            match entry.file_type() {
                Ok(kind) if kind.is_dir() && depth > 0 => visit(&entry.path(), depth - 1, found),
                Ok(kind) if kind.is_file() && entry.file_name() == DATABASE => found.push(entry.path()),
                _ => {}
            }
        }
    }
    if path.is_file() {
        return Some(path.to_owned());
    }
    let mut found = Vec::new();
    visit(path, 6, &mut found);
    // GG has several databases with this name; only the engine's has profiles.
    found.retain(|p| open_copy(p).is_ok_and(|(_, db)| db.table_exists(None, "configurations").unwrap_or(false)));
    found.into_iter().max_by_key(|p| fs::metadata(p).and_then(|m| m.modified()).ok())
}

/// Opens a private copy, including changes GG hasn't merged into the main file.
fn open_copy(database: &Path) -> Result<(tempfile::TempDir, Connection), ImportError> {
    let dir = tempfile::tempdir().map_err(ImportError::Copy)?;
    let copy = dir.path().join(DATABASE);
    fs::copy(database, &copy).map_err(ImportError::Copy)?;
    let mut log = database.as_os_str().to_owned();
    log.push("-wal");
    if Path::new(&log).exists() {
        fs::copy(&log, dir.path().join(format!("{DATABASE}-wal"))).map_err(ImportError::Copy)?;
    }
    let db = Connection::open_with_flags(copy, OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    Ok((dir, db))
}

/// GG's macros and their IDs.
type Macros = Vec<(Value, ImportedMacro)>;

fn read_macros(db: &Connection) -> Result<Macros, ImportError> {
    let mut query = db.prepare(
        "SELECT id, coalesce(name, ''), coalesce(events, '') FROM macros WHERE is_deleted = 0
         AND (user_id IN (SELECT id FROM users WHERE current = 1) OR NOT EXISTS (SELECT 1 FROM users WHERE current = 1))
         ORDER BY name",
    )?;
    let rows = query.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get::<_, String>(2)?)))?;
    let mut macros = Vec::new();
    for row in rows {
        let (id, name, events) = row?;
        let Ok(events) = serde_json::from_str(&events) else { continue };
        let (content, notes) = convert_macro(&events);
        macros.push((id, ImportedMacro { name, content, notes }));
    }
    Ok(macros)
}

/// A number, which GG's window sometimes saves as text.
fn whole(value: Option<&Json>) -> Option<i64> {
    let value = value?;
    value.as_i64().or_else(|| value.as_str()?.trim().parse().ok())
}

fn convert_macro(events: &Json) -> (Macro, Vec<String>) {
    const BUTTON: i64 = 0;
    const WHEEL: i64 = 1;
    const KEY: i64 = 2;
    const DELAY: i64 = 4;
    const WHEEL_SIDEWAYS: i64 = 12;
    const MEDIA_PAGE: i64 = 12;
    let step = |event: &Json| {
        let number = |name: &str| whole(event.get(name));
        let extra = number("extraData")?;
        let code = number("code").and_then(|code| u8::try_from(code).ok());
        let input = match (number("type")?, number("page")) {
            (DELAY, _) => return Some(Step::Wait(u32::try_from(extra).ok()?)),
            (WHEEL, _) => return Some(Step::Scroll(if extra == 1 { Direction::Up } else { Direction::Down })),
            (WHEEL_SIDEWAYS, _) => {
                return Some(Step::Scroll(if extra == 1 { Direction::Right } else { Direction::Left }));
            }
            (BUTTON, _) => Input::Button(code?),
            (KEY, Some(MEDIA_PAGE)) => Input::Media(code?),
            (KEY, _) => Input::Key(code?),
            _ => return None,
        };
        // Leaves out what squeak has no name for, and so couldn't save.
        Input::parse(&input.name()).ok()?;
        Some(if extra == 0 { Step::Release(input) } else { Step::Press(input) })
    };
    let events = events.as_array().map(Vec::as_slice).unwrap_or_default();
    let mut content = Macro { steps: events.iter().filter_map(step).collect() };
    let lost = events.len() - content.steps.len();
    content.close();
    let notes =
        if lost > 0 { vec![format!("{lost} steps were left out, because squeak doesn't know them")] } else { vec![] };
    (content, notes)
}

/// The button a binding is for, counting from 0 with the wheel last.
fn bound_button(trigger: &Json, buttons: usize) -> Option<usize> {
    const BUTTON: i64 = 0;
    const WHEEL: i64 = 1;
    const EXTRA_BUTTON: i64 = 13;
    let code = usize::try_from(whole(trigger.get("hidCode"))?).ok()?;
    match whole(trigger.get("type"))? {
        BUTTON => code.checked_sub(1).filter(|&b| b < buttons.min(8)),
        EXTRA_BUTTON => Some(code + 7).filter(|&b| b >= 8 && b < buttons),
        WHEEL if code == 49 => Some(buttons),
        WHEEL if code == 50 => Some(buttons + 1),
        _ => None,
    }
}

/// An ordinary action that GG performs in software.
fn simple_action(kind: &str, target: &Json, os_action: &str) -> Option<Action> {
    let code = || u8::try_from(whole(target.get("hidCode"))?).ok();
    match kind {
        "os_macro" => {
            let keys = match os_action {
                "copy" => "ctrl+c",
                "cut" => "ctrl+x",
                "paste" => "ctrl+v",
                "undo" => "ctrl+z",
                "redo" => "ctrl+y",
                "close_application" => "alt+f4",
                "close_window" => "ctrl+w",
                "show_desktop" => "super+d",
                "lock" => "super+l",
                "task_manager" => "ctrl+shift+escape",
                "run" => "super+r",
                "explorer" => "super+e",
                _ => return None,
            };
            Action::try_from(keys.to_owned()).ok()
        }
        "transparent_macro" => match (whole(target.get("page"))?, whole(target.get("type"))?) {
            (0, 0) => Action::from_codes(0, &[]),
            (1, 7 | 1) => Action::from_codes(code()?, &[]),
            (1, 8) => Action::from_codes(Action::KEYBOARD, &[code()?]),
            (12, 8) => Action::from_codes(Action::MEDIA, &[code()?]),
            _ => None,
        },
        _ => None,
    }
}

/// Adds what GG does in software when a button is pressed.
fn bindings(
    db: &Connection,
    profile: &Value,
    device: &DeviceProfile,
    macros: &Macros,
    config: &mut Config,
    notes: &mut Vec<String>,
) -> Result<(), ImportError> {
    let mut query = db.prepare_cached(
        "SELECT type, macro_id, trigger_data, transparent_macro_data, playback_options_data, os_macro_type
         FROM bindings WHERE config_id = ?1 AND is_passthrough = 0",
    )?;
    let names = mouse::button_names(device);
    let mut rows = query.query([profile])?;
    while let Some(row) = rows.next()? {
        let json = |column: usize| -> rusqlite::Result<Json> {
            let text: Option<String> = row.get(column)?;
            Ok(text.and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default())
        };
        let (kind, trigger, playback): (String, _, _) = (row.get(0)?, json(2)?, json(4)?);
        let Some(button) = bound_button(&trigger, mouse::button_count(device)).map(|i| names[i].clone()) else {
            notes.push("a special action belongs to a button this mouse doesn't have".into());
            continue;
        };
        let mode = whole(playback.get("type")).unwrap_or(0);
        let number = |field: &str, most: i64| whole(playback.get(field)).map(|n| n.clamp(0, most) as u32);
        if kind == "macro" {
            let id: Value = row.get(1)?;
            let Some((_, found)) = macros.iter().find(|(known, _)| *known == id) else {
                notes.push(format!("the macro of {button} is missing in GG"));
                continue;
            };
            let binding = Binding {
                name: found.name.clone(),
                play: match mode {
                    1 => Play::Repeat,
                    2 => Play::WhileHeld,
                    3 => Play::Toggle,
                    _ => Play::Once,
                },
                times: number("num_repeat", 255).unwrap_or(1).max(1),
                pause: number("repeat_delay", 65535).unwrap_or(15),
                on_release: whole(trigger.get("direction")) == Some(0),
            };
            config.macros.get_or_insert_default().insert(button, binding);
            continue;
        }
        let os_action: String = row.get(5)?;
        match simple_action(&kind, &json(3)?, &os_action).filter(|_| mode == 0) {
            Some(action) => _ = config.buttons.get_or_insert_default().insert(button, action),
            None => notes.push(format!("{button} has a special action in GG that squeak doesn't have")),
        }
    }
    Ok(())
}

fn read(db: &Connection, devices: &[DeviceProfile], macros: &Macros) -> Result<Vec<Imported>, ImportError> {
    let mut configs = db.prepare(
        "SELECT c.id, c.name, c.settings FROM configurations c JOIN devices d ON d.id = c.device_id
         WHERE d.product_id = ?1 AND c.is_deleted = 0
         AND (c.user_id IN (SELECT id FROM users WHERE current = 1)
              OR NOT EXISTS (SELECT 1 FROM users WHERE current = 1))
         ORDER BY c.name",
    )?;
    let mut profiles = Vec::new();
    for device in devices {
        let product = u32::from(device.vendor_id) << 16 | u32::from(device.product_id);
        let rows = configs.query_map([product], |row| {
            Ok((row.get::<_, Value>(0)?, row.get::<_, Option<String>>(1)?, row.get::<_, Option<String>>(2)?))
        })?;
        for row in rows {
            let (id, name, settings) = row?;
            let name = name.unwrap_or_default();
            let Ok(settings) = serde_json::from_str(&settings.unwrap_or_default()) else { continue };
            let (mut config, mut notes) = convert(&settings, device);
            bindings(db, &id, device, macros, &mut config, &mut notes)?;
            profiles.push(Imported { name, config, notes });
        }
    }
    Ok(profiles)
}

/// Converts one profile's settings. Anything missing gets its factory value.
fn convert(settings: &Json, device: &DeviceProfile) -> (Config, Vec<String>) {
    let mut notes = Vec::new();
    let number =
        |command: &str, field: &str| settings.get(command)?.get(field)?.as_u64().and_then(|n| u32::try_from(n).ok());
    let flag = |command: &str, field: &str| number(command, field).map(|n| n != 0);

    let tracking = |command: &str| number(command, "level").unwrap_or(0).min(mouse::MAX_TRACKING);
    let power = LightingPower::default();
    let config = Config {
        polling_hz: number("polling_rate", "level")
            .or_else(|| number("polling_rate", "val"))
            .and_then(|code| mouse::polling_hz(device, code)),
        sleep_minutes: number("power_saving_timeout", "timeout").map(|ms| (ms / 60_000).min(mouse::MAX_SLEEP_MINUTES)),
        sensor_power_saving: flag("low_power_gaming_mode_sensor", "lpgm_mode_on"),
        dpi: dpi(settings.get("batch_resolution"), device),
        lighting: Some(Lighting {
            colors: colors(settings, &mut notes),
            reactive: reactive(settings.get("reactive_lighting"), &mut notes),
            startup_effect: flag("default_lighting_enabled", "default_lighting_enabled"),
            power: settings.get("lighting_settings").map(|_| LightingPower {
                brightness: number("lighting_settings", "brightness").unwrap_or(power.brightness).min(15),
                idle_brightness: number("lighting_settings", "idle_brightness")
                    .unwrap_or(power.idle_brightness)
                    .min(15),
                idle_seconds: number("lighting_settings", "idle_timeout")
                    .map_or(power.idle_seconds, |ms| (ms / 1000).min(mouse::MAX_IDLE_SECONDS)),
                off_while_moving: flag("lighting_settings", "smart_lighting").unwrap_or(power.off_while_moving),
            }),
        }),
        tracking: Some(Tracking {
            acceleration: tracking("exact_accel"),
            deceleration: tracking("exact_aim"),
            angle_snapping: tracking("angle_snapping"),
        }),
        buttons: buttons(settings, device, &mut notes),
        macros: None,
    };
    (config.completed(), notes)
}

fn dpi(levels: Option<&Json>, device: &DeviceProfile) -> Option<Dpi> {
    let number = |field: &str| levels?.get(field)?.as_u64();
    let count = number("num_cpi_levels")?;
    let levels: Vec<u32> = (1..=count)
        .map_while(|i| {
            let raw = number(&format!("resolution_{i}"))?;
            // A few sensor values have no exact DPI; take the closest.
            device.dpi_table.iter().min_by_key(|&(_, &r)| u64::from(r).abs_diff(raw)).map(|(&dpi, _)| dpi)
        })
        .collect();
    let active = number("active_level_index").map_or(1, |i| i as u32 + 1);
    (!levels.is_empty()).then(|| Dpi { active: active.min(levels.len() as u32), levels })
}

fn rgb(value: &Json) -> Option<Color> {
    let part =
        |key: &str, i: usize| value.get(key).or_else(|| value.get(i))?.as_u64().and_then(|n| u8::try_from(n).ok());
    Some(Color([part("r", 0)?, part("g", 1)?, part("b", 2)?]))
}

/// GG stores each zone as a list of animation frames; a steady colour is a list
/// of identical ones.
fn colors(settings: &Json, notes: &mut Vec<String>) -> Option<Colors> {
    let zones: BTreeMap<&String, &Json> =
        settings.as_object()?.iter().filter(|(name, _)| name.ends_with("_color_sequence")).collect();
    let mut steady = Vec::new();
    for zone in zones.values() {
        let frames = zone.get("data")?.as_array()?;
        let first = rgb(frames.first()?)?;
        if frames.iter().any(|f| f != &frames[0]) {
            notes.push("animated colours are not supported yet, so it uses the built-in rainbow".into());
            return Some(Colors::Effect(Effect::Rainbow));
        }
        steady.push(first);
    }
    (!steady.is_empty()).then_some(Colors::Zones(steady))
}

fn reactive(setting: Option<&Json>, notes: &mut Vec<String>) -> Option<Reactive> {
    let setting = setting?;
    let on = |field: &str| setting.get(field).and_then(Json::as_u64) == Some(1);
    if !on("enable_custom_reactive") {
        return Some(Reactive::Off(Off::Off));
    }
    if on("enable_random_color") {
        notes.push("random click colours are not supported yet, so it uses the last fixed colour".into());
    }
    setting.get("color").and_then(rgb).map(Reactive::Color)
}

fn buttons(settings: &Json, device: &DeviceProfile, notes: &mut Vec<String>) -> Option<BTreeMap<String, Action>> {
    let list = settings.get("button_mappings")?.get("buttons")?.as_array()?;
    let buttons = mouse::button_count(device);
    if list.len() != buttons + 2 {
        notes.push("its buttons don't fit this mouse, so they keep their factory actions".into());
        return None;
    }
    let mut result = BTreeMap::new();
    for (entry, name) in list.iter().zip(mouse::button_names(device)) {
        let byte = |v: &Json| v.as_u64().and_then(|n| u8::try_from(n).ok());
        let keys = entry.get("key_codes").and_then(Json::as_array).map(|k| k.iter().filter_map(byte).collect());
        let keys: Vec<u8> = keys.unwrap_or_default();
        match entry.get("function").and_then(byte).and_then(|function| Action::from_codes(function, &keys)) {
            Some(action) => _ = result.insert(name, action),
            None => notes.push(format!("{name} has an action squeak doesn't know, so it keeps its factory one")),
        }
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{Command, Field, Kind, Rule};

    fn device() -> DeviceProfile {
        let level = Field { name: "level".into(), kind: Kind::U8, repeat: 1, rule: Rule::OneOf(vec![0, 1, 2, 3]) };
        let buttons = Field { name: "buttons".into(), kind: Kind::U8, repeat: 5, rule: Rule::Any };
        DeviceProfile {
            name: "toy".into(),
            vendor_id: 0x1234,
            product_id: 0x5678,
            usage_page: 0,
            usage: 0,
            commands: [("polling_rate", level), ("button_mappings", buttons)]
                .map(|(name, field)| (name.to_owned(), Command { report_len: 9, request: vec![field], reply: vec![] }))
                .into(),
            dpi_table: [(100, 1), (200, 3), (2000, 30)].into(),
        }
    }

    const SETTINGS: &str = r#"{
        "button_mappings": {"buttons": [
            {"function": 1, "key_codes": [0,0,0,0]}, {"function": 81, "key_codes": [224,6,0,0]},
            {"function": 113, "key_codes": [1,0,0,0]},
            {"function": 49, "key_codes": [0,0,0,0]}, {"function": 50, "key_codes": [0,0,0,0]}]},
        "batch_resolution": {"num_cpi_levels": 2, "active_level_index": 1, "resolution_1": 3, "resolution_2": 29},
        "exact_accel": {"level": 2}, "exact_aim": {"level": 99}, "angle_snapping": {"level": 3},
        "polling_rate": {"level": 1}, "power_saving_timeout": {"timeout": 300000},
        "lighting_settings": {"brightness": 9, "idle_brightness": 1, "smart_lighting": 0, "idle_timeout": 60000},
        "reactive_lighting": {"enable_custom_reactive": 0, "color": {"r": 1, "g": 2, "b": 3}},
        "toy_z1_color_sequence": {"data": [[255,80,0],[255,80,0]]}, "toy_z2_color_sequence": {"data": [[0,0,9]]}
    }"#;

    #[test]
    fn imports_from_a_database_once() {
        let dir = tempfile::tempdir().unwrap();
        let gg = dir.path().join("SteelSeries/GG/db");
        fs::create_dir_all(&gg).unwrap();
        let db = Connection::open(gg.join(DATABASE)).unwrap();
        db.execute_batch(
            "CREATE TABLE devices (id INTEGER, product_id INTEGER);
             CREATE TABLE configurations
                 (id UUID, device_id INTEGER, name TEXT, settings TEXT, is_deleted INTEGER, user_id INTEGER);
             CREATE TABLE users (id INTEGER, current INTEGER);
             INSERT INTO users VALUES (1, 0), (2, 1);
             CREATE TABLE bindings (config_id UUID, type TEXT, macro_id UUID DEFAULT 0, trigger_data TEXT,
                 transparent_macro_data TEXT DEFAULT '', playback_options_data TEXT DEFAULT '{}',
                 is_passthrough INTEGER DEFAULT 0, os_macro_type TEXT DEFAULT '');
             CREATE TABLE macros (id UUID, name TEXT, events TEXT, user_id INTEGER, is_deleted INTEGER);
             INSERT INTO devices VALUES (7, 0x12345678), (8, 99);
             INSERT INTO macros VALUES
                 ('m', 'Dodge: left', '[{\"type\":2,\"page\":7,\"code\":4,\"extraData\":1},{\"type\":4,\"extraData\":\"30\"},
                     {\"type\":2,\"page\":7,\"code\":4,\"extraData\":0},{\"type\":0,\"code\":1,\"extraData\":1},
                     {\"type\":1,\"code\":0,\"extraData\":255},{\"type\":99,\"extraData\":1}]', 2, 0),
                 ('n', 'deleted', '[]', 2, 1), ('o', 'of another user', '[]', 1, 0);
             INSERT INTO bindings (config_id, type, macro_id, trigger_data, playback_options_data) VALUES
                 ('a', 'macro', 'm', '{\"hidCode\":3,\"page\":1,\"type\":0,\"direction\":0}',
                     '{\"type\":1,\"num_repeat\":\"4\",\"repeat_delay\":20}'),
                 ('a', 'macro', 'n', '{\"hidCode\":1,\"page\":1,\"type\":0,\"direction\":1}', '{}');
             INSERT INTO bindings (config_id, type, trigger_data, os_macro_type, transparent_macro_data) VALUES
                 ('a', 'os_macro', '{\"hidCode\":49,\"page\":1,\"type\":1,\"direction\":1}', 'paste', ''),
                 ('a', 'transparent_macro', '{\"hidCode\":50,\"page\":1,\"type\":1}', '', '{\"hidCode\":205,\"page\":12,\"type\":8}');",
        )
        .unwrap();
        let mut add = db.prepare("INSERT INTO configurations VALUES (?1, ?2, ?3, ?4, ?5, ?6)").unwrap();
        add.execute(("a", 7, "Dune: 2", SETTINGS, 0, 2)).unwrap();
        add.execute(("b", 7, "deleted", SETTINGS, 1, 2)).unwrap();
        add.execute(("c", 8, "other mouse", SETTINGS, 0, 2)).unwrap();
        add.execute(("d", 7, "other user", SETTINGS, 0, 1)).unwrap();

        let store = Store::at(&dir.path().join("squeak"));
        assert!(matches!(import(&store, "toy_dongle", Some(dir.path())), Err(ImportError::NoDevices)));
        let found = find(dir.path()).unwrap();
        let (_copy, db) = open_copy(&found).unwrap();
        let macros = read_macros(&db).unwrap();
        assert_eq!(macros.len(), 1);
        let steps: Vec<String> = macros[0].1.content.steps.iter().map(|&s| s.into()).collect();
        assert_eq!(
            steps,
            ["press a", "wait 30", "release a", "press left_click", "scroll down", "release left_click"],
            "and nothing stays pressed"
        );
        assert!(macros[0].1.notes[0].starts_with("1 steps"));
        let profiles = read(&db, &[device()], &macros).unwrap();
        assert_eq!(profiles.len(), 1);
        let Imported { name, config, notes } = &profiles[0];
        assert_eq!(name, "Dune: 2");
        assert_eq!(config.dpi, Some(Dpi { levels: vec![200, 2000], active: 2 }));
        assert_eq!((config.polling_hz, config.sleep_minutes), (Some(500), Some(5)));
        assert_eq!(config.tracking, Some(Tracking { acceleration: 2, deceleration: 10, angle_snapping: 3 }));
        let lighting = config.lighting.as_ref().unwrap();
        assert_eq!(lighting.colors, Some(Colors::Zones(vec![Color([255, 80, 0]), Color([0, 0, 9])])));
        assert_eq!(lighting.reactive, Some(Reactive::Off(Off::Off)));
        assert_eq!(lighting.power.as_ref().unwrap().idle_seconds, 60);
        let buttons = config.buttons.as_ref().unwrap();
        assert_eq!(buttons["button2"].as_str(), "ctrl+c");
        assert!(!buttons.contains_key("button3"));
        assert_eq!(notes.len(), 2, "{notes:?}");
        assert!(notes[1].contains("missing"));
        let bound = config.macros.as_ref().unwrap();
        let dodge =
            Binding { play: Play::Repeat, times: 4, pause: 20, on_release: true, ..Binding::new("Dodge: left") };
        assert_eq!((bound.len(), &bound["button3"]), (1, &dodge));
        assert_eq!((buttons["scroll_up"].as_str(), buttons["scroll_down"].as_str()), ("ctrl+v", "play_pause"));

        let devices = dir.path().join("squeak/devices");
        fs::create_dir_all(&devices).unwrap();
        fs::write(devices.join("toy.json"), serde_json::to_vec(&device()).unwrap()).unwrap();
        // A definition for the other mouse must not bring in its profiles.
        let other = DeviceProfile { name: "other".into(), vendor_id: 0, product_id: 99, ..device() };
        fs::write(devices.join("other.json"), serde_json::to_vec(&other).unwrap()).unwrap();
        for _ in 0..2 {
            assert_eq!(import(&store, "toy_dongle", Some(dir.path())).unwrap().profiles[0].name, "Dune- 2");
            assert_eq!(store.profiles().unwrap(), ["Dune- 2"]);
            assert_eq!(store.macros().unwrap(), ["Dodge- left"]);
            let saved = store.load("Dune- 2").unwrap();
            assert!(saved.tracking.is_some());
            assert_eq!(saved.macros.unwrap()["button3"].name, "Dodge- left");
            // As saved by a version without tracking settings and macros.
            store.save("Dune- 2", &Config { tracking: None, macros: None, ..profiles[0].config.clone() }).unwrap();
        }
    }

    #[test]
    fn bindings_find_their_button() {
        let button = |kind, code| bound_button(&serde_json::json!({"type": kind, "hidCode": code}), 9);
        assert_eq!([button(0, 1), button(0, 8), button(13, 1)], [Some(0), Some(7), Some(8)]);
        assert_eq!([button(1, 49), button(1, 50)], [Some(9), Some(10)]);
        assert_eq!([button(0, 0), button(0, 9), button(13, 2), button(13, 0), button(2, 4)], [None; 5]);
    }

    #[test]
    fn buttons_of_another_mouse_are_not_mistaken_for_the_wheel() {
        let mut settings: Json = serde_json::from_str(SETTINGS).unwrap();
        settings["button_mappings"]["buttons"].as_array_mut().unwrap().pop();
        let (config, notes) = convert(&settings, &device());
        assert_eq!(config.buttons, Config::factory().buttons);
        assert!(notes[0].contains("don't fit"), "{notes:?}");
    }

    #[test]
    fn odd_settings_do_not_panic() {
        for text in
            ["null", "{}", "[]", r#"{"button_mappings":{"buttons":[]},"batch_resolution":{"num_cpi_levels":0}}"#]
        {
            let (config, _) = convert(&serde_json::from_str(text).unwrap(), &device());
            assert_eq!(config, Config::factory(), "{text}");
        }
    }
}
