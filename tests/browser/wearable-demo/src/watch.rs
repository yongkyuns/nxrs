use crate::panel::Panel;
use crate::{
    devices::Nor,
    phone::{self, Download},
    sensors::{self, Scenario},
};
use connectivity::ble::transfer::HistoryStatus;
use health_service::{Health, PulseInput};
use nxrs_smartwatch::{
    read_summary, Action, Alerts, HistoryState, Snapshot, Summary, Watch, PAYLOAD_FORMAT,
    PAYLOAD_VERSION, SCREEN,
};
use recording::{Gap, History, RecordMeta, Retention};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, VecDeque},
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
    download: Download,
    phone_records: BTreeMap<u64, Value>,
    notice_id: u32,
    phone_notice: Option<(u32, &'static str)>,
    dismiss_requested: bool,
    notice_status: &'static str,
    utc_base: u64,
    scenario: Scenario,
    sample_index: usize,
    sensors: bool,
    contact: bool,
    raw_accel: VecDeque<f32>,
    raw_optical: VecDeque<Option<f32>>,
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
            download: Download::default(),
            phone_records: BTreeMap::new(),
            notice_id: 0,
            phone_notice: None,
            dismiss_requested: false,
            notice_status: "No notification",
            utc_base: EPOCH,
            scenario: Scenario::Rest,
            sample_index: 0,
            sensors: true,
            contact: true,
            raw_accel: VecDeque::new(),
            raw_optical: VecDeque::new(),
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
            if self
                .download
                .deadline()
                .is_some_and(|deadline| deadline <= self.now)
            {
                self.receive_history();
            }
            if self.sample_index == sensors::SAMPLE_COUNT {
                if self.sensors {
                    self.restart_recording(self.now.saturating_sub(1));
                } else {
                    self.sample_index = 0;
                }
            }
            let index = self.sample_index;
            self.sample_index += 1;
            if self.sensors {
                let sequence = self.now / PERIOD;
                let sample = sensors::wrist(self.scenario, index, self.contact);
                self.health.imu(imu::ImuSample {
                    sequence,
                    timestamp_us: self.now,
                    is_capture_time: true,
                    sample_interval_us: PERIOD as u32,
                    accel_mps2: sample.acceleration,
                    // The E4 does not record gyroscope data. Health uses acceleration.
                    gyro_rps: [0.0; 3],
                });
                self.health.pulse(PulseInput {
                    sequence,
                    timestamp_us: self.now,
                    sample_interval_us: PERIOD as u32,
                    value: sample.optical,
                });
                if index == 0 || self.now.is_multiple_of(1_000_000) {
                    self.health.skin_temperature(self.now, sample.temperature);
                }
                if self.raw_accel.len() == 75 {
                    self.raw_accel.pop_front();
                    self.raw_optical.pop_front();
                }
                self.raw_accel.push_back(
                    sample
                        .acceleration
                        .iter()
                        .map(|axis| axis * axis)
                        .sum::<f32>()
                        .sqrt(),
                );
                self.raw_optical.push_back(sample.optical);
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
    // Excerpts are separate captures. Do not join step or pulse detection
    // across a source change or a loop boundary.
    fn restart_recording(&mut self, at: u64) {
        self.sample_index = 0;
        self.health.imu_stopped(at);
        self.health.pulse_stopped(at);
        self.health.skin_temperature(at, None);
        self.raw_accel.clear();
        self.raw_optical.clear();
    }
    pub fn control(&mut self, command: u32, value: u32) {
        match command {
            0 => {
                if let Some(scenario) =
                    Scenario::select(value).filter(|scenario| *scenario != self.scenario)
                {
                    self.scenario = scenario;
                    self.restart_recording(self.now);
                }
            }
            1 => {
                self.sensors = value != 0;
                if !self.sensors {
                    self.health.imu_stopped(self.now);
                    self.health.pulse_stopped(self.now);
                    self.health.skin_temperature(self.now + 1, None);
                    self.raw_accel.clear();
                    self.raw_optical.clear();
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
                self.download.interrupt();
                self.phone_notice = None;
                self.dismiss_requested = false;
                self.notice_status = "No notification";
                self.message = if value != 0 {
                    "Phone paired"
                } else {
                    "Phone disconnected"
                };
            }
            3 => self.send_notice(value),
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
                if let Some(peer) = self.peer.filter(|_| self.reading.history.granted) {
                    let range = self.history.range().unwrap();
                    self.download.start(
                        peer,
                        range.first.history_id,
                        range.first.record_id,
                        range.next.record_id,
                        self.now,
                    );
                    self.message = "Phone requested health history";
                } else {
                    self.download.fail(HistoryStatus::Unavailable);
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
            9 => self.acknowledge_dismissal(),
            10 => {
                self.contact = value != 0;
                if !self.contact {
                    self.health.pulse_stopped(self.now);
                    self.health.skin_temperature(self.now + 1, None);
                }
            }
            _ => {}
        }
        self.present();
    }
    fn send_notice(&mut self, selection: u32) {
        let Some(peer) = self.peer else {
            self.message = "Connect phone first";
            return;
        };
        let title = match selection {
            1 => "CALL HOME",
            2 => "PICK UP GROCERIES",
            _ => "MEETING AT 10",
        };
        self.notice_id += 1;
        let mut payload = vec![1, 1, 1, 0];
        payload.extend_from_slice(&self.notice_id.to_le_bytes());
        payload.extend_from_slice(title.as_bytes());
        if self
            .alerts
            .control(peer, &payload, self.utc(), |_| unreachable!())
            .is_ok()
        {
            self.phone_notice = Some((self.notice_id, title));
            self.dismiss_requested = false;
            self.notice_status = "Delivered";
            self.message = "Phone sent a notification";
        }
    }

    fn acknowledge_dismissal(&mut self) {
        let Some(peer) = self.peer.filter(|_| self.dismiss_requested) else {
            return;
        };
        if self
            .alerts
            .control(
                peer,
                b"\x01\x01\x00\x00\x00\x00\x00\x00",
                self.utc(),
                |_| unreachable!(),
            )
            .is_ok()
        {
            self.phone_notice = None;
            self.dismiss_requested = false;
            self.notice_status = "Dismissed";
            self.message = "Phone acknowledged dismissal";
        }
    }

    fn receive_history(&mut self) {
        let Some(demand) = self.download.request() else {
            return;
        };
        let response = if self.peer == Some(demand.peer) && self.reading.history.granted {
            read_summary(&mut self.history, demand.cursor)
                .map_err(|_| HistoryStatus::Corrupt)
                .and_then(|summary| phone::chunk(demand, summary.record, &summary.bytes))
        } else {
            Err(HistoryStatus::Unavailable)
        };
        if let Some((record, bytes)) = self.download.accept(response, self.now) {
            // Independent consumer decoding of the actual received record bytes.
            let flags = bytes[0];
            self.phone_records.insert(record.cursor.record_id, json!({
                "id":record.cursor.record_id,
                "minute":(flags & 1 != 0).then(|| u64::from_le_bytes(bytes[1..9].try_into().unwrap())),
                "steps":(flags & 2 != 0).then(|| u32::from_le_bytes(bytes[9..13].try_into().unwrap())),
                "pulse":(flags & 4 != 0).then(|| u16::from_le_bytes(bytes[13..15].try_into().unwrap())),
                "temperature":(flags & 8 != 0).then(|| i16::from_le_bytes(bytes[15..17].try_into().unwrap())),
                "gap":format!("{:?}",record.meta.missing_before),
            }));
            if self.download.complete() {
                self.message = "Phone received committed summaries";
            }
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
            Some(Action::Dismiss(key)) => {
                if let Some(bytes) = self.alerts.dismiss(key) {
                    let id = u32::from_le_bytes(bytes[2..].try_into().unwrap());
                    if bytes[..2] == [1, 0x81]
                        && self.peer == Some(key.peer)
                        && self.phone_notice.is_some_and(|(notice, _)| notice == id)
                    {
                        self.alerts.dismiss_admitted(key);
                        self.dismiss_requested = true;
                        self.notice_status = "Dismissal requested";
                        self.message = "Watch requested dismissal; phone can acknowledge";
                    }
                }
            }
            Some(Action::Alarm(alarm)) => {
                let _ = self.alerts.alarm_action(alarm, self.utc());
            }
            Some(Action::History { peer, granted }) if self.peer == Some(peer) => {
                self.reading.history.granted = !granted;
                if granted {
                    self.download.interrupt();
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
        json!({
            "page": format!("{:?}", self.watch.page()),
            "steps": self.reading.steps,
            "pulse": self.reading.heart_rate_bpm,
            "temperature": self.reading.temperature_centi_c,
            "battery": self.battery,
            "connected": self.peer.is_some(),
            "alarm": format!("{:?}", self.reading.alarm),
            "notice": self.reading.notice.map(|n| String::from_utf8_lossy(n.title()).into_owned()),
            "history": self.summaries,
            "granted": self.reading.history.granted,
            "synced": self.phone_records.len(),
            "phone_records": self.phone_records.values().collect::<Vec<_>>(),
            "phone_notice": self.phone_notice.map(|(_, title)| title),
            "notice_status": self.notice_status,
            "dismiss_requested": self.dismiss_requested,
            "download": self.download.view(),
            "raw_accel": self.raw_accel,
            "raw_optical": self.raw_optical,
            "time": self.now / 1000,
            "draws": self.watch.display().writes,
            "bytes": self.watch.display().bytes,
            "message": self.message,
        })
    }
}
