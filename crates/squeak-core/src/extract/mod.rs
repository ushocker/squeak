//! Reads device specs out of a user-supplied copy of SteelSeries GG.

mod goexe;
mod nsis;
mod openpgp;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::driver;

const ENGINE: &str = "SteelSeriesEngine.exe";
const SPEC_EXT: &str = ".edevice";

#[derive(Debug, thiserror::Error)]
pub enum ExtractError {
    #[error("{path}: {source}")]
    Io { path: PathBuf, source: std::io::Error },
    #[error("not a SteelSeries GG installer: {0}")]
    BadInstaller(String),
    #[error("{0} was not found; is this a SteelSeries GG installer or install folder?")]
    Missing(&'static str),
    #[error("could not find the spec passphrase in this GG version: {0}")]
    Passphrase(String),
    #[error("could not decrypt {name}: {reason}")]
    Decrypt { name: String, reason: String },
}

/// Decrypted spec sources, keyed by name without extension.
pub type SpecSources = BTreeMap<String, String>;

/// What we use from GG.
pub struct Extracted {
    pub specs: SpecSources,
    /// The files of the Windows mouse driver by name, untouched.
    pub driver: BTreeMap<String, Vec<u8>>,
}

/// The still-encrypted inputs, straight from GG.
#[derive(Default)]
struct RawFiles {
    engine: Option<Vec<u8>>,
    specs: BTreeMap<String, Vec<u8>>,
    driver: BTreeMap<String, Vec<u8>>,
}

impl RawFiles {
    fn wants(name: &str) -> bool {
        name.eq_ignore_ascii_case(ENGINE) || name.ends_with(SPEC_EXT) || driver::FILES.contains(&name)
    }

    fn add(&mut self, name: &str, data: Vec<u8>) {
        if let Some(stem) = name.strip_suffix(SPEC_EXT) {
            self.specs.insert(stem.to_owned(), data);
        } else if driver::FILES.contains(&name) {
            self.driver.insert(name.to_owned(), data);
        } else {
            self.engine = Some(data);
        }
    }
}

/// Loads every spec and the mouse driver from a GG installer (`.exe`) or an installed GG folder.
pub fn load(source: &Path) -> Result<Extracted, ExtractError> {
    let raw = if source.is_dir() { from_folder(source)? } else { nsis::read(source)? };
    let engine = raw.engine.ok_or(ExtractError::Missing(ENGINE))?;
    if raw.specs.is_empty() {
        return Err(ExtractError::Missing("the deviceSpecifications folder"));
    }
    let passphrase = goexe::find_passphrase(&engine).map_err(ExtractError::Passphrase)?;
    let specs = raw
        .specs
        .into_iter()
        .map(|(name, data)| match openpgp::decrypt_armored(&data, &passphrase) {
            Ok(text) => Ok((name, text)),
            Err(reason) => Err(ExtractError::Decrypt { name, reason }),
        })
        .collect::<Result<_, _>>()?;
    Ok(Extracted { specs, driver: raw.driver })
}

fn from_folder(root: &Path) -> Result<RawFiles, ExtractError> {
    let mut raw = RawFiles::default();
    // The deepest files are in GG/apps/engine/driver/Win10/amd64.
    visit(root, 5, &mut raw)?;
    Ok(raw)
}

fn visit(dir: &Path, depth: u32, raw: &mut RawFiles) -> Result<(), ExtractError> {
    let io = |source| ExtractError::Io { path: dir.to_owned(), source };
    for entry in fs::read_dir(dir).map_err(io)? {
        let entry = entry.map_err(io)?;
        let kind = entry.file_type().map_err(io)?;
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if kind.is_dir() && depth > 0 {
            visit(&path, depth - 1, raw)?;
        } else if kind.is_file() && RawFiles::wants(&name) {
            let data = fs::read(&path).map_err(|source| ExtractError::Io { path, source })?;
            raw.add(&name, data);
        }
    }
    Ok(())
}
