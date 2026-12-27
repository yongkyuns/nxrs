use super::dashboard::{GOLD, GRID, MUTED, RED, TEXT};
use crate::tracker::Reading;
use display::graphics::{Area, Raster};
use gnss::{Constellation, FixQuality, GnssFix, SatelliteReport, SatelliteSignal};
use std::fmt::Write;
use text::{FixedDecimal, Text};
use ui::{Font, TextCanvas};

#[derive(PartialEq)]
pub(super) struct View {
    fix: Reading<Option<FixQuality>>,
    satellites: Reading<SatelliteReport>,
}

impl View {
    pub(super) fn new(fix: Reading<GnssFix>, satellites: Reading<SatelliteReport>) -> Self {
        let fix = match fix {
            Reading::Live(fix) => Reading::Live(fix.quality.map(|quality| FixQuality {
                satellites: None,
                ..quality
            })),
            Reading::Waiting => Reading::Waiting,
            Reading::Stale => Reading::Stale,
            Reading::Fault => Reading::Fault,
        };
        Self { fix, satellites }
    }

    pub(super) fn paint(&self, canvas: &mut Raster<'_>, width: i32, height: i32, top: i32) {
        canvas.text(12, top + 6, b"GNSS SIGNAL", Font::LABEL, TEXT);
        if canvas.intersects_rows(top + 26, 22 + Font::CAPTION.height()) {
            self.fix_metrics(canvas, top + 26);
        }
        let Reading::Live(report) = &self.satellites else {
            let (label, color): (&[u8], _) = match self.satellites {
                Reading::Waiting => (b"WAITING FOR SATELLITE REPORT", GOLD),
                Reading::Stale => (b"SATELLITE REPORT STALE", GOLD),
                Reading::Fault => (b"GNSS SENSOR FAULT", RED),
                Reading::Live(_) => unreachable!(),
            };
            canvas.text(12, top + 64, label, Font::CAPTION, color);
            return;
        };
        let signals = report.signals();
        if canvas.intersects_rows(top + 62, Font::CAPTION.height()) {
            let mut line = Text::<36>::new();
            let _ = write!(line, "VIS {}  TRACK {}", report.visible, report.tracked);
            if let Some(mean) = report.mean_cn0_db_hz {
                let _ = write!(line, "   AVG {mean} DB-HZ");
            }
            canvas.text(12, top + 62, line.bytes(), Font::CAPTION, TEXT);
        }
        if signals.is_empty() {
            canvas.text(12, top + 78, b"NO SIGNAL MEASUREMENTS", Font::CAPTION, GOLD);
            return;
        }
        if canvas.intersects_rows(top + 76, Font::CAPTION.height()) {
            canvas.text(12, top + 76, b"C/N0 DB-HZ", Font::CAPTION, MUTED);
            if usize::from(report.measured) > signals.len() {
                let mut count = Text::<19>::new();
                let _ = write!(count, "TOP {} OF {}", signals.len(), report.measured);
                canvas.text(
                    width - 12 - Font::CAPTION.width(count.bytes()),
                    top + 76,
                    count.bytes(),
                    Font::CAPTION,
                    MUTED,
                );
            }
        }
        let chart_y = top + 87;
        let chart_height = height - 34 - chart_y;
        if canvas.intersects_rows(chart_y, chart_height + 3 + 8 + Font::CAPTION.height()) {
            bars(canvas, width, chart_y, chart_height, signals);
        }
        legend(canvas, height - 12);
    }

    fn fix_metrics(&self, canvas: &mut Raster<'_>, y: i32) {
        let Reading::Live(Some(fix)) = self.fix else {
            let (text, color): (&[u8], _) = match self.fix {
                Reading::Waiting => (b"WAITING FOR FIX", GOLD),
                Reading::Stale => (b"FIX STALE", GOLD),
                Reading::Fault => (b"FIX UNAVAILABLE", RED),
                Reading::Live(None) => (b"FIX QUALITY UNAVAILABLE", MUTED),
                Reading::Live(Some(_)) => unreachable!(),
            };
            canvas.text(12, y, text, Font::CAPTION, color);
            return;
        };
        let mut position = Text::<41>::new();
        let _ = write!(
            position,
            "H ACC {:.1} M  V ACC {:.1} M",
            FixedDecimal(f64::from(fix.horizontal_accuracy_m)),
            FixedDecimal(f64::from(fix.vertical_accuracy_m))
        );
        canvas.text(12, y, position.bytes(), Font::CAPTION, TEXT);
        let mut speed = Text::<36>::new();
        let _ = write!(
            speed,
            "S ACC {:.2} M/S  PDOP ",
            FixedDecimal(f64::from(fix.speed_accuracy_mps))
        );
        if let Some(pdop) = fix.position_dop {
            let _ = write!(speed, "{:.2}", FixedDecimal(f64::from(pdop)));
        } else {
            let _ = write!(speed, "--");
        }
        canvas.text(12, y + 11, speed.bytes(), Font::CAPTION, TEXT);
        let mut used = Text::<9>::new();
        let _ = write!(used, "USED {}", fix.satellites_used);
        canvas.text(12, y + 22, used.bytes(), Font::CAPTION, TEXT);
    }
}

fn bars(canvas: &mut Raster<'_>, width: i32, y: i32, height: i32, signals: &[SatelliteSignal]) {
    let plot_width = width - 43;
    let count = signals.len() as i32;
    let slot = plot_width / count;
    let first = 32 + (plot_width % count) / 2;
    let bar_width = slot * 3 / 4;
    let inset = (slot - bar_width) / 2;
    let peak = signals
        .iter()
        .map(|signal| u16::from(signal.cn0_db_hz))
        .max()
        .unwrap_or(0);
    let max = i32::from(peak.max(10).div_ceil(10) * 10);
    let bottom = y + height;
    for (value, line) in [(max, y), (max / 2, y + height / 2), (0, bottom)] {
        canvas.fill(
            Area {
                x: 32,
                y: line,
                w: plot_width,
                h: 1,
            },
            GRID,
        );
        let mut label = Text::<3>::new();
        let _ = write!(label, "{value}");
        canvas.text(
            7,
            if value == max { line } else { line - 3 },
            label.bytes(),
            Font::CAPTION,
            MUTED,
        );
    }
    for (index, signal) in signals.iter().enumerate() {
        let color = series(signal.constellation).1;
        let x = first + index as i32 * slot;
        let h = (i32::from(signal.cn0_db_hz) * height / max).max(1);
        canvas.fill(
            Area {
                x: x + inset,
                y: bottom - h,
                w: bar_width,
                h,
            },
            color,
        );
        // Stagger three-digit IDs in slots narrower than their native text width.
        let label_y = bottom
            + 3
            + if slot < Font::CAPTION.width(b"999") {
                (index % 2) as i32 * 8
            } else {
                0
            };
        if canvas.intersects_rows(label_y, Font::CAPTION.height()) {
            let mut label = Text::<3>::new();
            let _ = write!(label, "{}", signal.id);
            canvas.text(
                x + (slot - Font::CAPTION.width(label.bytes())) / 2,
                label_y,
                label.bytes(),
                Font::CAPTION,
                color,
            );
        }
    }
}

const SYSTEMS: [Constellation; 8] = [
    Constellation::Gps,
    Constellation::Galileo,
    Constellation::Beidou,
    Constellation::Glonass,
    Constellation::Sbas,
    Constellation::Qzss,
    Constellation::Navic,
    Constellation::Other,
];

fn series(system: Constellation) -> (&'static [u8], u16) {
    match system {
        Constellation::Gps => (b"GPS", 0x57f4),
        Constellation::Galileo => (b"GAL", 0x661f),
        Constellation::Beidou => (b"BDS", 0xff06),
        Constellation::Glonass => (b"GLO", 0xfb0d),
        Constellation::Sbas => (b"SBAS", 0xbc5f),
        Constellation::Qzss => (b"QZSS", 0x4fdf),
        Constellation::Navic => (b"NAVIC", 0xfc70),
        Constellation::Other => (b"OTHER", 0xbdf7),
    }
}

fn legend(canvas: &mut Raster<'_>, y: i32) {
    if canvas.intersects_rows(y, Font::CAPTION.height()) {
        let mut x = 12;
        for system in SYSTEMS {
            let (label, color) = series(system);
            canvas.text(x, y, label, Font::CAPTION, color);
            x += Font::CAPTION.width(label) + 8;
        }
    }
}
