//! Plays the sounds on a thread of its own, so that nobody waits for a sound
//! device.

use std::collections::HashSet;
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::time::Duration;

use super::{system, Cue};

/// Plays sounds, or is asked to in a test.
pub trait CuePlayer: Send {
    /// Play a sound after some time, at a volume from 0 to 1.
    fn play(&mut self, cue: Cue, volume: f32, after: Duration);
    /// Whether sounds may come at any moment.  Otherwise the sound device
    /// isn't kept.
    fn stay_ready(&mut self, ready: bool);
}

enum Order {
    Play(Cue, f32, Duration),
    Ready(bool),
}

/// The sound device that games are heard from, which is the system's default
/// one: the runtime makes the headset's, or the one the user chose, the
/// default, and the user can take another one at any time.  It belongs to
/// the thread that made it.
pub(super) trait Output {
    /// Have the device ready, unless it is already.
    fn prepare(&mut self) -> Result<(), String>;
    /// Begin a sound.  The device is ready.
    fn play(&mut self, cue: Cue, volume: f32, after: Duration) -> Result<(), String>;
    /// Go on with what is played, which takes a few milliseconds.  Returns
    /// whether there is more to do.  With `stay`, more sounds may come, and
    /// the device may be kept awake for them for a while.
    fn go_on(&mut self, stay: bool) -> Result<bool, String>;
    /// Give the device back.
    fn release(&mut self);
}

/// Plays the sounds on the PC.
pub struct Player {
    /// `None` when there is no thread.
    orders: Option<Sender<Order>>,
}

impl Player {
    /// Start the thread.  It sleeps until there is something to play.
    pub fn start() -> Self {
        Self::with(|| Box::new(system::Device::new()))
    }

    fn with(output: impl FnOnce() -> Box<dyn Output> + Send + 'static) -> Self {
        let (orders, heard) = channel();
        let thread = std::thread::Builder::new().name("openvrx-cues".into());
        let started = thread.spawn(move || Work::new(output()).run(&heard));
        if let Err(error) = &started {
            tracing::warn!(%error, "no thread for the dashboard's sounds, so there are none");
        }
        Self { orders: started.ok().map(|_| orders) }
    }

    fn order(&self, order: Order) {
        // A thread that ended has said why.
        if let Some(orders) = &self.orders {
            let _ = orders.send(order);
        }
    }
}

impl CuePlayer for Player {
    fn play(&mut self, cue: Cue, volume: f32, after: Duration) {
        self.order(Order::Play(cue, volume, after));
    }

    fn stay_ready(&mut self, ready: bool) {
        self.order(Order::Ready(ready));
    }
}

/// What the thread does.
struct Work {
    output: Box<dyn Output>,
    ready: bool,
    playing: bool,
    /// What went wrong so far, each of which is logged once.
    said: HashSet<String>,
}

impl Work {
    fn new(output: Box<dyn Output>) -> Self {
        Self { output, ready: false, playing: false, said: HashSet::new() }
    }

    /// Work until nobody is there to give orders, and what plays has ended.
    fn run(&mut self, orders: &Receiver<Order>) {
        let mut more = true;
        loop {
            if !self.playing {
                let Ok(order) = orders.recv() else { return };
                self.take(order);
            }
            loop {
                match orders.try_recv() {
                    Ok(order) => self.take(order),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) if !self.playing => return,
                    Err(TryRecvError::Disconnected) => {
                        more = false;
                        break;
                    }
                }
            }
            if self.playing {
                self.go_on(more && self.ready);
            }
        }
    }

    fn take(&mut self, order: Order) {
        match order {
            Order::Play(cue, volume, after) => self.play(cue, volume, after),
            Order::Ready(ready) => {
                self.ready = ready;
                if ready {
                    self.prepare();
                } else if !self.playing {
                    self.output.release();
                }
            }
        }
    }

    /// Open the device before it is needed.
    fn prepare(&mut self) {
        if self.ready && !self.playing {
            if let Err(problem) = self.output.prepare() {
                self.say(problem);
            }
        }
    }

    fn play(&mut self, cue: Cue, volume: f32, after: Duration) {
        let mut begin = || self.output.prepare().and_then(|()| self.output.play(cue, volume, after));
        // A device that was pulled out is noticed only now; the second time
        // another one is taken.
        let begun = begin().or_else(|problem| {
            tracing::debug!(problem, "the sound device is opened again");
            self.output.release();
            self.output.prepare().and_then(|()| self.output.play(cue, volume, after))
        });
        match begun {
            Ok(()) => self.playing = true,
            Err(problem) => self.fail(problem),
        }
    }

    fn go_on(&mut self, stay: bool) {
        match self.output.go_on(stay) {
            Ok(playing) => self.playing = playing,
            Err(problem) => self.fail(problem),
        }
        if !self.playing && !self.ready {
            self.output.release();
        }
    }

    fn fail(&mut self, problem: String) {
        self.playing = false;
        self.output.release();
        self.say(problem);
    }

    fn say(&mut self, problem: String) {
        if !self.said.contains(&problem) {
            tracing::warn!(problem, "a sound of the dashboard can't be played");
            self.said.insert(problem);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    /// Notes down what it is asked for; a sound takes three steps.
    #[derive(Clone, Default)]
    struct Notes {
        did: Arc<Mutex<Vec<String>>>,
        broken: Arc<Mutex<Option<String>>>,
        left: usize,
        open: bool,
        /// Stays awake as long as it may.
        wakeful: bool,
    }

    impl Notes {
        fn note(&self, what: impl Into<String>) {
            self.did.lock().unwrap().push(what.into());
        }

        fn taken(&self) -> Vec<String> {
            std::mem::take(&mut self.did.lock().unwrap())
        }
    }

    impl Output for Notes {
        fn prepare(&mut self) -> Result<(), String> {
            if let Some(problem) = self.broken.lock().unwrap().clone() {
                return Err(problem);
            }
            if !std::mem::replace(&mut self.open, true) {
                self.note("open");
            }
            Ok(())
        }

        fn play(&mut self, cue: Cue, _volume: f32, _after: Duration) -> Result<(), String> {
            self.left = 3;
            self.note(format!("{cue:?}"));
            Ok(())
        }

        fn go_on(&mut self, stay: bool) -> Result<bool, String> {
            self.left = self.left.saturating_sub(1);
            Ok(self.left > 0 || stay && self.wakeful)
        }

        fn release(&mut self) {
            if std::mem::take(&mut self.open) {
                self.note("close");
            }
        }
    }

    fn play(cue: Cue) -> Order {
        Order::Play(cue, 1.0, Duration::ZERO)
    }

    /// Give a worker its orders and let it end.
    fn work(work: &mut Work, orders: Vec<Order>) {
        let (sender, receiver) = channel();
        orders.into_iter().for_each(|order| sender.send(order).unwrap());
        drop(sender);
        work.run(&receiver);
    }

    #[test]
    fn the_device_is_open_only_while_sounds_may_come() {
        let notes = Notes::default();
        let mut thread = Work::new(Box::new(notes.clone()));
        work(&mut thread, vec![Order::Ready(false)]);
        assert!(notes.taken().is_empty(), "nothing is opened for nothing");
        work(&mut thread, vec![Order::Ready(true), play(Cue::Press), Order::Ready(false)]);
        assert_eq!(notes.taken(), ["open", "Press", "close"], "what plays ends first");
        work(&mut thread, vec![Order::Ready(true), Order::Ready(false)]);
        assert_eq!(notes.taken(), ["open", "close"]);
        work(&mut thread, vec![play(Cue::Trouble)]);
        assert_eq!(notes.taken(), ["open", "Trouble", "close"], "a single one while the dashboard is closed");
    }

    #[test]
    fn a_device_that_is_kept_awake_goes_with_the_dashboard() {
        let notes = Notes { wakeful: true, ..Notes::default() };
        let mut thread = Work::new(Box::new(notes.clone()));
        work(&mut thread, vec![Order::Ready(true), play(Cue::Press), Order::Ready(false)]);
        assert_eq!(notes.taken(), ["open", "Press", "close"]);
        // The thread ends with the dashboard too, whatever it was told last.
        work(&mut thread, vec![Order::Ready(true), play(Cue::Press)]);
        assert_eq!(notes.taken(), ["open", "Press"]);
    }

    #[test]
    fn a_missing_device_is_said_once_and_used_when_it_is_back() {
        let notes = Notes::default();
        *notes.broken.lock().unwrap() = Some("there is none".into());
        let mut thread = Work::new(Box::new(notes.clone()));
        work(&mut thread, vec![Order::Ready(true), play(Cue::Press), play(Cue::Press)]);
        assert!(notes.taken().is_empty());
        assert_eq!(thread.said.len(), 1);
        *notes.broken.lock().unwrap() = None;
        work(&mut thread, vec![play(Cue::Press)]);
        assert_eq!(notes.taken(), ["open", "Press"]);
    }

    #[test]
    fn the_thread_plays_what_it_was_asked_for_before_it_ends() {
        let notes = Notes::default();
        let output = notes.clone();
        let mut player = Player::with(move || Box::new(output));
        player.play(Cue::Close, 1.0, Duration::ZERO);
        drop(player);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while notes.did.lock().unwrap().len() < 3 {
            assert!(std::time::Instant::now() < deadline, "{:?}", notes.taken());
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(notes.taken(), ["open", "Close", "close"]);
    }
}
