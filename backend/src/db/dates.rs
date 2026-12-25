//! Local-calendar boundaries as epoch milliseconds that never panic on DST
//! transitions or on years chrono cannot represent.

use chrono::{DateTime, Local, LocalResult, NaiveDate, NaiveDateTime, NaiveTime, TimeZone};

/// Epoch ms of the first instant of `date` in the local time zone.
pub(crate) fn local_day_start_ms(date: NaiveDate) -> i64 {
    day_start_ms_with(date, |naive| Local.from_local_datetime(naive))
}

/// Epoch ms of local midnight on 1 January `year`, or `None` when the year
/// is outside chrono's range.
pub(crate) fn local_year_start_ms(year: i32) -> Option<i64> {
    NaiveDate::from_ymd_opt(year, 1, 1).map(local_day_start_ms)
}

/// `[start, end)` of `year` in local time, or `None` when either edge is
/// outside chrono's range.
pub(crate) fn local_year_bounds(year: i32) -> Option<(i64, i64)> {
    let end_year = year.checked_add(1)?;
    Some((local_year_start_ms(year)?, local_year_start_ms(end_year)?))
}

/// Resolve the start of `date` with `resolve` mapping a wall-clock time to
/// zero, one or two instants. Midnight can repeat (fall back: take the
/// earlier instant) or not exist (zones that spring forward at 00:00: take
/// the first valid half hour after it).
fn day_start_ms_with<Tz, F>(date: NaiveDate, resolve: F) -> i64
where
    Tz: TimeZone,
    F: Fn(&NaiveDateTime) -> LocalResult<DateTime<Tz>>,
{
    for hour in 0..6 {
        for minute in [0, 30] {
            let Some(naive) = date.and_hms_opt(hour, minute, 0) else {
                continue;
            };
            if let Some(instant) = resolve(&naive).earliest() {
                return instant.timestamp_millis();
            }
        }
    }
    // No real zone skips six hours; read the wall clock as UTC, never panic.
    date.and_time(NaiveTime::MIN).and_utc().timestamp_millis()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;

    fn date(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    fn utc_ms(y: i32, m: u32, d: u32, h: u32, min: u32) -> i64 {
        date(y, m, d)
            .and_hms_opt(h, min, 0)
            .unwrap()
            .and_utc()
            .timestamp_millis()
    }

    #[test]
    fn unambiguous_midnight_uses_the_zone_offset() {
        let ist = FixedOffset::east_opt(5 * 3600 + 1800).unwrap();
        let ms = day_start_ms_with(date(2026, 3, 8), |n| ist.from_local_datetime(n));
        assert_eq!(ms, utc_ms(2026, 3, 7, 18, 30));
    }

    #[test]
    fn repeated_midnight_takes_the_earlier_instant() {
        let early = FixedOffset::east_opt(-3 * 3600).unwrap();
        let late = FixedOffset::east_opt(-4 * 3600).unwrap();
        let ms = day_start_ms_with(date(2026, 4, 5), |n| {
            LocalResult::Ambiguous(
                early.from_local_datetime(n).unwrap(),
                late.from_local_datetime(n).unwrap(),
            )
        });
        assert_eq!(ms, utc_ms(2026, 4, 5, 3, 0));
    }

    #[test]
    fn skipped_midnight_moves_to_the_first_valid_time() {
        let offset = FixedOffset::east_opt(-3 * 3600).unwrap();
        let ms = day_start_ms_with(date(2026, 9, 6), |n| {
            if n.time() < NaiveTime::from_hms_opt(1, 0, 0).unwrap() {
                LocalResult::None
            } else {
                offset.from_local_datetime(n)
            }
        });
        assert_eq!(ms, utc_ms(2026, 9, 6, 4, 0));
    }

    #[test]
    fn unresolvable_day_falls_back_to_utc_midnight() {
        let ms = day_start_ms_with::<FixedOffset, _>(date(2026, 1, 1), |_| LocalResult::None);
        assert_eq!(ms, utc_ms(2026, 1, 1, 0, 0));
    }

    #[test]
    fn local_conversion_never_panics_across_a_year() {
        let mut day = date(2026, 1, 1);
        let mut previous = i64::MIN;
        while day < date(2027, 1, 1) {
            let ms = local_day_start_ms(day);
            assert!(ms > previous);
            previous = ms;
            day = day.succ_opt().unwrap();
        }
    }

    #[test]
    fn out_of_range_years_return_none() {
        assert!(local_year_start_ms(i32::MAX).is_none());
        assert!(local_year_bounds(i32::MAX).is_none());
        assert!(local_year_bounds(i32::MIN).is_none());
        let (start, end) = local_year_bounds(2026).unwrap();
        assert!(start < end);
    }
}
