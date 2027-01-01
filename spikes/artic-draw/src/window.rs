//! Track the drawing surface as the host reports changes.

use artic::render::SurfaceId;
use artic_platform::SurfaceInfo;
use std::io;

/// The benchmark window and the last surface report it accepted.
#[derive(Default)]
pub struct Window(Option<(SurfaceId, SurfaceInfo)>);

impl Window {
    /// Return the surface and its most recent accepted report.
    pub fn current(&self) -> Option<(SurfaceId, SurfaceInfo)> {
        self.0
    }

    /// Keep the latest report and return whether the size or scale changed.
    /// Reject other surfaces at any time and size or scale changes once input begins.
    pub fn changed(
        &mut self,
        surface: SurfaceId,
        info: SurfaceInfo,
        began: bool,
    ) -> io::Result<bool> {
        let changed = if let Some((id, old)) = self.0 {
            if id != surface {
                return Err(io::Error::other("unexpected window"));
            }
            info.size != old.size || info.scale != old.scale
        } else {
            false
        };
        if began && changed {
            return Err(io::Error::other("window size or scale changed"));
        }
        self.0 = Some((surface, info));
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use artic::render::PhysicalSize;
    use artic_platform::DisplayId;

    const SURFACE: SurfaceId = SurfaceId::new(1);
    const INITIAL: SurfaceInfo = SurfaceInfo {
        size: PhysicalSize::new(1280, 800),
        scale: 1.0,
        display: DisplayId::new(1),
        refresh_rate: None,
    };

    #[test]
    fn a_window_may_settle_before_the_first_input() {
        let mut window = Window::default();
        assert_eq!(window.current(), None);
        assert!(!window.changed(SURFACE, INITIAL, false).unwrap());
        assert_eq!(window.current(), Some((SURFACE, INITIAL)));
        let scaled = SurfaceInfo {
            scale: 1.5,
            ..INITIAL
        };
        let resized = SurfaceInfo {
            size: PhysicalSize::new(1920, 1200),
            ..scaled
        };
        for info in [scaled, resized] {
            assert!(window.changed(SURFACE, info, false).unwrap());
            assert_eq!(window.current(), Some((SURFACE, info)));
            assert!(!window.changed(SURFACE, info, false).unwrap());
        }
    }

    #[test]
    fn a_change_after_the_first_input_is_refused() {
        let mut window = Window::default();
        window.changed(SURFACE, INITIAL, false).unwrap();
        for info in [
            SurfaceInfo {
                scale: 1.5,
                ..INITIAL
            },
            SurfaceInfo {
                size: PhysicalSize::new(1920, 1200),
                ..INITIAL
            },
        ] {
            let error = window.changed(SURFACE, info, true).unwrap_err();
            assert_eq!(error.to_string(), "window size or scale changed");
            assert_eq!(window.current(), Some((SURFACE, INITIAL)));
        }
    }

    #[test]
    fn another_window_is_refused() {
        let mut window = Window::default();
        window.changed(SURFACE, INITIAL, false).unwrap();
        for began in [false, true] {
            assert!(window.changed(SurfaceId::new(2), INITIAL, began).is_err());
            assert_eq!(window.current(), Some((SURFACE, INITIAL)));
        }
    }

    #[test]
    fn a_late_refresh_rate_is_kept() {
        let mut window = Window::default();
        window.changed(SURFACE, INITIAL, false).unwrap();
        let rated = SurfaceInfo {
            refresh_rate: Some(60.0),
            ..INITIAL
        };
        let moved = SurfaceInfo {
            display: DisplayId::new(2),
            ..rated
        };
        for info in [rated, moved] {
            assert!(!window.changed(SURFACE, info, true).unwrap());
            assert_eq!(window.current(), Some((SURFACE, info)));
        }
    }
}
