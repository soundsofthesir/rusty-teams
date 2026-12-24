//! The date headings of the message list.

use chrono::{Datelike, Days, NaiveDate, Weekday};

use crate::i18n::tr;
use app_base::format::{self, WeekdayWidth};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum DayGroup {
    Today,
    Yesterday,
    /// Another day of the current week.
    ThisWeek(Weekday),
    LastWeek,
    ThisMonth,
    LastMonth,
    Older,
}

impl DayGroup {
    pub fn of(day: NaiveDate, today: NaiveDate, first_day: Weekday) -> DayGroup {
        let week_start = today.week(first_day).first_day();
        let month_start = today.with_day(1).unwrap_or(today);
        let last_month = month_start.pred_opt().unwrap_or(month_start);
        if day >= today {
            DayGroup::Today
        } else if today.pred_opt() == Some(day) {
            DayGroup::Yesterday
        } else if day >= week_start {
            DayGroup::ThisWeek(day.weekday())
        } else if week_start
            .checked_sub_days(Days::new(7))
            .is_some_and(|start| day >= start)
        {
            DayGroup::LastWeek
        } else if day >= month_start {
            DayGroup::ThisMonth
        } else if (day.year(), day.month()) == (last_month.year(), last_month.month()) {
            DayGroup::LastMonth
        } else {
            DayGroup::Older
        }
    }

    pub fn label(self) -> String {
        match self {
            DayGroup::Today => tr("regional.today"),
            DayGroup::Yesterday => tr("regional.yesterday"),
            DayGroup::ThisWeek(day) => format::weekday_name(day, WeekdayWidth::Full),
            DayGroup::LastWeek => tr("outlook.last_week"),
            DayGroup::ThisMonth => tr("outlook.this_month"),
            DayGroup::LastMonth => tr("outlook.last_month"),
            DayGroup::Older => tr("outlook.older"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(day: (i32, u32, u32)) -> DayGroup {
        // A Wednesday.
        let today = NaiveDate::from_ymd_opt(2026, 12, 16).unwrap();
        let day = NaiveDate::from_ymd_opt(day.0, day.1, day.2).unwrap();
        DayGroup::of(day, today, Weekday::Mon)
    }

    #[test]
    fn days_fall_into_outlooks_date_headings() {
        assert_eq!(group((2026, 12, 17)), DayGroup::Today);
        assert_eq!(group((2026, 12, 16)), DayGroup::Today);
        assert_eq!(group((2026, 12, 15)), DayGroup::Yesterday);
        assert_eq!(group((2026, 12, 14)), DayGroup::ThisWeek(Weekday::Mon));
        assert_eq!(group((2026, 12, 13)), DayGroup::LastWeek);
        assert_eq!(group((2026, 12, 7)), DayGroup::LastWeek);
        assert_eq!(group((2026, 12, 6)), DayGroup::ThisMonth);
        assert_eq!(group((2026, 11, 30)), DayGroup::LastMonth);
        assert_eq!(group((2026, 10, 31)), DayGroup::Older);
    }

    #[test]
    fn last_month_crosses_the_year() {
        let today = NaiveDate::from_ymd_opt(2027, 1, 20).unwrap();
        let day = NaiveDate::from_ymd_opt(2026, 12, 24).unwrap();
        assert_eq!(DayGroup::of(day, today, Weekday::Mon), DayGroup::LastMonth);
    }
}
