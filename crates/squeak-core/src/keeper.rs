//! Keeps a mouse configured.
//!
//! The mouse forgets its colours when it powers off, so something has to send
//! them again whenever it comes back. The keeper watches the connection, does
//! that, and is also how the app changes settings without blocking its window.

use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

use crate::config::{Config, Dpi, Tracking};
use crate::driver::{self, DriverError};
use crate::gg;
use crate::hid::{Device, DeviceError, Transport};
use crate::layout::DeviceProfile;
use crate::log;
use crate::mouse::{Battery, Mouse, MouseError};

const CHECK_EVERY: Duration = Duration::from_secs(2);
const BATTERY_EVERY: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Status {
    /// Name of the connected device.
    pub device: Option<String>,
    pub wireless: bool,
    pub battery: Option<Battery>,
    /// The level picked with the mouse's DPI button, counting from 1.
    pub dpi_level: Option<u32>,
    /// Why acceleration and angle snapping don't work, if they should.
    pub tracking_problem: Option<String>,
    /// SteelSeries GG is running, and changes the same mouse.
    pub gg_running: bool,
    /// Why the mouse can't be reached, or why the last change failed.
    pub problem: Option<String>,
}

struct Request {
    config: Config,
    save: bool,
}

/// Sends settings to a keeper running on its own thread. Dropping it stops the thread.
pub struct Handle(Sender<Request>);

impl Handle {
    /// Puts settings on the mouse now, or as soon as it connects.
    pub fn set(&self, config: Config, save: bool) {
        // Only fails if the thread is gone, which the status already shows.
        let _ = self.0.send(Request { config, save });
    }
}

/// Starts a keeper for connected USB mice. `on_status` runs on its thread.
#[cfg(any(target_os = "linux", windows))]
pub fn spawn(
    devices: Vec<DeviceProfile>,
    wanted: Option<Config>,
    on_status: impl FnMut(&Status) + Send + 'static,
) -> Handle {
    let (sender, receiver) = channel();
    std::thread::spawn(move || {
        Keeper::new(move || crate::hid::open(&devices), wanted).run(&receiver, on_status);
    });
    Handle(sender)
}

/// Finds every connected device that could be the mouse.
pub trait Finder<T>: FnMut() -> Result<Vec<Device<T>>, DeviceError> {}
impl<T, F: FnMut() -> Result<Vec<Device<T>>, DeviceError>> Finder<T> for F {}

type Tune = fn(&DeviceProfile, &Tracking, &Dpi) -> Result<(), DriverError>;

pub struct Keeper<T, F> {
    find: F,
    mouse: Option<Mouse<T>>,
    wanted: Option<Config>,
    /// What the mouse has been told since it connected.
    sent: Config,
    /// Survives reconnecting, because setting it again may restart the mouse.
    polling_hz: Option<u32>,
    save_pending: bool,
    tune: Tune,
    gg_running: fn() -> bool,
    /// The driver still needs the current settings.
    tune_pending: bool,
    battery_due: Instant,
    status: Status,
}

impl<T: Transport, F: Finder<T>> Keeper<T, F> {
    pub fn new(find: F, wanted: Option<Config>) -> Self {
        Keeper {
            find,
            mouse: None,
            wanted,
            sent: Config::default(),
            polling_hz: None,
            save_pending: false,
            tune: driver::tune,
            gg_running: gg::running,
            tune_pending: false,
            battery_due: Instant::now(),
            status: Status::default(),
        }
    }

    fn run(mut self, requests: &Receiver<Request>, mut on_status: impl FnMut(&Status)) {
        let mut reported = None;
        loop {
            self.check();
            if reported.as_ref() != Some(&self.status) {
                on_status(&self.status);
                reported = Some(self.status.clone());
            }
            match requests.recv_timeout(CHECK_EVERY) {
                Ok(mut request) => {
                    // While a slider moves, only the latest position matters.
                    while let Ok(newer) = requests.try_recv() {
                        request = Request { save: request.save | newer.save, ..newer };
                    }
                    self.set(request.config, request.save);
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    pub fn status(&self) -> &Status {
        &self.status
    }

    /// Changes what the mouse should be set to.
    pub fn set(&mut self, config: Config, save: bool) {
        self.wanted = Some(config);
        self.save_pending |= save;
        self.push();
    }

    /// Notices the mouse coming and going, and refreshes the battery level.
    pub fn check(&mut self) {
        let gg_running = (self.gg_running)();
        if self.status.gg_running && !gg_running {
            // Anything may be different on the mouse now.
            self.sent = Config::default();
            self.push();
        }
        self.talk();
        self.status.gg_running = gg_running;
    }

    fn talk(&mut self) {
        if let Some(mouse) = &mut self.mouse {
            match mouse.connected() {
                Ok(true) => {}
                Ok(false) => self.lost(DeviceError::Unreachable.into()),
                Err(e) => self.lost(e),
            }
        }
        if let Some(level) = self.mouse.as_mut().and_then(|m| m.0.new_dpi_level.take()) {
            let levels = self.sent.dpi.as_ref().map_or(0, |dpi| dpi.levels.len());
            // Right after switching profiles it can be about the previous one.
            if usize::from(level) < levels {
                self.status.dpi_level = Some(u32::from(level) + 1);
                self.tune_pending = true;
            }
        }
        if self.mouse.is_none() {
            match self.connect() {
                Ok(mouse) => {
                    self.status = Status {
                        device: Some(mouse.0.profile.name.clone()),
                        wireless: mouse.is_wireless(),
                        ..Status::default()
                    };
                    self.mouse = Some(mouse);
                    self.sent = Config { polling_hz: self.polling_hz, ..Config::default() };
                    self.battery_due = Instant::now();
                    self.push();
                }
                Err(e) => self.lost(e),
            }
        }
        // Keeps trying, because the driver may be installed later, and attaches
        // a moment after the mouse connects.
        self.tune();
        if let Some(mouse) = &mut self.mouse
            && Instant::now() >= self.battery_due
        {
            self.battery_due = Instant::now() + BATTERY_EVERY;
            // A missed reading is harmless; the connection check catches real trouble.
            if let Ok(battery) = mouse.battery() {
                self.status.battery = Some(battery);
            }
        }
    }

    fn connect(&mut self) -> Result<Mouse<T>, MouseError> {
        let mut mice: Vec<_> = (self.find)()?.into_iter().map(Mouse).collect();
        // A cable wins over a dongle, since both can be plugged in.
        mice.sort_by_key(Mouse::is_wireless);
        let mut problem = DeviceError::NotFound.into();
        for mut mouse in mice {
            match mouse.connected() {
                Ok(true) => return Ok(mouse),
                Ok(false) => problem = DeviceError::Unreachable.into(),
                Err(e) => problem = e,
            }
        }
        Err(problem)
    }

    fn lost(&mut self, why: MouseError) {
        if self.mouse.is_some() {
            log::line(|| format!("lost the mouse: {why}"));
        }
        self.mouse = None;
        self.status = Status { problem: Some(why.to_string()), ..Status::default() };
    }

    fn tune(&mut self) {
        let (true, Some(mouse), Some(wanted)) = (self.tune_pending, &self.mouse, &self.wanted) else { return };
        let Some(tracking) = &wanted.tracking else { return };
        let mut dpi = wanted.dpi.clone().unwrap_or(Dpi { levels: vec![800], active: 1 });
        // How fast the mouse moves can only be told from its current DPI.
        dpi.active = self.status.dpi_level.unwrap_or(dpi.active);
        let result = (self.tune)(&mouse.0.profile, tracking, &dpi);
        log::line(|| format!("driver: {tracking:?} at level {} of {:?}: {result:?}", dpi.active, dpi.levels));
        self.tune_pending = result.is_err();
        self.status.tracking_problem = result.err().map(|e| e.to_string());
    }

    /// Sends whatever the mouse doesn't have yet.
    fn push(&mut self) {
        let (Some(mouse), Some(wanted)) = (&mut self.mouse, &self.wanted) else { return };
        let changes = wanted.changes_since(&self.sent);
        match mouse.apply(&changes, self.save_pending) {
            Ok(()) => {
                self.sent = wanted.clone();
                self.polling_hz = wanted.polling_hz.or(self.polling_hz);
                self.save_pending = false;
                self.status.problem = None;
                if changes.dpi.is_some() {
                    self.status.dpi_level = None;
                }
                self.tune_pending |= changes.tracking.is_some() || changes.dpi.is_some();
                self.tune();
            }
            Err(MouseError::Invalid(why)) => {
                // Nothing was sent. Don't save this later without being asked again.
                self.save_pending = false;
                self.status.problem = Some(why);
            }
            // Some of it may have arrived; reconnecting sends everything again.
            Err(e) => self.lost(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;
    use crate::layout::{Command, Field, Kind, Rule};

    /// A pretend dongle whose mouse can be switched on and off.
    #[derive(Default)]
    struct World {
        on: bool,
        pending: Option<Vec<u8>>,
        sent: Vec<u8>,
        /// How many replies get lost.
        lose: u32,
    }

    const NOTHING: [u8; 0] = [];
    const STATUS: u8 = 1;
    const BATTERY: u8 = 2;
    const SLEEP: u8 = 3;
    const POLLING: u8 = 4;
    const SAVE: u8 = 5;
    const RESOLUTION: u8 = 6;

    struct Fake(Rc<RefCell<World>>);

    impl Transport for Fake {
        fn write(&mut self, report: &[u8]) -> Result<(), DeviceError> {
            let mut world = self.0.borrow_mut();
            let op = report[1];
            let answer = match op {
                STATUS => [0, op, world.on.into()],
                _ if !world.on => [0, 0x40, 0],
                BATTERY => [0, op, 21],
                _ => {
                    world.sent.push(op);
                    [0, op, 0]
                }
            };
            if op == SLEEP && world.lose > 0 {
                world.lose -= 1;
                return Ok(());
            }
            world.pending = Some(answer.to_vec());
            Ok(())
        }

        fn read(&mut self, _: Duration) -> Result<Option<Vec<u8>>, DeviceError> {
            Ok(self.0.borrow_mut().pending.take())
        }
    }

    fn profile() -> DeviceProfile {
        let field = |name: &str, rule| Field { name: name.into(), kind: Kind::U8, repeat: 1, rule };
        let command = |op: u8, data: Option<Field>, result: &str| Command {
            report_len: 9,
            request: [field("report_id", Rule::Constant(0)), field("command", Rule::Constant(op.into()))]
                .into_iter()
                .chain(data)
                .collect(),
            reply: vec![field("report_id", Rule::Any), field("command_readback", Rule::Any), field(result, Rule::Any)],
        };
        let timeout = Field { name: "timeout".into(), kind: Kind::U32, repeat: 1, rule: Rule::Any };
        let mut resolution = command(RESOLUTION, None, "err_val");
        let names = ["num_cpi_levels", "active_level_index", "resolution_1", "resolution_2", "resolution_3"];
        resolution.request.extend(names.map(|name| field(name, Rule::Any)));
        let commands = [
            ("fw_version_dongle", command(9, None, "err_val")),
            ("read_connection_status", command(STATUS, None, "status")),
            ("read_battery_status", command(BATTERY, None, "status")),
            ("power_saving_timeout", command(SLEEP, Some(timeout), "err_val")),
            ("polling_rate", command(POLLING, Some(field("level", Rule::OneOf(vec![0, 1, 2, 3]))), "err_val")),
            ("save_to_flash", command(SAVE, None, "err_val")),
            ("batch_resolution", resolution),
        ];
        DeviceProfile {
            name: "fake".into(),
            vendor_id: 1,
            product_id: 2,
            usage_page: 3,
            usage: 4,
            commands: commands.map(|(name, command)| (name.to_owned(), command)).into(),
            dpi_table: [(400, 4), (800, 8), (1600, 16)].into(),
        }
    }

    fn keeper(world: &Rc<RefCell<World>>, wanted: Option<Config>) -> Keeper<Fake, impl Finder<Fake> + use<>> {
        let world = world.clone();
        Keeper::new(move || Ok(vec![Device::new(profile(), Fake(world.clone()))]), wanted)
    }

    fn settings(sleep: u32, hz: u32) -> Config {
        Config { sleep_minutes: Some(sleep), polling_hz: Some(hz), ..Config::default() }
    }

    fn take(world: &Rc<RefCell<World>>) -> Vec<u8> {
        std::mem::take(&mut world.borrow_mut().sent)
    }

    #[test]
    fn resends_settings_when_the_mouse_comes_back() {
        let world = Rc::new(RefCell::new(World { on: true, ..World::default() }));
        let mut keeper = keeper(&world, Some(settings(5, 1000)));
        keeper.check();
        assert_eq!(take(&world), [SLEEP, POLLING]);
        assert_eq!(keeper.status().battery, Some(Battery { percent: 100, charging: false }));
        keeper.check();
        assert_eq!(take(&world), NOTHING, "nothing to do while it stays connected");

        world.borrow_mut().on = false;
        keeper.check();
        assert!(keeper.status().device.is_none() && keeper.status().problem.is_some());
        world.borrow_mut().on = true;
        keeper.check();
        assert_eq!(take(&world), [SLEEP], "polling rate is not repeated");
        assert_eq!(keeper.status().problem, None);
    }

    #[test]
    fn sends_only_changes_and_saves_once() {
        let world = Rc::new(RefCell::new(World { on: true, ..World::default() }));
        let mut keeper = keeper(&world, None);
        keeper.check();
        assert_eq!(take(&world), NOTHING, "leaves the mouse alone until asked");
        keeper.set(settings(5, 1000), false);
        assert_eq!(take(&world), [SLEEP, POLLING]);
        keeper.set(settings(6, 1000), true);
        assert_eq!(take(&world), [SLEEP, SAVE]);
        keeper.set(settings(99, 1000), true);
        assert_eq!(take(&world), NOTHING, "bad values are not sent");
        assert!(keeper.status().device.is_some() && keeper.status().problem.is_some());
        keeper.set(settings(6, 1000), false);
        assert_eq!(take(&world), NOTHING, "and the failed save is forgotten");
    }

    #[test]
    fn tracking_waits_for_the_driver_and_survives_reconnecting() {
        use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
        static CALLS: AtomicU32 = AtomicU32::new(0);
        let world = Rc::new(RefCell::new(World { on: true, ..World::default() }));
        let tracking = Some(Tracking { acceleration: 3, ..Tracking::default() });
        let dpi = Some(Dpi { levels: vec![400, 800, 1600], active: 1 });
        let mut keeper = keeper(&world, Some(Config { tracking, dpi, ..Config::default() }));
        keeper.tune = |_, _, _| Err(DriverError::Missing);
        keeper.check();
        assert!(keeper.status().tracking_problem.is_some());
        assert!(keeper.status().device.is_some() && keeper.status().problem.is_none());

        keeper.tune = |_, t, _| {
            assert_eq!(t.acceleration, 3);
            CALLS.fetch_add(1, Relaxed);
            Ok(())
        };
        keeper.check();
        keeper.check();
        assert_eq!((CALLS.load(Relaxed), keeper.status().tracking_problem.as_ref()), (1, None));
        world.borrow_mut().on = false;
        keeper.check();
        world.borrow_mut().on = true;
        keeper.check();
        assert_eq!(CALLS.load(Relaxed), 2);

        // The DPI button changes what the driver has to know.
        keeper.tune = |_, _, dpi| {
            assert_eq!(dpi.active, 3);
            CALLS.fetch_add(1, Relaxed);
            Ok(())
        };
        world.borrow_mut().pending = Some(vec![0, 0xad, 0, 2]);
        keeper.check();
        keeper.check();
        assert_eq!((CALLS.load(Relaxed), keeper.status().dpi_level), (3, Some(3)));
        // There is no sixth level.
        world.borrow_mut().pending = Some(vec![0, 0xad, 0, 5]);
        keeper.check();
        assert_eq!((CALLS.load(Relaxed), keeper.status().dpi_level), (3, Some(3)));
    }

    #[test]
    fn settings_are_sent_again_after_gg_closes() {
        let world = Rc::new(RefCell::new(World { on: true, ..World::default() }));
        let mut keeper = keeper(&world, Some(settings(5, 1000)));
        keeper.gg_running = || true;
        keeper.check();
        assert_eq!(take(&world), [SLEEP, POLLING]);
        keeper.check();
        assert!(keeper.status().gg_running);
        assert_eq!(take(&world), NOTHING);
        keeper.gg_running = || false;
        keeper.check();
        assert!(!keeper.status().gg_running);
        assert_eq!(take(&world), [SLEEP, POLLING]);
    }

    #[test]
    fn a_lost_reply_is_not_a_lost_mouse() {
        let world = Rc::new(RefCell::new(World { on: true, lose: 2, ..World::default() }));
        let mut keeper = keeper(&world, Some(Config { sleep_minutes: Some(5), ..Config::default() }));
        keeper.check();
        assert_eq!(take(&world), [SLEEP; 3]);
        assert!(keeper.status().device.is_some() && keeper.status().problem.is_none());

        // After too many, it starts over by itself.
        world.borrow_mut().lose = 3;
        keeper.set(Config { sleep_minutes: Some(6), ..Config::default() }, false);
        assert!(keeper.status().problem.is_some());
        keeper.check();
        assert!(keeper.status().device.is_some() && keeper.status().problem.is_none());
    }

    #[test]
    fn changes_made_while_away_are_saved_on_return() {
        let world = Rc::new(RefCell::new(World::default()));
        let mut keeper = keeper(&world, None);
        keeper.check();
        keeper.set(settings(5, 500), true);
        assert_eq!(take(&world), NOTHING);
        world.borrow_mut().on = true;
        keeper.check();
        assert_eq!(take(&world), [SLEEP, POLLING, SAVE]);
    }
}
