//! Watch-owned notification and UTC alarm state. Transfer authenticates the
//! peer; this policy rechecks its generation when applying a product action.
use std::{
    num::NonZeroU32,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const VERSION: u8 = 1;
const MAX_UTC_SECONDS: u64 = 4_102_444_799; // 2099-12-31 23:59:59 UTC.
const MAX_ALARM_SECONDS: u64 = 24 * 60 * 60;
const TITLE_BYTES: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NoticeKey {
    pub peer: NonZeroU32,
    pub id: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Notice {
    pub key: NoticeKey,
    title: [u8; TITLE_BYTES],
    len: u8,
    pub dismiss_pending: bool,
}

impl Notice {
    pub fn new(key: NoticeKey, title: &[u8]) -> Option<Self> {
        if key.id == 0
            || title.is_empty()
            || title.len() > TITLE_BYTES
            || !title.iter().all(|byte| {
                byte.is_ascii_alphanumeric()
                    || matches!(*byte, b' ' | b'-' | b'%' | b'+' | b':' | b'.' | b'/')
            })
            || !title.iter().any(|byte| *byte != b' ')
        {
            return None;
        }
        let mut bytes = [0; TITLE_BYTES];
        bytes[..title.len()].copy_from_slice(title);
        Some(Self {
            key,
            title: bytes,
            len: title.len() as u8,
            dismiss_pending: false,
        })
    }

    pub fn title(&self) -> &[u8] {
        &self.title[..usize::from(self.len)]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Alarm {
    #[default]
    Off,
    Armed(u64),
    Fired,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Dismiss(NoticeKey),
    Alarm(Alarm),
    History { peer: NonZeroU32, granted: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ControlError {
    StalePeer,
    Invalid,
    Clock(os::clock::Error),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Change {
    Display,
    Clock,
}

#[derive(Default)]
pub(crate) struct Alerts {
    peer: Option<NonZeroU32>,
    unread: Option<u16>,
    notice: Option<Notice>,
    alarm: Alarm,
}

fn seconds(now: SystemTime) -> Option<u64> {
    let seconds = now.duration_since(UNIX_EPOCH).ok()?.as_secs();
    (seconds <= MAX_UTC_SECONDS).then_some(seconds)
}

fn utc(bytes: &[u8]) -> Result<SystemTime, ControlError> {
    let seconds = u64::from_le_bytes(bytes.try_into().map_err(|_| ControlError::Invalid)?);
    if seconds > MAX_UTC_SECONDS {
        return Err(ControlError::Invalid);
    }
    UNIX_EPOCH
        .checked_add(Duration::from_secs(seconds))
        .ok_or(ControlError::Invalid)
}

impl Alerts {
    pub(crate) fn observe_peer(&mut self, peer: Option<NonZeroU32>) {
        if self.peer != peer {
            self.peer = peer;
            self.unread = None;
            self.notice = None;
        }
    }

    pub(crate) fn view(&self) -> (bool, Option<u16>, Option<Notice>, Alarm) {
        (self.peer.is_some(), self.unread, self.notice, self.alarm)
    }

    /// Version 1: notice = count u16 LE, ID u32 LE, printable ASCII title;
    /// UTC/alarm = whole Unix seconds u64 LE; clear alarm has no body.
    pub(crate) fn control(
        &mut self,
        peer: NonZeroU32,
        payload: &[u8],
        now: SystemTime,
        mut set_clock: impl FnMut(SystemTime) -> Result<(), os::clock::Error>,
    ) -> Result<Change, ControlError> {
        if self.peer != Some(peer) {
            return Err(ControlError::StalePeer);
        }
        match payload {
            [VERSION, 1, lo, hi, a, b, c, d, title @ ..] => {
                let unread = u16::from_le_bytes([*lo, *hi]);
                let id = u32::from_le_bytes([*a, *b, *c, *d]);
                let notice = if unread == 0 && id == 0 && title.is_empty() {
                    None
                } else if unread != 0 {
                    Some(Notice::new(NoticeKey { peer, id }, title).ok_or(ControlError::Invalid)?)
                } else {
                    return Err(ControlError::Invalid);
                };
                self.unread = Some(unread);
                self.notice = notice;
            }
            [VERSION, 2, value @ ..] => {
                let time = utc(value)?;
                set_clock(time).map_err(ControlError::Clock)?;
                self.advance_alarm(time);
                return Ok(Change::Clock);
            }
            [VERSION, 3, value @ ..] => self.arm(now, utc(value)?)?,
            [VERSION, 4] => self.alarm = Alarm::Off,
            _ => return Err(ControlError::Invalid),
        }
        Ok(Change::Display)
    }

    fn arm(&mut self, now: SystemTime, when: SystemTime) -> Result<(), ControlError> {
        seconds(now).ok_or(ControlError::Invalid)?;
        let elapsed = when
            .duration_since(now)
            .map_err(|_| ControlError::Invalid)?;
        if elapsed.is_zero() || elapsed > Duration::from_secs(MAX_ALARM_SECONDS) {
            return Err(ControlError::Invalid);
        }
        let when = seconds(when).ok_or(ControlError::Invalid)?;
        self.alarm = Alarm::Armed(when);
        Ok(())
    }

    /// Local alarm control is available offline. A tap on the confirmed alarm
    /// card sets a one-minute UTC alarm, cancels an armed alarm or clears fired.
    pub(crate) fn alarm_action(
        &mut self,
        displayed: Alarm,
        now: SystemTime,
    ) -> Result<(), ControlError> {
        if displayed != self.alarm {
            return Err(ControlError::Invalid);
        }
        if self.alarm == Alarm::Off {
            let when = seconds(now)
                .and_then(|seconds| seconds.checked_add(60))
                .and_then(|seconds| UNIX_EPOCH.checked_add(Duration::from_secs(seconds)))
                .ok_or(ControlError::Invalid)?;
            self.arm(now, when)
        } else {
            self.alarm = Alarm::Off;
            Ok(())
        }
    }

    /// Update on every owner deadline/clock step. A backward correction
    /// changes the next wait; a fired alarm cannot fire again after a step.
    pub(crate) fn advance_alarm(&mut self, now: SystemTime) -> Option<Duration> {
        let Alarm::Armed(when) = self.alarm else {
            return None;
        };
        let when = UNIX_EPOCH + Duration::from_secs(when);
        match when.duration_since(now) {
            Ok(delay) if !delay.is_zero() => Some(delay),
            _ => {
                self.alarm = Alarm::Fired;
                None
            }
        }
    }

    /// A local dismiss can only target the notification shown on the current
    /// authenticated generation. Keep unread state authoritative at the peer.
    pub(crate) fn dismiss(&self, key: NoticeKey) -> Option<[u8; 6]> {
        let notice = self.notice?;
        if self.peer != Some(key.peer) || notice.key != key || notice.dismiss_pending {
            return None;
        }
        let mut bytes = [VERSION, 0x81, 0, 0, 0, 0];
        bytes[2..].copy_from_slice(&key.id.to_le_bytes());
        Some(bytes)
    }

    /// Mark only after the caller admits the control to the current Transfer.
    pub(crate) fn dismiss_admitted(&mut self, key: NoticeKey) {
        if self.dismiss(key).is_some() {
            self.notice
                .as_mut()
                .expect("validated notice")
                .dismiss_pending = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn time(seconds: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(seconds)
    }
    fn peer(id: u32) -> NonZeroU32 {
        NonZeroU32::new(id).unwrap()
    }

    #[test]
    fn notices_follow_authenticated_generation_and_authoritative_updates() {
        let mut alerts = Alerts::default();
        let bytes = b"\x01\x01\x02\x00\x07\x00\x00\x00CALL HOME";
        assert_eq!(
            alerts.control(peer(1), bytes, time(100), |_| unreachable!()),
            Err(ControlError::StalePeer)
        );
        alerts.observe_peer(Some(peer(1)));
        assert_eq!(
            alerts.control(peer(1), bytes, time(100), |_| unreachable!()),
            Ok(Change::Display)
        );
        let (_, count, notice, _) = alerts.view();
        let notice = notice.unwrap();
        assert_eq!((count, notice.title()), (Some(2), b"CALL HOME".as_slice()));
        assert_eq!(alerts.dismiss(notice.key), Some([1, 0x81, 7, 0, 0, 0]));
        alerts.dismiss_admitted(notice.key);
        assert_eq!(alerts.dismiss(notice.key), None);
        assert_eq!(alerts.view().1, Some(2));
        // A malformed update cannot replace admitted content.
        assert_eq!(
            alerts.control(
                peer(1),
                b"\x01\x01\x00\x00\x07\x00\x00\x00X",
                time(100),
                |_| unreachable!()
            ),
            Err(ControlError::Invalid)
        );
        assert_eq!(alerts.view().2.unwrap().key, notice.key);
        alerts.observe_peer(Some(peer(2)));
        assert_eq!(alerts.view(), (true, None, None, Alarm::Off));
        assert_eq!(alerts.dismiss(notice.key), None);
        assert_eq!(
            alerts.control(peer(1), bytes, time(100), |_| unreachable!()),
            Err(ControlError::StalePeer)
        );
    }

    #[test]
    fn alarm_is_offline_and_clock_correction_fires_once() {
        let mut alerts = Alerts::default();
        alerts.alarm_action(Alarm::Off, time(100)).unwrap();
        assert_eq!(alerts.view().3, Alarm::Armed(160));
        assert_eq!(
            alerts.advance_alarm(time(130)),
            Some(Duration::from_secs(30))
        );
        alerts.observe_peer(Some(peer(3)));
        let mut correction = [1, 2, 0, 0, 0, 0, 0, 0, 0, 0];
        correction[2..].copy_from_slice(&120u64.to_le_bytes());
        assert_eq!(
            alerts.control(peer(3), &correction, time(130), |_| Err(
                os::clock::Error::Unsupported
            )),
            Err(ControlError::Clock(os::clock::Error::Unsupported))
        );
        assert_eq!(
            alerts.control(peer(3), &correction, time(130), |new| {
                assert_eq!(new, time(120));
                Ok(())
            }),
            Ok(Change::Clock)
        );
        assert_eq!(
            alerts.advance_alarm(time(120)),
            Some(Duration::from_secs(40))
        );
        correction[2..].copy_from_slice(&170u64.to_le_bytes());
        alerts
            .control(peer(3), &correction, time(120), |_| Ok(()))
            .unwrap();
        alerts.observe_peer(None);
        assert_eq!(alerts.view().3, Alarm::Fired);
        assert_eq!(alerts.advance_alarm(time(110)), None);
        assert_eq!(
            alerts.alarm_action(Alarm::Armed(160), time(110)),
            Err(ControlError::Invalid)
        );
        alerts.alarm_action(Alarm::Fired, time(110)).unwrap();
        assert_eq!(alerts.view().3, Alarm::Off);
    }
}
