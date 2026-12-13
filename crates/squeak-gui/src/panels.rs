//! The editor: buttons, sensitivity, power and lighting.

use std::collections::BTreeMap;

use eframe::egui::{self, Button, Color32, ComboBox, DragValue, Event, Key, RichText, ScrollArea, Slider, Ui};
use squeak_core::config::{Color, Colors, Dpi, Effect, Lighting, LightingPower, Off, Reactive};
use squeak_core::keys::{Action, MEDIA_KEYS, SIMPLE};
use squeak_core::macros::{self, Play};
use squeak_core::mouse::{self, MAX_IDLE_SECONDS, MAX_SLEEP_MINUTES, MAX_TRACKING, POLLING_HZ};

use crate::app::{App, Binding, Driver, Tab, WARNING};
use crate::mouse_view::{self, Overlay};

const MAX_LEVELS: usize = 5;
const SIDE_WIDTH: f32 = 270.0;
const DEFAULT_COLOR: Color = Color([255, 80, 0]);

impl App {
    pub fn editor(&mut self, ui: &mut Ui) {
        let left = egui::Panel::left("left").resizable(false).exact_size(SIDE_WIDTH).show_separator_line(false);
        let right =
            egui::Panel::right("right").resizable(false).exact_size(SIDE_WIDTH + 30.0).show_separator_line(false);
        left.show(ui, |ui| {
            ScrollArea::vertical().show(ui, |ui| match self.tab {
                Tab::Settings => self.buttons(ui),
                Tab::Lighting => self.colors(ui),
                Tab::Macros => self.macro_list(ui),
            })
        });
        right.show(ui, |ui| {
            ScrollArea::vertical().show(ui, |ui| match self.tab {
                Tab::Settings => {
                    self.sensitivity(ui);
                    self.tracking(ui);
                    self.power(ui);
                }
                Tab::Lighting => self.light_options(ui),
                Tab::Macros => self.macro_options(ui),
            })
        });
        ui.vertical_centered(|ui| {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let size = egui::vec2(110.0, 32.0);
                ui.add_space(((ui.available_width() - 3.0 * size.x) / 2.0 - ui.spacing().item_spacing.x).max(0.0));
                for (tab, name) in [(Tab::Settings, "Settings"), (Tab::Lighting, "Lighting"), (Tab::Macros, "Macros")] {
                    if ui.add_sized(size, Button::selectable(self.tab == tab, name).frame_when_inactive(true)).clicked()
                    {
                        self.tab = tab;
                    }
                }
            });
            ui.add_space(8.0);
            if self.tab == Tab::Macros {
                self.macro_steps(ui);
            } else {
                self.picture(ui);
            }
        });
    }

    fn button_names(&self) -> Vec<String> {
        self.device().map(mouse::button_names).unwrap_or_default()
    }

    fn action(&self, button: &str) -> Action {
        let chosen = self.draft.buttons.as_ref().and_then(|b| b.get(button));
        chosen.cloned().unwrap_or_else(|| factory_action(button))
    }

    fn edit_button(&mut self, button: String) {
        let text = self.action(&button).as_str().to_owned();
        let play = self.draft.macros.as_ref().and_then(|m| m.get(&button)).cloned();
        self.binding = Some(Binding { button, text, play, listening: false });
    }

    fn picture(&mut self, ui: &mut Ui) {
        let lights = match self.lighting().colors.as_ref() {
            Some(Colors::Zones(colors)) if !colors.is_empty() => [0, 1, 2].map(|i| color32(colors[i % colors.len()])),
            _ => [Color32::from_rgb(230, 60, 60), Color32::from_rgb(60, 210, 90), Color32::from_rgb(70, 100, 240)],
        };
        match self.tab {
            Tab::Settings => {
                // The labels are placed for a nine-button Aerox 5.
                if self.button_names().len() != 11 {
                    return;
                }
                let editing =
                    self.binding.as_ref().and_then(|b| b.button.strip_prefix("button")?.parse::<usize>().ok());
                let overlay = Overlay::Buttons { selected: editing.map(|n| n - 1) };
                if let Some(i) = mouse_view::show(ui, lights, &overlay) {
                    self.edit_button(format!("button{}", i + 1));
                }
            }
            Tab::Lighting => {
                if let Some(i) = mouse_view::show(ui, lights, &Overlay::Zones(&self.zones)) {
                    if ui.input(|input| input.modifiers.command) {
                        self.zones[i] = !self.zones[i];
                    } else {
                        self.zones = [0, 1, 2].map(|zone| zone == i);
                    }
                }
                ui.weak("Ctrl+click to select more than one zone");
            }
            Tab::Macros => {}
        }
    }

    fn buttons(&mut self, ui: &mut Ui) {
        section(ui, "Buttons");
        for button in self.button_names() {
            ui.horizontal(|ui| {
                let left = egui::Layout::left_to_right(egui::Align::Center);
                ui.allocate_ui_with_layout(egui::vec2(86.0, 24.0), left, |ui| {
                    ui.set_min_width(86.0);
                    ui.label(pretty(&button));
                });
                let text = match self.draft.macros.as_ref().and_then(|m| m.get(&button)) {
                    Some(play) if self.macros.names.contains(&play.name) => format!("Macro: {}", play.name).into(),
                    Some(play) => RichText::new(format!("Missing macro: {}", play.name)).color(WARNING),
                    None => describe(&self.action(&button)).into(),
                };
                let label = Button::new(text).truncate();
                if ui.add_sized([ui.available_width() - 8.0, 24.0], label).clicked() {
                    self.edit_button(button.clone());
                }
            });
        }
        ui.add_space(8.0);
        if ui.button("Reset all buttons").clicked() {
            self.draft.buttons = Some(BTreeMap::new());
            self.draft.macros = Some(BTreeMap::new());
        }
    }

    pub fn binding_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut binding) = self.binding.take() else { return };
        if binding.listening
            && let Some(keys) = ctx.input_mut(|input| pressed_keys(&mut input.events))
        {
            binding.text = keys;
            binding.play = None;
            binding.listening = false;
        }
        let mut close = false;
        let mut accept = false;
        let mut simple = false;
        let modal = egui::Modal::new(egui::Id::unique("binding")).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.heading(pretty(&binding.button));
            ui.add_space(8.0);
            ui.label("Mouse");
            simple |= choices(ui, SIMPLE, &mut binding.text);
            ui.add_space(4.0);
            ui.label("Media");
            simple |= choices(ui, MEDIA_KEYS, &mut binding.text);
            ui.add_space(4.0);
            let label = ui.label("Keyboard, up to 4 keys");
            ui.horizontal(|ui| {
                let field =
                    egui::TextEdit::singleline(&mut binding.text).desired_width(180.0).hint_text("ctrl+shift+t");
                let response = ui.add_enabled(!binding.listening, field).labelled_by(label.id);
                if response.changed() {
                    binding.play = None;
                }
                accept |= response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                let listen = if binding.listening { "Press a key..." } else { "Record" };
                if ui.button(listen).clicked() {
                    binding.listening = !binding.listening;
                }
            });
            let action = Action::try_from(binding.text.clone());
            if let Err(problem) = &action {
                ui.colored_label(WARNING, problem);
            }
            ui.add_space(4.0);
            macro_choice(ui, &self.macros.names, &mut binding.play);
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                accept |= ui.add_enabled(action.is_ok() || binding.play.is_some(), Button::new("OK")).clicked();
                close |= ui.button("Cancel").clicked();
            });
        });
        if simple {
            binding.play = None;
            accept = true;
        }
        let chosen = self.draft.macros.get_or_insert_default();
        if accept && let Some(play) = binding.play.clone() {
            chosen.insert(binding.button.clone(), play);
            close = true;
        } else if accept && let Ok(action) = Action::try_from(binding.text.clone()) {
            chosen.remove(&binding.button);
            self.draft.buttons.get_or_insert_default().insert(binding.button.clone(), action);
            close = true;
        }
        if !close && (binding.listening || !modal.should_close()) {
            self.binding = Some(binding);
        }
    }

    fn sensitivity(&mut self, ui: &mut Ui) {
        section(ui, "Sensitivity");
        let (low, high) = match self.device().map(|d| &d.dpi_table) {
            Some(table) if !table.is_empty() => (*table.keys().next().unwrap(), *table.keys().last().unwrap()),
            _ => (100, 18000),
        };
        let dpi = self.draft.dpi.get_or_insert(Dpi { levels: vec![800], active: 1 });
        self.level = self.level.min(dpi.levels.len().saturating_sub(1));
        ui.horizontal_wrapped(|ui| {
            for (i, level) in dpi.levels.iter().enumerate() {
                let tab = Button::selectable(i == self.level, format!("{level}")).frame_when_inactive(true);
                if ui.add(tab).on_hover_text(format!("Level {}", i + 1)).clicked() {
                    self.level = i;
                }
            }
            if dpi.levels.len() < MAX_LEVELS && ui.button("+").on_hover_text("Add a level").clicked() {
                dpi.levels.push(*dpi.levels.last().unwrap_or(&800));
                self.level = dpi.levels.len() - 1;
            }
        });
        if let Some(level) = dpi.levels.get_mut(self.level) {
            slider(
                ui,
                &format!("This level, {low} to {high} DPI"),
                Slider::new(level, low..=high).step_by(100.0).logarithmic(true).suffix(" DPI"),
            );
        }
        ui.horizontal(|ui| {
            let mut starts = dpi.active as usize == self.level + 1;
            if ui.checkbox(&mut starts, "Start on this level").clicked() {
                dpi.active = self.level as u32 + 1;
            }
            if ui.add_enabled(dpi.levels.len() > 1, Button::new("Remove")).clicked() {
                dpi.levels.remove(self.level);
                if dpi.active as usize > self.level + 1 || dpi.active as usize > dpi.levels.len() {
                    dpi.active -= 1;
                }
            }
        });

        section(ui, "Polling rate");
        let chosen = self.draft.polling_hz.get_or_insert(POLLING_HZ[0]);
        ui.horizontal(|ui| {
            for hz in POLLING_HZ.into_iter().rev() {
                ui.selectable_value(chosen, hz, format!("{hz} Hz"));
            }
        });
    }

    fn tracking(&mut self, ui: &mut Ui) {
        section(ui, "Acceleration");
        match self.driver {
            Driver::Unavailable => {
                ui.weak("Acceleration and angle snapping only work on Windows, with SteelSeries' driver.");
                return;
            }
            Driver::Checking => {
                ui.weak("Looking for SteelSeries' driver...");
                return;
            }
            Driver::Installing => {
                ui.weak("Installing. Windows asks for permission first.");
                return;
            }
            Driver::Missing => {
                ui.label("Acceleration and angle snapping need SteelSeries' mouse driver, which isn't installed.");
                if self.driver_source() {
                    let install = ui.button("Install driver");
                    let hint = "Takes the driver from your copy of GG. Windows will ask for permission, and the mouse may stop for a moment.";
                    if install.on_hover_text(hint).clicked() {
                        self.install_driver(&ui.ctx().clone());
                    }
                } else {
                    ui.label("Drop the GG installer onto this window to get it.");
                }
                return;
            }
            Driver::Installed => {}
        }
        let tracking = self.draft.tracking.get_or_insert_default();
        for (name, level) in [
            ("Speed up fast movements", &mut tracking.acceleration),
            ("Slow down slow movements", &mut tracking.deceleration),
            ("Angle snapping", &mut tracking.angle_snapping),
        ] {
            let off = |n: f64, _: std::ops::RangeInclusive<usize>| if n == 0.0 { "off".into() } else { n.to_string() };
            slider(ui, name, Slider::new(level, 0..=MAX_TRACKING).custom_formatter(off));
        }
        if let Some(problem) = self.tracking_problem() {
            ui.colored_label(WARNING, problem);
        }
    }

    fn power(&mut self, ui: &mut Ui) {
        section(ui, "Battery");
        let minutes = self.draft.sleep_minutes.get_or_insert(5);
        let sleep = Slider::new(minutes, 0..=MAX_SLEEP_MINUTES).custom_formatter(|n, _| or_never(n, "min"));
        slider(ui, "Sleep after", sleep);
        let saving = self.draft.sensor_power_saving.get_or_insert(false);
        ui.checkbox(saving, "Sensor power saving").on_hover_text("Longer battery life, slightly less precise tracking");
        self.dimming(ui);
    }

    fn lighting(&self) -> Lighting {
        self.draft.lighting.clone().unwrap_or_default()
    }

    fn lighting_mut(&mut self) -> &mut Lighting {
        self.draft.lighting.get_or_insert_default()
    }

    fn dimming(&mut self, ui: &mut Ui) {
        let power = self.lighting_mut().power.get_or_insert_with(LightingPower::default);
        let seconds = Slider::new(&mut power.idle_seconds, 0..=MAX_IDLE_SECONDS).step_by(10.0).logarithmic(true);
        let seconds = seconds.smallest_positive(10.0).custom_formatter(|n, _| or_never(n, "s"));
        slider(ui, "Dim the lights after", seconds);
        ui.checkbox(&mut power.off_while_moving, "Lights off while moving");
    }

    fn colors(&mut self, ui: &mut Ui) {
        section(ui, "Colours");
        let selected = self.zones;
        let colors = self.lighting_mut().colors.get_or_insert(Colors::Effect(Effect::Rainbow));
        let mut steady = matches!(colors, Colors::Zones(_));
        ComboBox::from_label("Effect").selected_text(if steady { "Steady" } else { "Rainbow" }).show_ui(ui, |ui| {
            ui.selectable_value(&mut steady, true, "Steady");
            ui.selectable_value(&mut steady, false, "Rainbow");
        });
        match (steady, &mut *colors) {
            (true, Colors::Effect(_)) => *colors = Colors::Zones(vec![DEFAULT_COLOR; 3]),
            (false, Colors::Zones(_)) => *colors = Colors::Effect(Effect::Rainbow),
            _ => {}
        }
        let Colors::Zones(zones) = colors else {
            ui.weak("Uses the effect built into the mouse.");
            return;
        };
        // A single colour means every zone.
        let all = zones.first().copied().unwrap_or(DEFAULT_COLOR);
        zones.resize(3, all);
        let Some(first) = selected.iter().position(|&on| on) else {
            ui.weak("Select a zone on the mouse.");
            return;
        };
        let mut rgb = zones[first].0;
        ui.add_space(4.0);
        if picker(ui, &mut rgb) {
            for (zone, _) in zones.iter_mut().zip(selected).filter(|(_, on)| *on) {
                *zone = Color(rgb);
            }
        }
    }

    fn light_options(&mut self, ui: &mut Ui) {
        section(ui, "Brightness");
        let power = self.lighting_mut().power.get_or_insert_with(LightingPower::default);
        slider(ui, "In use", Slider::new(&mut power.brightness, 0..=15));
        slider(ui, "Dimmed", Slider::new(&mut power.idle_brightness, 0..=15));
        self.dimming(ui);

        section(ui, "Click lighting");
        let reactive = self.lighting_mut().reactive.get_or_insert(Reactive::Off(Off::Off));
        let mut on = matches!(reactive, Reactive::Color(_));
        if ui.checkbox(&mut on, "Flash when a button is pressed").changed() {
            *reactive = if on { Reactive::Color(Color([255; 3])) } else { Reactive::Off(Off::Off) };
        }
        if let Reactive::Color(color) = reactive {
            ui.color_edit_button_srgb(&mut color.0).on_hover_text("Flash colour");
        }

        section(ui, "Starting up");
        let startup = self.lighting_mut().startup_effect.get_or_insert(true);
        ui.checkbox(startup, "Play the built-in effect until colours are set");
        ui.weak("The mouse forgets its colours when it powers off. squeak sends them again while it is running.");
    }
}

pub fn section(ui: &mut Ui, title: &str) {
    ui.add_space(12.0);
    ui.label(RichText::new(title).strong().size(15.0));
    ui.add_space(2.0);
}

fn slider(ui: &mut Ui, name: &str, slider: Slider) {
    let label = ui.label(name);
    ui.spacing_mut().slider_width = 180.0;
    // By default, merely showing a value rounds it, which would count as a change.
    ui.add(slider.clamping(egui::SliderClamping::Edits)).labelled_by(label.id);
}

fn or_never(value: f64, unit: &str) -> String {
    if value == 0.0 { "never".into() } else { format!("{value:.0} {unit}") }
}

fn color32(Color([r, g, b]): Color) -> Color32 {
    Color32::from_rgb(r, g, b)
}

fn picker(ui: &mut Ui, rgb: &mut [u8; 3]) -> bool {
    let mut color = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
    let picked = egui::color_picker::color_picker_color32(ui, &mut color, egui::color_picker::Alpha::Opaque);
    let mut changed = picked && [color.r(), color.g(), color.b()] != *rgb;
    if changed {
        *rgb = [color.r(), color.g(), color.b()];
    }
    ui.horizontal_wrapped(|ui| {
        const SWATCHES: [[u8; 3]; 8] = [
            [255, 0, 0],
            [255, 80, 0],
            [255, 200, 0],
            [0, 255, 0],
            [0, 255, 200],
            [0, 80, 255],
            [160, 0, 255],
            [255, 255, 255],
        ];
        for [r, g, b] in SWATCHES {
            let name = format!("Use #{r:02x}{g:02x}{b:02x}");
            let swatch = Button::new("").fill(Color32::from_rgb(r, g, b)).min_size(egui::vec2(22.0, 22.0));
            if ui.add(swatch).on_hover_text(name).clicked() {
                *rgb = [r, g, b];
                changed = true;
            }
        }
    });
    changed
}

/// Picks a macro and how to play it.
fn macro_choice(ui: &mut Ui, names: &[String], play: &mut Option<macros::Binding>) {
    let label = ui.label("Macro");
    if names.is_empty() && play.is_none() {
        ui.weak("None yet; make one in the Macros tab.");
        return;
    }
    let chosen = play.as_ref().map(|p| p.name.clone());
    let picker = ComboBox::from_id_salt("macro").width(220.0).selected_text(chosen.as_deref().unwrap_or("None"));
    let shown = picker.show_ui(ui, |ui| {
        if ui.selectable_label(chosen.is_none(), "None").clicked() {
            *play = None;
        }
        for name in names {
            if ui.selectable_label(chosen.as_ref() == Some(name), name).clicked() {
                play.get_or_insert_with(|| macros::Binding::new(name)).name = name.clone();
            }
        }
    });
    shown.response.labelled_by(label.id);
    let Some(play) = play else { return };
    ui.horizontal_wrapped(|ui| {
        for (mode, text) in [
            (Play::Once, "Play once"),
            (Play::Repeat, "Repeat"),
            (Play::WhileHeld, "While held"),
            (Play::Toggle, "Until pressed again"),
        ] {
            if ui.radio_value(&mut play.play, mode, text).changed() && mode == Play::Repeat {
                play.times = play.times.max(2);
            }
        }
    });
    if play.play != Play::Once {
        ui.horizontal(|ui| {
            if play.play == Play::Repeat {
                let label = ui.label("Times");
                ui.add(DragValue::new(&mut play.times).range(1..=255)).labelled_by(label.id);
            }
            let label = ui.label("Pause between");
            ui.add(DragValue::new(&mut play.pause).range(0..=65535).suffix(" ms")).labelled_by(label.id);
        });
    }
    if play.play != Play::WhileHeld {
        ui.checkbox(&mut play.on_release, "Start when the button is released");
    }
}

/// A row of preset actions. True if one was picked.
fn choices(ui: &mut Ui, actions: &[(&str, u8)], text: &mut String) -> bool {
    let mut picked = false;
    ui.horizontal_wrapped(|ui| {
        for (name, _) in actions {
            if ui.add(Button::selectable(text == name, pretty(name)).frame_when_inactive(true)).clicked() {
                *text = (*name).to_owned();
                picked = true;
            }
        }
    });
    picked
}

fn factory_action(button: &str) -> Action {
    match button.strip_prefix("button").and_then(|n| n.parse().ok()) {
        Some(n) => Action::factory(n),
        None => Action::try_from(button.to_owned()).unwrap_or_else(|_| Action::factory(0)),
    }
}

/// `scroll_up` becomes "Scroll up" and `button3` becomes "Button 3".
pub fn pretty(name: &str) -> String {
    let spaced = name.replace('_', " ").replace("button", "button ").replace("mouse", "mouse ");
    match spaced.as_str() {
        "dpi" => "Next DPI level".into(),
        "left" | "right" | "middle" => format!("{}{} click", spaced[..1].to_uppercase(), &spaced[1..]),
        _ => spaced[..1].to_uppercase() + &spaced[1..],
    }
}

fn describe(action: &Action) -> String {
    let text = action.as_str();
    if SIMPLE.iter().chain(MEDIA_KEYS).any(|(name, _)| *name == text) {
        return pretty(text);
    }
    text.split('+').map(pretty).collect::<Vec<_>>().join(" + ")
}

/// The first key press in the events, as action text such as `ctrl+c`.
/// The press is removed so it doesn't also close the dialog.
fn pressed_keys(events: &mut Vec<Event>) -> Option<String> {
    let (index, text) = events.iter().enumerate().find_map(|(i, event)| {
        // Copy, cut and paste shortcuts arrive as events of their own.
        let (key, modifiers) = match event {
            Event::Copy => return Some((i, "ctrl+c".to_owned())),
            Event::Cut => return Some((i, "ctrl+x".to_owned())),
            Event::Paste(_) => return Some((i, "ctrl+v".to_owned())),
            Event::Key { key, physical_key, pressed: true, modifiers, .. } => (physical_key.unwrap_or(*key), modifiers),
            _ => return None,
        };
        let held = [(modifiers.ctrl, "ctrl"), (modifiers.shift, "shift"), (modifiers.alt, "alt")];
        let mut parts: Vec<String> = held.iter().filter(|(on, _)| *on).map(|(_, name)| (*name).to_owned()).collect();
        parts.push(key_name(key));
        let text = parts.join("+");
        Action::try_from(text.clone()).is_ok().then_some((i, text))
    })?;
    events.remove(index);
    Some(text)
}

pub fn key_name(key: Key) -> String {
    match key {
        Key::ArrowUp => "arrow_up",
        Key::ArrowDown => "arrow_down",
        Key::ArrowLeft => "arrow_left",
        Key::ArrowRight => "arrow_right",
        Key::PageUp => "page_up",
        Key::PageDown => "page_down",
        Key::Minus => "-",
        Key::Equals | Key::Plus => "=",
        Key::OpenBracket => "[",
        Key::CloseBracket => "]",
        Key::Backslash => "\\",
        Key::Semicolon => ";",
        Key::Quote => "'",
        Key::Backtick => "`",
        Key::Comma => ",",
        Key::Period => ".",
        Key::Slash => "/",
        Key::CapsLock => "caps_lock",
        Key::NumLock => "num_lock",
        Key::ScrollLock => "scroll_lock",
        Key::PrintScreen => "print_screen",
        Key::IntlBackslash => "iso_backslash",
        _ => return key.name().to_ascii_lowercase(),
    }
    .to_owned()
}
