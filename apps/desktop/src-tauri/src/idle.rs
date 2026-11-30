//! The presence signals the adaptive poll cadence reads (DAILY_DRIVER_PLAN
//! §9; policy in `riddle_app::cadence`): seconds since the last input
//! anywhere on the Mac, whether the display is asleep, and the battery.
//!
//! Input comes from `CGEventSourceSecondsSinceLastEventType` over the
//! combined session state, so typing in another app counts as being here;
//! it needs no accessibility permission. The display is read with
//! `CGDisplayIsAsleep(CGMainDisplayID())` on every tick rather than through
//! `NSWorkspace` sleep notifications: the loop polls every few seconds
//! anyway, and a poll needs no observer or run loop. Both are tiny
//! `extern "C"` declarations against the CoreGraphics framework; no crate
//! is added for them. The battery is `pmset -g batt`, parsed, refreshed
//! once a minute on its own thread: `IOPSCopyPowerSourcesInfo` returns
//! CoreFoundation containers that would need a CoreFoundation binding to
//! read, and the one number we want changes by the minute, not the second.
//! Off macOS every signal says "unknown", which the policy reads as Active.

use riddle_app::cadence::PresenceSignals;
use std::sync::Arc;

/// What `pmset -g batt` last said.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Battery {
    pub on_battery: bool,
    pub percent: Option<u8>,
}

/// The macOS signals; a stub elsewhere.
pub struct SystemSignals {
    battery: Arc<parking_lot::Mutex<Battery>>,
}

impl Default for SystemSignals {
    fn default() -> Self {
        Self::new()
    }
}

impl SystemSignals {
    pub fn new() -> Self {
        let battery = Arc::new(parking_lot::Mutex::new(Battery::default()));
        platform::watch_battery(battery.clone());
        Self { battery }
    }
}

impl PresenceSignals for SystemSignals {
    fn seconds_since_input(&self) -> Option<f64> {
        platform::seconds_since_input()
    }

    fn display_asleep(&self) -> bool {
        platform::display_asleep()
    }

    fn on_battery_below(&self, pct: u8) -> bool {
        let b = *self.battery.lock();
        b.on_battery && b.percent.is_some_and(|p| p < pct)
    }
}

/// `pmset -g batt` → whether the Mac draws from its battery and how full it
/// is. The output is two lines: "Now drawing from 'Battery Power'" and a
/// battery line such as " -InternalBattery-0 (id=123)\t85%; discharging;
/// 4:12 remaining present: true". A desktop Mac has no battery line.
pub fn parse_pmset(text: &str) -> Battery {
    let on_battery = text.contains("'Battery Power'");
    let percent = text
        .lines()
        .find(|l| l.contains("InternalBattery"))
        .and_then(|l| {
            l.split(|c: char| c.is_whitespace() || c == ';')
                .find_map(|tok| tok.strip_suffix('%'))
                .and_then(|n| n.parse::<u8>().ok())
        });
    Battery {
        on_battery,
        percent,
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::{parse_pmset, Battery};
    use riddle_observability::{rdebug, Category};
    use std::sync::Arc;
    use std::time::Duration;

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGEventSourceSecondsSinceLastEventType(state_id: i32, event_type: u32) -> f64;
        fn CGMainDisplayID() -> u32;
        fn CGDisplayIsAsleep(display: u32) -> u32;
    }

    /// `kCGEventSourceStateCombinedSessionState`: every input source of
    /// the login session together.
    const COMBINED_SESSION_STATE: i32 = 0;
    /// `kCGAnyInputEventType`: keyboard, mouse, trackpad, anything.
    const ANY_INPUT_EVENT_TYPE: u32 = u32::MAX;

    pub fn seconds_since_input() -> Option<f64> {
        // Safety: a plain query with constant arguments; no pointers cross.
        let s = unsafe {
            CGEventSourceSecondsSinceLastEventType(COMBINED_SESSION_STATE, ANY_INPUT_EVENT_TYPE)
        };
        (s.is_finite() && s >= 0.0).then_some(s)
    }

    pub fn display_asleep() -> bool {
        // Safety: both are queries by value on the main display's id.
        unsafe { CGDisplayIsAsleep(CGMainDisplayID()) != 0 }
    }

    /// Refresh the battery reading once a minute on a thread of its own,
    /// so a signal read never waits on a process.
    pub fn watch_battery(slot: Arc<parking_lot::Mutex<Battery>>) {
        std::thread::Builder::new()
            .name("riddle-battery".into())
            .spawn(move || loop {
                match std::process::Command::new("pmset")
                    .args(["-g", "batt"])
                    .output()
                {
                    Ok(out) if out.status.success() => {
                        let text = String::from_utf8_lossy(&out.stdout);
                        *slot.lock() = parse_pmset(&text);
                    }
                    Ok(out) => rdebug!(
                        Category::App,
                        "pmset exited with {}; battery unknown",
                        out.status
                    ),
                    Err(e) => rdebug!(Category::App, "pmset not run: {e}; battery unknown"),
                }
                std::thread::sleep(Duration::from_secs(60));
            })
            .map(drop)
            .unwrap_or_else(|e| rdebug!(Category::App, "battery watcher not started: {e}"));
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use super::Battery;
    use std::sync::Arc;

    pub fn seconds_since_input() -> Option<f64> {
        None
    }

    pub fn display_asleep() -> bool {
        false
    }

    pub fn watch_battery(_slot: Arc<parking_lot::Mutex<Battery>>) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pmset_output_says_whether_the_mac_is_on_battery_and_how_full_it_is() {
        let laptop = "Now drawing from 'Battery Power'\n -InternalBattery-0 (id=4653155)\t17%; discharging; 1:02 remaining present: true\n";
        assert_eq!(
            parse_pmset(laptop),
            Battery {
                on_battery: true,
                percent: Some(17)
            }
        );
        let plugged = "Now drawing from 'AC Power'\n -InternalBattery-0 (id=4653155)\t100%; charged; 0:00 remaining present: true\n";
        assert_eq!(
            parse_pmset(plugged),
            Battery {
                on_battery: false,
                percent: Some(100)
            }
        );
        let desktop = "Now drawing from 'AC Power'\n";
        assert_eq!(parse_pmset(desktop), Battery::default());
        let signals = SystemSignals {
            battery: Arc::new(parking_lot::Mutex::new(parse_pmset(laptop))),
        };
        assert!(signals.on_battery_below(20));
        assert!(!signals.on_battery_below(15));
        let signals = SystemSignals {
            battery: Arc::new(parking_lot::Mutex::new(parse_pmset(plugged))),
        };
        assert!(!signals.on_battery_below(101), "plugged in is never low");
    }
}
