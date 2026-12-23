//! The life of one recording as a state machine without any user interface types: events go in,
//! effects come out. The application performs the effects and reports what happened.

use std::{path::PathBuf, time::Duration};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Idle,
    /// Waiting for the user to mark an area.
    Picking,
    Counting(u8),
    /// The recorder is being opened on a worker thread.
    Starting,
    Recording {
        paused: bool,
    },
    /// The file is being finished on a worker thread.
    Stopping,
}

/// What a finished recording looks like to the user.
#[derive(Clone, Debug, PartialEq)]
pub struct Done {
    pub files: Vec<PathBuf>,
    /// The pointer log and camera file the recording created: renamed and deleted with it, never copied.
    pub aux: Vec<PathBuf>,
    pub duration: Option<Duration>,
    /// Why the recording may be shorter or poorer than expected.
    pub notice: Option<String>,
    pub recovered: bool,
}

#[derive(Debug, PartialEq)]
pub enum Event {
    /// The Record button or its shortcut: starts when idle, stops when recording.
    Toggle {
        needs_area: bool,
        countdown: bool,
    },
    Pause,
    /// The recorder paused by itself (the computer slept).
    SelfPaused,
    /// The area selector closed; `true` if the user confirmed an area.
    Picked(bool),
    /// One second of the countdown passed.
    Second,
    Started(Result<(), String>),
    /// Escape or the cancel button before the recording began.
    Cancel,
    /// The recorder ended on its own: the window closed, the disk filled up.
    Ended,
    Stopped(Result<Done, String>),
}

#[derive(Debug, PartialEq)]
pub enum Effect {
    PickArea,
    /// Show the number of seconds left.
    Countdown(u8),
    /// The countdown is over, but the recorder is still opening.
    Waiting,
    /// Open the recorder on a worker thread; with `true` the engine itself waits out the countdown, so the
    /// devices open while the number is shown.
    Start(bool),
    /// The countdown or the area selection was abandoned.
    Abort,
    Pause(bool),
    /// Finish the file, on a worker thread.
    Stop,
    Failed(String),
    Finished(Done),
}

pub const COUNTDOWN: u8 = 3;

pub struct Controller {
    phase: Phase,
    /// Remembered from the press that began the flow, for after the area was picked.
    countdown: bool,
}

impl Controller {
    pub fn new() -> Self {
        Self { phase: Phase::Idle, countdown: false }
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    pub fn on(&mut self, event: Event) -> Vec<Effect> {
        use Effect::*;
        use Phase::*;
        match (self.phase, event) {
            (Idle, Event::Toggle { needs_area: true, countdown }) => {
                self.countdown = countdown;
                self.phase = Picking;
                vec![PickArea]
            }
            (Idle, Event::Toggle { countdown, .. }) => {
                self.countdown = countdown;
                self.begin()
            }
            (Picking, Event::Picked(true)) => self.begin(),
            (Picking, Event::Picked(false) | Event::Cancel) => self.abort(),
            (Counting(1), Event::Second) => {
                self.phase = Starting;
                vec![Waiting]
            }
            (Counting(n), Event::Second) => {
                self.phase = Counting(n - 1);
                vec![Countdown(n - 1)]
            }
            (Counting(_), Event::Cancel | Event::Toggle { .. }) | (Starting, Event::Cancel) => self.abort(),
            (Counting(_) | Starting, Event::Started(Ok(()))) => {
                self.phase = Recording { paused: false };
                vec![]
            }
            (Counting(_) | Starting, Event::Started(Err(why))) => {
                self.phase = Idle;
                vec![Failed(why)]
            }
            (Recording { paused }, Event::Pause) => {
                self.phase = Recording { paused: !paused };
                vec![Pause(!paused)]
            }
            (Recording { .. }, Event::SelfPaused) => {
                self.phase = Recording { paused: true };
                vec![]
            }
            (Recording { .. }, Event::Toggle { .. } | Event::Ended) => {
                self.phase = Stopping;
                vec![Stop]
            }
            (Stopping, Event::Stopped(result)) => {
                self.phase = Idle;
                vec![result.map_or_else(Failed, Finished)]
            }
            // Everything else is a press that came too early or too late.
            _ => vec![],
        }
    }

    fn begin(&mut self) -> Vec<Effect> {
        if self.countdown {
            self.phase = Phase::Counting(COUNTDOWN);
            // The toolbar is up before the start, so that a start that fails at once can take it down again.
            vec![Effect::Countdown(COUNTDOWN), Effect::Start(true)]
        } else {
            self.phase = Phase::Starting;
            vec![Effect::Start(false)]
        }
    }

    fn abort(&mut self) -> Vec<Effect> {
        self.phase = Phase::Idle;
        vec![Effect::Abort]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Effect::*;

    const PRESS: Event = Event::Toggle { needs_area: false, countdown: true };

    fn done() -> Done {
        Done {
            files: vec!["a.mp4".into()],
            aux: Vec::new(),
            duration: Some(Duration::from_secs(5)),
            notice: None,
            recovered: false,
        }
    }

    fn run(c: &mut Controller, events: Vec<Event>) -> Vec<Effect> {
        events.into_iter().flat_map(|e| c.on(e)).collect()
    }

    /// The engine pauses by itself after a system sleep; the first press of Pause/Resume must then resume.
    #[test]
    fn the_first_press_after_the_recorder_paused_itself_resumes() {
        let mut c = Controller::new();
        run(&mut c, vec![Event::Toggle { needs_area: false, countdown: false }, Event::Started(Ok(()))]);
        assert_eq!(run(&mut c, vec![Event::SelfPaused, Event::Pause]), [Pause(false)]);
    }

    #[test]
    fn a_recording_with_countdown_runs_from_press_to_result() {
        let mut c = Controller::new();
        let effects = run(
            &mut c,
            vec![
                PRESS,
                Event::Second,
                Event::Second,
                Event::Second,
                Event::Started(Ok(())),
                Event::Pause,
                Event::Pause,
                Event::Toggle { needs_area: false, countdown: true },
                Event::Stopped(Ok(done())),
            ],
        );
        assert_eq!(
            effects,
            [
                Countdown(3),
                Start(true),
                Countdown(2),
                Countdown(1),
                Waiting,
                Pause(true),
                Pause(false),
                Stop,
                Finished(done())
            ]
        );
        assert_eq!(c.phase(), Phase::Idle);
    }

    #[test]
    fn without_countdown_the_recorder_starts_at_once() {
        let mut c = Controller::new();
        assert_eq!(c.on(Event::Toggle { needs_area: false, countdown: false }), [Start(false)]);
        assert_eq!(c.phase(), Phase::Starting);
    }

    #[test]
    fn an_area_is_picked_first_and_the_choice_about_the_countdown_is_kept() {
        let mut c = Controller::new();
        assert_eq!(c.on(Event::Toggle { needs_area: true, countdown: false }), [PickArea]);
        assert_eq!(c.on(Event::Picked(true)), [Start(false)]);

        let mut c = Controller::new();
        run(&mut c, vec![Event::Toggle { needs_area: true, countdown: true }]);
        assert_eq!(c.on(Event::Picked(false)), [Abort]);
        assert_eq!(c.phase(), Phase::Idle);
    }

    #[test]
    fn the_countdown_can_be_cancelled_by_escape_or_by_pressing_again() {
        for cancel in [Event::Cancel, PRESS] {
            let mut c = Controller::new();
            run(&mut c, vec![PRESS, Event::Second]);
            assert_eq!(c.on(cancel), [Abort]);
            assert_eq!(c.on(Event::Second), [], "a late tick does nothing");
        }
    }

    #[test]
    fn the_recorder_may_be_ready_before_the_last_tick_and_a_start_can_be_cancelled() {
        let mut c = Controller::new();
        run(&mut c, vec![PRESS, Event::Second]);
        assert_eq!(c.on(Event::Started(Ok(()))), []);
        assert_eq!(c.phase(), Phase::Recording { paused: false });

        let mut c = Controller::new();
        run(&mut c, vec![Event::Toggle { needs_area: false, countdown: false }]);
        assert_eq!(c.on(Event::Cancel), [Abort]);
        assert_eq!(c.on(Event::Started(Ok(()))), [], "the late recorder is not ours any more");
        assert_eq!(c.phase(), Phase::Idle);
    }

    #[test]
    fn a_failed_start_returns_to_idle_with_the_reason() {
        let mut c = Controller::new();
        let effects =
            run(&mut c, vec![PRESS, Event::Second, Event::Second, Event::Second, Event::Started(Err("no".into()))]);
        assert_eq!(effects.last(), Some(&Failed("no".into())));
        assert_eq!(c.phase(), Phase::Idle);
    }

    #[test]
    fn a_recording_that_ends_by_itself_is_stopped_once() {
        let mut c = Controller::new();
        run(&mut c, vec![Event::Toggle { needs_area: false, countdown: false }, Event::Started(Ok(()))]);
        assert_eq!(c.on(Event::Ended), [Stop]);
        assert_eq!(c.on(Event::Ended), [], "polling again while stopping");
        assert_eq!(c.on(Event::Toggle { needs_area: false, countdown: false }), []);
        assert_eq!(c.on(Event::Stopped(Err("disk".into()))), [Failed("disk".into())]);
    }

    #[test]
    fn presses_that_do_not_fit_the_phase_are_ignored() {
        let mut c = Controller::new();
        assert_eq!(run(&mut c, vec![Event::Pause, Event::Second, Event::Ended, Event::Cancel]), []);
        run(&mut c, vec![Event::Toggle { needs_area: false, countdown: false }]);
        // Stopping before the recorder exists is not possible; the press is dropped.
        assert_eq!(c.on(Event::Toggle { needs_area: false, countdown: false }), []);
        assert_eq!(c.phase(), Phase::Starting);
    }
}
