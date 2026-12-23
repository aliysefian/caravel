//! Five-field cron expressions (minute hour day-of-month month day-of-week), in UTC.
//!
//! This is the scheduler's vocabulary (ADR-0023): a standard five-field cron, numeric only.
//! Per field the supported syntax is `*`, `N`, `N-M`, `*/S`, `N-M/S`, and comma-separated
//! combinations thereof. Names such as `JAN` or `MON` are **not** supported. Day-of-week
//! accepts 0–7, where both 0 and 7 mean Sunday. As in standard cron, when both the
//! day-of-month and day-of-week fields are restricted, a day matches if **either** matches.
//!
//! Expressions are parsed once at startup: an invalid expression is a startup error, never a
//! runtime one. An expression that can never match (e.g. `0 0 30 2 *`, February 30th) parses
//! fine, but [`CronExpr::next_after`] eventually returns `None`, and the scheduler logs that
//! and stops that schedule.

use chrono::{DateTime, Datelike, NaiveDate, TimeDelta, Timelike, Utc};

/// How far [`CronExpr::next_after`] looks ahead for a matching day. Comfortably covers the leap
/// cycle *including* century non-leap years (2096 → 2104 is eight years), so any expression that
/// can ever match is found; anything needing more than this never matches (e.g. February 30th).
const MAX_DAY_LOOK_AHEAD_DAYS: u32 = 3000;

/// A parsed five-field cron expression. Ticks are computed in UTC.
#[derive(Debug, Clone)]
pub struct CronExpr {
    minute: [bool; 60],
    hour: [bool; 24],
    dom: [bool; 32],   // indices 1..=31
    month: [bool; 13], // indices 1..=12
    dow: [bool; 7],    // indices 0..=6, 0 = Sunday
    dom_restricted: bool,
    dow_restricted: bool,
}

/// Why an expression failed to parse.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid cron expression {expression:?}: {reason}")]
#[non_exhaustive]
pub struct CronError {
    pub expression: String,
    pub reason: String,
}

impl CronError {
    fn new(expression: &str, reason: impl Into<String>) -> Self {
        Self { expression: expression.to_owned(), reason: reason.into() }
    }
}

impl CronExpr {
    /// Parse `minute hour day-of-month month day-of-week`, five whitespace-separated fields.
    pub fn parse(expression: &str) -> Result<Self, CronError> {
        let fields: Vec<&str> = expression.split_whitespace().collect();
        if fields.len() != 5 {
            return Err(CronError::new(
                expression,
                format!(
                    "expected 5 fields (minute hour day-of-month month day-of-week), got {}",
                    fields.len()
                ),
            ));
        }
        // Each field parses to a membership table indexed by `value - min`; the bool is
        // whether the field was anything other than a plain `*` (the cron day rule).
        let (minute, _) = parse_field(expression, fields[0], 0, 59, "minute")?;
        let (hour, _) = parse_field(expression, fields[1], 0, 23, "hour")?;
        let (dom, _) = parse_field(expression, fields[2], 1, 31, "day-of-month")?;
        let (month, _) = parse_field(expression, fields[3], 1, 12, "month")?;
        let (dow, _) = parse_field(expression, fields[4], 0, 7, "day-of-week")?;

        let mut minute_arr = [false; 60];
        minute_arr.copy_from_slice(&minute);
        let mut hour_arr = [false; 24];
        hour_arr.copy_from_slice(&hour);
        // Day-of-month / month tables are indexed by value (1-based), so the parsed
        // 0-based tables fill indices 1.. of the wider array.
        let mut dom_arr = [false; 32];
        dom_arr[1..].copy_from_slice(&dom);
        let mut month_arr = [false; 13];
        month_arr[1..].copy_from_slice(&month);
        // Day-of-week: both 0 and 7 mean Sunday (standard cron); other values index directly.
        let mut dow_arr = [false; 7];
        for (i, slot) in dow_arr.iter_mut().enumerate() {
            *slot = dow[i] || (i == 0 && dow[7]);
        }
        Ok(Self {
            minute: minute_arr,
            hour: hour_arr,
            dom: dom_arr,
            month: month_arr,
            dow: dow_arr,
            dom_restricted: fields[2] != "*",
            dow_restricted: fields[4] != "*",
        })
    }

    /// The next tick strictly after `from`, in UTC, at minute resolution.
    ///
    /// Returns `None` when the expression can never match again within the lookahead window
    /// (e.g. `0 0 30 2 *`: February 30th does not exist). The result is exclusive: a tick
    /// exactly at `from` is not returned, so missed ticks are never replayed.
    pub fn next_after(&self, from: DateTime<Utc>) -> Option<DateTime<Utc>> {
        // Truncate `from` to the minute, then step one minute forward: exclusive semantics.
        let mut cand = from.with_second(0)?.with_nanosecond(0)? + TimeDelta::minutes(1);
        let mut days = 0u32;
        loop {
            if !self.month[cand.month() as usize] {
                cand = month_start(&cand)?;
                days += 1;
                if days > MAX_DAY_LOOK_AHEAD_DAYS {
                    return None;
                }
                continue;
            }
            if !self.day_matches(&cand.date_naive()) {
                cand = day_start(&cand)?;
                days += 1;
                if days > MAX_DAY_LOOK_AHEAD_DAYS {
                    return None;
                }
                continue;
            }
            // The day matches: scan hours from this one forward, and within each matching
            // hour scan minutes from the appropriate start. This is what keeps the scan
            // from walking past a matching hour on a minute mismatch.
            let first_hour = cand.hour();
            let first_minute = cand.minute();
            for h in first_hour..24 {
                if !self.hour[h as usize] {
                    continue;
                }
                let m0 = if h == first_hour { first_minute } else { 0 };
                for m in m0..60 {
                    if self.minute[m as usize] {
                        // All four setters are infallible for valid field values, but their
                        // `Option` is the type here: the last `?` is the return value itself.
                        return cand.with_hour(h)?.with_minute(m)?.with_second(0)?.with_nanosecond(0);
                    }
                }
            }
            // Nothing later today matches: try the next day from midnight.
            cand = day_start(&cand)?;
            days += 1;
            if days > MAX_DAY_LOOK_AHEAD_DAYS {
                return None;
            }
        }
    }

    /// Standard cron's day-of-month / day-of-week rule: when both fields are restricted
    /// (anything other than `*`), a day matches if either matches; otherwise the restricted
    /// one constrains.
    fn day_matches(&self, date: &NaiveDate) -> bool {
        let dom = self.dom[date.day() as usize];
        let dow = self.dow[date.weekday().num_days_from_sunday() as usize];
        if self.dom_restricted && self.dow_restricted { dom || dow } else { dom && dow }
    }
}

/// Parse one comma-separated field into a membership table indexed by value (`min..=max`).
/// The second component reports whether the field was anything other than a plain `*`, which
/// is what triggers the day-of-month / day-of-week OR rule.
fn parse_field(
    expression: &str,
    spec: &str,
    min: u32,
    max: u32,
    what: &str,
) -> Result<(Vec<bool>, bool), CronError> {
    let mut values = vec![false; (max - min + 1) as usize];
    for term in spec.split(',') {
        parse_term(expression, term, min, max, what, &mut values)?;
    }
    Ok((values, spec != "*"))
}

/// One comma-separated term: `*`, `N`, `N-M`, `*/S` or `N-M/S`.
fn parse_term(
    expression: &str,
    term: &str,
    min: u32,
    max: u32,
    what: &str,
    values: &mut [bool],
) -> Result<(), CronError> {
    let bad = |reason: String| CronError::new(expression, format!("'{what}' term {term:?}: {reason}"));
    let (base, step_spec) = match term.split_once('/') {
        None => (term, None),
        Some((b, s)) => (b, Some(s)),
    };
    if base.is_empty() {
        return Err(bad("empty range or value".into()));
    }
    let step = match step_spec {
        None => 1,
        Some(s) => {
            let n: u32 = s.parse().map_err(|_| bad(format!("step {s:?} must be a positive integer")))?;
            if n == 0 {
                return Err(bad("step must be at least 1".into()));
            }
            if base != "*" && !base.contains('-') {
                return Err(bad(format!("a step needs * or a range as its base (e.g. */{s} or 0-30/{s})")));
            }
            n
        }
    };
    let (start, end) = if base == "*" {
        (min, max)
    } else if let Some((a, b)) = base.split_once('-') {
        let a = parse_value(expression, a, min, max, what, term)?;
        let b = parse_value(expression, b, min, max, what, term)?;
        if a > b {
            return Err(bad(format!("range start {a} exceeds end {b}; ranges do not wrap")));
        }
        (a, b)
    } else {
        let a = parse_value(expression, base, min, max, what, term)?;
        (a, a)
    };
    let mut v = start;
    while v <= end {
        values[(v - min) as usize] = true;
        v += step;
    }
    Ok(())
}

fn parse_value(
    expression: &str,
    s: &str,
    min: u32,
    max: u32,
    what: &str,
    term: &str,
) -> Result<u32, CronError> {
    let n: u32 = s.parse().map_err(|_| {
        CronError::new(
            expression,
            format!("'{what}' term {term:?}: expected a number in {min}-{max} (names such as JAN or MON are not supported)"),
        )
    })?;
    if !(min..=max).contains(&n) {
        return Err(CronError::new(expression, format!("'{what}' value {n} is out of range {min}-{max}")));
    }
    Ok(n)
}

/// Midnight UTC on the first day of the month after `dt`'s.
fn month_start(dt: &DateTime<Utc>) -> Option<DateTime<Utc>> {
    let (year, month) =
        if dt.month() == 12 { (dt.year().checked_add(1)?, 1u32) } else { (dt.year(), dt.month() + 1) };
    NaiveDate::from_ymd_opt(year, month, 1).and_then(|d| d.and_hms_opt(0, 0, 0)).map(|dt| dt.and_utc())
}

/// Midnight UTC on the day after `dt`'s.
fn day_start(dt: &DateTime<Utc>) -> Option<DateTime<Utc>> {
    dt.date_naive().succ_opt()?.and_hms_opt(0, 0, 0).map(|dt| dt.and_utc())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Utc};

    fn utc(y: i32, m: u32, d: u32, hh: u32, mm: u32) -> DateTime<Utc> {
        Utc.from_utc_datetime(&NaiveDate::from_ymd_opt(y, m, d).unwrap().and_hms_opt(hh, mm, 0).unwrap())
    }

    fn next(expr: &str, from: DateTime<Utc>) -> Option<DateTime<Utc>> {
        CronExpr::parse(expr).unwrap().next_after(from)
    }

    fn fmt(t: DateTime<Utc>) -> String {
        t.format("%Y-%m-%d %H:%M").to_string()
    }

    #[test]
    fn rejects_malformed_expressions() {
        for bad in [
            "",             // no fields
            "* * * *",      // four fields
            "* * * * * *",  // six fields
            "60 * * * *",   // minute out of range
            "* 24 * * *",   // hour out of range
            "* * 0 * *",    // day-of-month starts at 1
            "* * * 13 *",   // month out of range
            "* * * * 8",    // day-of-week out of range (0-7)
            "*/0 * * * *",  // zero step
            "JAN * * * *",  // names are not supported
            "5-1 * * * *",  // ranges do not wrap
            "5/2 * * * *",  // a step needs * or a range
            "1,,2 * * * *", // empty term
            "* * * * MON",  // names are not supported
            "*/ * * * *",   // empty step
        ] {
            assert!(CronExpr::parse(bad).is_err(), "{bad:?} must be rejected");
        }
    }

    #[test]
    fn accepts_the_documented_syntax() {
        for ok in [
            "* * * * *",
            "*/15 * * * *",
            "0 3 * * *",
            "0 0 * * 1-5",
            "0 0 1,15 * *",
            "30 4 * * *",
            "0 0 * * 7", // 7 is Sunday, like 0
            "0 0 * * 0",
            "0-30/10 * * * *",
            "0 0 1-7,15 * *",
        ] {
            assert!(CronExpr::parse(ok).is_ok(), "{ok:?} must parse");
        }
    }

    #[test]
    fn day_of_week_seven_is_sunday_like_zero() {
        let sun = utc(2026, 12, 13, 0, 0); // a Sunday
        assert_eq!(next("0 9 * * 0", sun).map(fmt), next("0 9 * * 7", sun).map(fmt));
        // 09:00 the same Sunday is strictly after 00:00, so it is the next tick.
        assert_eq!(next("0 9 * * 0", sun).map(fmt), Some("2026-12-13 09:00".into()));
    }

    #[test]
    fn ticks_are_exclusive_and_minute_aligned() {
        // A tick exactly at `from` is not returned: missed ticks are never replayed.
        assert_eq!(next("* * * * *", utc(2026, 12, 13, 10, 0)).map(fmt), Some("2026-12-13 10:01".into()));
        assert_eq!(next("* * * * *", utc(2026, 12, 13, 10, 30)).map(fmt), Some("2026-12-13 10:31".into()));
        assert_eq!(next("0 * * * *", utc(2026, 12, 13, 10, 30)).map(fmt), Some("2026-12-13 11:00".into()));
    }

    #[test]
    fn computes_daily_weekly_and_monthly_ticks() {
        // 2026-12-13 is a Sunday.
        let sun = utc(2026, 12, 13, 5, 0);
        assert_eq!(next("30 4 * * *", sun).map(fmt), Some("2026-12-14 04:30".into()));
        assert_eq!(next("0 9 * * 1", sun).map(fmt), Some("2026-12-14 09:00".into())); // Monday
        assert_eq!(next("*/15 * * * *", utc(2026, 12, 13, 10, 7)).map(fmt), Some("2026-12-13 10:15".into()));
        assert_eq!(next("0 0 1,15 * *", utc(2026, 12, 2, 12, 0)).map(fmt), Some("2026-12-15 00:00".into()));
        assert_eq!(next("0 0 * * 1-5", utc(2026, 12, 18, 12, 0)).map(fmt), Some("2026-12-21 00:00".into())); // Friday -> Monday
    }

    #[test]
    fn day_of_month_and_day_of_week_or_when_both_restricted() {
        // Standard cron: with both fields restricted, either may match. From Sunday 2026-12-13
        // 00:00 (exclusive) the 13th is skipped as the starting instant; the next match is Monday
        // 2026-12-14, which matches through the (restricted) day-of-week field.
        let sun = utc(2026, 12, 13, 0, 0);
        assert_eq!(next("0 0 13 * 1", sun).map(fmt), Some("2026-12-14 00:00".into()));
    }

    #[test]
    fn leap_days_and_impossible_days() {
        // February 29th exists: it is found within the four-year leap cycle.
        assert_eq!(next("0 0 29 2 *", utc(2026, 3, 1, 0, 0)).map(fmt), Some("2028-02-29 00:00".into()));
        // February 30th does not: next_after gives up and the scheduler stops that schedule.
        assert_eq!(next("0 0 30 2 *", utc(2026, 1, 1, 0, 0)), None);
    }

    #[test]
    fn month_and_year_rollovers() {
        assert_eq!(next("0 0 1 1 *", utc(2026, 6, 1, 0, 0)).map(fmt), Some("2027-01-01 00:00".into()));
        assert_eq!(next("0 0 1 12 *", utc(2026, 6, 1, 0, 0)).map(fmt), Some("2026-12-01 00:00".into()));
    }
}
