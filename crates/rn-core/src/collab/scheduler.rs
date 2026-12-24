//! Power-aware sync scheduling.
//!
//! The legacy behaviour (`Always`) is the original 1-second tick loop.
//! The scheduled modes exist for battery-sensitive contexts (Android
//! background service, headless server): outside a sync window the
//! engine does **no** periodic network work at all — gossip topics are
//! suspended, peers are not pinged, and the loop sleeps until the next
//! window (capped at 30s just to re-read the clock/schedule). Inside a
//! window it bursts: flush, join-poling, one peer ping, reconcile —
//! then re-checks every few seconds until the window ends. Incoming
//! iroh connections remain event-driven at all times (the endpoint
//! accepts streams/datagrams without any polling).

use crate::vault::config::DeveloperConfig;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum SyncSchedule {
    /// Legacy continuous loop (desktop default).
    #[default]
    Always,
    /// Daily window at a fixed UTC time-of-day (frontend converts from
    /// local time using the device timezone offset).
    Window {
        start_utc_min: u32,
        duration_mins: u32,
    },
    /// Every `interval_secs`, stay due for `window_secs`.
    Periodic {
        interval_secs: u64,
        window_secs: u64,
        anchor_unix: u64,
    },
}

impl SyncSchedule {
    pub fn from_developer_config(cfg: &DeveloperConfig) -> Self {
        match cfg.bg_mode.as_str() {
            "scheduled" => SyncSchedule::Window {
                start_utc_min: cfg.bg_window_start_utc_mins % 1440,
                duration_mins: cfg.bg_window_duration_mins.max(1),
            },
            "periodic" => SyncSchedule::Periodic {
                interval_secs: (cfg.bg_periodic_interval_mins.max(1) as u64) * 60,
                window_secs: (cfg.bg_periodic_window_mins.max(1) as u64) * 60,
                anchor_unix: cfg.bg_anchor_unix,
            },
            _ => SyncSchedule::Always,
        }
    }

    pub fn is_always(&self) -> bool {
        matches!(self, SyncSchedule::Always)
    }

    pub fn is_due(&self, now_unix: u64) -> bool {
        match self {
            SyncSchedule::Always => true,
            SyncSchedule::Window {
                start_utc_min,
                duration_mins,
            } => {
                if *duration_mins == 0 {
                    return false;
                }
                let minute_of_day = ((now_unix / 60) % 1440) as u32;
                let since_start = (minute_of_day + 1440 - (*start_utc_min % 1440)) % 1440;
                since_start < *duration_mins
            }
            SyncSchedule::Periodic {
                interval_secs,
                window_secs,
                anchor_unix,
            } => {
                if *interval_secs == 0 || *window_secs == 0 {
                    return false;
                }
                if now_unix < *anchor_unix {
                    return false;
                }
                (now_unix - *anchor_unix) % *interval_secs < *window_secs
            }
        }
    }

    /// Seconds until the next due moment (0 when already due).
    pub fn secs_until_due(&self, now_unix: u64) -> u64 {
        if self.is_due(now_unix) {
            return 0;
        }
        match self {
            SyncSchedule::Always => 0,
            SyncSchedule::Window { start_utc_min, .. } => {
                let now_day_secs = now_unix % 86_400;
                let start_secs = ((*start_utc_min % 1440) as u64) * 60;
                let delta = (start_secs + 86_400 - now_day_secs) % 86_400;
                if delta == 0 {
                    86_400
                } else {
                    delta
                }
            }
            SyncSchedule::Periodic {
                interval_secs,
                anchor_unix,
                ..
            } => {
                if *interval_secs == 0 {
                    return 86_400;
                }
                if now_unix < *anchor_unix {
                    return anchor_unix - now_unix;
                }
                let elapsed = (now_unix - *anchor_unix) % *interval_secs;
                interval_secs - elapsed
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utc(yday_secs: u64) -> u64 {
        // 2026-01-01T00:00:00Z-ish base (any midnight-aligned epoch works)
        1_767_225_600 + yday_secs
    }

    #[test]
    fn window_due_and_wrap_midnight() {
        // 22:00 UTC window, 6 minutes (e.g. 10PM local converted to UTC).
        let s = SyncSchedule::Window {
            start_utc_min: 22 * 60,
            duration_mins: 6,
        };
        assert!(!s.is_due(utc(21 * 3600)));
        assert!(s.is_due(utc(22 * 3600)));
        assert!(s.is_due(utc(22 * 3600 + 5 * 60 + 59)));
        assert!(!s.is_due(utc(22 * 3600 + 6 * 60)));
        assert_eq!(s.secs_until_due(utc(21 * 3600)), 3600);
        assert_eq!(s.secs_until_due(utc(22 * 3600)), 0);
        // Wraps past midnight: 23:58 + 6 min covers 00:02 next day.
        let w = SyncSchedule::Window {
            start_utc_min: 23 * 60 + 58,
            duration_mins: 6,
        };
        assert!(w.is_due(utc(23 * 3600 + 59 * 60)));
        assert!(w.is_due(utc(24 * 3600 + 2 * 60)));
        assert!(!w.is_due(utc(24 * 3600 + 4 * 60)));
        assert_eq!(w.secs_until_due(utc(12 * 3600)), (23 * 3600 + 58 * 60) - 12 * 3600);
    }

    #[test]
    fn periodic_hourly_one_minute_window() {
        let anchor = utc(0);
        let s = SyncSchedule::Periodic {
            interval_secs: 3600,
            window_secs: 60,
            anchor_unix: anchor,
        };
        assert!(s.is_due(anchor));
        assert!(s.is_due(anchor + 59));
        assert!(!s.is_due(anchor + 60));
        assert!(!s.is_due(anchor + 3599));
        assert!(s.is_due(anchor + 3600));
        assert_eq!(s.secs_until_due(anchor + 60), 3540);
        assert_eq!(s.secs_until_due(anchor + 3600), 0);
        // Before the anchor: not due, countdown to the anchor.
        assert!(!s.is_due(anchor - 10));
        assert_eq!(s.secs_until_due(anchor - 10), 10);
    }

    #[test]
    fn always_is_always_due() {
        let s = SyncSchedule::Always;
        assert!(s.is_due(0));
        assert!(s.is_due(utc(12345)));
        assert_eq!(s.secs_until_due(utc(999)), 0);
    }

    #[test]
    fn from_developer_config_modes() {
        let mut cfg = DeveloperConfig::default();
        assert_eq!(SyncSchedule::from_developer_config(&cfg), SyncSchedule::Always);
        cfg.bg_mode = "scheduled".into();
        cfg.bg_window_start_utc_mins = 22 * 60;
        cfg.bg_window_duration_mins = 6;
        assert_eq!(
            SyncSchedule::from_developer_config(&cfg),
            SyncSchedule::Window { start_utc_min: 1320, duration_mins: 6 }
        );
        cfg.bg_mode = "periodic".into();
        cfg.bg_periodic_interval_mins = 60;
        cfg.bg_periodic_window_mins = 1;
        cfg.bg_anchor_unix = 42;
        assert_eq!(
            SyncSchedule::from_developer_config(&cfg),
            SyncSchedule::Periodic { interval_secs: 3600, window_secs: 60, anchor_unix: 42 }
        );
        cfg.bg_mode = "bogus".into();
        assert_eq!(SyncSchedule::from_developer_config(&cfg), SyncSchedule::Always);
    }
}
