//! Window state: which profile is open, what was edited, and what the mouse says.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex};

use eframe::egui::{self, Align, Button, Color32, Key, Layout, RichText, Ui};
use squeak_core::backup;
use squeak_core::config::Config;
use squeak_core::driver::{self, DriverError};
use squeak_core::gg;
use squeak_core::gg_profiles;
use squeak_core::keeper::{Handle, Status};
use squeak_core::layout::DeviceProfile;
use squeak_core::macros;
use squeak_core::mouse;
use squeak_core::player::Player;
use squeak_core::startup;
use squeak_core::store::{Options, Store};

use crate::macro_editor::MacroEditor;

pub const ACCENT: Color32 = Color32::from_rgb(64, 196, 170);
pub const WARNING: Color32 = Color32::from_rgb(240, 170, 80);

type OnStatus = Box<dyn FnMut(&Status) + Send>;
/// Starts the thread that talks to the mouse. Tests leave it out.
pub type Connect = fn(Vec<DeviceProfile>, Option<Config>, OnStatus) -> Handle;

#[derive(Clone, Copy, PartialEq)]
pub enum Tab {
    Settings,
    Lighting,
    Macros,
}

/// Where things stand with the Windows mouse driver.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Driver {
    /// Not on Windows.
    Unavailable,
    Checking,
    Missing,
    Installing,
    Installed,
}

/// What an installation came to, if there was one, and whether the driver is there now.
type DriverNews = (Option<Result<bool, DriverError>>, bool);

/// What a chosen file is for.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Transfer {
    Export,
    Import,
}

/// Something waiting for an answer before it can happen.
pub enum Prompt {
    /// Unsaved changes are in the way of opening another profile.
    Switch(String),
    Rename {
        from: String,
        to: String,
    },
    Delete(Vec<String>),
    RenameMacro {
        from: String,
        to: String,
    },
    DeleteMacro(String),
}

/// The button being given a new action.
pub struct Binding {
    pub button: String,
    pub text: String,
    /// Takes the place of the action.
    pub play: Option<macros::Binding>,
    /// Waiting for a key press to use as the action.
    pub listening: bool,
}

pub struct App {
    pub store: Store,
    connect: Option<Connect>,
    link: Option<Handle>,
    /// Plays macros while there is a link to the mouse.
    player: Player,
    status: Arc<Mutex<Status>>,
    pub devices: Vec<DeviceProfile>,
    profiles: Vec<String>,
    search: String,
    /// Highlighted in the list, which can be more than the open one.
    selected: BTreeSet<String>,
    /// Where a range selected with Shift starts.
    anchor: Option<String>,
    /// A profile the list should scroll to.
    reveal: Option<String>,
    /// The open profile, also the one on the mouse.
    current: Option<String>,
    saved: Config,
    pub draft: Config,
    /// What the mouse was last told, to notice edits for the live preview.
    previewed: Config,
    live: bool,
    pub tab: Tab,
    pub level: usize,
    pub zones: [bool; 3],
    pub binding: Option<Binding>,
    pub prompt: Option<Prompt>,
    pub macros: MacroEditor,
    gg_path: String,
    pub driver: Driver,
    driver_news: Option<Receiver<DriverNews>>,
    /// The file picked in an open file window, or none if it was cancelled.
    picking: Option<(Transfer, Receiver<Option<PathBuf>>)>,
    options: Options,
    #[cfg(windows)]
    tray: Option<crate::tray::Tray>,
    /// The window is hidden, and the tray icon brings it back.
    #[cfg(windows)]
    hidden: bool,
    /// Quit was picked, so closing the window is meant.
    #[cfg(windows)]
    quitting: bool,
    /// The window was just brought back. Until it is drawn, we may be told again
    /// about the closing that hid it.
    #[cfg(windows)]
    opening: bool,
    /// How many more times to minimize the window after starting out of sight.
    #[cfg(windows)]
    minimize: u8,
    /// The user opened the app again while it was running.
    #[cfg(windows)]
    reopened: Arc<std::sync::atomic::AtomicBool>,
    /// Whether Windows starts the app, where that is possible.
    starts_with_system: Option<bool>,
    /// Result of the last action, and whether it is a problem.
    message: Option<(String, bool)>,
}

impl App {
    pub fn new(store: Store, connect: Option<Connect>) -> Self {
        let gg = Path::new(r"C:\Program Files\SteelSeries\GG");
        let mut app = App {
            options: store.options(),
            store,
            connect,
            link: None,
            player: Player::default(),
            status: Arc::default(),
            devices: vec![],
            profiles: vec![],
            search: String::new(),
            selected: BTreeSet::new(),
            anchor: None,
            reveal: None,
            current: None,
            saved: Config::factory(),
            draft: Config::factory(),
            previewed: Config::factory(),
            live: true,
            tab: Tab::Settings,
            level: 0,
            zones: [true; 3],
            binding: None,
            prompt: None,
            macros: MacroEditor::default(),
            gg_path: if gg.exists() { gg.display().to_string() } else { String::new() },
            driver: Driver::Unavailable,
            driver_news: None,
            picking: None,
            #[cfg(windows)]
            tray: None,
            #[cfg(windows)]
            hidden: false,
            #[cfg(windows)]
            quitting: false,
            #[cfg(windows)]
            opening: false,
            #[cfg(windows)]
            minimize: 0,
            #[cfg(windows)]
            reopened: Arc::default(),
            starts_with_system: startup::enabled(),
            message: None,
        };
        app.refresh();
        if let Some(active) = app.store.active() {
            app.load(&active);
        }
        app
    }

    /// Begins talking to the mouse, once there are definitions to do so.
    pub fn start(&mut self, ctx: &egui::Context) {
        let Some(connect) = self.connect.filter(|_| !self.devices.is_empty()) else { return };
        let (status, waker) = (self.status.clone(), ctx.clone());
        let on_status = Box::new(move |new: &Status| {
            *status.lock().unwrap() = new.clone();
            waker.request_repaint();
        });
        let wanted = self.current.is_some().then(|| self.saved.clone());
        self.link = Some(connect(self.devices.clone(), wanted, on_status));
        self.play_macros();
        if cfg!(windows) {
            self.driver = Driver::Checking;
            self.work_on_driver(None, ctx);
        }
    }

    /// Has the buttons play the macros that the mouse was set up for.
    pub fn play_macros(&mut self) {
        let Some(device) = self.device().filter(|_| self.link.is_some() && self.current.is_some()) else { return };
        let bindings = self.store.bindings(device, &self.previewed);
        let set = self.player.set(bindings);
        self.report(set);
    }

    /// Looks for the driver, after installing it from a folder if given. Windows
    /// asks the user for permission meanwhile, so the window must not wait for it.
    fn work_on_driver(&mut self, folder: Option<PathBuf>, ctx: &egui::Context) {
        let (sender, news) = channel();
        self.driver_news = Some(news);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = folder.map(|f| driver::install(&f));
            // Nobody is left to tell if the window closed or a newer check started.
            let _ = sender.send((result, driver::installed()));
            ctx.request_repaint();
        });
    }

    fn driver_result(&mut self) {
        let Some((result, installed)) = self.driver_news.as_ref().and_then(|news| news.try_recv().ok()) else { return };
        self.driver_news = None;
        self.driver = if installed { Driver::Installed } else { Driver::Missing };
        match result {
            Some(Ok(restart)) => {
                let hint = if restart { ". Restart Windows to finish" } else { "" };
                self.message = Some((format!("Installed the mouse driver{hint}"), false));
            }
            Some(Err(e)) => self.message = Some((e.to_string(), true)),
            None => {}
        }
    }

    /// Whether the driver's files are at hand, or can be had from an installed GG.
    pub fn driver_source(&self) -> bool {
        self.store.driver().is_some() || !self.gg_path.is_empty()
    }

    pub fn install_driver(&mut self, ctx: &egui::Context) {
        if self.store.driver().is_none() {
            let imported = self.store.import(Path::new(self.gg_path.trim().trim_matches('"')));
            if self.report(imported).is_none() {
                return;
            }
        }
        let Some(folder) = self.store.driver().map(Path::to_owned) else {
            self.message = Some(("This copy of GG has no mouse driver".to_owned(), true));
            return;
        };
        self.message = None;
        self.driver = Driver::Installing;
        self.work_on_driver(Some(folder), ctx);
    }

    pub fn tracking_problem(&self) -> Option<String> {
        self.status.lock().unwrap().tracking_problem.clone()
    }

    #[cfg(windows)]
    pub fn start_hidden(&mut self, hidden: bool) {
        // The window only obeys once it is there, which takes a moment.
        self.minimize = if hidden { 3 } else { 0 };
        if self.starts_with_system == Some(true) {
            // The program may have been moved or replaced by a newer one elsewhere.
            let set = startup::set(true);
            self.report(set);
        }
    }

    /// What to call to bring the window to the front.
    #[cfg(windows)]
    pub fn reopener(&self, ctx: &egui::Context) -> impl Fn() + Send + 'static {
        let (reopened, ctx) = (self.reopened.clone(), ctx.clone());
        move || {
            reopened.store(true, std::sync::atomic::Ordering::Relaxed);
            ctx.request_repaint();
        }
    }

    #[cfg(windows)]
    fn show_window(&mut self, ctx: &egui::Context) {
        use egui::ViewportCommand::{Focus, Minimized, Visible};
        self.hidden = false;
        self.opening = true;
        self.minimize = 0;
        for command in [Visible(true), Minimized(false), Focus] {
            ctx.send_viewport_cmd(command);
        }
    }

    /// Hides the window when it is minimized or closed, and follows the tray icon.
    #[cfg(windows)]
    fn follow_tray(&mut self, ctx: &egui::Context) {
        use crate::tray::{Ask, Tray};
        use egui::ViewportCommand::{CancelClose, Close, Minimized, Visible};

        // Nothing below may skip this, or the app would quit.
        let closing = ctx.input(|i| i.viewport().close_requested())
            && !self.quitting
            && self.options.minimize_to_tray
            && self.tray.is_some();
        if closing {
            ctx.send_viewport_cmd(CancelClose);
        }
        if self.reopened.swap(false, std::sync::atomic::Ordering::Relaxed) {
            self.show_window(ctx);
            return;
        }
        if self.minimize > 0 && !self.hidden {
            self.minimize -= 1;
            ctx.send_viewport_cmd(Minimized(true));
            ctx.request_repaint();
        }
        if !self.options.minimize_to_tray {
            self.tray = None;
            return;
        }
        if self.tray.is_none() {
            match Tray::new(ctx) {
                Ok(tray) => self.tray = Some(tray),
                Err(e) => {
                    self.options.minimize_to_tray = false;
                    self.message = Some((format!("No tray icon: {e}"), true));
                    return;
                }
            }
        }
        match self.tray.as_ref().and_then(Tray::asked) {
            Some(Ask::Open) => {
                self.show_window(ctx);
                return;
            }
            Some(Ask::Quit) => {
                self.quitting = true;
                ctx.send_viewport_cmd(Close);
            }
            None => {}
        }
        if closing && !self.opening {
            self.hidden = true;
            ctx.send_viewport_cmd(Visible(false));
        }
        self.opening &= closing;
        if !self.hidden {
            if ctx.input(|i| i.viewport().minimized == Some(true)) {
                self.hidden = true;
                ctx.send_viewport_cmd(Visible(false));
            } else {
                // Minimizing doesn't always cause a call to this function.
                ctx.request_repaint_after(std::time::Duration::from_millis(500));
            }
        }
    }

    pub fn report<T, E: std::fmt::Display>(&mut self, result: Result<T, E>) -> Option<T> {
        result.map_err(|e| self.message = Some((e.to_string(), true))).ok()
    }

    pub fn refresh(&mut self) {
        let (devices, profiles) = (self.store.devices(), self.store.profiles());
        let macros = self.store.macros();
        self.macros.names = self.report(macros).unwrap_or_default();
        self.devices = self.report(devices).unwrap_or_default();
        self.profiles = self.report(profiles).unwrap_or_default();
        self.selected.retain(|name| self.profiles.contains(name));
    }

    /// The connected mouse, or else the best guess at which one it will be.
    pub fn device(&self) -> Option<&DeviceProfile> {
        let connected = self.status.lock().unwrap().device.clone();
        let named = |name: &str| self.devices.iter().find(|d| d.name == name);
        connected
            .and_then(|name| named(&name))
            .or_else(|| named("aerox_5_wireless_mouse"))
            .or_else(|| self.devices.first())
    }

    fn unsaved(&self) -> bool {
        self.current.is_some() && self.draft != self.saved
    }

    fn load(&mut self, name: &str) -> bool {
        let loaded = self.store.load(name);
        let Some(config) = self.report(loaded) else { return false };
        // Files may leave settings out; the window needs a value for each.
        self.saved = config.completed();
        self.draft = self.saved.clone();
        self.previewed = self.saved.clone();
        self.level = self.draft.dpi.as_ref().map_or(0, |d| d.active.max(1) as usize - 1);
        self.binding = None;
        self.current = Some(name.to_owned());
        self.select(name);
        self.reveal = Some(name.to_owned());
        true
    }

    /// Opens a profile and puts it on the mouse.
    fn open(&mut self, name: &str) {
        if !self.load(name) {
            return;
        }
        self.message = None;
        let set = self.store.set_active(name);
        self.report(set);
        self.send(true);
    }

    fn send(&mut self, save: bool) {
        self.previewed = self.draft.clone();
        if let Some(link) = &self.link {
            link.set(self.draft.clone(), save);
        }
        self.play_macros();
    }

    fn request_open(&mut self, name: &str) {
        if self.unsaved() {
            self.prompt = Some(Prompt::Switch(name.to_owned()));
        } else {
            self.open(name);
        }
    }

    fn save(&mut self) -> bool {
        let Some(name) = self.current.clone() else { return false };
        if let Some(problem) = self.device().and_then(|d| mouse::plan(d, &self.draft).err()) {
            self.message = Some((problem.to_string(), true));
            return false;
        }
        let saved = self.store.save(&name, &self.draft);
        if self.report(saved).is_none() {
            return false;
        }
        self.saved = self.draft.clone();
        self.message = Some((format!("Saved \"{name}\""), false));
        self.send(true);
        true
    }

    fn create(&mut self) {
        let name = self.store.free_name("New profile");
        let Some(name) = self.report(name) else { return };
        let saved = self.store.save(&name, &Config::factory());
        if self.report(saved).is_some() {
            self.search.clear();
            self.refresh();
            self.request_open(&name);
        }
    }

    fn delete(&mut self, names: &[String]) {
        for name in names {
            let deleted = self.store.delete(name);
            if self.report(deleted).is_none() {
                break;
            }
            if self.current.as_ref() == Some(name) {
                self.current = None;
            }
        }
        self.refresh();
    }

    fn rename_macro(&mut self, from: &str, to: &str) {
        let renamed = self.store.rename_macro(from, to);
        if self.report(renamed).is_some() {
            for config in [&mut self.saved, &mut self.draft, &mut self.previewed] {
                config.rename_macro(from, to);
            }
            self.macros.open = Some(to.to_owned());
        }
        self.refresh();
    }

    fn duplicate(&mut self, name: &str) {
        let copied = self.store.free_name(name).and_then(|copy| self.store.save(&copy, &self.store.load(name)?));
        self.report(copied);
        self.refresh();
    }

    fn import_devices(&mut self, source: &Path, ctx: &egui::Context) {
        let imported = self.store.import(source);
        if let Some((count, _)) = self.report(imported) {
            self.message = Some((format!("Imported {count} device definitions"), false));
            self.refresh();
            self.start(ctx);
        }
    }

    fn import_profiles(&mut self, source: Option<&Path>) {
        let mouse = self.device().map(|d| d.name.clone()).unwrap_or_default();
        let imported = gg_profiles::import(&self.store, &mouse, source);
        if let Some(gg_profiles::Import { profiles, macros }) = self.report(imported) {
            let incomplete = profiles.iter().filter(|p| !p.notes.is_empty()).count()
                + macros.iter().filter(|m| !m.notes.is_empty()).count();
            let mut text = format!("Imported {} profiles and {} macros from GG", profiles.len(), macros.len());
            if incomplete > 0 {
                text += &format!("; {incomplete} use something squeak doesn't have, such as animated colours");
            }
            self.message = Some((text, false));
            self.refresh();
        }
    }

    /// Asks for a file. The window stays usable meanwhile.
    fn pick_file(&mut self, purpose: Transfer, ctx: &egui::Context) {
        let (sender, picked) = channel();
        self.picking = Some((purpose, picked));
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let dialog = rfd::FileDialog::new().add_filter("squeak profiles", &["toml"]);
            let path = match purpose {
                Transfer::Export => dialog.set_file_name("squeak-profiles.toml").save_file(),
                Transfer::Import => dialog.pick_file(),
            };
            // Nobody is left to tell if squeak closed.
            let _ = sender.send(path);
            ctx.request_repaint();
        });
    }

    fn picked_file(&mut self) {
        let Some((purpose, picked)) = &self.picking else { return };
        let (purpose, path) = match picked.try_recv() {
            Ok(path) => (*purpose, path),
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => (*purpose, None),
        };
        self.picking = None;
        if let Some(path) = path {
            self.transfer(purpose, &path);
        }
    }

    fn transfer(&mut self, purpose: Transfer, path: &Path) {
        let result = match purpose {
            Transfer::Export => backup::export(&self.store, path),
            Transfer::Import => backup::import(&self.store, path),
        };
        // Some may have been added before a problem came up.
        self.refresh();
        let Some(backup::Count { profiles, macros }) = self.report(result) else { return };
        let done = if purpose == Transfer::Export { "Exported" } else { "Imported" };
        let mut text = format!("{done} {profiles} profiles and {macros} macros");
        if purpose == Transfer::Export && self.unsaved() {
            text += ", without your unsaved changes";
        }
        self.message = Some((text, false));
    }

    fn sidebar(&mut self, ui: &mut Ui) {
        ui.add_space(8.0);
        let title = ui.heading("Profiles");
        ui.add_space(4.0);
        let search = egui::TextEdit::singleline(&mut self.search).hint_text("Search").desired_width(f32::INFINITY);
        ui.add(search).labelled_by(title.id);
        ui.add_space(4.0);
        let shown = self.shown();
        egui::Panel::bottom("profile-buttons").show(ui, |ui| {
            ui.add_space(6.0);
            let wide = [ui.available_width(), 28.0];
            if ui.add_sized(wide, Button::new("+ New profile")).clicked() {
                self.create();
            }
            let hint = "Copies your mouse profiles out of SteelSeries GG.\nIf they aren't found, drop GG's database.db file here.";
            if ui.add_sized(wide, Button::new("Import from GG")).on_hover_text(hint).clicked() {
                self.import_profiles(None);
            }
            ui.horizontal(|ui| {
                let half = [(ui.available_width() - ui.spacing().item_spacing.x) / 2.0, 28.0];
                let free = self.picking.is_none();
                for (purpose, text, hint) in [
                    (Transfer::Export, "Export", "Saves all profiles and macros to one file, for another computer"),
                    (Transfer::Import, "Import", "Adds the profiles and macros from an exported file.\nNothing you have is replaced."),
                ] {
                    let button = ui.add_enabled_ui(free, |ui| ui.add_sized(half, Button::new(text))).inner;
                    if button.on_hover_text(hint).clicked() {
                        self.pick_file(purpose, ui.ctx());
                    }
                }
            });
            let count = self.selection(&shown).len();
            let text = if count > 1 { format!("Delete {count} profiles") } else { "Delete profile".to_owned() };
            let hint = "Ctrl+click or Shift+click to select several. The Delete key works too.";
            let delete = ui.add_enabled_ui(count > 0, |ui| ui.add_sized(wide, Button::new(text))).inner;
            if delete.on_hover_text(hint).clicked() {
                self.ask_to_delete(&shown);
            }
            ui.add_space(6.0);
        });
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            if shown.is_empty() && !self.search.trim().is_empty() {
                ui.weak("No matches");
            }
            for name in &shown {
                let open = self.current.as_ref() == Some(name);
                let label = if open && self.unsaved() { format!("{name} *") } else { name.clone() };
                let label = if open { RichText::new(label).color(ACCENT) } else { RichText::new(label) };
                let selected = self.selected.contains(name);
                let row = ui
                    .with_layout(Layout::top_down_justified(Align::Min), |ui| {
                        ui.add(Button::selectable(selected, label).truncate().min_size(egui::vec2(0.0, 26.0)))
                    })
                    .inner;
                if self.reveal.as_ref() == Some(name) {
                    self.reveal = None;
                    row.scroll_to_me(None);
                }
                if row.clicked() {
                    self.click_profile(name, &shown, ui.input(|i| i.modifiers));
                }
                if row.secondary_clicked() && !selected {
                    self.select(name);
                }
                row.context_menu(|ui| self.profile_menu(ui, name, &shown));
            }
            let free = ui.ctx().memory(|m| m.focused().is_none())
                && self.prompt.is_none()
                && self.binding.is_none()
                && self.tab != Tab::Macros;
            if free && ui.input(|i| i.key_pressed(Key::Delete)) {
                self.ask_to_delete(&shown);
            }
        });
    }

    fn profile_menu(&mut self, ui: &mut Ui, name: &str, shown: &[String]) {
        let count = self.selection(shown).len();
        if count > 1 {
            if ui.button(format!("Delete {count} profiles")).clicked() {
                self.ask_to_delete(shown);
            }
            return;
        }
        if ui.button("Rename").clicked() {
            self.prompt = Some(Prompt::Rename { from: name.to_owned(), to: name.to_owned() });
        }
        if ui.button("Duplicate").clicked() {
            self.duplicate(name);
        }
        if ui.button("Delete").clicked() {
            self.prompt = Some(Prompt::Delete(vec![name.to_owned()]));
        }
    }

    /// Profiles matching the search.
    fn shown(&self) -> Vec<String> {
        let search = self.search.trim().to_lowercase();
        self.profiles.iter().filter(|name| name.to_lowercase().contains(&search)).cloned().collect()
    }

    /// Selected profiles in list order. Ones hidden by the search don't count,
    /// so nothing is deleted that can't be seen.
    fn selection(&self, shown: &[String]) -> Vec<String> {
        shown.iter().filter(|name| self.selected.contains(*name)).cloned().collect()
    }

    fn select(&mut self, name: &str) {
        self.selected = BTreeSet::from([name.to_owned()]);
        self.anchor = Some(name.to_owned());
    }

    /// Works like files: Ctrl adds or removes one, Shift selects up to here, and
    /// a plain click selects and opens just this one.
    fn click_profile(&mut self, name: &str, shown: &[String], modifiers: egui::Modifiers) {
        let place = |wanted: &str| shown.iter().position(|n| n == wanted);
        if modifiers.shift {
            let to = place(name).unwrap_or(0);
            let from = self.anchor.as_deref().and_then(place).unwrap_or(to);
            let range = shown[from.min(to)..=from.max(to)].iter().cloned();
            if modifiers.command {
                self.selected.extend(range);
            } else {
                self.selected = range.collect();
            }
        } else if modifiers.command {
            if !self.selected.remove(name) {
                self.selected.insert(name.to_owned());
            }
            self.anchor = Some(name.to_owned());
        } else {
            self.search.clear();
            self.select(name);
            self.reveal = Some(name.to_owned());
            if self.current.as_deref() != Some(name) {
                self.request_open(name);
            }
        }
    }

    fn ask_to_delete(&mut self, shown: &[String]) {
        let names = self.selection(shown);
        if !names.is_empty() {
            self.prompt = Some(Prompt::Delete(names));
        }
    }

    fn header(&self, ui: &mut Ui) {
        let status = self.status.lock().unwrap().clone();
        ui.horizontal(|ui| {
            let (color, text) = match (&status.device, &status.problem) {
                // It also explains any other problem.
                _ if status.gg_running => (WARNING, gg::RUNNING.to_owned()),
                (Some(_), Some(problem)) | (None, Some(problem)) => (WARNING, capitalized(problem)),
                (Some(_), None) => {
                    (ACCENT, format!("Connected by {}", if status.wireless { "dongle" } else { "cable" }))
                }
                (None, None) => (Color32::GRAY, "Looking for the mouse...".to_owned()),
            };
            let (dot, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
            ui.painter().circle_filled(dot.center(), 4.0, color);
            ui.label(text);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some(battery) = status.battery {
                    let low = battery.percent <= 15 && !battery.charging;
                    let text =
                        format!("Battery {}%{}", battery.percent, if battery.charging { ", charging" } else { "" });
                    ui.label(if low { RichText::new(text).color(WARNING) } else { RichText::new(text) });
                }
                if let Some(level) = status.dpi_level
                    && let Some(dpi) = self.previewed.dpi.as_ref().and_then(|d| d.levels.get(level as usize - 1))
                {
                    ui.label(format!("Level {level}: {dpi} DPI")).on_hover_text("Picked with the mouse's DPI button");
                }
            });
        });
    }

    fn footer(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.live, "Live preview").on_hover_text("Try changes on the mouse as you make them");
            if cfg!(windows) {
                let tray = ui.checkbox(&mut self.options.minimize_to_tray, "Minimize to tray");
                let hint = "Minimizing or closing the window hides it next to the clock, where it keeps your mouse set up.\nTo quit, right-click the icon there.";
                if tray.on_hover_text(hint).changed() {
                    let saved = self.store.set_options(&self.options);
                    self.report(saved);
                }
            }
            if let Some(on) = &mut self.starts_with_system {
                let hint = "Starts out of sight: next to the clock with \"Minimize to tray\", or else minimized";
                if ui.checkbox(on, "Start with Windows").on_hover_text(hint).changed() {
                    let set = startup::set(*on);
                    self.report(set);
                    self.starts_with_system = startup::enabled();
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let unsaved = self.unsaved();
                let save = Button::new(RichText::new("Save").color(Color32::BLACK)).fill(ACCENT);
                if ui.add_enabled(unsaved, save.min_size(egui::vec2(80.0, 28.0))).clicked() {
                    self.save();
                }
                if ui.add_enabled(unsaved, Button::new("Revert").min_size(egui::vec2(80.0, 28.0))).clicked() {
                    self.draft = self.saved.clone();
                    self.message = None;
                    self.send(false);
                }
                // Takes what is left between the two sides.
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    if let Some((text, problem)) = &self.message {
                        ui.add_space(12.0);
                        let text = RichText::new(capitalized(text));
                        let text = if *problem { text.color(WARNING) } else { text };
                        ui.add(egui::Label::new(text).truncate());
                    }
                });
            });
        });
    }

    /// First run: nothing works without device definitions.
    fn welcome(&mut self, ui: &mut Ui) {
        ui.vertical_centered(|ui| {
            ui.set_max_width(560.0);
            ui.add_space(120.0);
            ui.heading("Welcome to squeak");
            ui.add_space(8.0);
            ui.label("squeak learns how to talk to your mouse from your own copy of SteelSeries GG. This is only needed once, and nothing from GG is run.");
            ui.add_space(16.0);
            let label = ui.label("Drop the GG installer here, or enter the path of the installer or the folder GG is installed in:");
            ui.add_space(4.0);
            let path = ui.add_sized([520.0, 26.0], egui::TextEdit::singleline(&mut self.gg_path)).labelled_by(label.id);
            let enter = path.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            ui.add_space(8.0);
            let ready = !self.gg_path.trim().is_empty();
            if ui.add_enabled(ready, Button::new("Import")).clicked() || (enter && ready) {
                let path = PathBuf::from(self.gg_path.trim().trim_matches('"'));
                self.import_devices(&path, &ui.ctx().clone());
            }
            if let Some((text, true)) = &self.message {
                ui.add_space(8.0);
                ui.colored_label(WARNING, capitalized(text));
            }
        });
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        let Some(mut prompt) = self.prompt.take() else { return };
        let mut done = false;
        let modal = egui::Modal::new(egui::Id::unique("prompt")).show(ctx, |ui| {
            ui.set_width(340.0);
            match &mut prompt {
                Prompt::Switch(to) => {
                    let current = self.current.clone().unwrap_or_default();
                    ui.heading(format!("Save changes to \"{current}\"?"));
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        if ui.button("Save").clicked() {
                            done = true;
                            if self.save() {
                                self.open(to);
                            }
                        }
                        if ui.button("Discard").clicked() {
                            done = true;
                            self.open(to);
                        }
                        done |= ui.button("Cancel").clicked();
                    });
                }
                Prompt::Rename { from, to } => {
                    let title = ui.heading(format!("Rename \"{from}\""));
                    ui.add_space(8.0);
                    let field = ui.text_edit_singleline(to).labelled_by(title.id);
                    let enter = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        if ui.button("Rename").clicked() || enter {
                            done = true;
                            let to = to.trim().to_owned();
                            let renamed = self.store.rename(from, &to);
                            if self.report(renamed).is_some() && self.current.as_ref() == Some(from) {
                                self.select(&to);
                                self.reveal = Some(to.clone());
                                self.current = Some(to);
                            }
                            self.refresh();
                        }
                        done |= ui.button("Cancel").clicked();
                    });
                }
                Prompt::RenameMacro { from, to } => {
                    let title = ui.heading(format!("Rename \"{from}\""));
                    ui.add_space(8.0);
                    let field = ui.text_edit_singleline(to).labelled_by(title.id);
                    let enter = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        if ui.button("Rename").clicked() || enter {
                            done = true;
                            self.rename_macro(from, to.trim());
                        }
                        done |= ui.button("Cancel").clicked();
                    });
                }
                Prompt::DeleteMacro(name) => {
                    ui.heading(format!("Delete \"{name}\"?"));
                    ui.add_space(4.0);
                    ui.label("This can't be undone. Buttons that play it will do nothing.");
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        if ui.button("Delete").clicked() {
                            done = true;
                            let deleted = self.store.delete_macro(name);
                            if self.report(deleted).is_some() {
                                self.macros.open = None;
                            }
                            self.refresh();
                            self.play_macros();
                        }
                        done |= ui.button("Cancel").clicked();
                    });
                }
                Prompt::Delete(names) => {
                    match names.as_slice() {
                        [name] => _ = ui.heading(format!("Delete \"{name}\"?")),
                        _ => {
                            ui.heading(format!("Delete {} profiles?", names.len()));
                            ui.add_space(4.0);
                            egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                names.iter().for_each(|name| _ = ui.label(format!("\u{2022} {name}")));
                            });
                        }
                    }
                    ui.add_space(4.0);
                    ui.label("This can't be undone. The mouse keeps its current settings.");
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        if ui.button("Delete").clicked() {
                            done = true;
                            self.delete(names);
                        }
                        done |= ui.button("Cancel").clicked();
                    });
                }
            }
        });
        if !done && !modal.should_close() {
            self.prompt = Some(prompt);
        }
    }

    /// A dropped file is GG itself, its profile database, or our own export.
    fn dropped_files(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_owned()).collect());
        for path in dropped {
            if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("db")) {
                self.import_profiles(Some(&path));
            } else if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("toml")) {
                self.transfer(Transfer::Import, &path);
            } else {
                self.import_devices(&path, ctx);
            }
        }
    }

    pub fn show(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        self.dropped_files(&ctx);
        self.driver_result();
        self.picked_file();
        if self.devices.is_empty() {
            egui::CentralPanel::default().show(ui, |ui| self.welcome(ui));
            return;
        }
        egui::Panel::left("profiles").resizable(false).exact_size(190.0).show(ui, |ui| self.sidebar(ui));
        egui::Panel::top("header").exact_size(36.0).show(ui, |ui| {
            ui.add_space(8.0);
            self.header(ui);
        });
        egui::Panel::bottom("footer").exact_size(44.0).show(ui, |ui| {
            ui.add_space(6.0);
            self.footer(ui);
        });
        egui::CentralPanel::default().show(ui, |ui| {
            if self.current.is_some() {
                self.editor(ui);
            } else {
                ui.centered_and_justified(|ui| {
                    ui.label("Choose a profile on the left, make a new one, or import yours from GG.\nChoosing one puts it on the mouse.")
                });
            }
        });
        self.binding_dialog(&ctx);
        self.recording_dialog(&ctx);
        self.dialogs(&ctx);
        if self.live && self.current.is_some() && self.draft != self.previewed {
            self.send(false);
        }
    }
}

impl eframe::App for App {
    #[cfg(windows)]
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.follow_tray(ctx);
    }

    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        self.show(ui);
    }
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or(String::new(), |first| first.to_uppercase().chain(chars).collect())
}

pub fn style(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(10.0, 4.0);
        let visuals = &mut style.visuals;
        visuals.panel_fill = Color32::from_rgb(27, 30, 36);
        visuals.window_fill = Color32::from_rgb(36, 40, 48);
        visuals.faint_bg_color = Color32::from_rgb(34, 38, 45);
        visuals.selection.bg_fill = Color32::from_rgb(34, 92, 82);
        visuals.selection.stroke.color = Color32::WHITE;
        visuals.slider_trailing_fill = true;
        visuals.override_text_color = Some(Color32::from_gray(215));
    });
}

#[cfg(test)]
mod tests;
