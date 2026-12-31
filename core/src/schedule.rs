//! The download window: days of the week and a time of day when downloads may run (for night-time
//! data plans, or to keep the line free during the day). Local wall-clock time.

use chrono::{Datelike, NaiveDateTime, Timelike};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Window {
    pub enabled: bool,
    /// Monday first. The day a window *starts* on: 23:00-07:00 on Friday runs into Saturday morning.
    pub days: [bool; 7],
    /// Minutes after midnight. start == end means the whole day.
    pub start: u16,
    pub end: u16,
}

impl Default for Window {
    fn default() -> Self {
        Window { enabled: false, days: [true; 7], start: 0, end: 0 }
    }
}

impl Window {
    /// Whether downloads may run at this moment.
    pub fn open_at(&self, t: NaiveDateTime) -> bool {
        if !self.enabled {
            return true;
        }
        let (start, end) = (self.start.min(1439) as u32, self.end.min(1439) as u32);
        let m = t.hour() * 60 + t.minute();
        let today = t.weekday().num_days_from_monday() as usize;
        let yesterday = (today + 6) % 7;
        if start == end {
            return self.days[today];
        }
        if start < end {
            self.days[today] && m >= start && m < end
        } else {
            // crosses midnight: the evening part belongs to today, the morning part to yesterday
            (self.days[today] && m >= start) || (self.days[yesterday] && m < end)
        }
    }

    pub fn valid(&self) -> bool {
        self.start < 1440 && self.end < 1440 && self.days.iter().any(|d| *d)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    fn at(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(y, mo, d).unwrap().and_hms_opt(h, mi, 0).unwrap()
    }

    #[test]
    fn plain_and_overnight() {
        let off = Window::default();
        assert!(off.open_at(at(2026, 12, 2, 13, 0)));
        // 09:00-17:00 on weekdays (2026-12-02 is a Wednesday)
        let day = Window { enabled: true, days: [true, true, true, true, true, false, false], start: 540, end: 1020 };
        assert!(day.open_at(at(2026, 12, 2, 9, 0)));
        assert!(!day.open_at(at(2026, 12, 2, 17, 0)));
        assert!(!day.open_at(at(2026, 12, 5, 12, 0)), "Saturday");
        // 23:00-07:00 starting Friday only
        let night = Window { enabled: true, days: [false, false, false, false, true, false, false], start: 1380, end: 420 };
        assert!(night.open_at(at(2026, 12, 4, 23, 30)), "Friday night");
        assert!(night.open_at(at(2026, 12, 5, 6, 59)), "into Saturday morning");
        assert!(!night.open_at(at(2026, 12, 5, 7, 0)));
        assert!(!night.open_at(at(2026, 12, 5, 23, 30)), "Saturday night isn't in it");
        assert!(!night.open_at(at(2026, 12, 4, 6, 0)), "Friday morning belongs to Thursday");
        // whole days
        let weekend = Window { enabled: true, days: [false, false, false, false, false, true, true], start: 0, end: 0 };
        assert!(weekend.open_at(at(2026, 12, 6, 3, 0)));
        assert!(!weekend.open_at(at(2026, 12, 7, 3, 0)));
    }

    #[test]
    fn daylight_saving_days_are_wall_clock() {
        // 2027-03-28 (Europe) skips 02:00-03:00 and 2027-10-31 repeats it: the window follows the
        // clock on the wall, so 01:00-04:00 is simply shorter or longer those nights
        let w = Window { enabled: true, days: [true; 7], start: 60, end: 240 };
        assert!(w.open_at(at(2027, 3, 28, 3, 30)));
        assert!(w.open_at(at(2027, 10, 31, 2, 30)));
        assert!(!w.open_at(at(2027, 10, 31, 4, 0)));
    }
}
