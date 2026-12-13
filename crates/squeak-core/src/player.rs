//! Plays macros when the mouse sends their signal keys.

use std::collections::BTreeMap;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::log;
use crate::macros::{Binding, Direction, Input, Macro, Play, Step};

#[cfg(target_os = "linux")]
#[path = "player/linux.rs"]
mod system;
#[cfg(windows)]
#[path = "player/windows.rs"]
mod system;

/// Where played input goes.
pub trait Output {
    fn set(&mut self, input: Input, pressed: bool);
    fn scroll(&mut self, direction: Direction);
}

/// Macros by button, counting from 0.
pub type Bindings = BTreeMap<usize, (Binding, Macro)>;

/// Repeating without any pause would flood the system.
const SHORTEST_PAUSE: Duration = Duration::from_millis(1);

/// A macro being played.
struct Running {
    button: usize,
    next: usize,
    due: Instant,
    /// Passes after this one; `None` means until stopped.
    left: Option<u32>,
    held: Vec<Input>,
}

struct Engine<O> {
    bindings: Bindings,
    output: O,
    /// Buttons that are down, to ignore the keyboard's automatic repeats.
    down: Vec<usize>,
    running: Vec<Running>,
}

impl<O: Output> Engine<O> {
    fn new(output: O) -> Self {
        Engine { bindings: Bindings::new(), output, down: vec![], running: vec![] }
    }

    fn set(&mut self, bindings: Bindings) {
        if self.bindings != bindings {
            self.stop(|_| true);
            self.bindings = bindings;
        }
    }

    fn signal(&mut self, button: usize, pressed: bool, now: Instant) {
        if self.down.contains(&button) == pressed {
            return;
        }
        if pressed {
            self.down.push(button)
        } else {
            self.down.retain(|&b| b != button)
        }
        let Some((binding, _)) = self.bindings.get(&button) else { return };
        let (play, times) = (binding.play, binding.times.max(1));
        let starts = pressed != (binding.on_release && play != Play::WhileHeld);
        let running = self.running.iter_mut().find(|r| r.button == button);
        let left = match (play, starts, running) {
            // A pass that began is finished, so even a short tap does something.
            (Play::WhileHeld, false, Some(running)) => {
                running.left = Some(0);
                return;
            }
            // Pressed again before that pass ended.
            (Play::WhileHeld, true, Some(running)) => {
                running.left = None;
                return;
            }
            (Play::Toggle, true, Some(_)) => return self.stop(|r| r.button == button),
            (_, false, _) | (_, _, Some(_)) => return,
            (Play::Once, ..) => Some(0),
            (Play::Repeat, ..) => Some(times - 1),
            (Play::WhileHeld | Play::Toggle, ..) => None,
        };
        self.running.push(Running { button, next: 0, due: now, left, held: vec![] });
    }

    /// Plays everything that is due. Returns when there will be more to do.
    fn advance(&mut self, now: Instant) -> Option<Instant> {
        let Engine { bindings, output, running, .. } = self;
        running.retain_mut(|run| {
            let Some((binding, played)) = bindings.get(&run.button) else { return false };
            // After the computer slept, don't rush through what was missed.
            if now.saturating_duration_since(run.due) > Duration::from_secs(1) {
                run.due = now;
            }
            while run.due <= now {
                let Some(&step) = played.steps.get(run.next) else {
                    release(&mut run.held, output);
                    if run.left == Some(0) || played.steps.is_empty() {
                        return false;
                    }
                    run.left = run.left.map(|left| left - 1);
                    run.next = 0;
                    run.due += Duration::from_millis(binding.pause.into()).max(SHORTEST_PAUSE);
                    continue;
                };
                run.next += 1;
                match step {
                    // Counted from when it was due, so delays don't add up.
                    Step::Wait(ms) => run.due += Duration::from_millis(ms.into()),
                    Step::Scroll(direction) => output.scroll(direction),
                    Step::Press(input) => {
                        if !run.held.contains(&input) {
                            run.held.push(input);
                        }
                        output.set(input, true);
                    }
                    Step::Release(input) => {
                        run.held.retain(|&h| h != input);
                        output.set(input, false);
                    }
                }
            }
            true
        });
        self.running.iter().map(|r| r.due).min()
    }

    fn stop(&mut self, which: impl Fn(&Running) -> bool) {
        let output = &mut self.output;
        self.running.retain_mut(|run| {
            let stop = which(run);
            if stop {
                release(&mut run.held, output);
            }
            !stop
        });
    }
}

fn release(held: &mut Vec<Input>, output: &mut impl Output) {
    while let Some(input) = held.pop() {
        output.set(input, false);
    }
}

pub(crate) enum Event {
    Bindings(Bindings),
    Signal { button: usize, pressed: bool },
    Quit,
}

/// Plays macros on a thread of its own. Nothing is started before there is a
/// macro to play. Dropping this releases everything that is held.
#[derive(Default)]
pub struct Player(Option<(Sender<Event>, JoinHandle<()>)>);

impl Player {
    /// Replaces all bindings. Macros that are playing stop, unless nothing changed.
    pub fn set(&mut self, bindings: Bindings) -> Result<(), String> {
        if self.0.is_none() {
            if bindings.is_empty() {
                return Ok(());
            }
            let (sender, events) = channel();
            let engine = Engine::new(system::Keyboard::new()?);
            system::listen(sender.clone())?;
            self.0 = Some((sender, std::thread::spawn(move || run(engine, &events))));
        }
        let Some((events, _)) = &self.0 else { return Ok(()) };
        system::claim(bindings.keys().fold(0, |mask, button| mask | 1 << button));
        events.send(Event::Bindings(bindings)).map_err(|_| "macros stopped working; restart squeak".to_owned())
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        if let Some((events, thread)) = self.0.take() {
            system::claim(0);
            // If the thread is gone there is nothing left to release.
            let _ = events.send(Event::Quit);
            let _ = thread.join();
        }
    }
}

fn run(mut engine: Engine<impl Output>, events: &Receiver<Event>) {
    /// Waiting for an event can take this much longer than asked on Windows,
    /// while sleeping is exact. So short waits are slept through in small bits.
    const INEXACT: Duration = Duration::from_millis(20);
    const BIT: Duration = Duration::from_millis(2);
    loop {
        let event = match engine.advance(Instant::now()).map(|due| due.saturating_duration_since(Instant::now())) {
            None => events.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(wait) if wait > INEXACT => events.recv_timeout(wait - INEXACT),
            Some(wait) => {
                std::thread::sleep(wait.min(BIT));
                events.try_recv().map_err(|e| match e {
                    TryRecvError::Empty => RecvTimeoutError::Timeout,
                    TryRecvError::Disconnected => RecvTimeoutError::Disconnected,
                })
            }
        };
        match event {
            Ok(Event::Bindings(bindings)) => engine.set(bindings),
            Ok(Event::Signal { button, pressed }) => {
                log::line(|| format!("macro button {} {}", button + 1, if pressed { "pressed" } else { "released" }));
                engine.signal(button, pressed, Instant::now());
            }
            Err(RecvTimeoutError::Timeout) => {}
            Ok(Event::Quit) | Err(RecvTimeoutError::Disconnected) => {
                engine.stop(|_| true);
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Paper(Vec<String>);

    impl Output for Paper {
        fn set(&mut self, input: Input, pressed: bool) {
            self.0.push(format!("{}{}", if pressed { "+" } else { "-" }, input.name()));
        }
        fn scroll(&mut self, direction: Direction) {
            self.0.push(direction.name().into());
        }
    }

    /// A macro on the first button that holds A for 10 ms.
    struct Desk {
        engine: Engine<Paper>,
        start: Instant,
    }

    impl Desk {
        fn new(play: Play, change: impl FnOnce(&mut Binding)) -> Self {
            let mut binding = Binding { play, times: 3, pause: 5, ..Binding::new("test") };
            change(&mut binding);
            let a = Input::Key(4);
            let mut engine = Engine::new(Paper::default());
            let steps = vec![Step::Press(a), Step::Wait(10), Step::Release(a)];
            engine.set([(0, (binding, Macro { steps }))].into());
            Desk { engine, start: Instant::now() }
        }

        fn at(&self, ms: u64) -> Instant {
            self.start + Duration::from_millis(ms)
        }

        fn signal(&mut self, ms: u64, pressed: bool) {
            self.engine.signal(0, pressed, self.at(ms));
        }

        /// What gets typed by then, as one text.
        fn typed(&mut self, ms: u64) -> String {
            self.engine.advance(self.at(ms));
            std::mem::take(&mut self.engine.output.0).join(" ")
        }
    }

    #[test]
    fn plays_once_per_press() {
        let mut desk = Desk::new(Play::Once, |_| {});
        desk.signal(0, true);
        desk.signal(1, true);
        assert_eq!(desk.typed(9), "+a");
        assert_eq!(desk.typed(10), "-a");
        desk.signal(20, true);
        assert_eq!(desk.typed(40), "", "keyboards repeat held keys");
        desk.signal(50, false);
        desk.signal(60, true);
        assert_eq!(desk.typed(99), "+a -a");

        let mut desk = Desk::new(Play::Once, |b| b.on_release = true);
        desk.signal(0, true);
        assert_eq!(desk.typed(50), "");
        desk.signal(50, false);
        assert_eq!(desk.typed(99), "+a -a");
    }

    #[test]
    fn repeats_a_number_of_times() {
        let mut desk = Desk::new(Play::Repeat, |_| {});
        desk.signal(0, true);
        desk.signal(1, false);
        assert_eq!(desk.typed(14), "+a -a");
        assert_eq!(desk.typed(39), "+a -a +a");
        assert_eq!(desk.typed(900), "-a");
        assert!(desk.engine.running.is_empty());
    }

    #[test]
    fn repeats_while_held_and_finishes() {
        let mut desk = Desk::new(Play::WhileHeld, |_| {});
        desk.signal(0, true);
        assert_eq!(desk.typed(17), "+a -a +a");
        desk.signal(18, false);
        assert_eq!(desk.typed(500), "-a");
        desk.signal(600, true);
        desk.signal(601, false);
        assert_eq!(desk.typed(900), "+a -a", "a tap plays it once");
        desk.signal(1000, true);
        desk.typed(1002);
        desk.signal(1003, false);
        desk.signal(1004, true);
        assert_eq!(desk.typed(1016), "-a +a", "pressed again in time, it goes on");
    }

    #[test]
    fn toggles_and_never_leaves_keys_down() {
        let mut desk = Desk::new(Play::Toggle, |_| {});
        desk.signal(0, true);
        desk.signal(1, false);
        assert_eq!(desk.typed(17), "+a -a +a");
        desk.signal(18, true);
        assert_eq!(desk.typed(500), "-a");
        desk.signal(501, false);
        desk.signal(510, true);
        assert_eq!(desk.typed(511), "+a");
        desk.engine.set(Bindings::new());
        assert_eq!(desk.typed(900), "-a", "another profile was opened");
        desk.signal(901, false);
        desk.signal(902, true);
        assert_eq!(desk.typed(999), "");
    }

    #[test]
    fn copes_with_endless_and_empty_macros_and_a_sleeping_computer() {
        let scroll = |play| {
            let mut desk = Desk::new(play, |b| b.pause = 0);
            let binding = desk.engine.bindings[&0].0.clone();
            desk.engine.set([(0, (binding, Macro { steps: vec![Step::Scroll(Direction::Up)] }))].into());
            desk.signal(0, true);
            desk
        };
        let mut desk = scroll(Play::Toggle);
        assert_eq!(desk.typed(4), "up up up up up");
        assert_eq!(desk.typed(3_600_000), "up");

        let mut desk = Desk::new(Play::Toggle, |_| {});
        let binding = desk.engine.bindings[&0].0.clone();
        desk.engine.set([(0, (binding, Macro::default()))].into());
        desk.signal(0, true);
        assert_eq!(desk.typed(50), "");
        assert!(desk.engine.running.is_empty());
    }
}
