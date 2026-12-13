use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use squeak_core::config::Dpi;
use squeak_core::driver;
use squeak_core::gg;
use squeak_core::gg_profiles;
use squeak_core::hid::{self, Device, DryRun};
use squeak_core::keeper::{Keeper, Status};
use squeak_core::layout::DeviceProfile;
use squeak_core::mouse::Mouse;
use squeak_core::player::Player;
use squeak_core::store::{Store, load_config};

/// Set up SteelSeries mice without SteelSeries GG.
#[derive(Parser)]
#[command(version)]
struct Args {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Read device definitions from your own copy of SteelSeries GG.
    ///
    /// Needed once. Nothing from GG is run, and only report layouts are kept.
    Import {
        /// The GG installer (.exe), or the folder GG is installed in.
        source: PathBuf,
    },
    /// Copy your mouse profiles and macros out of SteelSeries GG.
    ///
    /// Reads GG's database without changing it.
    ImportProfiles {
        /// GG's database.db or a folder containing it. Found automatically on Windows.
        source: Option<PathBuf>,
        /// The mouse to take profiles of, as named by `squeak list`.
        #[arg(long, default_value = "aerox_5_wireless_mouse")]
        mouse: String,
    },
    /// List connected mice and devices with imported definitions.
    List,
    /// Show the battery level.
    Battery,
    /// Apply a settings file.
    Apply {
        config: PathBuf,
        /// Don't store the settings on the mouse; they last until it powers off.
        #[arg(long)]
        no_save: bool,
        /// Print the USB reports for this device instead of sending them.
        #[arg(long, value_name = "DEVICE")]
        dry_run: Option<String>,
    },
    /// Manage SteelSeries' Windows mouse driver, which acceleration and angle snapping need.
    Driver {
        #[command(subcommand)]
        action: DriverAction,
    },
    /// Keep running and send settings again whenever the mouse reconnects.
    ///
    /// The mouse forgets its colours when it powers off. Also plays macros. Not needed while the
    /// squeak app is open, which does the same.
    Watch {
        /// Settings file. Without one, uses the app's active profile.
        config: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum DriverAction {
    /// Show whether the driver is running.
    Status,
    /// Install the driver from your copy of GG. Windows will ask for permission.
    Install {
        /// The GG installer or install folder, if it wasn't imported before.
        source: Option<PathBuf>,
    },
    /// Remove the driver from Windows. GG also uses it, if you still have that.
    Remove,
}

fn main() -> Result<()> {
    let store = Store::open()?;
    match Args::parse().command {
        Command::Import { source } => import(&store, &source),
        Command::ImportProfiles { source, mouse } => {
            let imported = gg_profiles::import(&store, &mouse, source.as_deref())?;
            for found in imported.macros {
                println!("imported macro \"{}\"", found.name);
                found.notes.iter().for_each(|note| println!("    {note}"));
            }
            for profile in imported.profiles {
                println!("imported \"{}\"", profile.name);
                profile.notes.iter().for_each(|note| println!("    {note}"));
            }
            Ok(())
        }
        Command::List => list(&store),
        Command::Battery => {
            let battery = connected_mouse(&store)?.battery()?;
            println!("{}%{}", battery.percent, if battery.charging { ", charging" } else { "" });
            Ok(())
        }
        Command::Apply { config, no_save, dry_run } => apply(&store, &config, !no_save, dry_run.as_deref()),
        Command::Driver { action } => manage_driver(&store, action),
        Command::Watch { config } => watch(&store, config.as_deref()),
    }
}

fn import(store: &Store, source: &Path) -> Result<()> {
    println!("Reading {}...", source.display());
    let (saved, skipped) = store.import(source)?;
    skipped.iter().for_each(|reason| eprintln!("skipped {reason}"));
    println!("Saved {saved} device definitions");
    Ok(())
}

fn manage_driver(store: &Store, action: DriverAction) -> Result<()> {
    let restart = match action {
        DriverAction::Status => {
            println!("{}", if driver::installed() { "The driver is running" } else { "The driver is not running" });
            return Ok(());
        }
        DriverAction::Install { source } => {
            if let Some(source) = source {
                import(store, &source)?;
            }
            let folder = store.driver().context("no driver files yet; add the path of the GG installer or folder")?;
            driver::install(folder)?
        }
        DriverAction::Remove => driver::uninstall()?,
    };
    println!("Done{}", if restart { ". Restart Windows to finish" } else { "" });
    Ok(())
}

fn devices(store: &Store) -> Result<Vec<DeviceProfile>> {
    let devices = store.devices()?;
    if devices.is_empty() {
        bail!("no device definitions yet; run `squeak import <GG installer or folder>` first");
    }
    Ok(devices)
}

/// The mouse to configure. A cable wins over a dongle, since both can be plugged in.
fn connected_mouse(store: &Store) -> Result<Mouse<hid::Usb>> {
    if gg::running() {
        bail!("{}", gg::RUNNING);
    }
    let mut mice: Vec<_> = hid::open(&devices(store)?)?.into_iter().map(Mouse).collect();
    mice.sort_by_key(Mouse::is_wireless);
    for mut mouse in mice {
        if mouse.connected()? {
            return Ok(mouse);
        }
    }
    bail!("the dongle is plugged in, but the mouse is off, asleep or out of range")
}

fn list(store: &Store) -> Result<()> {
    let devices = devices(store)?;
    match hid::open(&devices) {
        Ok(found) => found.iter().for_each(|d| println!("connected: {}", d.profile.name)),
        Err(e) => println!("{e}"),
    }
    println!("\nimported definitions:");
    for d in &devices {
        println!("  {:04x}:{:04x}  {}", d.vendor_id, d.product_id, d.name);
    }
    Ok(())
}

fn apply(store: &Store, path: &Path, save: bool, dry_run: Option<&str>) -> Result<()> {
    let config = load_config(path)?;
    if let Some(name) = dry_run {
        let profile = devices(store)?.into_iter().find(|p| p.name == name);
        let profile = profile.with_context(|| format!("no definition for {name}; see `squeak list`"))?;
        let mut mouse = Mouse(Device::new(profile, DryRun::default()));
        mouse.apply(&config, save)?;
        for report in &mouse.0.transport.sent {
            let end = report.iter().rposition(|&b| b != 0).map_or(1, |i| i + 1);
            let bytes: Vec<String> = report[..end].iter().map(|b| format!("{b:02x}")).collect();
            println!("{} (+{} zeros)", bytes.join(" "), report.len() - end);
        }
        return Ok(());
    }
    let mut mouse = connected_mouse(store)?;
    mouse.apply(&config, save)?;
    if let Some(tracking) = &config.tracking {
        driver::tune(&mouse.0.profile, tracking, &config.dpi.clone().unwrap_or(Dpi { levels: vec![800], active: 1 }))?;
    }
    if config.macros.as_ref().is_some_and(|m| !m.is_empty()) {
        println!("Macros only play while the app or `squeak watch` is running");
    }
    println!("Applied {} to {}", path.display(), mouse.0.profile.name);
    Ok(())
}

fn watch(store: &Store, path: Option<&Path>) -> Result<()> {
    let devices = devices(store)?;
    let load = || match path {
        Some(path) => load_config(path).map_err(anyhow::Error::from),
        None => {
            let name = store.active().context("no active profile; give a settings file")?;
            Ok(store.load(&name)?)
        }
    };
    let mut config = load()?;
    let mut keeper = Keeper::new(|| hid::open(&devices), Some(config.clone()));
    let mut shown = Status::default();
    let mut player = Player::default();
    let mut macro_problem = None;
    println!("Watching for the mouse. Press Ctrl+C to stop.");
    loop {
        keeper.check();
        // Pick up edits. While a file is half-written or gone, keep the last good one.
        if let Ok(new) = load()
            && new != config
        {
            config = new;
            keeper.set(config.clone(), false);
        }
        let status = keeper.status();
        let mouse = devices.iter().find(|d| Some(&d.name) == status.device.as_ref());
        if let Some(mouse) = mouse {
            let problem = player.set(store.bindings(mouse, &config)).err();
            if problem != macro_problem {
                problem.iter().for_each(|p| println!("{p}"));
                macro_problem = problem;
            }
        }
        if status.gg_running && !shown.gg_running {
            println!("{}", gg::RUNNING);
        }
        if let Some(problem) = &status.tracking_problem
            && shown.tracking_problem.is_none()
        {
            println!("{problem}");
        }
        if (&status.device, &status.problem) != (&shown.device, &shown.problem) {
            match (&status.problem, &status.device) {
                (Some(problem), _) => println!("{problem}"),
                (None, Some(name)) => println!("{name} is connected and set up"),
                (None, None) => {}
            }
        }
        shown = status.clone();
        std::thread::sleep(std::time::Duration::from_secs(2));
    }
}
