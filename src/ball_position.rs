//! Physical coordinates in one monitor's work area, independent of the capture display.
use super::{HIGH, TOP};
use crate::config::{Anchor, Ball};
use crate::overlay::scaling;
use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFOEXW, MonitorFromPoint};

pub(super) type Point = (i32, i32);
pub(super) type Size = (f32, f32);

/// Work rectangle as x, y, width, height; all in physical pixels.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Monitor {
    pub work: [i32; 4],
    pub dpi: f32,
    pub name: String,
}

impl Monitor {
    pub fn at((x, y): Point) -> Self {
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        let m = unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST) };
        if unsafe { GetMonitorInfoW(m, &mut info.monitorInfo) }.as_bool() {
            let r = info.monitorInfo.rcWork;
            if r.right > r.left && r.bottom > r.top {
                let end = info.szDevice.iter().position(|c| *c == 0).unwrap_or(info.szDevice.len());
                return Self { work: [r.left, r.top, r.right - r.left, r.bottom - r.top], dpi: scaling((x, y)), name: String::from_utf16_lossy(&info.szDevice[..end]) };
            }
        }
        let [left, top, right, bottom] = crate::overlay::display((x, y));
        Self { work: [left, top, (right - left).max(1), (bottom - top).max(1)], dpi: scaling((x, y)), name: String::new() }
    }

    /// Only re-enumerate when the selected display or the desktop topology changes.
    /// Keep the saved name when it disappears so reconnecting the display works.
    pub fn selected(name: &str, follow: Point) -> Self {
        if !name.is_empty() {
            for d in crate::displays::list() {
                let at = Self::at((d.x, d.y));
                if at.name.eq_ignore_ascii_case(name) {
                    return at;
                }
            }
        }
        Self::at(follow)
    }

    pub fn scale(&self, settings: &Ball) -> f32 {
        // Room for the longest one-line confirmation, text field and the close button.
        (self.dpi * settings.scale).min(self.work[2] as f32 / 468.).min(self.work[3] as f32 / 304.).max(0.25)
    }

    pub fn corner(&self, settings: &Ball, k: f32, size: Size) -> Size {
        let origin = self.origin(settings.anchor, k, size);
        self.fit((origin.0 + settings.offset_x as f32 * self.dpi, origin.1 + settings.offset_y as f32 * self.dpi), k, size)
    }

    /// Keep a stable edge while the strip opens to make room for the question or field.
    fn origin(&self, anchor: Anchor, k: f32, (w, h): Size) -> Size {
        use Anchor::*;
        let [x, y, width, height] = self.work.map(|n| n as f32);
        let dx = match anchor {
            TopLeft | BottomLeft => 16. * k,
            TopCenter | BottomCenter => (width - w * k) * 0.5,
            TopRight | BottomRight => width - (w + 16.) * k,
        };
        let dy = if bottom(anchor) { height - (h + TOP) * k } else { TOP * k };
        (x + dx, y + dy)
    }

    pub fn fit(&self, (x, y): Size, k: f32, (w, h): Size) -> Size {
        let [left, top, width, height] = self.work.map(|n| n as f32);
        let safe = |value: f32, min: f32, max: f32| value.clamp(min, max.max(min));
        // Leave room for the close button at the upper right even when it is not yet visible.
        (safe(x, left + 4. * k, left + width - (w + 16.) * k), safe(y, top + TOP * k, top + height - (h + 6.) * k))
    }

    /// Invert the placement at release, rather than saving absolute pixels.
    pub fn dropped(&self, corner: Size, k: f32, size: Size, settings: &Ball) -> Ball {
        use Anchor::*;
        let [left, top, width, height] = self.work.map(|n| n as f32);
        let fraction = (corner.0 + size.0 * k * 0.5 - left) / width;
        let side = if fraction < 0.25 {
            0
        } else if fraction > 0.75 {
            2
        } else {
            1
        };
        let anchor = if corner.1 + size.1 * k * 0.5 < top + height / 2. { [TopLeft, TopCenter, TopRight][side] } else { [BottomLeft, BottomCenter, BottomRight][side] };
        let origin = self.origin(anchor, k, size);
        let offset = |delta: f32| (delta / self.dpi).round().clamp(-32768., 32768.) as i32;
        Ball { anchor, offset_x: offset(corner.0 - origin.0), offset_y: offset(corner.1 - origin.1), display: self.name.clone(), ..settings.clone() }
    }
}

pub(super) fn bottom(anchor: Anchor) -> bool {
    matches!(anchor, Anchor::BottomLeft | Anchor::BottomCenter | Anchor::BottomRight)
}

pub(super) struct Drag {
    /// The hot point within the visible strip, in logical units, even when crossing DPI boundaries.
    pub start: Point,
    pub grab: Size,
    pub at: Point,
}

impl Drag {
    pub fn corner(&self, monitor: &Monitor, k: f32, size: Size) -> Size {
        let x = self.at.0 as f32 - self.grab.0.clamp(0., size.0) * k;
        let y = self.at.1 as f32 - self.grab.1.clamp(0., size.1.max(HIGH)) * k;
        monitor.fit((x, y), k, size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Anchor::*;

    fn screen(dpi: f32) -> Monitor {
        Monitor { work: [-2560, -1408, 2560, 1408], dpi, name: "left".into() }
    }

    #[test]
    fn origin_respects_top_taskbar_and_the_original_center() {
        let screen = Monitor { work: [0, 32, 1920, 1048], dpi: 1., name: String::new() };
        assert_eq!(screen.corner(&Ball::default(), 1., (44., 44.)), (938., 44.));
        let options = Ball { anchor: TopRight, offset_x: -18, offset_y: 14, ..Default::default() };
        assert_eq!(screen.corner(&options, 1., (44., 44.)), (1842., 58.));
        let plain = Monitor { work: [0, 0, 1920, 1080], ..screen };
        assert_eq!(plain.corner(&Ball::default(), 1., (44., 44.)), (938., 12.));
    }

    #[test]
    fn the_handle_stays_under_the_pointer_when_crossing_displays() {
        let grab = (8., 15.);
        let options = Ball { scale: 0.8, ..Default::default() };
        let size = (175., 44.);
        for dpi in [1., 1.25, 1.5, 2., 2.5] {
            let screen = screen(dpi);
            let k = screen.scale(&options);
            let drag = Drag { start: (900, 40), grab, at: (-1300, -600) };
            let at = drag.corner(&screen, k, size);
            assert!((at.0 + grab.0 * k + 1300.).abs() < 0.01 && (at.1 + grab.1 * k + 600.).abs() < 0.01);
            let saved = screen.dropped(at, k, size, &options);
            assert_eq!(saved.display, "left");
            let reopened = screen.corner(&saved, k, size);
            assert!((reopened.0 - at.0).abs() <= dpi / 2. + 0.01 && (reopened.1 - at.1).abs() <= dpi / 2. + 0.01);
        }
    }

    #[test]
    fn even_extreme_offsets_keep_the_whole_strip_and_close_button_reachable() {
        for monitor in [screen(2.), Monitor { work: [40, 0, 728, 700], dpi: 2., name: "portrait".into() }] {
            let [left, top, width, height] = monitor.work.map(|v| v as f32);
            for anchor in [TopLeft, TopCenter, TopRight, BottomLeft, BottomCenter, BottomRight] {
                for (offset_x, offset_y) in [(0, 0), (-32768, 32768), (32768, -32768)] {
                    let opts = Ball { anchor, offset_x, offset_y, scale: 1.5, ..Default::default() };
                    let k = monitor.scale(&opts);
                    for size in [(44., 44.), (392., 130.), (439., 272.)] {
                        let (x, y) = monitor.corner(&opts, k, size);
                        assert!(x >= left && y - 11. * k >= top);
                        assert!(x + (size.0 + 15.) * k <= left + width + 0.01 && y + size.1 * k <= top + height + 0.01);
                    }
                }
            }
        }
    }

    #[test]
    fn a_saved_right_edge_stays_put_as_the_bar_grows() {
        let screen = screen(1.5);
        let opts = Ball::default();
        let size = (44., 44.);
        let at = (-150., -140.);
        let saved = screen.dropped(at, 1.5, size, &opts);
        assert_eq!(saved.anchor, BottomRight);
        let small = screen.corner(&saved, 1.5, size);
        let expanded = screen.corner(&saved, 1.5, (392., 160.));
        assert_eq!((small.0 + 66., small.1 + 66.), (expanded.0 + 588., expanded.1 + 240.));
    }
}
