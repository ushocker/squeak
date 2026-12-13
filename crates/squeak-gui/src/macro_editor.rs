//! The Macros tab: a list of macros, their steps, and recording.

use std::collections::BTreeSet;

use eframe::egui::{self, Button, ComboBox, DragValue, Event, Key, PointerButton, Rect, ScrollArea, Ui};
use squeak_core::keys::{MEDIA_KEYS, all_keys};
use squeak_core::macros::{Direction, Input, Macro, Step};

use crate::app::{App, Prompt};
use crate::panels::{key_name, pretty, section};

const MAX_DELAY: u32 = 600_000;

#[derive(Clone, Copy, PartialEq)]
pub enum Delays {
    AsPressed,
    Fixed,
    None,
}

/// Input being recorded.
pub struct Recording {
    steps: Vec<Step>,
    held: BTreeSet<String>,
    /// When the last step happened, in the window's time.
    last: Option<f64>,
    /// Clicking here stops, so it isn't recorded.
    stop: Rect,
}

pub struct MacroEditor {
    pub names: Vec<String>,
    pub open: Option<String>,
    pub content: Macro,
    /// What is in the file.
    saved: Macro,
    undo: Vec<Macro>,
    step: Option<usize>,
    /// The key to add as a step.
    key: String,
    delays: Delays,
    delay: u32,
    clicks: bool,
    pub recording: Option<Recording>,
}

impl Default for MacroEditor {
    fn default() -> Self {
        MacroEditor {
            names: vec![],
            open: None,
            content: Macro::default(),
            saved: Macro::default(),
            undo: vec![],
            step: None,
            key: "a".into(),
            delays: Delays::AsPressed,
            delay: 15,
            clicks: false,
            recording: None,
        }
    }
}

impl App {
    pub fn open_macro(&mut self, name: &str) {
        self.keep_macro();
        let loaded = self.store.load_macro(name);
        let Some(content) = self.report(loaded) else { return };
        let editor = &mut self.macros;
        editor.open = Some(name.to_owned());
        editor.saved = content.clone();
        editor.content = content;
        editor.undo.clear();
        editor.step = None;
    }

    /// Saves the open macro if it changed.
    fn keep_macro(&mut self) {
        let Some(name) = self.macros.open.clone() else { return };
        if self.macros.content == self.macros.saved {
            return;
        }
        let saved = self.store.save_macro(&name, &self.macros.content);
        let old = std::mem::replace(&mut self.macros.saved, self.macros.content.clone());
        self.macros.undo.push(old);
        if self.report(saved).is_some() {
            self.play_macros();
        }
    }

    fn undo_macro(&mut self) {
        let Some(last) = self.macros.undo.pop() else { return };
        self.macros.content = last;
        self.macros.step = None;
        self.keep_macro();
        // That noted the change, but it shouldn't be undone in turn.
        self.macros.undo.pop();
    }

    pub fn create_macro(&mut self) {
        let created = self.store.free_macro_name("New macro").and_then(|name| {
            self.store.save_macro(&name, &Macro::default())?;
            Ok(name)
        });
        if let Some(name) = self.report(created) {
            self.refresh();
            self.open_macro(&name);
        }
    }

    pub fn macro_list(&mut self, ui: &mut Ui) {
        section(ui, "Macros");
        for name in self.macros.names.clone() {
            let open = self.macros.open.as_ref() == Some(&name);
            let row = Button::selectable(open, &name).truncate().min_size(egui::vec2(ui.available_width() - 8.0, 26.0));
            if ui.add(row).clicked() && !open {
                self.open_macro(&name);
            }
        }
        ui.add_space(4.0);
        if ui.button("+ New macro").clicked() {
            self.create_macro();
        }
        ui.add_space(8.0);
        ui.weak("All profiles share these. To use one, pick a button under Settings.");
        ui.add_space(4.0);
        ui.weak("squeak plays macros on this computer, so it has to keep running.");
    }

    pub fn macro_steps(&mut self, ui: &mut Ui) {
        let Some(name) = self.macros.open.clone() else {
            ui.add_space(80.0);
            ui.label("Choose a macro on the left, or make a new one.");
            return;
        };
        let free = ui.ctx().memory(|m| m.focused().is_none()) && self.prompt.is_none();
        let editor = &mut self.macros;
        let count = editor.content.steps.len();
        ui.heading(&name);
        ui.weak(format!("{count} steps, {:.2} seconds", editor.content.milliseconds() as f32 / 1000.0));
        ui.add_space(4.0);

        let (mut record, mut undo) = (false, false);
        ui.horizontal(|ui| {
            record = ui.button("Record").on_hover_text("Adds what you press to the end").clicked();
            undo = ui.add_enabled(!editor.undo.is_empty(), Button::new("Undo")).clicked();
            if ui.add_enabled(count > 0, Button::new("Clear")).clicked() {
                editor.content.steps.clear();
                editor.step = None;
            }
        });
        if undo {
            self.undo_macro();
        }
        ui.separator();

        let editor = &mut self.macros;
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            if editor.content.steps.is_empty() {
                ui.weak("No steps yet");
            }
            for (i, step) in editor.content.steps.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    let row = Button::selectable(editor.step == Some(i), format!("{}. {}", i + 1, describe(*step)));
                    let left = egui::Layout::top_down_justified(egui::Align::Min);
                    let row = ui.allocate_ui_with_layout(egui::vec2(190.0, 22.0), left, |ui| ui.add(row)).inner;
                    if row.clicked() {
                        editor.step = Some(i);
                    }
                    if let Step::Wait(ms) = step {
                        ui.add(DragValue::new(ms).range(0..=MAX_DELAY).suffix(" ms"));
                    }
                });
            }
        });
        if free && ui.input(|i| i.key_pressed(Key::Delete)) {
            editor.remove();
        }
        if record {
            // So that the keys to record don't work the window.
            ui.ctx().memory_mut(|m| {
                if let Some(id) = m.focused() {
                    m.surrender_focus(id)
                }
            });
            editor.recording =
                Some(Recording { steps: vec![], held: BTreeSet::new(), last: None, stop: Rect::NOTHING });
        }
        // One change at a time, not every position of a value being dragged.
        if !ui.input(|i| i.pointer.any_down()) {
            self.keep_macro();
        }
    }

    pub fn macro_options(&mut self, ui: &mut Ui) {
        let Some(name) = self.macros.open.clone() else { return };
        let editor = &mut self.macros;
        section(ui, "Recording");
        for (choice, text) in [
            (Delays::AsPressed, "Delays as pressed"),
            (Delays::Fixed, "The same delay everywhere"),
            (Delays::None, "No delays"),
        ] {
            ui.radio_value(&mut editor.delays, choice, text);
        }
        ui.checkbox(&mut editor.clicks, "Record mouse clicks and scrolling");
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let label = ui.label("Delay");
            let value = DragValue::new(&mut editor.delay).range(0..=MAX_DELAY).suffix(" ms");
            ui.add(value).labelled_by(label.id);
            let hint = "Replaces all delays of this macro. 0 removes them.";
            if ui.button("Use for all steps").on_hover_text(hint).clicked() {
                editor.content.set_waits(editor.delay);
                editor.step = None;
            }
        });

        section(ui, "Add a step");
        ui.weak("Goes after the selected step, or at the end.");
        ui.horizontal(|ui| {
            let label = ui.label("Key");
            let picker = ComboBox::from_id_salt("key").selected_text(pretty(&editor.key)).height(320.0);
            let shown = picker.show_ui(ui, |ui| {
                let clicks = (1..=5).map(|n| Input::Button(n).name());
                for key in clicks.chain(all_keys()).chain(MEDIA_KEYS.iter().map(|(name, _)| (*name).to_owned())) {
                    let text = pretty(&key);
                    ui.selectable_value(&mut editor.key, key, text);
                }
            });
            shown.response.labelled_by(label.id);
        });
        if let Ok(input) = Input::parse(&editor.key) {
            ui.horizontal_wrapped(|ui| {
                for (text, steps) in [
                    ("Press and release", vec![Step::Press(input), Step::Release(input)]),
                    ("Press", vec![Step::Press(input)]),
                    ("Release", vec![Step::Release(input)]),
                ] {
                    if ui.button(text).clicked() {
                        editor.add(&steps);
                    }
                }
            });
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button("Wait").clicked() {
                editor.add(&[Step::Wait(editor.delay)]);
            }
            for (direction, name) in Direction::ALL {
                if ui.button(format!("Scroll {name}")).clicked() {
                    editor.add(&[Step::Scroll(direction)]);
                }
            }
        });

        section(ui, "Selected step");
        let last = editor.content.steps.len().saturating_sub(1);
        ui.horizontal(|ui| {
            let chosen = editor.step.filter(|&i| i <= last);
            if ui.add_enabled(chosen.is_some_and(|i| i > 0), Button::new("Move up")).clicked() {
                editor.shift(-1);
            }
            if ui.add_enabled(chosen.is_some_and(|i| i < last), Button::new("Move down")).clicked() {
                editor.shift(1);
            }
            let hint = "Removing a press also removes its release";
            if ui.add_enabled(chosen.is_some(), Button::new("Remove")).on_hover_text(hint).clicked() {
                editor.remove();
            }
        });

        section(ui, "This macro");
        ui.horizontal(|ui| {
            if ui.button("Rename").clicked() {
                self.prompt = Some(Prompt::RenameMacro { from: name.clone(), to: name.clone() });
            }
            if ui.button("Delete").clicked() {
                self.prompt = Some(Prompt::DeleteMacro(name));
            }
        });
    }

    pub fn recording_dialog(&mut self, ctx: &egui::Context) {
        let editor = &mut self.macros;
        let Some(mut recording) = editor.recording.take() else { return };
        ctx.input_mut(|input| {
            let time = input.time;
            for step in recording.take(&mut input.events, editor.clicks) {
                recording.add(step, time, editor.delays, editor.delay);
            }
        });
        let mut stopped = false;
        egui::Modal::new(egui::Id::unique("recording")).show(ctx, |ui| {
            ui.set_width(320.0);
            ui.heading("Recording");
            ui.label(if editor.clicks {
                "Press keys, click or scroll. Clicking Stop isn't recorded."
            } else {
                "Press keys, then click Stop."
            });
            ui.add_space(4.0);
            ScrollArea::vertical().max_height(260.0).min_scrolled_height(260.0).stick_to_bottom(true).show(ui, |ui| {
                ui.set_width(ui.available_width());
                recording.steps.iter().for_each(|step| _ = ui.label(describe(*step)));
            });
            ui.add_space(8.0);
            let stop = ui.add_sized([ui.available_width(), 32.0], Button::new("Stop"));
            recording.stop = stop.rect;
            stopped = stop.clicked();
        });
        if stopped {
            let mut new = Macro { steps: recording.steps };
            new.close();
            editor.content.steps.append(&mut new.steps);
            editor.step = None;
            self.keep_macro();
        } else {
            editor.recording = Some(recording);
            // Delays are only as exact as how often we look.
            ctx.request_repaint();
        }
    }
}

impl MacroEditor {
    fn add(&mut self, steps: &[Step]) {
        let at = self.step.map_or(usize::MAX, |i| i + 1).min(self.content.steps.len());
        self.content.steps.splice(at..at, steps.iter().copied());
        self.step = Some(at + steps.len() - 1);
    }

    fn remove(&mut self) {
        if let Some(i) = self.step.take() {
            self.content.remove(i);
            self.step = self.content.steps.len().checked_sub(1).map(|last| i.min(last));
        }
    }

    fn shift(&mut self, by: isize) {
        let count = self.content.steps.len();
        if let Some(from) = self.step
            && let Some(to) = from.checked_add_signed(by).filter(|&to| to < count)
        {
            self.content.steps.swap(from, to);
            self.step = Some(to);
        }
    }
}

impl Recording {
    fn add(&mut self, step: Step, time: f64, delays: Delays, delay: u32) {
        if let Some(last) = self.last.replace(time) {
            let wait = match delays {
                Delays::AsPressed => ((time - last) * 1000.0).round() as u32,
                Delays::Fixed => delay,
                Delays::None => 0,
            };
            if wait > 0 {
                self.steps.push(Step::Wait(wait.min(MAX_DELAY)));
            }
        }
        self.steps.push(step);
    }

    /// Turns events into steps. Key events are removed, so they don't work the window.
    fn take(&mut self, events: &mut Vec<Event>, clicks: bool) -> Vec<Step> {
        let mut steps = Vec::new();
        events.retain(|event| {
            match event {
                Event::Key { repeat: true, .. } | Event::Text(_) => {}
                // These take the place of the key being pressed.
                Event::Copy => self.set("c", true, &mut steps),
                Event::Cut => self.set("x", true, &mut steps),
                Event::Paste(_) => self.set("v", true, &mut steps),
                Event::Key { key, physical_key, pressed, .. } => {
                    let name = recorded_name(physical_key.unwrap_or(*key));
                    // There is no event for pasting an empty clipboard.
                    if !pressed && name == "v" && !self.held.contains(&name) && self.held.contains("ctrl") {
                        self.set(&name, true, &mut steps);
                    }
                    self.set(&name, *pressed, &mut steps);
                }
                Event::PointerButton { pos, button, pressed, .. } => {
                    let name = match button {
                        PointerButton::Primary => "left_click",
                        PointerButton::Secondary => "right_click",
                        PointerButton::Middle => "middle_click",
                        PointerButton::Extra1 => "back_click",
                        PointerButton::Extra2 => "forward_click",
                    };
                    if clicks && !(*pressed && self.stop.contains(*pos)) {
                        self.set(name, *pressed, &mut steps);
                    }
                    return true;
                }
                // Touchpads scroll in points, which have no notches to count.
                Event::MouseWheel { unit: egui::MouseWheelUnit::Line, delta, .. } if clicks => {
                    let (notches, direction) = if delta.y != 0.0 {
                        (delta.y, if delta.y > 0.0 { Direction::Up } else { Direction::Down })
                    } else {
                        (delta.x, if delta.x > 0.0 { Direction::Left } else { Direction::Right })
                    };
                    let count = notches.abs().round().clamp(1.0, 20.0) as usize;
                    steps.extend(std::iter::repeat_n(Step::Scroll(direction), count));
                }
                _ => return true,
            }
            false
        });
        steps
    }

    /// Ignores presses of what is down already, and releases of what went down
    /// before the recording, such as the click that started it.
    fn set(&mut self, name: &str, pressed: bool, steps: &mut Vec<Step>) {
        let Ok(input) = Input::parse(name) else { return };
        let changed = if pressed { self.held.insert(name.to_owned()) } else { self.held.remove(name) };
        if changed {
            steps.push(if pressed { Step::Press(input) } else { Step::Release(input) });
        }
    }
}

fn recorded_name(key: Key) -> String {
    match key {
        Key::ControlLeft => "ctrl",
        Key::ControlRight => "right_ctrl",
        Key::ShiftLeft => "shift",
        Key::ShiftRight => "right_shift",
        Key::AltLeft => "alt",
        Key::AltRight => "right_alt",
        Key::SuperLeft => "super",
        Key::SuperRight => "right_super",
        _ => return key_name(key),
    }
    .to_owned()
}

fn describe(step: Step) -> String {
    match step {
        Step::Press(input) => format!("Press {}", pretty(&input.name())),
        Step::Release(input) => format!("Release {}", pretty(&input.name())),
        Step::Wait(ms) => format!("Wait {ms} ms"),
        Step::Scroll(direction) => format!("Scroll {}", direction.name()),
    }
}
