use chrono::{DateTime, Datelike, Days, NaiveDateTime, TimeDelta, Timelike, Utc};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};

use super::POLICY;
use crate::{
    Fault, INVALID,
    event::{Fold, instant},
    routes::GAP,
};

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
enum Frequency {
    Once,
    Daily,
    Weekly,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Schedule {
    start: NaiveDateTime,
    end: NaiveDateTime,
    timezone: Tz,
    #[serde(default)]
    start_fold: Fold,
    #[serde(default)]
    end_fold: Fold,
    frequency: Frequency,
    count: i16,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub(crate) struct Slot {
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
}

impl Schedule {
    /// Resolve civil times independently, including both ends across a DST change.
    /// A gap or one disallowed occurrence rejects the entire reservation.
    pub(super) fn slots(
        &self,
        now: DateTime<Utc>,
        max_minutes: i16,
        advance_days: i16,
        max_occurrences: i16,
    ) -> Result<Vec<Slot>, Fault> {
        if !(1..=52).contains(&self.count)
            || (self.count == 1) != (self.frequency == Frequency::Once)
            || [self.start, self.end].iter().any(|t| {
                !(1900..=2199).contains(&t.year()) || t.second() != 0 || t.nanosecond() != 0
            })
        {
            return Err(INVALID);
        }
        if self.count > max_occurrences {
            return Err(POLICY);
        }
        let horizon = now + TimeDelta::days(advance_days.into());
        let step = match self.frequency {
            Frequency::Once => 0,
            Frequency::Daily => 1,
            Frequency::Weekly => 7,
        };
        let mut slots = Vec::new();
        for i in 0..self.count {
            let offset = Days::new((step * i) as u64);
            let start = instant(
                self.start.checked_add_days(offset).ok_or(INVALID)?,
                self.timezone,
                &self.start_fold,
            )
            .map_err(|_| GAP)?;
            let end = instant(
                self.end.checked_add_days(offset).ok_or(INVALID)?,
                self.timezone,
                &self.end_fold,
            )
            .map_err(|_| GAP)?;
            if start >= end || slots.last().is_some_and(|last: &Slot| last.end > start) {
                return Err(INVALID);
            }
            if start < now || end > horizon || end - start > TimeDelta::minutes(max_minutes.into())
            {
                return Err(POLICY);
            }
            slots.push(Slot { start, end });
        }
        Ok(slots)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn weekly(start: &str, end: &str) -> Schedule {
        serde_json::from_value(json!({
            "start": start, "end": end, "timezone": "America/New_York", "frequency": "weekly", "count": 2
        })).unwrap()
    }

    #[test]
    fn weekly_wall_times_cross_dst_and_one_gap_fails_the_series() {
        let now = "2027-03-01T00:00:00Z".parse().unwrap();
        let schedule = weekly("2027-03-07T09:00:00", "2027-03-07T10:00:00");
        let slots = schedule.slots(now, 60, 20, 2).ok().unwrap();
        assert_eq!(slots.len(), 2);
        assert_eq!(slots[1].start - slots[0].start, TimeDelta::hours(167));
        assert!(schedule.slots(now, 59, 20, 2).is_err());
        assert!(schedule.slots(now, 60, 12, 2).is_err());
        assert!(schedule.slots(now, 60, 20, 1).is_err());
        let gap = weekly("2027-03-07T02:30:00", "2027-03-07T03:30:00");
        assert_eq!(gap.slots(now, 60, 20, 2).unwrap_err().1, GAP.1);
    }

    #[test]
    fn repeated_hour_is_explicit_and_policy_uses_elapsed_time() {
        let now = "2027-11-01T00:00:00Z".parse().unwrap();
        let mut schedule = weekly("2027-11-07T01:00:00", "2027-11-07T01:30:00");
        schedule.end_fold = Fold::Later;
        assert!(schedule.slots(now, 60, 20, 2).is_err());
        let slots = schedule.slots(now, 90, 20, 2).ok().unwrap();
        assert_eq!(slots[0].end - slots[0].start, TimeDelta::minutes(90));
        schedule.start_fold = Fold::Later;
        assert!(schedule.slots(now, 30, 20, 2).is_ok());
    }
}
