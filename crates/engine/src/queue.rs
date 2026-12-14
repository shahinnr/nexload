//! Queues: how many downloads run at once, and at what times.

use crate::platform::{Date, DateTime};
use crate::{Error, ErrorKind, Result};

pub type QueueId = i64;

/// The queue that always exists.
pub const MAIN_QUEUE: QueueId = 1;
/// Most downloads of one queue that may be allowed at once.
pub const MAX_ACTIVE: u32 = 50;

const DAY: i64 = 24 * 60;

/// What the user wants to happen once a queue has nothing left to do. The engine only
/// stores this and repeats it in [`crate::Event::QueueFinished`]; the front end acts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum WhenDone {
    #[default]
    Nothing,
    CloseApp,
    Sleep,
    Hibernate,
    ShutDown,
}

impl WhenDone {
    const ALL: [Self; 5] = [
        Self::Nothing,
        Self::CloseApp,
        Self::Sleep,
        Self::Hibernate,
        Self::ShutDown,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Nothing => "nothing",
            Self::CloseApp => "close_app",
            Self::Sleep => "sleep",
            Self::Hibernate => "hibernate",
            Self::ShutDown => "shut_down",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|w| w.as_str() == text)
    }
}

/// When a queue starts and stops by itself. Times are minutes after midnight.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Schedule {
    pub start: Option<u16>,
    /// Belongs to the start before it, so it may be on the next day.
    pub stop: Option<u16>,
    /// Bit 0 is Monday.
    pub days: u8,
}

impl Schedule {
    pub const EVERY_DAY: u8 = 0b111_1111;

    pub fn is_empty(&self) -> bool {
        self.start.is_none() && self.stop.is_none()
    }

    fn check(&self) -> Result<()> {
        let wrong = |why| Err(Error::new(ErrorKind::InvalidInput, why));
        if [self.start, self.stop].iter().flatten().any(|&m| m >= 1440) {
            return wrong("a time must be before 24:00");
        }
        if !self.is_empty() && self.days & Self::EVERY_DAY == 0 {
            return wrong("a schedule needs at least one day");
        }
        if self.start.is_some() && self.start == self.stop {
            return wrong("the queue cannot start and stop at the same time");
        }
        Ok(())
    }

    /// The latest planned start (`true`) or stop up to `now`, and when that was. Times are
    /// as [`minutes`] counts them.
    pub(crate) fn latest(&self, now: i64) -> Option<(i64, bool)> {
        let today = now.div_euclid(DAY);
        // A week back, and one day more for a stop that belongs to the day before.
        (today - 8..=today)
            .filter(|&day| self.days & (1 << weekday(day)) != 0)
            .flat_map(|day| {
                let at = |minute: u16| day * DAY + i64::from(minute);
                let overnight = self.start.zip(self.stop).is_some_and(|(a, b)| b < a);
                let stop = self.stop.map(|m| at(m) + if overnight { DAY } else { 0 });
                [self.start.map(|m| (at(m), true)), stop.map(|m| (m, false))]
            })
            .flatten()
            .filter(|&(minute, _)| minute <= now)
            .max()
    }

    /// Whether a queue that just got this schedule should run now; `None` leaves it as is.
    pub(crate) fn runs_at(&self, now: i64) -> Option<bool> {
        match (self.start, self.stop) {
            (None, _) => None,
            // It waits for its time. "The last start" may have been a week ago.
            (Some(_), None) => Some(false),
            (Some(_), Some(_)) => Some(self.latest(now).is_some_and(|(_, start)| start)),
        }
    }
}

/// What the user can choose about a queue.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QueueSettings {
    /// Empty for the main queue, which the front end names in the user's language.
    pub name: String,
    /// How many downloads run at once.
    pub max_active: u32,
    pub schedule: Schedule,
    pub when_done: WhenDone,
}

impl QueueSettings {
    pub(crate) fn check(&self, id: Option<QueueId>) -> Result<()> {
        let wrong = |why: String| Err(Error::new(ErrorKind::InvalidInput, why));
        if id != Some(MAIN_QUEUE) && self.name.trim().is_empty() {
            return wrong("the queue needs a name".into());
        }
        if !(1..=MAX_ACTIVE).contains(&self.max_active) {
            return wrong(format!(
                "a queue can run between 1 and {MAX_ACTIVE} downloads at once"
            ));
        }
        self.schedule.check()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Queue {
    pub id: QueueId,
    pub settings: QueueSettings,
    /// Whether waiting downloads get started.
    pub running: bool,
    /// When `running` was last decided, by the user or the schedule. See [`minutes`].
    pub(crate) decided_at: i64,
}

/// Minutes since 1970 in the user's time zone. Only for comparing with each other.
pub(crate) fn minutes(now: DateTime) -> i64 {
    days(now.date) * DAY + i64::from(now.hour) * 60 + i64::from(now.minute)
}

/// Days since 1970-01-01. Counts years from March, so that the leap day comes last.
fn days(date: Date) -> i64 {
    let (month, day) = (i64::from(date.month), i64::from(date.day));
    let year = i64::from(date.year) - i64::from(month <= 2);
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    year * 365 + year.div_euclid(4) - year.div_euclid(100) + year.div_euclid(400) + day_of_year
        - 719_468
}

/// 0 is Monday.
fn weekday(day: i64) -> i64 {
    // 1970 began on a Thursday.
    (day + 3).rem_euclid(7)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(day: u16, hour: u16, minute: u16) -> i64 {
        // March 2026 begins on a Sunday, so the 2nd is a Monday.
        minutes(DateTime {
            date: Date {
                year: 2026,
                month: 3,
                day,
            },
            hour,
            minute,
        })
    }

    #[test]
    fn days_are_counted_correctly() {
        let date = |year, month, day| Date { year, month, day };
        assert_eq!(days(date(1970, 1, 1)), 0);
        assert_eq!(days(date(2000, 3, 1)), 11_017);
        assert_eq!(
            days(date(2028, 3, 1)) - days(date(2028, 2, 28)),
            2,
            "leap year"
        );
        assert_eq!(weekday(days(date(2026, 3, 2))), 0);
        assert_eq!(weekday(days(date(2026, 12, 13))), 6);
    }

    #[test]
    fn a_night_belongs_to_the_day_it_starts_on() {
        let night = Schedule {
            start: Some(22 * 60),
            stop: Some(6 * 60),
            days: 0b1, // Monday
        };
        assert_eq!(night.runs_at(at(2, 21, 59)), Some(false));
        assert_eq!(night.runs_at(at(2, 22, 0)), Some(true));
        assert_eq!(night.runs_at(at(3, 5, 59)), Some(true));
        assert_eq!(night.runs_at(at(3, 6, 0)), Some(false));
        assert_eq!(night.runs_at(at(3, 23, 0)), Some(false), "not on Tuesday");
        assert_eq!(night.latest(at(8, 23, 0)), Some((at(3, 6, 0), false)));
        assert_eq!(night.latest(at(9, 22, 5)), Some((at(9, 22, 0), true)));
    }

    #[test]
    fn half_a_schedule() {
        let start = Schedule {
            start: Some(120),
            stop: None,
            days: Schedule::EVERY_DAY,
        };
        assert_eq!(start.runs_at(at(2, 3, 0)), Some(false));
        assert_eq!(start.latest(at(2, 1, 0)), Some((at(1, 2, 0), true)));
        let stop = Schedule {
            start: None,
            stop: Some(480),
            days: Schedule::EVERY_DAY,
        };
        assert_eq!(stop.runs_at(at(2, 9, 0)), None);
        assert_eq!(stop.latest(at(2, 9, 0)), Some((at(2, 8, 0), false)));
        assert_eq!(Schedule::default().latest(at(2, 9, 0)), None);
    }

    #[test]
    fn nonsense_is_refused() {
        let good = QueueSettings {
            name: "Night".into(),
            max_active: 2,
            ..QueueSettings::default()
        };
        assert!(good.check(None).is_ok());
        for change in [
            |q: &mut QueueSettings| q.name = " ".into(),
            |q: &mut QueueSettings| q.max_active = 0,
            |q: &mut QueueSettings| q.max_active = MAX_ACTIVE + 1,
            |q: &mut QueueSettings| q.schedule.start = Some(5),
            |q: &mut QueueSettings| {
                q.schedule = Schedule {
                    start: Some(1440),
                    stop: None,
                    days: 1,
                }
            },
            |q: &mut QueueSettings| {
                q.schedule = Schedule {
                    start: Some(5),
                    stop: Some(5),
                    days: 1,
                }
            },
        ] {
            let mut bad = good.clone();
            change(&mut bad);
            assert!(bad.check(None).is_err(), "{bad:?}");
        }
        let mut main = good;
        main.name.clear();
        assert!(main.check(Some(MAIN_QUEUE)).is_ok());
    }
}
