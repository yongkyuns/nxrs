//! Compose the tracker's independently owned sensor sessions and output endpoints.
use gnss_service::{GnssHandle, GnssService};
use imu_service::{ImuHandle, ImuService};
use messaging::{DeliveryError, DeliveryResult, Rejected, Sender};
use navigation::FusionInputs;
use navigation_telemetry::observations::{
    Observation, ObservationReader, Reading, SensorFault, Snapshot,
};
use std::sync::mpsc::TrySendError;
use std::time::Instant;

pub(super) struct Sensors {
    imu: [Option<ImuHandle>; 2],
    gnss: Option<GnssHandle>,
    readings: ObservationReader<2>,
    fusion: FusionInputs,
}
impl Sensors {
    pub(super) fn new(readings: ObservationReader<2>, fusion: FusionInputs) -> Self {
        Self {
            imu: [None, None],
            gnss: None,
            readings,
            fusion,
        }
    }
    pub(super) fn start_imu<E: Send + 'static, const READERS: usize>(
        &mut self,
        index: usize,
        record_temperature: bool,
        device: &'static impl imu::Device,
        publisher: imu_service::Publisher<READERS>,
        sender: Sender<E>,
        mut wrap: impl FnMut(Observation) -> Option<E> + Send + 'static,
    ) -> Result<(), SensorFault> {
        let fusion = self.fusion.imu(index).cloned();
        let sink = move |event: messaging::reading::Received<imu::Event>| {
            let notice = wrap(Observation::imu(index, event.value, event.at));
            if let Some(input) = &fusion {
                // An estimator is an independent consumer; raw measurements
                // continue to telemetry even if its bounded inbox rejects work.
                let _ = input.accept(event.value);
            }
            deliver(&sender, notice, event.value)
        };
        let service = ImuService::new();
        let session = if record_temperature {
            service.start_with_temperature_on(device, publisher, sink)
        } else {
            service.start_published_on(device, publisher, sink)
        };
        match session {
            Ok(handle) => {
                self.imu[index] = Some(handle);
                Ok(())
            }
            Err(error) => {
                self.fail_imu(index);
                Err(SensorFault::Imu(index, error))
            }
        }
    }
    pub(super) fn start_gnss<E: Send + 'static, const READERS: usize>(
        &mut self,
        device: &'static impl gnss::Device,
        publisher: gnss_service::Publisher<READERS>,
        sender: Sender<E>,
        mut wrap: impl FnMut(Observation) -> Option<E> + Send + 'static,
    ) -> Result<(), SensorFault> {
        let fusion = self.fusion.gnss.clone();
        match GnssService::new().start_published_on(device, publisher, move |event| {
            let notice = wrap(Observation::gnss(event.value, event.at));
            let _ = fusion.accept(event.value);
            deliver(&sender, notice, event.value)
        }) {
            Ok(handle) => {
                self.gnss = Some(handle);
                Ok(())
            }
            Err(error) => {
                self.fusion.gnss.fail();
                Err(SensorFault::Gnss(error))
            }
        }
    }
    fn fail_imu(&self, index: usize) {
        if let Some(input) = self.fusion.imu(index) {
            input.fail();
        }
    }
    pub(super) fn take_gnss_aiding(&mut self) -> Option<gnss::AidingHandle> {
        self.gnss.as_mut()?.take_aiding()
    }
    pub(super) fn snapshot(&mut self, now: Instant) -> Snapshot<2> {
        self.readings.snapshot(now)
    }
    pub(super) fn satellites(&mut self, now: Instant) -> Reading<gnss::SatelliteReport> {
        self.readings.satellites(now)
    }
    pub(super) fn dropped(&self) -> ([Option<u32>; 2], Option<u32>) {
        (
            self.imu
                .each_ref()
                .map(|handle| handle.as_ref().map(ImuHandle::dropped)),
            self.gnss.as_ref().map(GnssHandle::dropped),
        )
    }
    pub(super) fn reap_finished(&mut self, mut report: impl FnMut(SensorFault)) {
        for index in 0..self.imu.len() {
            if let Some(error) = self.imu[index].as_mut().and_then(ImuHandle::reap) {
                self.fail_imu(index);
                report(SensorFault::Imu(index, error));
            }
        }
        if let Some(error) = self.gnss.as_mut().and_then(GnssHandle::reap) {
            self.fusion.gnss.fail();
            report(SensorFault::Gnss(error));
        }
    }
    pub(super) fn request_stop(&mut self, mut report: impl FnMut(SensorFault)) {
        for (index, handle) in self.imu.iter_mut().enumerate() {
            if let Some(error) = handle
                .as_mut()
                .and_then(|handle| handle.request_stop().err())
            {
                report(SensorFault::Imu(index, error));
            }
        }
        if let Some(error) = self
            .gnss
            .as_mut()
            .and_then(|handle| handle.request_stop().err())
        {
            report(SensorFault::Gnss(error));
        }
    }
    pub(super) fn join(&mut self, mut report: impl FnMut(SensorFault)) {
        for (index, handle) in self.imu.iter_mut().enumerate() {
            if let Some(error) = handle.as_mut().and_then(|handle| handle.join().err()) {
                report(SensorFault::Imu(index, error));
            }
        }
        if let Some(error) = self.gnss.as_mut().and_then(|handle| handle.join().err()) {
            report(SensorFault::Gnss(error));
        }
    }
    pub(super) fn is_quiescent(&self) -> bool {
        self.imu
            .iter()
            .all(|handle| handle.as_ref().is_none_or(ImuHandle::is_quiescent))
            && self.gnss.as_ref().is_none_or(GnssHandle::is_quiescent)
    }
}
fn deliver<T, E>(sender: &Sender<E>, notice: Option<E>, value: T) -> DeliveryResult<T> {
    if let Some(event) = notice {
        sender.try_send(event).map_err(|error| Rejected {
            value,
            error: match error {
                TrySendError::Full(_) => DeliveryError::Full,
                TrySendError::Disconnected(_) => DeliveryError::Closed,
            },
        })
    } else {
        Ok(())
    }
}
