//! One product owner and one bounded inbox. Native acquisition callbacks
//! only admit typed events; encoding, storage and transport run in this owner.
use crate::gesture::Gesture;
use crate::{AssistantPeer, Command, Directive, Input, PeerError, Reply, SessionId, Voice};
use audio::{DeviceError, OrderedBlock, OrderedError, OrderedFault, OrderedStream};
use button::Session;
use connectivity::ble::transfer::{HistoryDemand, HistoryStatus};
use flash::Partition;
use led::Led;
use messaging::{DeliveryError, DeliveryResult, Inbox, Rejected, Sender};
use std::{
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{RecvTimeoutError, TryRecvError, TrySendError},
        Arc,
    },
    time::Duration,
};

// Ten 20 ms PCM blocks cover the 200 ms recording budget, with two more
// slots for shared control events. Overload ends capture at its first
// rejected block. No per-block allocation.
const CAPACITY: usize = 12;
const START_TIMEOUT_US: u64 = 500_000;
const BLOCK_TIMEOUT_US: u64 = 200_000;
const POWER_REFRESH_US: u64 = 1_000_000;
const MIN_BATTERY_PERCENT: u8 = 10;
const RETIRE_RETRY: Duration = Duration::from_millis(20);

#[derive(Default)]
pub struct PeerTurn {
    pub reply: Option<(Command, Reply)>,
    pub live_lost: Option<Command>,
    pub history: Option<HistoryDemand>,
}

/// The caller's authenticated transport operation. Progress/deadlines use
/// the same acquisition clock. Already-ready work may request another turn
/// by returning the current time, only while progressing.
pub trait RuntimePeer: AssistantPeer {
    /// A deliberate idle sync action may reopen an expired commissioned
    /// listener. This does not authenticate a peer or grant history.
    fn rearm(&mut self, _now_us: u64) -> Result<(), PeerError> {
        Ok(())
    }
    fn service(&mut self, now_us: u64) -> PeerTurn;
    fn next_deadline_us(&self) -> Option<u64>;
    /// Copy one chunk of an already validated record, or end the request.
    /// The storage owner retains the borrowed bytes.
    fn offer_history(
        &mut self,
        demand: HistoryDemand,
        reply: Result<(recording::Record, &[u8]), HistoryStatus>,
        now_us: u64,
    ) -> Result<(), PeerError>;
}

impl<T: RuntimePeer> RuntimePeer for Option<T> {
    fn rearm(&mut self, now_us: u64) -> Result<(), PeerError> {
        self.as_mut().ok_or(PeerError::Closed)?.rearm(now_us)
    }

    fn service(&mut self, now_us: u64) -> PeerTurn {
        self.as_mut()
            .map_or_else(PeerTurn::default, |peer| peer.service(now_us))
    }

    fn next_deadline_us(&self) -> Option<u64> {
        self.as_ref()?.next_deadline_us()
    }

    fn offer_history(
        &mut self,
        demand: HistoryDemand,
        reply: Result<(recording::Record, &[u8]), HistoryStatus>,
        now_us: u64,
    ) -> Result<(), PeerError> {
        self.as_mut()
            .ok_or(PeerError::Closed)?
            .offer_history(demand, reply, now_us)
    }
}

fn power_allowed(power: &dyn battery::Device) -> bool {
    power.status().is_ok_and(|status| {
        status.external_power
            || matches!(status.battery, battery::BatteryPresence::Present(battery)
                if battery.percent.is_some_and(|percent| (MIN_BATTERY_PERCENT..=100).contains(&percent)))
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RunError {
    Button(button::Error),
    Feedback(led::DeviceError),
    InputLost,
}

#[allow(
    clippy::large_enum_variant,
    reason = "Reserve owned PCM in the bounded inbox; avoid per-frame heap allocation."
)]
enum Event {
    Button(button::Event),
    Audio(SessionId, OrderedBlock),
    AudioFailed(SessionId),
    Local(Input),
    Wake,
}

impl Event {
    fn revokes_history(&self) -> bool {
        matches!(
            self,
            Self::Button(
                button::Event::State(button::State { pressed: true, .. }) | button::Event::Fault(_)
            ) | Self::Local(
                Input::Button(true)
                    | Input::BeginMemo
                    | Input::BeginExtended
                    | Input::Stop
                    | Input::Cancel
                    | Input::EndSync
                    | Input::InputLost
                    | Input::FeedbackFailed
                    | Input::PowerAllowed(false)
            )
        )
    }
}

#[derive(Default)]
struct Signals {
    input_lost: AtomicBool,
    shutdown: AtomicBool,
    peer_ready: AtomicBool,
    // Count revoking actions until the owner consumes them. A queued BeginSync
    // ahead of EndSync cannot re-grant history while that cutoff is pending.
    history_revokers: AtomicUsize,
}

/// The bounded callback endpoints for local input, audio and peer readiness.
#[derive(Clone)]
pub struct Events {
    sender: Sender<Event>,
    signals: Arc<Signals>,
}

pub struct RuntimeInbox {
    inbox: Inbox<Event>,
    signals: Arc<Signals>,
}

pub fn events() -> (Events, RuntimeInbox) {
    let (sender, inbox) = messaging::bounded(CAPACITY);
    let signals = Arc::new(Signals::default());
    (
        Events {
            sender,
            signals: signals.clone(),
        },
        RuntimeInbox { inbox, signals },
    )
}

impl Events {
    fn send(&self, event: Event) -> Result<(), DeliveryError> {
        if event.revokes_history() {
            // Publish before queue admission. Rejected local input is terminal,
            // so retain this cutoff until the owner observes its failure.
            self.signals
                .history_revokers
                .fetch_add(1, Ordering::Release);
        }
        self.sender.try_send(event).map_err(|error| match error {
            TrySendError::Full(_) => DeliveryError::Full,
            TrySendError::Disconnected(_) => DeliveryError::Closed,
        })
    }

    pub fn button(&self, event: button::Event) -> DeliveryResult<button::Event> {
        self.send(Event::Button(event)).map_err(|error| {
            self.signals.input_lost.store(true, Ordering::Release);
            let _ = self.send(Event::Wake);
            Rejected {
                value: event,
                error,
            }
        })
    }

    pub fn audio<'a>(
        &self,
        id: SessionId,
        event: audio::Event<'a>,
    ) -> DeliveryResult<audio::Event<'a>> {
        let owned = match event {
            audio::Event::Block(block) => Event::Audio(id, block.clone()),
            audio::Event::Failed(_) => Event::AudioFailed(id),
        };
        self.send(owned).map_err(|error| Rejected {
            value: event,
            error,
        })
    }

    /// Only local trusted input sources use this endpoint. A rejected user
    /// or power event disarms the owner. Peer data never becomes local input.
    pub fn local(&self, input: Input) -> Result<(), DeliveryError> {
        self.send(Event::Local(input)).inspect_err(|_| {
            self.signals.input_lost.store(true, Ordering::Release);
            let _ = self.send(Event::Wake);
        })
    }

    pub fn peer_ready(&self) {
        if !self.signals.peer_ready.swap(true, Ordering::AcqRel) && self.send(Event::Wake).is_err()
        {
            // The full inbox already wakes the owner.
            self.signals.peer_ready.store(false, Ordering::Release);
        }
    }

    pub fn shutdown(&self) {
        self.signals.shutdown.store(true, Ordering::Release);
        let _ = self.send(Event::Wake);
    }
}

struct Capture<S> {
    id: SessionId,
    stream: S,
    stopping: bool,
    deadline_us: u64,
}

/// Actual HAL composition. The supplied Voice already owns provisioned
/// history and the authenticated transport. No board or provider knowledge.
pub fn run_devices<'a, P: Partition, T: RuntimePeer>(
    voice: Voice<'a, P, T>,
    events: Events,
    inbox: RuntimeInbox,
    led: impl Led,
    button: &'static impl button::Device,
    audio: &'static impl audio::Device,
    power: &impl battery::Device,
) -> (Voice<'a, P, T>, Result<(), RunError>) {
    let buttons = events.clone();
    let session = match button.open(move |event| buttons.button(event)) {
        Ok(session) => session,
        Err(error) => return (voice, Err(RunError::Button(error))),
    };
    run(
        voice,
        events,
        inbox,
        led,
        session,
        Some(power),
        move |id, events| audio.ordered(move |event| events.audio(id, event)),
    )
}

/// The same owner loop may be driven by explicit fixture devices. The session
/// and the opener are called only in this task. Retain capture and button
/// ownership through cancellation, draining and join on every exit.
pub fn run<'a, P: Partition, T: RuntimePeer, S: OrderedStream>(
    mut voice: Voice<'a, P, T>,
    events: Events,
    inbox: RuntimeInbox,
    mut led: impl Led,
    mut button: impl Session,
    power: Option<&dyn battery::Device>,
    mut open: impl FnMut(SessionId, Events) -> Result<S, DeviceError>,
) -> (Voice<'a, P, T>, Result<(), RunError>) {
    let mut capture: Option<Capture<S>> = None;
    let mut error = led.set(0, false).err().map(RunError::Feedback);
    let mut exit = error.is_some();
    let mut next = None;
    let mut power_deadline = None;
    let mut gesture = Gesture::default();
    loop {
        let mut now = audio::monotonic_us();
        if next.is_none() && gesture.deadline().is_some_and(|deadline| now >= deadline) {
            // Work can arrive after the timeout return. Recheck the bounded
            // inbox once before confirming a hold; do not start past an
            // admitted release.
            match inbox.inbox.try_recv() {
                Ok(event) => {
                    next = Some(event);
                    now = audio::monotonic_us();
                }
                Err(TryRecvError::Disconnected) => {
                    inbox.signals.input_lost.store(true, Ordering::Release);
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if inbox.signals.history_revokers.load(Ordering::Acquire) != 0 {
            voice.revoke_history(now);
        }
        let revoker = next.as_ref().is_some_and(Event::revokes_history);
        let gesture_action = match next.as_ref() {
            Some(Event::Button(button::Event::State(state))) => {
                match gesture.observe(*state, now, voice.power_sensitive()) {
                    Ok(action) => action,
                    Err(()) => {
                        inbox.signals.input_lost.store(true, Ordering::Release);
                        None
                    }
                }
            }
            // Only a deadline turn after the inbox is empty may confirm a
            // hold. Admitted release and terminal input take precedence.
            None => gesture.confirm(now, voice.power_sensitive()),
            _ => None,
        };
        let deliberate_action = gesture_action.or(match next.as_ref() {
            Some(Event::Local(input)) => Some(*input),
            _ => None,
        });
        let local_start = matches!(
            deliberate_action,
            Some(Input::Button(true) | Input::BeginMemo | Input::BeginExtended | Input::BeginSync)
        );
        let mut power_update = None;
        if let Some(power) = power {
            let refresh = local_start
                || (voice.power_sensitive()
                    && power_deadline.is_none_or(|deadline| now >= deadline));
            if !exit
                && refresh
                && !inbox.signals.shutdown.load(Ordering::Acquire)
                && !inbox.signals.input_lost.load(Ordering::Acquire)
                && !button.is_finished()
            {
                power_update = Some(power_allowed(power));
                now = audio::monotonic_us();
                power_deadline = Some(now.saturating_add(POWER_REFRESH_US));
            }
        }
        if deliberate_action == Some(Input::BeginSync)
            && !exit
            && voice.armed
            && !voice.power_sensitive()
            && power_update.unwrap_or(voice.power_allowed)
            && inbox.signals.history_revokers.load(Ordering::Acquire) == 0
            && !inbox.signals.shutdown.load(Ordering::Acquire)
            && !inbox.signals.input_lost.load(Ordering::Acquire)
            && !button.is_finished()
        {
            let _ = voice.peer_mut().rearm(now);
            now = audio::monotonic_us();
        }
        // Sample terminal state after a gauge read or listener reopen.
        let input_lost = inbox.signals.input_lost.load(Ordering::Acquire) || button.is_finished();
        let shutdown = inbox.signals.shutdown.load(Ordering::Acquire);
        if input_lost {
            error.get_or_insert(RunError::InputLost);
            exit = true;
        }
        if shutdown {
            exit = true;
        }
        let mut directive = if input_lost {
            voice.input(Input::InputLost, now).unwrap()
        } else if exit {
            voice.input(Input::Cancel, now).unwrap()
        } else if let Some(allowed) = power_update {
            voice.input(Input::PowerAllowed(allowed), now).unwrap()
        } else {
            Directive::None
        };

        if let Some(event) = next.take() {
            // Only accepted source blocks are handled on retirement. No new
            // user actions once input has failed or shutdown was requested.
            match event {
                // Keep the previous transport progress before the next PCM
                // admission. All local and terminal input is applied first.
                event @ Event::Audio(_, _) => next = Some(event),
                Event::AudioFailed(id) => {
                    if let Some(active) = &mut capture {
                        if active.id == id {
                            active.stopping = true;
                        }
                    }
                }
                Event::Button(button::Event::Fault(fault)) => {
                    error.get_or_insert(RunError::Button(fault));
                    exit = true;
                    directive = voice.input(Input::InputLost, now).unwrap();
                }
                Event::Local(Input::PowerAllowed(_)) if power.is_some() => {}
                Event::Local(input) if !exit => {
                    let action = voice.input(input, now).unwrap_or(Directive::None);
                    if action != Directive::None {
                        directive = action;
                    }
                }
                _ => {}
            }
        }
        if let Some(input) = gesture_action.filter(|_| !exit) {
            match voice.input(input, now) {
                Ok(action) if action != Directive::None => directive = action,
                Ok(_) => {}
                Err(_) => gesture.reject_confirmation(),
            }
        }
        if revoker {
            inbox
                .signals
                .history_revokers
                .fetch_sub(1, Ordering::Release);
        }
        if inbox.signals.history_revokers.load(Ordering::Acquire) != 0 {
            voice.revoke_history(now);
        }
        // Consume the coalesced hint before progressing the transport. A new
        // callback during or after this turn must be able to enqueue a wake.
        // Locally admitted revocation and terminal input take precedence over
        // any pending history/control bytes.
        let peer = if exit {
            PeerTurn::default()
        } else {
            inbox.signals.peer_ready.store(false, Ordering::Release);
            voice.peer_mut().service(now)
        };
        if let Some(command) = peer.live_lost {
            voice.live_lost(command, now);
        }
        if let Some((command, reply)) = peer.reply {
            voice.reply(command, reply, now);
        }
        voice.tick(now);
        if let Some(Event::Audio(id, block)) = next.take() {
            let result = voice.block(id, &block, now);
            if let Some(active) = &mut capture {
                if active.id == id && result.admitted {
                    active.deadline_us = now.saturating_add(BLOCK_TIMEOUT_US);
                }
            }
            if result.directive != Directive::None {
                directive = result.directive;
            }
        }
        match directive {
            Directive::Open(id) => {
                if let Err(fault) = led.set(0, true) {
                    error.get_or_insert(RunError::Feedback(fault));
                    exit = true;
                    voice.input(Input::FeedbackFailed, now).unwrap();
                    voice.capture_joined(id, Ok(()), now);
                } else {
                    match open(id, events.clone()) {
                        Ok(stream) => {
                            capture = Some(Capture {
                                id,
                                stream,
                                stopping: false,
                                deadline_us: now.saturating_add(START_TIMEOUT_US),
                            })
                        }
                        Err(fault) => {
                            voice.capture_joined(
                                id,
                                Err(OrderedError::Interrupted {
                                    fault: OrderedFault::Capture {
                                        next_sample: 0,
                                        error: fault,
                                    },
                                    retirement: None,
                                }),
                                now,
                            );
                            if let Err(fault) = led.set(0, false) {
                                error.get_or_insert(RunError::Feedback(fault));
                                exit = true;
                            }
                        }
                    }
                }
            }
            Directive::Stop(id) => {
                if let Some(active) = &mut capture {
                    if active.id == id {
                        active.stopping = true;
                    }
                }
            }
            Directive::None => {}
        }
        if let Some(active) = &mut capture {
            if !active.stopping && now >= active.deadline_us {
                voice.capture_timeout(active.id, now);
                active.stopping = true;
            }
            if active.stopping || active.stream.is_finished() {
                active.stream.request_stop();
                let result = active.stream.join();
                if result != Err(OrderedError::Pending) {
                    // The source cannot admit new blocks after join. Drain the
                    // at most CAPACITY events that were accepted beforehand.
                    for _ in 0..CAPACITY {
                        let Ok(event) = inbox.inbox.try_recv() else {
                            break;
                        };
                        if event.revokes_history() {
                            voice.revoke_history(audio::monotonic_us());
                            inbox
                                .signals
                                .history_revokers
                                .fetch_sub(1, Ordering::Release);
                        }
                        match event {
                            Event::Audio(id, block) => {
                                voice.block(id, &block, audio::monotonic_us());
                            }
                            Event::Button(button::Event::State(state)) if !exit => {
                                let now = audio::monotonic_us();
                                match gesture.observe(state, now, true) {
                                    Ok(Some(input)) => {
                                        let _ = voice.input(input, now);
                                    }
                                    Ok(None) => {}
                                    Err(()) => {
                                        error.get_or_insert(RunError::InputLost);
                                        exit = true;
                                        voice.input(Input::InputLost, now).unwrap();
                                    }
                                }
                            }
                            Event::Button(button::Event::Fault(fault)) => {
                                error.get_or_insert(RunError::Button(fault));
                                exit = true;
                                voice
                                    .input(Input::InputLost, audio::monotonic_us())
                                    .unwrap();
                            }
                            Event::Local(Input::PowerAllowed(_)) if power.is_some() => {}
                            Event::Local(input) if !exit => {
                                let _ = voice.input(input, audio::monotonic_us());
                            }
                            _ => {}
                        }
                    }
                    let now = audio::monotonic_us();
                    if inbox.signals.input_lost.load(Ordering::Acquire) || button.is_finished() {
                        error.get_or_insert(RunError::InputLost);
                        exit = true;
                        voice.input(Input::InputLost, now).unwrap();
                    }
                    if inbox.signals.shutdown.load(Ordering::Acquire) {
                        exit = true;
                        voice.input(Input::Cancel, now).unwrap();
                    }
                    voice.capture_joined(active.id, result, now);
                    capture = None;
                    if let Err(fault) = led.set(0, false) {
                        error.get_or_insert(RunError::Feedback(fault));
                        exit = true;
                    }
                } else {
                    active.deadline_us =
                        audio::monotonic_us().saturating_add(RETIRE_RETRY.as_micros() as u64);
                }
            }
        }
        if exit && capture.is_none() {
            break;
        }
        // A callback may publish revocation or terminal state during a peer
        // turn. No subsequent history read or offer can use the old grant.
        let terminal = inbox.signals.shutdown.load(Ordering::Acquire)
            || inbox.signals.input_lost.load(Ordering::Acquire)
            || button.is_finished();
        if terminal || inbox.signals.history_revokers.load(Ordering::Acquire) != 0 {
            voice.revoke_history(audio::monotonic_us());
        }
        if let Some(demand) = peer.history.filter(|_| !terminal) {
            let _ = voice.serve_history(demand, audio::monotonic_us());
        }
        let now = audio::monotonic_us();
        if !voice.power_sensitive() {
            power_deadline = None;
        }
        let deadline = [
            gesture.deadline(),
            power_deadline,
            voice.next_deadline_us(),
            voice.peer_mut().next_deadline_us(),
            capture.as_ref().map(|active| active.deadline_us),
        ]
        .into_iter()
        .flatten()
        .min();
        let wait = deadline.map(|until| Duration::from_micros(until.saturating_sub(now)));
        match inbox.inbox.wait(wait) {
            Ok(event) => next = Some(event),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                error.get_or_insert(RunError::InputLost);
                exit = true;
            }
        }
    }
    // A cancellation failure retains the worker. Retry with a blocking wait,
    // and observe its final result before the callback endpoint is released.
    loop {
        let result = button.join();
        if let Err(fault) = result {
            error.get_or_insert(RunError::Button(fault));
        }
        if button.is_finished() {
            // A worker may finish concurrently after a failed cancellation.
            // Join once more to consume any retained handle.
            if result.is_err() {
                let _ = button.join();
            }
            break;
        }
        let _ = inbox.inbox.wait(Some(RETIRE_RETRY));
    }
    (voice, error.map_or(Ok(()), Err))
}
