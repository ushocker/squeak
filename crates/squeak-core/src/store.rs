//! Files squeak keeps for the user: device definitions and settings profiles.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::driver;
use crate::extract::{self, ExtractError};
use crate::layout::DeviceProfile;
use crate::macros::Macro;
use crate::mouse;
use crate::spec;

const STEELSERIES: u16 = 0x1038;
const ACTIVE: &str = "active-profile";
const OPTIONS: &str = "options.toml";
const MAX_NAME: usize = 60;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("this account has no home folder")]
    NoHome,
    #[error("{}: {source}", path.display())]
    Io { path: PathBuf, source: io::Error },
    #[error("problem in {}: {reason}", path.display())]
    Damaged { path: PathBuf, reason: String },
    #[error("\"{0}\" can't be used as a name")]
    BadName(String),
    #[error("there is already one named \"{0}\"")]
    Exists(String),
    #[error(transparent)]
    Extract(#[from] ExtractError),
    #[error("no supported mice found in this GG version")]
    NoMice,
}

type Result<T> = std::result::Result<T, StoreError>;

/// Options of the app itself, not the mouse.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    /// Minimizing hides the window in the notification area.
    pub minimize_to_tray: bool,
}

#[derive(Debug, Clone)]
pub struct Store {
    devices: PathBuf,
    driver: PathBuf,
    config: PathBuf,
}

impl Store {
    /// The standard per-user location.
    pub fn open() -> Result<Self> {
        let dirs = directories::ProjectDirs::from("", "", "squeak").ok_or(StoreError::NoHome)?;
        let data = dirs.data_local_dir();
        Ok(Store { devices: data.join("devices"), driver: data.join("driver"), config: dirs.config_dir().to_owned() })
    }

    /// Keeps everything under one folder.
    pub fn at(root: &Path) -> Self {
        Store { devices: root.join("devices"), driver: root.join("driver"), config: root.join("config") }
    }

    /// Reads device definitions and the Windows mouse driver from a GG installer or install folder.
    /// Returns how many were saved and the specs that could not be read.
    pub fn import(&self, source: &Path) -> Result<(usize, Vec<String>)> {
        let extract::Extracted { specs: sources, driver: driver_files } = extract::load(source)?;
        let (mut saved, mut skipped) = (0, Vec::new());
        create_dir(&self.devices)?;
        for name in sources.keys() {
            let profiles = match spec::compile(&sources, name) {
                Ok(profiles) => profiles,
                Err(e) => {
                    skipped.push(format!("{name}: {e}"));
                    continue;
                }
            };
            // Mice only, and not their Bluetooth identities (which use other vendor
            // IDs): settings have to go over the cable or the dongle.
            let usable = |p: &&DeviceProfile| p.vendor_id == STEELSERIES && p.commands.contains_key("button_mappings");
            for profile in profiles.iter().filter(usable) {
                let path = self.devices.join(format!("{:04x}-{:04x}.json", profile.vendor_id, profile.product_id));
                write(&path, &serde_json::to_vec_pretty(profile).expect("profiles always serialize"))?;
                saved += 1;
            }
        }
        if driver::FILES.iter().all(|&name| driver_files.contains_key(name)) {
            create_dir(&self.driver)?;
            for (name, data) in &driver_files {
                write(&self.driver.join(name), data)?;
            }
        }
        if saved == 0 { Err(StoreError::NoMice) } else { Ok((saved, skipped)) }
    }

    /// The folder with the mouse driver's files, if this GG version had them.
    pub fn driver(&self) -> Option<&Path> {
        driver::FILES.iter().all(|name| self.driver.join(name).is_file()).then_some(&self.driver)
    }

    /// Where the app records what it sends to the mouse.
    pub fn log(&self) -> PathBuf {
        self.driver.with_file_name("squeak.log")
    }

    /// The app's own options. Damaged or missing ones go back to their defaults.
    pub fn options(&self) -> Options {
        read(&self.config.join(OPTIONS)).ok().and_then(|data| toml::from_slice(&data).ok()).unwrap_or_default()
    }

    pub fn set_options(&self, options: &Options) -> Result<()> {
        create_dir(&self.config)?;
        write(&self.config.join(OPTIONS), toml::to_string(options).expect("options always serialize").as_bytes())
    }

    /// Imported device definitions; empty before the first import.
    pub fn devices(&self) -> Result<Vec<DeviceProfile>> {
        let mut devices: Vec<DeviceProfile> = files(&self.devices, "json")?
            .iter()
            .map(|path| {
                serde_json::from_slice(&read(path)?)
                    .map_err(|e| StoreError::Damaged { path: path.clone(), reason: format!("{e}; import GG again") })
            })
            .collect::<Result<_>>()?;
        devices.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(devices)
    }

    fn profiles_dir(&self) -> PathBuf {
        self.config.join("profiles")
    }

    fn macros_dir(&self) -> PathBuf {
        self.config.join("macros")
    }

    fn profile_path(&self, name: &str) -> Result<PathBuf> {
        named_file(&self.profiles_dir(), name)
    }

    fn macro_path(&self, name: &str) -> Result<PathBuf> {
        named_file(&self.macros_dir(), name)
    }

    /// The closest name that is allowed for a profile or macro.
    pub fn clean_name(&self, wanted: &str, fallback: &str) -> String {
        let allowed = |c: char| !c.is_control() && !"<>:\"/\\|?*".contains(c);
        let clean: String = wanted.chars().map(|c| if allowed(c) { c } else { '-' }).take(MAX_NAME - 5).collect();
        let clean = clean.trim_matches(|c: char| c == '.' || c.is_whitespace());
        if self.profile_path(clean).is_ok() { clean.into() } else { fallback.into() }
    }

    /// An allowed name for a new profile, with a number added if it is taken.
    pub fn free_name(&self, wanted: &str) -> Result<String> {
        Ok(free(&self.clean_name(wanted, "Profile"), &self.profiles()?))
    }

    /// Like [`Self::free_name`], for a macro.
    pub fn free_macro_name(&self, wanted: &str) -> Result<String> {
        Ok(free(&self.clean_name(wanted, "Macro"), &self.macros()?))
    }

    /// Profile names in alphabetical order.
    pub fn profiles(&self) -> Result<Vec<String>> {
        names(&self.profiles_dir())
    }

    /// Macro names in alphabetical order. All profiles share them.
    pub fn macros(&self) -> Result<Vec<String>> {
        names(&self.macros_dir())
    }

    pub fn load_macro(&self, name: &str) -> Result<Macro> {
        load_toml(&self.macro_path(name)?)
    }

    pub fn save_macro(&self, name: &str, content: &Macro) -> Result<()> {
        let path = self.macro_path(name)?;
        create_dir(&self.macros_dir())?;
        write(&path, toml::to_string(content).expect("macros always serialize").as_bytes())
    }

    /// Renames a macro, also in the profiles that use it.
    pub fn rename_macro(&self, from: &str, to: &str) -> Result<()> {
        rename_file(&self.macro_path(from)?, &self.macro_path(to)?, to)?;
        for profile in self.profiles()? {
            // A damaged profile is reported when it is opened.
            let Ok(mut config) = self.load(&profile) else { continue };
            if config.rename_macro(from, to) {
                self.save(&profile, &config)?;
            }
        }
        Ok(())
    }

    pub fn delete_macro(&self, name: &str) -> Result<()> {
        let path = self.macro_path(name)?;
        fs::remove_file(&path).map_err(|source| StoreError::Io { path, source })
    }

    /// The macros a profile needs, for the player. Ones that can't be read are left out.
    #[cfg(any(target_os = "linux", windows))]
    pub fn bindings(&self, device: &DeviceProfile, config: &Config) -> crate::player::Bindings {
        let bound = config.macros.iter().flatten();
        bound
            .filter_map(|(button, binding)| {
                let button = mouse::button_index(device, button)?;
                Some((button, (binding.clone(), self.load_macro(&binding.name).ok()?)))
            })
            .collect()
    }

    pub fn load(&self, name: &str) -> Result<Config> {
        load_config(&self.profile_path(name)?)
    }

    pub fn save(&self, name: &str, config: &Config) -> Result<()> {
        let path = self.profile_path(name)?;
        create_dir(&self.profiles_dir())?;
        write(&path, toml::to_string(config).expect("settings always serialize").as_bytes())
    }

    pub fn rename(&self, from: &str, to: &str) -> Result<()> {
        let was_active = self.active().as_deref() == Some(from);
        rename_file(&self.profile_path(from)?, &self.profile_path(to)?, to)?;
        if was_active {
            self.set_active(to)?;
        }
        Ok(())
    }

    pub fn delete(&self, name: &str) -> Result<()> {
        let path = self.profile_path(name)?;
        fs::remove_file(&path).map_err(|source| StoreError::Io { path, source })
    }

    /// The profile last put on the mouse, if it still exists.
    pub fn active(&self) -> Option<String> {
        let name = fs::read_to_string(self.config.join(ACTIVE)).ok()?;
        self.profile_path(&name).ok()?.exists().then_some(name)
    }

    pub fn set_active(&self, name: &str) -> Result<()> {
        create_dir(&self.config)?;
        write(&self.config.join(ACTIVE), name.as_bytes())
    }
}

pub fn load_config(path: &Path) -> Result<Config> {
    load_toml(path)
}

pub(crate) fn load_toml<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let damaged = |reason| StoreError::Damaged { path: path.to_owned(), reason };
    let text = String::from_utf8(read(path)?).map_err(|_| damaged("not a text file".into()))?;
    toml::from_str(&text).map_err(|e| damaged(e.to_string()))
}

/// The file for something the user named, if the name is safe for one.
fn named_file(dir: &Path, name: &str) -> Result<PathBuf> {
    // Files may be copied between systems, so follow Windows' stricter rules.
    let stem = name.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")));
    let bad = name.is_empty()
        || name.trim() != name
        || name.starts_with('.')
        || name.ends_with('.')
        || name.chars().count() > MAX_NAME
        || name.chars().any(|c| c.is_control() || "<>:\"/\\|?*".contains(c))
        || reserved;
    if bad { Err(StoreError::BadName(name.into())) } else { Ok(dir.join(format!("{name}.toml"))) }
}

fn names(dir: &Path) -> Result<Vec<String>> {
    let mut names: Vec<String> = files(dir, "toml")?
        .iter()
        .filter_map(|p| Some(p.file_stem()?.to_str()?.to_owned()))
        .filter(|name| named_file(dir, name).is_ok())
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    Ok(names)
}

fn free(base: &str, taken: &[String]) -> String {
    let taken: Vec<String> = taken.iter().map(|n| n.to_lowercase()).collect();
    let mut names = std::iter::once(base.to_owned()).chain((2..).map(|n| format!("{base} {n}")));
    names.find(|n| !taken.contains(&n.to_lowercase())).expect("the sequence is endless")
}

fn rename_file(old: &Path, new: &Path, name: &str) -> Result<()> {
    // Changing only upper/lower case finds the same file on Windows.
    let lower = |path: &Path| path.to_string_lossy().to_lowercase();
    if new.exists() && lower(old) != lower(new) {
        return Err(StoreError::Exists(name.into()));
    }
    fs::rename(old, new).map_err(|source| StoreError::Io { path: old.to_owned(), source })
}

fn read(path: &Path) -> Result<Vec<u8>> {
    fs::read(path).map_err(|source| StoreError::Io { path: path.to_owned(), source })
}

/// Writes to a temporary file first, so a crash can't leave half a file.
pub(crate) fn write(path: &Path, data: &[u8]) -> Result<()> {
    let mut temp = path.as_os_str().to_owned();
    temp.push(".tmp");
    let temp = PathBuf::from(temp);
    fs::write(&temp, data)
        .and_then(|()| fs::rename(&temp, path))
        .map_err(|source| StoreError::Io { path: path.to_owned(), source })
}

fn create_dir(path: &Path) -> Result<()> {
    fs::create_dir_all(path).map_err(|source| StoreError::Io { path: path.to_owned(), source })
}

/// Files with an extension; a missing folder counts as empty.
fn files(dir: &Path, extension: &str) -> Result<Vec<PathBuf>> {
    let io = |source| StoreError::Io { path: dir.to_owned(), source };
    let entries = match fs::read_dir(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
        entries => entries.map_err(io)?,
    };
    let paths: Vec<PathBuf> = entries.map(|e| e.map(|e| e.path())).collect::<io::Result<_>>().map_err(io)?;
    Ok(paths.into_iter().filter(|p| p.extension().is_some_and(|e| e == extension)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::at(dir.path());
        assert!(store.profiles().unwrap().is_empty());
        assert!(store.devices().unwrap().is_empty());

        let config = Config { polling_hz: Some(500), ..Config::factory() };
        store.save("Path of exile", &config).unwrap();
        store.save("apex", &Config::default()).unwrap();
        assert_eq!(store.profiles().unwrap(), ["apex", "Path of exile"]);
        assert_eq!(store.load("Path of exile").unwrap(), config);

        store.set_active("apex").unwrap();
        assert!(matches!(store.rename("apex", "Path of exile"), Err(StoreError::Exists(_))));
        store.rename("apex", "Apex").unwrap();
        assert_eq!(store.active().as_deref(), Some("Apex"));
        assert_eq!(store.free_name("apex").unwrap(), "apex 2");
        assert_eq!(store.free_name(" a/b. ").unwrap(), "a-b");
        assert_eq!(store.free_name("nul").unwrap(), "Profile");
        assert!(!store.options().minimize_to_tray);
        store.set_options(&Options { minimize_to_tray: true }).unwrap();
        assert!(store.options().minimize_to_tray);
        store.delete("Apex").unwrap();
        assert_eq!(store.active(), None);
    }

    #[test]
    fn renaming_a_macro_keeps_profiles_working() {
        use crate::macros::{Binding, Step};
        let dir = tempfile::tempdir().unwrap();
        let store = Store::at(dir.path());
        let dodge = Macro { steps: vec![Step::Wait(5)] };
        store.save_macro("Dodge", &dodge).unwrap();
        store.save_macro("Jump", &Macro::default()).unwrap();
        let bound =
            |name| Config { macros: Some([("button9".into(), Binding::new(name))].into()), ..Config::factory() };
        store.save("Dune", &bound("Dodge")).unwrap();
        store.save("Apex", &bound("Jump")).unwrap();
        assert!(matches!(store.rename_macro("Dodge", "Jump"), Err(StoreError::Exists(_))));
        store.rename_macro("Dodge", "Roll").unwrap();
        assert_eq!(store.macros().unwrap(), ["Jump", "Roll"]);
        assert_eq!(store.load_macro("Roll").unwrap(), dodge);
        assert_eq!(store.load("Dune").unwrap(), bound("Roll"));
        assert_eq!(store.load("Apex").unwrap(), bound("Jump"));
        assert_eq!(store.free_macro_name("roll").unwrap(), "roll 2");
        store.delete_macro("Roll").unwrap();
        assert!(store.load_macro("Roll").is_err() && store.load_macro("../x").is_err());
    }

    #[test]
    fn unsafe_names_are_rejected() {
        let store = Store::at(Path::new("unused"));
        for bad in ["", "..", "../x", "a/b", "a\\b", "C:", " x", "x.", "nul", "COM1.x", "a\nb"] {
            assert!(store.profile_path(bad).is_err(), "{bad:?}");
        }
        assert!(store.profile_path("Modded minecraft v1.2").is_ok());
    }
}
