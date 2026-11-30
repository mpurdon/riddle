//! The adaptive poll cadence (DAILY_DRIVER_PLAN §9): how often the sync
//! loop checks for mail, chosen from what the Mac knows about the person
//! rather than from the window. A fixed 45-second poll meant a reply could
//! sit unseen for most of a minute while you waited for it, and the same
//! poll ran all night for nobody.
//!
//! Pure policy, so it is tested with a scripted double and a given clock
//! time; the macOS calls (`CGEventSourceSecondsSinceLastEventType`, display
//! sleep, the battery) live behind `PresenceSignals` in the Tauri shell.
//! `NoSignals` reports nothing, which reads as Active: the CLI and the
//! tests keep polling as before. The loop that applies this is in `ops.rs`;
//! `CadenceStatus` is what it shares with the sync handler (a sync heard
//! from the provider) and with the Task Centre.
//!
//! | state | known by | poll |
//! |---|---|---|
//! | Active | input in the last 2 min | 10 s (or 1 min, or none, per the setting) |
//! | Away | no input for 2 to 30 min, display on | 1 min |
//! | Idle | no input for over 30 min, or display asleep | 5 min |
//! | Quiet hours | the window, while there is no input | 15 min |
//! | battery below 20 % | one tier slower than the state says | |
//!
//! `Manual` ("only when I ask") polls nothing on its own in any state; the
//! event-driven syncs (focus, Sync now, a send, a drain) still run.

use chrono::{DateTime, NaiveTime, Utc};
use parking_lot::Mutex;
use riddle_core::PollingStatus;
use riddle_settings::{ActiveCadence, NotificationSettings, SyncSettings};
use std::sync::Arc;
use std::time::Duration;

/// What the platform knows about the person. Every method is cheap and
/// never blocks: the loop reads them every few seconds.
pub trait PresenceSignals: Send + Sync {
    /// Seconds since the last keyboard, mouse or trackpad input anywhere on
    /// the machine (typing in another app counts); `None` when the platform
    /// cannot say.
    fn seconds_since_input(&self) -> Option<f64>;
    /// The main display is asleep.
    fn display_asleep(&self) -> bool;
    /// Running on battery with less than `pct` percent left.
    fn on_battery_below(&self, pct: u8) -> bool;
}

/// The signals as registered in `Services` (a concrete type, since
/// `Services::get` is keyed by type).
pub struct PresenceSource(pub Arc<dyn PresenceSignals>);

/// No idle information at all: reads as Active, so a headless process
/// polls at the active cadence as it always did.
pub struct NoSignals;

impl PresenceSignals for NoSignals {
    fn seconds_since_input(&self) -> Option<f64> {
        None
    }
    fn display_asleep(&self) -> bool {
        false
    }
    fn on_battery_below(&self, _pct: u8) -> bool {
        false
    }
}

/// No input for this long is Away.
pub const AWAY_AFTER: Duration = Duration::from_secs(2 * 60);
/// No input for this long is Idle.
pub const IDLE_AFTER: Duration = Duration::from_secs(30 * 60);
/// Input after a slower state syncs at once when the last poll is older.
pub const SNAP_IF_OLDER_THAN: Duration = Duration::from_secs(10);
/// Below this much battery the cadence is one tier slower.
pub const LOW_BATTERY_PCT: u8 = 20;

/// The tiers, slowest last: one tier slower from the last stays the last.
const TIERS: [Duration; 5] = [
    Duration::from_secs(10),
    Duration::from_secs(60),
    Duration::from_secs(5 * 60),
    Duration::from_secs(15 * 60),
    Duration::from_secs(30 * 60),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PollState {
    Active,
    Away,
    Idle,
    QuietHours,
    Manual,
}

impl PollState {
    pub fn as_str(self) -> &'static str {
        match self {
            PollState::Active => "active",
            PollState::Away => "away",
            PollState::Idle => "idle",
            PollState::QuietHours => "quiet_hours",
            PollState::Manual => "manual",
        }
    }
}

/// The state right now, from the signals, the settings and the local time.
pub fn poll_state(
    signals: &dyn PresenceSignals,
    settings: &SyncSettings,
    local_now: NaiveTime,
) -> PollState {
    if settings.active_cadence == ActiveCadence::Manual {
        return PollState::Manual;
    }
    // No information reads as input just now.
    let since = Duration::from_secs_f64(signals.seconds_since_input().unwrap_or(0.0).max(0.0));
    let no_input = since >= AWAY_AFTER;
    let quiet = settings.quiet_hours.enabled
        && in_window(
            local_now,
            &settings.quiet_hours.from,
            &settings.quiet_hours.to,
        );
    if signals.display_asleep() || since >= IDLE_AFTER {
        return if quiet {
            PollState::QuietHours
        } else {
            PollState::Idle
        };
    }
    if no_input {
        return if quiet {
            PollState::QuietHours
        } else {
            PollState::Away
        };
    }
    PollState::Active
}

/// How long between polls in `state`; `None` polls nothing on its own.
pub fn poll_every(
    state: PollState,
    settings: &SyncSettings,
    low_battery: bool,
) -> Option<Duration> {
    let tier = match state {
        PollState::Active => match settings.active_cadence {
            ActiveCadence::TenSeconds => 0,
            ActiveCadence::OneMinute => 1,
            ActiveCadence::Manual => return None,
        },
        PollState::Away => 1,
        PollState::Idle => 2,
        PollState::QuietHours => 3,
        PollState::Manual => return None,
    };
    let tier = if low_battery { tier + 1 } else { tier };
    Some(TIERS[tier.min(TIERS.len() - 1)])
}

/// Input after Away, Idle or Quiet hours syncs at once, if the last poll is
/// older than `SNAP_IF_OLDER_THAN`: coming back after an hour means current
/// mail within a second or two, not after the next tick.
pub fn snap_to_active(prev: PollState, now: PollState, last_poll_age: Duration) -> bool {
    now == PollState::Active
        && matches!(
            prev,
            PollState::Away | PollState::Idle | PollState::QuietHours
        )
        && last_poll_age > SNAP_IF_OLDER_THAN
}

/// Whether `now` falls in the window `from..to` (local "HH:MM"); a `to`
/// before `from` crosses midnight. An unparseable time or an empty window
/// is never inside.
fn in_window(now: NaiveTime, from: &str, to: &str) -> bool {
    let (Some((fh, fm)), Some((th, tm))) = (
        NotificationSettings::parse_time(from),
        NotificationSettings::parse_time(to),
    ) else {
        return false;
    };
    let (Some(from), Some(to)) = (
        NaiveTime::from_hms_opt(fh, fm, 0),
        NaiveTime::from_hms_opt(th, tm, 0),
    ) else {
        return false;
    };
    if from == to {
        false
    } else if from < to {
        from <= now && now < to
    } else {
        now >= from || now < to
    }
}

#[derive(Default)]
struct Inner {
    state: Option<PollState>,
    every: Option<Duration>,
    heard_at: Option<DateTime<Utc>>,
}

/// What the sync loop shares: the state it is in, for the Task Centre, and
/// when a sync last heard from the provider.
#[derive(Default)]
pub struct CadenceStatus {
    inner: Mutex<Inner>,
}

impl CadenceStatus {
    pub fn set_state(&self, state: PollState, every: Option<Duration>) {
        let mut inner = self.inner.lock();
        inner.state = Some(state);
        inner.every = every;
    }

    /// A sync got an answer from the provider.
    pub fn heard(&self, at: DateTime<Utc>) {
        self.inner.lock().heard_at = Some(at);
    }

    pub fn snapshot(&self) -> Option<PollingStatus> {
        let inner = self.inner.lock();
        inner.state.map(|state| PollingStatus {
            state: state.as_str().into(),
            every_seconds: inner.every.map(|d| d.as_secs() as u32),
            heard_at: inner.heard_at,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use riddle_settings::QuietHours;

    struct Scripted {
        since: Option<f64>,
        asleep: bool,
        battery: Option<u8>,
    }

    impl PresenceSignals for Scripted {
        fn seconds_since_input(&self) -> Option<f64> {
            self.since
        }
        fn display_asleep(&self) -> bool {
            self.asleep
        }
        fn on_battery_below(&self, pct: u8) -> bool {
            self.battery.is_some_and(|b| b < pct)
        }
    }

    fn input(seconds_ago: f64) -> Scripted {
        Scripted {
            since: Some(seconds_ago),
            asleep: false,
            battery: None,
        }
    }

    fn at(h: u32, m: u32) -> NaiveTime {
        NaiveTime::from_hms_opt(h, m, 0).unwrap()
    }

    fn settings() -> SyncSettings {
        SyncSettings::default()
    }

    const MIN: f64 = 60.0;

    #[test]
    fn the_poll_cadence_follows_system_input_display_sleep_and_quiet_hours() {
        let s = settings();
        let noon = at(12, 0);
        let state = |sig: &Scripted| poll_state(sig, &s, noon);
        assert_eq!(state(&input(5.0)), PollState::Active);
        assert_eq!(state(&input(119.0)), PollState::Active);
        assert_eq!(state(&input(2.0 * MIN)), PollState::Away);
        assert_eq!(state(&input(29.0 * MIN)), PollState::Away);
        assert_eq!(state(&input(30.0 * MIN)), PollState::Idle);
        assert_eq!(state(&input(3.0 * 60.0 * MIN)), PollState::Idle);
        let asleep = Scripted {
            since: Some(30.0),
            asleep: true,
            battery: None,
        };
        assert_eq!(state(&asleep), PollState::Idle, "a dark display is Idle");
        assert_eq!(
            poll_state(&input(10.0 * MIN), &s, at(23, 30)),
            PollState::QuietHours
        );
        assert_eq!(
            poll_state(&input(60.0 * MIN), &s, at(3, 0)),
            PollState::QuietHours,
            "the default window crosses midnight"
        );
        assert_eq!(
            poll_state(&input(60.0 * MIN), &s, at(7, 0)),
            PollState::Idle,
            "the window ends at 07:00"
        );
        assert_eq!(poll_state(&NoSignals, &s, at(23, 30)), PollState::Active);
        for (state, every) in [
            (PollState::Active, 10),
            (PollState::Away, 60),
            (PollState::Idle, 5 * 60),
            (PollState::QuietHours, 15 * 60),
        ] {
            assert_eq!(
                poll_every(state, &s, false),
                Some(Duration::from_secs(every)),
                "{state:?}"
            );
        }
        let mut minute = settings();
        minute.active_cadence = ActiveCadence::OneMinute;
        assert_eq!(
            poll_every(PollState::Active, &minute, false),
            Some(Duration::from_secs(60))
        );
        assert_eq!(
            poll_every(PollState::Away, &minute, false),
            Some(Duration::from_secs(60)),
            "the other tiers follow from the state, not the setting"
        );
        let mut manual = settings();
        manual.active_cadence = ActiveCadence::Manual;
        assert_eq!(poll_state(&input(1.0), &manual, noon), PollState::Manual);
        assert_eq!(poll_every(PollState::Manual, &manual, false), None);
        assert_eq!(PollState::QuietHours.as_str(), "quiet_hours");
    }

    #[test]
    fn input_after_an_hour_away_syncs_at_once_and_returns_to_ten_seconds() {
        let s = settings();
        let noon = at(12, 0);
        let before = poll_state(&input(60.0 * MIN), &s, noon);
        assert_eq!(before, PollState::Idle);
        let after = poll_state(&input(0.5), &s, noon);
        assert_eq!(after, PollState::Active);
        assert!(
            snap_to_active(before, after, Duration::from_secs(4 * 60)),
            "the last poll was minutes ago: sync now"
        );
        assert!(
            !snap_to_active(before, after, Duration::from_secs(4)),
            "a poll four seconds ago is current enough"
        );
        assert!(snap_to_active(
            PollState::Away,
            PollState::Active,
            Duration::from_secs(50)
        ));
        assert!(snap_to_active(
            PollState::QuietHours,
            PollState::Active,
            Duration::from_secs(50)
        ));
        assert!(
            !snap_to_active(
                PollState::Active,
                PollState::Active,
                Duration::from_secs(50)
            ),
            "staying Active is the ordinary tick, not a snap"
        );
        assert!(!snap_to_active(
            PollState::Active,
            PollState::Away,
            Duration::from_secs(50)
        ));
        assert_eq!(
            poll_every(after, &s, false),
            Some(Duration::from_secs(10)),
            "back to ten seconds"
        );
    }

    #[test]
    fn quiet_hours_override_only_while_there_is_no_input() {
        let s = settings();
        let night = at(23, 30);
        assert_eq!(
            poll_state(&input(10.0), &s, night),
            PollState::Active,
            "typing at 23:30 is Active"
        );
        assert_eq!(
            poll_state(&input(5.0 * MIN), &s, night),
            PollState::QuietHours,
            "away at night is quiet hours, not Away"
        );
        assert_eq!(
            poll_state(&input(45.0 * MIN), &s, night),
            PollState::QuietHours,
            "idle at night is quiet hours, not Idle"
        );
        let asleep = Scripted {
            since: Some(10.0 * MIN),
            asleep: true,
            battery: None,
        };
        assert_eq!(poll_state(&asleep, &s, night), PollState::QuietHours);
        let mut off = settings();
        off.quiet_hours.enabled = false;
        assert_eq!(poll_state(&input(5.0 * MIN), &off, night), PollState::Away);
        let mut day = settings();
        day.quiet_hours = QuietHours {
            enabled: true,
            from: "09:00".into(),
            to: "17:00".into(),
        };
        assert_eq!(
            poll_state(&input(5.0 * MIN), &day, at(12, 0)),
            PollState::QuietHours,
            "a window inside one day"
        );
        assert_eq!(
            poll_state(&input(5.0 * MIN), &day, at(17, 0)),
            PollState::Away
        );
        let mut empty = settings();
        empty.quiet_hours.from = "09:00".into();
        empty.quiet_hours.to = "09:00".into();
        assert_eq!(
            poll_state(&input(5.0 * MIN), &empty, at(9, 0)),
            PollState::Away,
            "from equal to to is no window"
        );
        let mut broken = settings();
        broken.quiet_hours.from = "nine".into();
        assert_eq!(
            poll_state(&input(5.0 * MIN), &broken, night),
            PollState::Away,
            "an unreadable time is no window, not a window all day"
        );
    }

    #[test]
    fn a_low_battery_slows_the_cadence_one_tier() {
        let s = settings();
        let low = Scripted {
            since: Some(1.0),
            asleep: false,
            battery: Some(15),
        };
        let fine = Scripted {
            since: Some(1.0),
            asleep: false,
            battery: Some(80),
        };
        assert!(low.on_battery_below(LOW_BATTERY_PCT));
        assert!(!fine.on_battery_below(LOW_BATTERY_PCT));
        assert_eq!(
            poll_every(PollState::Active, &s, true),
            Some(Duration::from_secs(60))
        );
        assert_eq!(
            poll_every(PollState::Away, &s, true),
            Some(Duration::from_secs(5 * 60))
        );
        assert_eq!(
            poll_every(PollState::Idle, &s, true),
            Some(Duration::from_secs(15 * 60))
        );
        assert_eq!(
            poll_every(PollState::QuietHours, &s, true),
            Some(Duration::from_secs(30 * 60))
        );
        let mut manual = settings();
        manual.active_cadence = ActiveCadence::Manual;
        assert_eq!(
            poll_every(PollState::Manual, &manual, true),
            None,
            "nothing is slower than nothing"
        );
    }

    #[test]
    fn the_status_snapshot_carries_the_state_the_interval_and_when_the_provider_was_heard() {
        let status = CadenceStatus::default();
        assert_eq!(status.snapshot(), None, "nothing before the loop runs");
        status.set_state(PollState::Idle, Some(Duration::from_secs(300)));
        let heard = Utc::now();
        status.heard(heard);
        let snap = status.snapshot().unwrap();
        assert_eq!(snap.state, "idle");
        assert_eq!(snap.every_seconds, Some(300));
        assert_eq!(snap.heard_at, Some(heard));
        status.set_state(PollState::Manual, None);
        assert_eq!(status.snapshot().unwrap().every_seconds, None);
    }
}
