use crate::devices::Nor;
use crate::panel::Panel;
use health_service::{Health, PulseInput};
use nxrs_smartwatch::{
    Action, Alerts, HistoryState, PAYLOAD_FORMAT, PAYLOAD_VERSION, SCREEN, Snapshot, Summary,
    Watch, read_summary,
};
use recording::{Gap, History, RecordMeta, Retention};
use serde_json::{Value, json};
use std::{
    num::NonZeroU32,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const PERIOD: u64 = 40_000;
const MINUTE: u64 = 60_000_000;
const EPOCH: u64 = 1_798_305_000;

pub struct Demo {
    watch: Watch<Panel>,
    alerts: Alerts,
    health: Health,
    reading: Snapshot,
    peer: Option<NonZeroU32>,
    generation: u32,
    history: History<Nor>,
    stream_id: u64,
    now: u64,
    next_sample: u64,
    next_summary: u64,
    summaries: u32,
    last_summary: Option<u64>,
    synced: u32,
    utc_base: u64,
    moving: bool,
    sensors: bool,
    battery: u8,
    scratch: [u8; 32],
    message: &'static str,
}

impl Demo {
    pub fn new(flash: Nor) -> Self {
        let mut history = History::open(flash, 1, Retention::Preserve).unwrap();
        let range = history.range().unwrap();
        let mut reading = Snapshot::default();
        let mut summaries = 0;
        for record_id in range.first.record_id..range.next.record_id {
            let point = read_summary(
                &mut history,
                recording::Cursor {
                    history_id: 1,
                    record_id,
                },
            )
            .ok()
            .map(|summary| summary.point());
            summaries += u32::from(point.is_some());
            reading.recent_history.push(point);
        }
        let mut demo = Self {
            watch: Watch::new(Panel::new(SCREEN)).unwrap(),
            alerts: Alerts::default(),
            health: Health::default(),
            reading,
            peer: None,
            generation: 0,
            history,
            stream_id: range.next.record_id,
            now: 0,
            next_sample: PERIOD,
            next_summary: MINUTE,
            summaries,
            last_summary: None,
            synced: 0,
            utc_base: EPOCH,
            moving: false,
            sensors: true,
            battery: 82,
            scratch: [0; 32],
            message: if summaries > 0 {
                "Recovered committed summaries"
            } else {
                "Ready"
            },
        };
        demo.present();
        demo
    }
    fn utc(&self) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(self.utc_base + self.now / 1_000_000)
    }
    fn update(&mut self) {
        self.alerts.advance_alarm(self.utc());
        let (connected, unread, notice, alarm) = self.alerts.view();
        let latest = self.health.latest(self.now);
        self.reading.utc_minute =
            Some(self.utc_base / 60 + (self.utc_base % 60 + self.now / 1_000_000) / 60);
        self.reading.battery_percent = Some(self.battery);
        self.reading.connected = connected;
        self.reading.unread_notifications = unread;
        self.reading.notice = notice;
        self.reading.alarm = alarm;
        self.reading.steps = latest
            .activity
            .and_then(|o| o.value.ok())
            .map(|a| a.observed_steps);
        self.reading.heart_rate_bpm = latest.pulse_bpm.and_then(|o| o.value.ok());
        self.reading.temperature_centi_c = latest
            .skin_temperature_c
            .and_then(|o| o.value.ok())
            .map(|t| (t * 100.0).round() as i16);
        self.reading.history.state = if self.history.remaining_records().unwrap() == Some(0) {
            HistoryState::Full
        } else {
            HistoryState::Ready
        };
        self.reading.history.peer = self.peer.filter(|_| self.summaries > 0);
        if self.reading.history.peer.is_none() {
            self.reading.history.granted = false;
        }
    }
    fn present(&mut self) {
        self.update();
        self.watch.present(self.reading).unwrap();
    }
    pub fn advance(&mut self, milliseconds: u32) {
        let until = self.now + u64::from(milliseconds.min(60_000)) * 1000;
        while self.next_sample <= until {
            self.now = self.next_sample;
            self.next_sample += PERIOD;
            if self.sensors {
                let sequence = self.now / PERIOD;
                let phase = (self.now % 600_000) as f32 / 600_000.0 * std::f32::consts::TAU;
                let z = if self.moving {
                    9.8 + 2.5 * phase.sin()
                } else {
                    9.8
                };
                self.health.imu(imu::ImuSample {
                    sequence,
                    timestamp_us: self.now,
                    is_capture_time: true,
                    sample_interval_us: PERIOD as u32,
                    accel_mps2: [0., 0., z],
                    gyro_rps: [0.; 3],
                });
                let angle = (self.now % 1_000_000) as f32 / 1_000_000.0 * std::f32::consts::TAU;
                self.health.pulse(PulseInput {
                    sequence,
                    timestamp_us: self.now,
                    sample_interval_us: PERIOD as u32,
                    value: Some(10_000. + 500. * angle.sin()),
                });
                if self.now.is_multiple_of(1_000_000) {
                    self.health.skin_temperature(self.now, Some(36.25));
                }
            }
            if self.now >= self.next_summary {
                self.update();
                if let Some(summary) = Summary::from_snapshot(self.reading) {
                    let index = self.next_summary / MINUTE - 1;
                    let meta = RecordMeta {
                        stream_id: self.stream_id,
                        first_sample: index,
                        sample_count: 1,
                        missing_before: match index - self.last_summary.map_or(0, |last| last + 1) {
                            0 => Gap::None,
                            count => Gap::Known(count as u32),
                        },
                        timestamp_us: self.now,
                        payload_format: PAYLOAD_FORMAT,
                        payload_version: PAYLOAD_VERSION,
                    };
                    if self
                        .history
                        .commit(meta, &summary.encode(), &mut self.scratch)
                        .is_ok()
                    {
                        self.summaries += 1;
                        self.last_summary = Some(index);
                        self.reading.recent_history.push(Some(summary.point()));
                    }
                }
                self.next_summary += MINUTE;
            }
        }
        self.now = until;
        self.present();
    }
    pub fn control(&mut self, command: u32, value: u32) {
        match command {
            0 => self.moving = value != 0,
            1 => {
                self.sensors = value != 0;
                if !self.sensors {
                    self.health.imu_stopped(self.now);
                    self.health.pulse_stopped(self.now);
                    self.health.skin_temperature(self.now + 1, None);
                }
            }
            2 => {
                self.peer = if value != 0 {
                    self.generation += 1;
                    NonZeroU32::new(self.generation)
                } else {
                    None
                };
                self.alerts.observe_peer(self.peer);
                self.reading.history.granted = false;
                self.synced = 0;
                self.message = if value != 0 {
                    "Modeled phone connected"
                } else {
                    "Phone disconnected"
                };
            }
            3 => self.phone_notice(false),
            4 => self.battery = value.min(100) as u8,
            5 => {
                if let Some(peer) = self.peer {
                    let mut data = vec![1, 2];
                    data.extend_from_slice(&(EPOCH + 3600 + self.now / 1_000_000).to_le_bytes());
                    let mut utc = None;
                    let _ = self.alerts.control(peer, &data, self.utc(), |t| {
                        utc = Some(t);
                        Ok(())
                    });
                    if let Some(t) = utc {
                        self.utc_base =
                            t.duration_since(UNIX_EPOCH).unwrap().as_secs() - self.now / 1_000_000;
                    }
                }
            }
            6 => {
                if self.reading.history.granted && self.peer.is_some() {
                    let range = self.history.range().unwrap();
                    self.synced = (range.first.record_id..range.next.record_id)
                        .filter(|id| {
                            read_summary(
                                &mut self.history,
                                recording::Cursor {
                                    history_id: 1,
                                    record_id: *id,
                                },
                            )
                            .is_ok()
                        })
                        .count() as u32;
                    self.message = "Modeled phone read committed summaries";
                } else {
                    self.message = "History unavailable until granted on watch";
                }
            }
            7 | 8 => {
                if let Some(peer) = self.peer {
                    let mut data = vec![1, if command == 7 { 3 } else { 4 }];
                    if command == 7 {
                        let when = self.utc().duration_since(UNIX_EPOCH).unwrap().as_secs() + 60;
                        data.extend_from_slice(&when.to_le_bytes());
                    }
                    self.alerts
                        .control(peer, &data, self.utc(), |_| unreachable!())
                        .unwrap();
                }
            }
            _ => {}
        }
        self.present();
    }
    fn phone_notice(&mut self, clear: bool) {
        if let Some(peer) = self.peer {
            let data: &[u8] = if clear {
                b"\x01\x01\x00\x00\x00\x00\x00\x00"
            } else {
                b"\x01\x01\x01\x00\x07\x00\x00\x00MEETING AT 10"
            };
            self.alerts
                .control(peer, data, self.utc(), |_| unreachable!())
                .unwrap();
            self.message = if clear {
                "Phone acknowledged dismissal"
            } else {
                "Phone sent a notification"
            };
        } else {
            self.message = "Connect the modeled phone first";
        }
    }
    pub fn touch(&mut self, event: u32, x: u16, y: u16) {
        let point = touch::Point { x, y };
        let e = match event {
            0 => touch::Event::Pressed(point),
            1 => touch::Event::Moved(point),
            _ => touch::Event::Released,
        };
        match self.watch.input(e, event == 3) {
            Some(Action::Dismiss(key)) if self.alerts.dismiss(key).is_some() => {
                self.alerts.dismiss_admitted(key);
                self.phone_notice(true);
            }
            Some(Action::Alarm(alarm)) => {
                let _ = self.alerts.alarm_action(alarm, self.utc());
            }
            Some(Action::History { peer, granted }) if self.peer == Some(peer) => {
                self.reading.history.granted = !granted;
                if granted {
                    self.synced = 0;
                }
            }
            _ => {}
        }
        self.present();
    }
    pub fn pixels(&self) -> *const u16 {
        self.watch.display().pixels().as_ptr()
    }
    pub fn status(&self) -> Value {
        json!({"page": format!("{:?}", self.watch.page()), "steps": self.reading.steps, "pulse": self.reading.heart_rate_bpm, "temperature": self.reading.temperature_centi_c, "battery":self.battery, "connected":self.peer.is_some(), "alarm":format!("{:?}",self.reading.alarm), "notice":self.reading.notice.map(|n|String::from_utf8_lossy(n.title()).into_owned()), "history":self.summaries, "granted":self.reading.history.granted, "synced":self.synced, "time":self.now/1000, "draws":self.watch.display().writes, "bytes":self.watch.display().bytes, "message":self.message})
    }
}
