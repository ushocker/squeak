//! All profiles and macros in one file, for moving to another computer.
//!
//! Device definitions stay out, because they come from the user's copy of GG.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::macros::Macro;
use crate::store::{Store, StoreError, load_toml, write};

const VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Backup {
    /// Also tells these files from others.
    squeak_backup: u32,
    #[serde(default)]
    macros: BTreeMap<String, Macro>,
    #[serde(default)]
    profiles: BTreeMap<String, Config>,
}

/// How many profiles and macros a file had.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Count {
    pub profiles: usize,
    pub macros: usize,
}

impl Backup {
    fn count(&self) -> Count {
        Count { profiles: self.profiles.len(), macros: self.macros.len() }
    }
}

pub fn export(store: &Store, path: &Path) -> Result<Count, StoreError> {
    let profiles = store.profiles()?.into_iter().map(|n| Ok((n.clone(), store.load(&n)?)));
    let macros = store.macros()?.into_iter().map(|n| Ok((n.clone(), store.load_macro(&n)?)));
    let backup = Backup {
        squeak_backup: VERSION,
        macros: macros.collect::<Result<_, StoreError>>()?,
        profiles: profiles.collect::<Result<_, StoreError>>()?,
    };
    write(path, toml::to_string(&backup).expect("settings always serialize").as_bytes())?;
    Ok(backup.count())
}

/// Adds everything in the file. What is there already is never replaced: the
/// same thing is skipped, and a different one with the same name gets a number.
pub fn import(store: &Store, path: &Path) -> Result<Count, StoreError> {
    let backup: Backup = load_toml(path)?;
    let count = backup.count();
    if backup.squeak_backup > VERSION {
        let reason = "it was made by a newer version of squeak".to_owned();
        return Err(StoreError::Damaged { path: path.to_owned(), reason });
    }
    let mut renamed = BTreeMap::new();
    for (name, content) in backup.macros {
        let base = store.clean_name(&name, "Macro");
        let same = |n: &String| n.starts_with(&base) && store.load_macro(n).is_ok_and(|m| m == content);
        let new = match store.macros()?.into_iter().find(same) {
            Some(existing) => existing,
            None => {
                let free = store.free_macro_name(&base)?;
                store.save_macro(&free, &content)?;
                free
            }
        };
        renamed.insert(name, new);
    }
    for (name, mut config) in backup.profiles {
        for binding in config.macros.iter_mut().flat_map(BTreeMap::values_mut) {
            if let Some(new) = renamed.get(&binding.name) {
                binding.name.clone_from(new);
            }
        }
        let base = store.clean_name(&name, "Profile");
        let same = |n: &String| n.starts_with(&base) && store.load(n).is_ok_and(|c| c == config);
        if !store.profiles()?.iter().any(same) {
            store.save(&store.free_name(&base)?, &config)?;
        }
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::macros::{Binding, Step};

    #[test]
    fn moves_everything_without_replacing_anything() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("backup.toml");
        let old = Store::at(&dir.path().join("old"));
        let wait = |ms| Macro { steps: vec![Step::Wait(ms)] };
        let bound =
            |name| Config { macros: Some([("button9".into(), Binding::new(name))].into()), ..Config::factory() };
        old.save_macro("Dodge", &wait(1)).unwrap();
        // Would be mixed up with the renamed one if names were changed in turn.
        old.save_macro("Dodge 2", &wait(2)).unwrap();
        old.save("Dune v1.2", &bound("Dodge")).unwrap();
        old.save("Apex", &bound("Dodge 2")).unwrap();
        assert_eq!(export(&old, &file).unwrap(), Count { profiles: 2, macros: 2 });

        let new = Store::at(&dir.path().join("new"));
        new.save_macro("Dodge", &wait(3)).unwrap();
        new.save("Apex", &Config::factory()).unwrap();
        for _ in 0..2 {
            assert_eq!(import(&new, &file).unwrap(), Count { profiles: 2, macros: 2 });
            assert_eq!(new.profiles().unwrap(), ["Apex", "Apex 2", "Dune v1.2"]);
            assert_eq!(new.macros().unwrap().len(), 3);
        }
        assert_eq!(new.load("Apex").unwrap(), Config::factory());
        assert_eq!(new.load_macro("Dodge").unwrap(), wait(3));
        for (profile, ms) in [("Dune v1.2", 1), ("Apex 2", 2)] {
            let name = new.load(profile).unwrap().macros.unwrap()["button9"].name.clone();
            assert_eq!(new.load_macro(&name).unwrap(), wait(ms), "{profile}");
        }
    }

    #[test]
    fn refuses_other_files_and_unsafe_names() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("backup.toml");
        let store = Store::at(&dir.path().join("store"));
        for bad in ["polling_hz = 500", "squeak_backup = 2", "squeak_backup = 1\n[profiles.x]\nwarp = 1", "\u{0}"] {
            std::fs::write(&file, bad).unwrap();
            assert!(import(&store, &file).is_err(), "{bad}");
        }
        std::fs::write(&file, "squeak_backup = 1\n[profiles.\"../../evil\"]\npolling_hz = 500").unwrap();
        import(&store, &file).unwrap();
        assert_eq!(store.profiles().unwrap().len(), 1);
        assert!(!dir.path().join("evil.toml").exists());
    }
}
