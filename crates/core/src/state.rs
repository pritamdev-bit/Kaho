//! Pure push-to-talk state machine (plan.md §8.5).
//!
//! `LoadingModel -> Idle -> Recording -> Transcribing -> Injecting -> Idle`, plus `Error`.
//! The machine is deliberately free of Tauri/audio/STT types so every transition can be tested.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    LoadingModel,
    Idle,
    Recording,
    Transcribing,
    Injecting,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// Model loaded and warmed up.
    ModelReady,
    /// PTT key pressed.
    Pressed,
    /// PTT key released.
    Released,
    /// Maximum recording length reached (missed release).
    Timeout,
    /// User cancelled (cancel chord).
    Cancel,
    /// STT + conversion + sanitisation finished.
    TranscriptionDone,
    /// Text injection finished.
    InjectionDone,
    /// Any stage failed.
    Failed,
    /// Clear an error and return to Idle.
    Reset,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Transition {
    pub from: State,
    pub to: State,
    pub changed: bool,
}

#[derive(Debug, Clone)]
pub struct StateMachine {
    state: State,
}

impl Default for StateMachine {
    fn default() -> Self {
        Self::new()
    }
}

impl StateMachine {
    pub fn new() -> Self {
        Self {
            state: State::LoadingModel,
        }
    }

    pub fn state(&self) -> State {
        self.state
    }

    /// Apply an event and return the transition. Unhandled events leave the state unchanged.
    pub fn on_event(&mut self, event: Event) -> Transition {
        let from = self.state;
        let to = match (from, event) {
            (State::LoadingModel, Event::ModelReady) => State::Idle,
            (State::LoadingModel, Event::Failed) => State::Error,
            (State::LoadingModel, Event::Cancel) => State::Idle,

            (State::Idle, Event::Pressed) => State::Recording,
            (State::Idle, Event::Failed) => State::Error,

            (State::Recording, Event::Released) => State::Transcribing,
            (State::Recording, Event::Timeout) => State::Transcribing,
            (State::Recording, Event::Cancel) => State::Idle,
            (State::Recording, Event::Failed) => State::Error,

            (State::Transcribing, Event::TranscriptionDone) => State::Injecting,
            (State::Transcribing, Event::Cancel) => State::Idle,
            (State::Transcribing, Event::Failed) => State::Error,

            (State::Injecting, Event::InjectionDone) => State::Idle,
            (State::Injecting, Event::Failed) => State::Error,

            (State::Error, Event::Reset) => State::Idle,
            (State::Error, Event::Cancel) => State::Idle,
            (State::Error, Event::Failed) => State::Error,

            // Everything else is ignored (repeated presses, presses while busy, stray releases).
            _ => from,
        };
        self.state = to;
        Transition {
            from,
            to,
            changed: from != to,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ready() -> StateMachine {
        let mut m = StateMachine::new();
        assert_eq!(m.on_event(Event::ModelReady).to, State::Idle);
        m
    }

    #[test]
    fn happy_path() {
        let mut m = ready();
        assert_eq!(m.on_event(Event::Pressed).to, State::Recording);
        assert_eq!(m.on_event(Event::Released).to, State::Transcribing);
        assert_eq!(m.on_event(Event::TranscriptionDone).to, State::Injecting);
        assert_eq!(m.on_event(Event::InjectionDone).to, State::Idle);
    }

    #[test]
    fn repeated_press_is_ignored_while_recording() {
        let mut m = ready();
        m.on_event(Event::Pressed);
        let t = m.on_event(Event::Pressed);
        assert_eq!(t.to, State::Recording);
        assert!(!t.changed);
    }

    #[test]
    fn press_is_ignored_while_transcribing_or_injecting() {
        let mut m = ready();
        m.on_event(Event::Pressed);
        m.on_event(Event::Released);
        assert!(!m.on_event(Event::Pressed).changed);
        m.on_event(Event::TranscriptionDone);
        assert!(!m.on_event(Event::Pressed).changed);
        assert_eq!(m.state(), State::Injecting);
    }

    #[test]
    fn timeout_ends_recording_and_transcribes() {
        let mut m = ready();
        m.on_event(Event::Pressed);
        assert_eq!(m.on_event(Event::Timeout).to, State::Transcribing);
    }

    #[test]
    fn cancel_returns_to_idle_from_recording_and_transcribing() {
        let mut m = ready();
        m.on_event(Event::Pressed);
        assert_eq!(m.on_event(Event::Cancel).to, State::Idle);

        m.on_event(Event::Pressed);
        m.on_event(Event::Released);
        assert_eq!(m.on_event(Event::Cancel).to, State::Idle);
    }

    #[test]
    fn cancel_is_ignored_while_injecting() {
        let mut m = ready();
        m.on_event(Event::Pressed);
        m.on_event(Event::Released);
        m.on_event(Event::TranscriptionDone);
        assert!(!m.on_event(Event::Cancel).changed);
        assert_eq!(m.state(), State::Injecting);
    }

    #[test]
    fn failure_from_any_active_state_goes_to_error_and_reset_recovers() {
        for setup in [
            vec![],
            vec![Event::Pressed],
            vec![Event::Pressed, Event::Released],
            vec![Event::Pressed, Event::Released, Event::TranscriptionDone],
        ] {
            let mut m = ready();
            for e in setup {
                m.on_event(e);
            }
            assert_eq!(m.on_event(Event::Failed).to, State::Error);
            assert_eq!(m.on_event(Event::Reset).to, State::Idle);
        }
    }

    #[test]
    fn loading_model_ignores_press() {
        let mut m = StateMachine::new();
        assert!(!m.on_event(Event::Pressed).changed);
        assert_eq!(m.state(), State::LoadingModel);
        assert_eq!(m.on_event(Event::ModelReady).to, State::Idle);
    }

    #[test]
    fn stray_release_in_idle_is_ignored() {
        let mut m = ready();
        assert!(!m.on_event(Event::Released).changed);
        assert_eq!(m.state(), State::Idle);
    }
}
