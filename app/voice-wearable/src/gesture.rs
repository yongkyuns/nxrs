//! Deliberate single-button actions. Taps choose a mode; holding confirms it.
use crate::Input;

const HOLD_US: u64 = 300_000;
const SELECTION_US: u64 = 1_200_000;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Choice {
    Talk,
    Memo,
    Extended,
    Sync,
}

impl Choice {
    fn start(self) -> Input {
        match self {
            Self::Talk => Input::Button(true),
            Self::Memo => Input::BeginMemo,
            Self::Extended => Input::BeginExtended,
            Self::Sync => Input::BeginSync,
        }
    }
}

#[derive(Default)]
enum Phase {
    #[default]
    Unarmed,
    Ready {
        taps: u8,
        expires: u64,
    },
    Pressed {
        choice: Choice,
        taps: u8,
        observed: u64,
        hold_at: u64,
    },
    Held(Choice),
    Latched(Choice),
    IgnoreHeld,
}

/// Decode observed button states into deliberate product actions.
#[derive(Default)]
pub struct Gesture {
    phase: Phase,
    previous: Option<button::State>,
}

impl Gesture {
    fn ready(&mut self) {
        self.phase = Phase::Ready {
            taps: 0,
            expires: 0,
        };
    }

    /// The button contract reports observed levels, not an edge count.
    /// Never infer a tap from missing or duplicate notifications.
    pub fn observe(
        &mut self,
        state: button::State,
        now: u64,
        busy: bool,
    ) -> Result<Option<Input>, ()> {
        let previous = self.previous.replace(state);
        if state.observed_us > now
            || previous.is_some_and(|old| state.observed_us < old.observed_us)
        {
            self.phase = Phase::Unarmed;
            return Err(());
        }
        if previous.is_some_and(|old| old.pressed == state.pressed) {
            return Ok(None);
        }
        // A completed or revoked latched action needs no additional stop
        // gesture. The next press starts a new selection.
        if !busy && matches!(self.phase, Phase::Latched(_)) {
            self.ready();
        }
        let input = match (&self.phase, state.pressed) {
            (Phase::Unarmed, false) => {
                self.ready();
                Some(Input::Button(false))
            }
            (Phase::Ready { taps, expires }, true) => {
                let taps = *taps;
                let choice = match taps {
                    0 => Some(Choice::Talk),
                    1 => Some(Choice::Memo),
                    2 => Some(Choice::Extended),
                    3 => Some(Choice::Sync),
                    _ => None,
                };
                // An expired/overrun selection cannot silently turn into PTT.
                self.phase = match choice {
                    Some(choice) if !busy && (taps == 0 || now < *expires) => Phase::Pressed {
                        choice,
                        taps,
                        observed: state.observed_us,
                        hold_at: now.saturating_add(HOLD_US),
                    },
                    _ => Phase::IgnoreHeld,
                };
                None
            }
            (Phase::Pressed { taps, observed, .. }, false) => {
                if state.observed_us - *observed < HOLD_US {
                    self.phase = Phase::Ready {
                        taps: taps + 1,
                        expires: state.observed_us.saturating_add(SELECTION_US),
                    };
                } else {
                    // The owner never observed a confirmation before release.
                    self.ready();
                }
                None
            }
            (Phase::Held(Choice::Talk), false) => {
                self.ready();
                Some(Input::Button(false))
            }
            (Phase::Held(choice), false) => {
                self.phase = Phase::Latched(*choice);
                None
            }
            (Phase::Latched(choice), true) => {
                let input = if *choice == Choice::Sync {
                    Input::EndSync
                } else {
                    Input::Stop
                };
                self.phase = Phase::IgnoreHeld;
                Some(input)
            }
            (Phase::IgnoreHeld, false) => {
                self.ready();
                None
            }
            _ => None,
        };
        Ok(input)
    }

    pub fn reject_confirmation(&mut self) {
        // Push-to-talk has already delivered Button(true), even if admission
        // failed. Preserve the observed release so the owner can rearm.
        if matches!(self.phase, Phase::Held(choice) if choice != Choice::Talk) {
            self.phase = Phase::IgnoreHeld;
        }
    }

    pub fn deadline(&self) -> Option<u64> {
        match self.phase {
            Phase::Pressed { hold_at, .. } => Some(hold_at),
            _ => None,
        }
    }

    /// Confirm only on an owner deadline turn with no admitted input waiting.
    /// A release already waiting in the inbox takes precedence.
    pub fn confirm(&mut self, now: u64, busy: bool) -> Option<Input> {
        let Phase::Pressed {
            choice, hold_at, ..
        } = self.phase
        else {
            return None;
        };
        if now < hold_at {
            return None;
        }
        if busy {
            self.phase = Phase::IgnoreHeld;
            return None;
        }
        self.phase = Phase::Held(choice);
        Some(choice.start())
    }
}

#[cfg(test)]
#[path = "../tests/gesture/mod.rs"]
mod tests;
