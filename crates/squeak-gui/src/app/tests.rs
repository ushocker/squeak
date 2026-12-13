//! Drives the real window without a display.

use eframe::egui::{Key, Modifiers};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use squeak_core::config::Colors;

use super::*;

fn toy_device() -> DeviceProfile {
    use squeak_core::layout::{Command, Field, Kind, Rule};
    let buttons = Field { name: "buttons".into(), kind: Kind::U8, repeat: 11, rule: Rule::Any };
    let levels = (1..=5).map(|i| Field { name: format!("resolution_{i}"), kind: Kind::U8, repeat: 1, rule: Rule::Any });
    let polling = Field { name: "level".into(), kind: Kind::U8, repeat: 1, rule: Rule::OneOf(vec![0, 1, 2, 3]) };
    let zone = Field { name: "zones".into(), kind: Kind::Struct(vec![]), repeat: 3, rule: Rule::Any };
    let command = |request| Command { report_len: 65, request, reply: vec![] };
    DeviceProfile {
        name: "toy".into(),
        vendor_id: 1,
        product_id: 2,
        usage_page: 3,
        usage: 4,
        commands: [
            ("button_mappings".to_owned(), command(vec![buttons])),
            ("batch_resolution".to_owned(), command(levels.collect())),
            ("polling_rate".to_owned(), command(vec![polling])),
            ("direct_write".to_owned(), command(vec![zone])),
        ]
        .into(),
        dpi_table: (1..=180).map(|n| (n * 100, n)).collect(),
    }
}

/// Pictures can be taken larger, to check details.
fn scale() -> f32 {
    std::env::var("SQUEAK_SCALE").ok().and_then(|s| s.parse().ok()).unwrap_or(1.0)
}

fn window(profiles: &[&str]) -> (tempfile::TempDir, Harness<'static, App>) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::at(dir.path());
    for name in profiles {
        store.save(name, &Config::factory()).unwrap();
    }
    if let Some(first) = profiles.first() {
        store.set_active(first).unwrap();
    }
    std::fs::create_dir_all(dir.path().join("devices")).unwrap();
    std::fs::write(dir.path().join("devices/toy.json"), serde_json::to_vec(&toy_device()).unwrap()).unwrap();
    let app = App::new(store, None);
    let builder =
        Harness::builder().with_size([1180.0, 720.0]).with_pixels_per_point(scale()).with_context_setup(style);
    (dir, builder.build_ui_state(|ui, app: &mut App| app.show(ui), app))
}

fn click(harness: &mut Harness<App>, label: &str) {
    harness.get_by_label(label).click();
    harness.run();
}

#[test]
fn binds_a_recorded_key_and_saves() {
    let (_dir, mut window) = window(&["Dune"]);
    click(&mut window, "B9");
    click(&mut window, "Record");
    window.key_press_modifiers(Modifiers::CTRL, Key::T);
    window.run();
    click(&mut window, "OK");
    let action = |config: &Config| config.buttons.as_ref().unwrap()["button9"].as_str().to_owned();
    assert_eq!(action(&window.state().draft), "ctrl+t");
    assert!(window.state().unsaved());
    click(&mut window, "Save");
    assert!(!window.state().unsaved());
    assert_eq!(action(&window.state().store.load("Dune").unwrap()), "ctrl+t");
}

#[test]
fn refuses_to_save_without_a_left_click() {
    let (_dir, mut window) = window(&["Dune"]);
    click(&mut window, "B1");
    click(&mut window, "Disabled");
    click(&mut window, "Save");
    assert!(window.state().unsaved());
    assert!(window.state().message.as_ref().unwrap().1);
    click(&mut window, "Revert");
    assert!(!window.state().unsaved());
}

#[test]
fn asks_before_dropping_changes() {
    let (_dir, mut window) = window(&["Dune", "Tarkov"]);
    click(&mut window, "500 Hz");
    click(&mut window, "Tarkov");
    assert_eq!(window.state().current.as_deref(), Some("Dune"));
    click(&mut window, "Cancel");
    assert!(window.state().unsaved());
    click(&mut window, "Tarkov");
    click(&mut window, "Discard");
    assert_eq!(window.state().current.as_deref(), Some("Tarkov"));
    assert_eq!(window.state().store.active().as_deref(), Some("Tarkov"));
    assert_eq!(window.state().store.load("Dune").unwrap().polling_hz, Some(1000));
}

#[test]
fn colours_only_the_selected_zone() {
    let (_dir, mut window) = window(&["Dune"]);
    click(&mut window, "Lighting");
    window.state_mut().draft.lighting.as_mut().unwrap().colors =
        Some(Colors::Zones(vec![squeak_core::config::Color([1, 2, 3])]));
    window.run();
    click(&mut window, "Middle");
    assert_eq!(window.state().zones, [false, true, false]);
    click(&mut window, "Use #00ff00");
    let color = squeak_core::config::Color;
    let expected = Colors::Zones(vec![color([1, 2, 3]), color([0, 255, 0]), color([1, 2, 3])]);
    assert_eq!(window.state().draft.lighting.as_ref().unwrap().colors, Some(expected));
}

#[test]
fn starts_empty_and_creates_a_profile() {
    let (_dir, mut window) = window(&[]);
    assert!(window.state().current.is_none());
    click(&mut window, "+ New profile");
    assert_eq!(window.state().current.as_deref(), Some("New profile"));
}

#[test]
fn search_narrows_the_list_until_a_profile_is_clicked() {
    let (_dir, mut window) = window(&["Apex", "Dune active", "Path of exile"]);
    window.get_by_role(egui::accesskit::Role::TextInput).focus();
    window.run();
    window.get_by_role(egui::accesskit::Role::TextInput).type_text("DUNE");
    window.run();
    assert!(window.query_by_label("Path of exile").is_none());
    click(&mut window, "Dune active");
    assert_eq!(window.state().current.as_deref(), Some("Dune active"));
    assert!(window.state().search.is_empty());
    assert!(window.query_by_label("Path of exile").is_some());
}

#[test]
fn installs_the_driver_only_when_asked() {
    let (dir, mut window) = window(&["Dune"]);
    window.state_mut().gg_path.clear();
    window.state_mut().driver = Driver::Missing;
    window.run();
    assert!(window.query_by_label("Install driver").is_none(), "there is nothing to install from");

    std::fs::create_dir(dir.path().join("driver")).unwrap();
    for name in driver::FILES {
        std::fs::write(dir.path().join("driver").join(name), "").unwrap();
    }
    window.run();
    assert_eq!(window.state().driver, Driver::Missing);
    if cfg!(windows) {
        return; // The rest would really ask to install it.
    }
    window.get_by_label("Install driver").click();
    while window.state().driver != Driver::Missing || window.state().message.is_none() {
        window.step();
    }
    assert!(window.state().message.as_ref().unwrap().1);
}

#[test]
fn removing_levels_keeps_a_valid_start() {
    let (_dir, mut window) = window(&["Dune"]);
    window.state_mut().draft.dpi.as_mut().unwrap().active = 5;
    window.state_mut().level = 4;
    window.run();
    for left in (1..5).rev() {
        click(&mut window, "Remove");
        let dpi = window.state().draft.dpi.clone().unwrap();
        assert_eq!((dpi.levels.len(), dpi.active as usize), (left, left));
    }
}

#[test]
fn records_a_macro_and_binds_it() {
    use squeak_core::macros::Play;
    let (_dir, mut window) = window(&["Dune"]);
    click(&mut window, "Macros");
    click(&mut window, "+ New macro");
    click(&mut window, "No delays");
    // Recording repaints all the time, so the window never settles.
    window.get_by_label("Record").click();
    window.run_steps(3);
    window.key_press_modifiers(Modifiers::CTRL, Key::T);
    window.run_steps(3);
    // These would otherwise move around the window, or close the recorder.
    for key in [Key::Tab, Key::Space, Key::Escape] {
        window.key_press(key);
        window.run_steps(3);
    }
    window.get_by_label("Stop").click();
    window.run_steps(3);
    assert!(window.state().macros.recording.is_none());
    let steps = |window: &Harness<App>| {
        let content = window.state().store.load_macro("New macro").unwrap();
        content.steps.into_iter().map(String::from).collect::<Vec<_>>()
    };
    let recorded = [
        "press t",
        "release t",
        "press tab",
        "release tab",
        "press space",
        "release space",
        "press escape",
        "release escape",
    ];
    assert_eq!(steps(&window), recorded);

    click(&mut window, "3. Press Tab");
    window.key_press(Key::Delete);
    window.run();
    assert_eq!(steps(&window).len(), 6, "the release goes too, and profiles are left alone");
    assert!(window.state().prompt.is_none());
    click(&mut window, "Undo");
    assert_eq!(steps(&window), recorded);

    click(&mut window, "Settings");
    click(&mut window, "B9");
    window.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Macro").click();
    window.run();
    click(&mut window, "New macro");
    click(&mut window, "While held");
    click(&mut window, "OK");
    let bound = window.state().draft.macros.as_ref().unwrap()["button9"].clone();
    assert_eq!((bound.name.as_str(), bound.play), ("New macro", Play::WhileHeld));
    assert!(window.query_by_label("Macro: New macro").is_some());
    click(&mut window, "Save");
    assert_eq!(window.state().store.load("Dune").unwrap().macros.unwrap()["button9"], bound);

    // Picking an ordinary action takes the macro off again.
    click(&mut window, "B9");
    click(&mut window, "Mute");
    assert!(window.state().draft.macros.as_ref().unwrap().is_empty());
    assert_eq!(window.state().draft.buttons.as_ref().unwrap()["button9"].as_str(), "mute");
}

#[test]
fn records_shortcuts_and_clicks_with_their_delays() {
    let (_dir, mut window) = window(&["Dune"]);
    click(&mut window, "Macros");
    click(&mut window, "+ New macro");
    click(&mut window, "Record mouse clicks and scrolling");
    window.get_by_label("Record").click();
    window.run_steps(3);
    let key = |key, pressed| egui::Event::Key {
        key,
        physical_key: Some(key),
        pressed,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    let at = window.get_by_label("Press keys, click or scroll. Clicking Stop isn't recorded.").rect().center();
    let button = egui::PointerButton::Primary;
    let click = |pressed| egui::Event::PointerButton { pos: at, button, pressed, modifiers: Modifiers::NONE };
    let events = [
        key(Key::ControlLeft, true),
        egui::Event::Copy,
        key(Key::C, false),
        key(Key::V, false),
        key(Key::ControlLeft, false),
        click(true),
        click(false),
        key(Key::W, true),
    ];
    for event in events {
        window.event(event);
        window.step();
    }
    window.get_by_label("Stop").click();
    window.run_steps(3);
    let all: Vec<String> =
        window.state().store.load_macro("New macro").unwrap().steps.into_iter().map(String::from).collect();
    let (waits, others): (Vec<&String>, Vec<&String>) = all.iter().partition(|s| s.starts_with("wait"));
    let expected = [
        "press ctrl",
        "press c",
        "release c",
        "press v",
        "release v",
        "release ctrl",
        "press left_click",
        "release left_click",
        "press w",
        "release w",
    ];
    assert_eq!(others, expected, "a key that is still down is released");
    assert!(waits.len() >= 7, "{all:?}");
}

#[test]
fn renames_and_deletes_macros_in_use() {
    let (_dir, mut window) = window(&["Dune"]);
    let store = window.state().store.clone();
    store.save_macro("Dodge", &macros::Macro::default()).unwrap();
    let bound = [("button9".to_owned(), macros::Binding::new("Dodge"))].into();
    store.save("Dune", &Config { macros: Some(bound), ..Config::factory() }).unwrap();
    window.state_mut().refresh();
    window.state_mut().load("Dune");
    click(&mut window, "Macros");
    click(&mut window, "Dodge");
    window.state_mut().prompt = Some(Prompt::RenameMacro { from: "Dodge".into(), to: "Roll".into() });
    window.run();
    window.get_all_by_label("Rename").last().unwrap().click();
    window.run();
    assert!(!window.state().unsaved());
    assert_eq!(window.state().draft.macros.as_ref().unwrap()["button9"].name, "Roll");
    click(&mut window, "Delete");
    window.get_all_by_label("Delete").last().unwrap().click();
    window.run();
    assert!(store.macros().unwrap().is_empty());
    click(&mut window, "Settings");
    assert!(window.query_by_label("Missing macro: Roll").is_some());
}

#[test]
fn exports_and_imports_picked_files() {
    let (dir, mut window) = window(&["Dune", "Apex"]);
    let file = dir.path().join("out.toml");
    let pick = |window: &mut Harness<App>, purpose, path| {
        let (sender, picked) = channel();
        sender.send(path).unwrap();
        window.state_mut().picking = Some((purpose, picked));
        window.run();
        assert!(window.state().picking.is_none());
    };
    click(&mut window, "500 Hz");
    pick(&mut window, Transfer::Export, Some(file.clone()));
    let text = "Exported 2 profiles and 0 macros, without your unsaved changes";
    assert_eq!(window.state().message, Some((text.into(), false)));
    window.state_mut().delete(&["Apex".into()]);
    pick(&mut window, Transfer::Import, Some(file));
    assert_eq!(window.state().profiles, ["Apex", "Dune"]);
    assert!(window.state().unsaved(), "the open profile is left alone");

    window.state_mut().message = None;
    pick(&mut window, Transfer::Import, None);
    assert!(window.state().message.is_none(), "cancelling does nothing");
    pick(&mut window, Transfer::Import, Some(dir.path().join("missing.toml")));
    assert!(window.state().message.as_ref().unwrap().1);
}

#[test]
fn says_when_gg_is_running() {
    let (_dir, mut window) = window(&["Dune"]);
    let problem = Some("the mouse did not answer".to_owned());
    *window.state().status.lock().unwrap() = Status { gg_running: true, problem, ..Status::default() };
    window.run();
    assert!(window.query_by_label(gg::RUNNING).is_some());
}

/// Not a check: saves pictures of the window to look at.
#[test]
#[ignore = "needs a graphics adapter; set SQUEAK_SHOTS to a folder"]
fn pictures() {
    let folder = PathBuf::from(std::env::var_os("SQUEAK_SHOTS").expect("SQUEAK_SHOTS is set"));
    let (_dir, mut window) = window(&["Apex", "Default", "Dune active", "Path of exile"]);
    let shot = |window: &mut Harness<App>, name: &str| {
        window.run();
        window.render().unwrap().save(folder.join(format!("{name}.png"))).unwrap();
    };
    window.state_mut().starts_with_system = Some(true);
    shot(&mut window, "settings");
    click_with(&mut window, Modifiers::COMMAND, "Default");
    click_with(&mut window, Modifiers::COMMAND, "Path of exile");
    click(&mut window, "Delete 3 profiles");
    shot(&mut window, "delete");
    click(&mut window, "Cancel");
    window.state_mut().driver = Driver::Missing;
    window.state_mut().message = Some((
        "Imported 24 profiles and 11 macros from GG; 3 use something squeak doesn't have, such as animated colours"
            .into(),
        false,
    ));
    shot(&mut window, "driver-missing");
    window.state_mut().message = None;
    window.state_mut().driver = Driver::Installed;
    window.state_mut().draft.tracking = Some(squeak_core::config::Tracking { acceleration: 3, ..Default::default() });
    window.state_mut().search = "de".into();
    shot(&mut window, "driver-installed");
    window.state_mut().search.clear();
    click(&mut window, "B7");
    shot(&mut window, "binding");
    click(&mut window, "Cancel");
    click(&mut window, "Macros");
    click(&mut window, "+ New macro");
    let steps = ["press ctrl", "press c", "wait 35", "release c", "release ctrl", "wait 120", "press left_click"];
    window.state_mut().macros.content.steps = steps.map(|s| macros::Step::try_from(s.to_owned()).unwrap()).into();
    window.run();
    click(&mut window, "3. Wait 35 ms");
    shot(&mut window, "macros");
    click(&mut window, "Settings");
    click(&mut window, "B7");
    window.state_mut().binding.as_mut().unwrap().play =
        Some(macros::Binding { play: macros::Play::Repeat, ..macros::Binding::new("New macro") });
    shot(&mut window, "binding-macro");
    click(&mut window, "Cancel");
    window.state().status.lock().unwrap().gg_running = true;
    click(&mut window, "Lighting");
    let color = squeak_core::config::Color;
    window.state_mut().draft.lighting.as_mut().unwrap().colors =
        Some(Colors::Zones(vec![color([255, 0, 0]), color([0, 255, 0]), color([0, 0, 255])]));
    shot(&mut window, "lighting");
    window.state_mut().devices.clear();
    shot(&mut window, "welcome");
}

#[test]
fn showing_unusual_values_does_not_change_them() {
    let (_dir, mut window) = window(&["Dune"]);
    let app = window.state_mut();
    app.saved.sleep_minutes = Some(7);
    app.saved.lighting.as_mut().unwrap().power.as_mut().unwrap().idle_seconds = 1195;
    app.draft = app.saved.clone();
    window.run();
    click(&mut window, "Lighting");
    assert!(!window.state().unsaved());
}

fn click_with(harness: &mut Harness<App>, modifiers: Modifiers, label: &str) {
    harness.get_by_label(label).click_modifiers(modifiers);
    harness.run();
}

#[test]
fn deletes_several_profiles_after_asking() {
    let (_dir, mut window) = window(&["A1", "A2", "A3", "A4", "A5", "A6"]);
    click(&mut window, "A2");
    click_with(&mut window, Modifiers::SHIFT, "A4");
    click_with(&mut window, Modifiers::COMMAND, "A3");
    click_with(&mut window, Modifiers::COMMAND, "A6");
    assert_eq!(window.state().current.as_deref(), Some("A2"), "selecting more doesn't open them");
    let left = |window: &Harness<App>| window.state().store.profiles().unwrap();

    window.key_press(Key::Delete);
    window.run();
    assert!(window.query_by_label("Delete 3 profiles?").is_some());
    assert_eq!(left(&window).len(), 6);
    click(&mut window, "Cancel");
    assert_eq!(left(&window).len(), 6);

    click(&mut window, "Delete 3 profiles");
    click(&mut window, "Delete");
    assert_eq!(left(&window), ["A1", "A3", "A5"]);
    assert!(window.state().current.is_none() && window.state().selected.is_empty());
}

#[test]
fn the_delete_key_leaves_profiles_alone_while_typing_or_hidden() {
    let (_dir, mut window) = window(&["Apex", "Dune"]);
    window.get_by_role(egui::accesskit::Role::TextInput).focus();
    window.run();
    window.get_by_role(egui::accesskit::Role::TextInput).type_text("Dune");
    window.run();
    window.key_press(Key::Delete);
    window.run();
    assert!(window.state().prompt.is_none());
    // Apex is open and selected, but the search hides it.
    window.get_by_label("Delete profile").click();
    window.run();
    assert!(window.state().prompt.is_none());
}

#[test]
fn the_list_scrolls_to_a_profile_found_by_searching() {
    let names: Vec<String> = (10..70).map(|n| format!("Game {n}")).collect();
    let (_dir, mut window) = window(&names.iter().map(String::as_str).collect::<Vec<_>>());
    window.state_mut().search = "62".into();
    window.run();
    click(&mut window, "Game 62");
    window.run();
    assert!(window.state().search.is_empty());
    let row = window.get_by_label("Game 62").rect();
    assert!(row.top() > 60.0 && row.bottom() < 600.0, "{row:?}");
}
