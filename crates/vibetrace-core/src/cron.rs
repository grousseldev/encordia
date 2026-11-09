//! The cron rule of a Trigger (milestone 10, spec #387, "Cron rule"): a
//! hand-written five-field expression and its next due time. Pure: no I/O,
//! no clock.
//!
//! Syntax: `minute hour day-of-month month day-of-week`, numbers only (day of
//! week `0` to `7`, both `0` and `7` meaning Sunday). Each field takes `*`, a
//! number, a range `a-b`, a list with `,` and a step `*/n` or `a-b/n`. There
//! are no names, no macros and no `L`, `W`, `#` or `?`.
//!
//! Vixie's day rule: when both day fields start with something other than a
//! star, a day matches if either field matches. A field that starts with a
//! star (`*`, `*/2`) is a star, and then both fields must match.

use std::fmt::Display;

use chrono::Timelike;
use chrono::offset::LocalResult;
use chrono::{DateTime, Datelike, Duration, NaiveDate, NaiveDateTime, SecondsFormat, TimeZone};

/// How many years ahead a due time is looked for before giving up.
const SEARCH_YEARS: i32 = 100;

/// A field's name and its lowest and highest values.
const FIELDS: [(&str, u32, u32); 5] = [
    ("minute", 0, 59),
    ("hour", 0, 23),
    ("day of the month", 1, 31),
    ("month", 1, 12),
    ("day of the week", 0, 7),
];

/// A parsed cron expression: for each field, the set of values it allows as
/// a bit mask (bit `n` is the value `n`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cron {
    minutes: u64,
    hours: u64,
    days: u64,
    months: u64,
    /// Bits 0 to 6, Sunday being 0.
    weekdays: u64,
    days_star: bool,
    weekdays_star: bool,
}

/// Parses an expression, or says why it is refused.
pub fn parse(text: &str) -> Result<Cron, String> {
    let fields: Vec<&str> = text.split_whitespace().collect();
    if let Some(first) = fields.first()
        && first.starts_with('@')
    {
        return Err(format!(
            "macros such as {first:?} are not supported, write the five fields"
        ));
    }
    if fields.len() != 5 {
        return Err(format!(
            "expected 5 fields (minute hour day-of-month month day-of-week), found {}",
            fields.len()
        ));
    }
    let mut masks = [0u64; 5];
    for (index, field) in fields.iter().enumerate() {
        masks[index] = field_mask(field, FIELDS[index])?;
    }
    // Both 0 and 7 are Sunday.
    let weekdays = (masks[4] | (masks[4] >> 7 & 1)) & 0x7f;
    let rule = Cron {
        minutes: masks[0],
        hours: masks[1],
        days: masks[2],
        months: masks[3],
        weekdays,
        days_star: fields[2].starts_with('*'),
        weekdays_star: fields[4].starts_with('*'),
    };
    if (rule.days_star || rule.weekdays_star) && !rule.has_a_calendar_day() {
        return Err(format!(
            "never due: no month of {:?} has the day {:?}",
            fields[3], fields[2]
        ));
    }
    Ok(rule)
}

/// The values a field allows, as a bit mask.
fn field_mask(text: &str, (name, min, max): (&str, u32, u32)) -> Result<u64, String> {
    let mut mask = 0u64;
    for item in text.split(',') {
        if item.is_empty() {
            return Err(format!("{name}: empty item in {text:?}"));
        }
        let (range, step) = match item.split_once('/') {
            Some((range, step)) => (range, Some(step)),
            None => (item, None),
        };
        let (from, to) = if range == "*" {
            (min, max)
        } else if range.contains('-') {
            let parts: Vec<&str> = range.split('-').collect();
            if parts.len() != 2 || parts[0].is_empty() || parts[1].is_empty() {
                return Err(format!("{name}: malformed range {range:?}, use a-b"));
            }
            let from = number(parts[0], name, min, max)?;
            let to = number(parts[1], name, min, max)?;
            if from > to {
                return Err(format!("{name}: range {range:?} goes backwards"));
            }
            (from, to)
        } else if step.is_some() {
            return Err(format!(
                "{name}: a step follows * or a range, not {range:?}"
            ));
        } else {
            let value = number(range, name, min, max)?;
            (value, value)
        };
        let step = match step {
            None => 1,
            Some(text) => match step_of(text) {
                Some(step) => step,
                None => {
                    return Err(format!(
                        "{name}: invalid step {text:?}, use a positive number"
                    ));
                }
            },
        };
        let mut value = from;
        while value <= to {
            mask |= 1 << value;
            value = value.saturating_add(step);
        }
    }
    Ok(mask)
}

/// A step: digits only, at least 1.
fn step_of(text: &str) -> Option<u32> {
    if text.is_empty() || !text.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    text.parse().ok().filter(|step| *step > 0)
}

/// A number of a field, within its bounds.
fn number(text: &str, name: &str, min: u32, max: u32) -> Result<u32, String> {
    if text.is_empty() || !text.chars().all(|c| c.is_ascii_digit()) {
        return Err(not_a_number(text, name));
    }
    match text.parse::<u32>() {
        Ok(value) if (min..=max).contains(&value) => Ok(value),
        _ => Err(format!(
            "{name}: {text} is out of range, expected {min}-{max}"
        )),
    }
}

fn not_a_number(text: &str, name: &str) -> String {
    if text.contains('*') {
        return format!("{name}: {text:?} is not valid, a star stands alone or before a step");
    }
    if let Some(syntax) = ["#", "?"].iter().find(|syntax| text.contains(**syntax)) {
        return format!("{name}: the {syntax:?} syntax is not supported, use numbers");
    }
    let letters = text.chars().filter(|c| c.is_ascii_alphabetic()).count();
    if letters >= 2 {
        return format!("{name}: names such as {text:?} are not supported, use numbers");
    }
    if let Some(letter) = text.chars().find(|c| matches!(c, 'L' | 'W')) {
        return format!(
            "{name}: the {:?} syntax is not supported, use numbers",
            letter.to_string()
        );
    }
    format!("{name}: {text:?} is not a number")
}

impl Cron {
    /// The first due time strictly after `after`, in the time zone of
    /// `after`, or `None` when there is none in the next hundred years.
    ///
    /// The expression is read on the wall clock. A time that does not exist
    /// there (the gap of a DST change) is skipped. One that happens twice
    /// (the repeated hour) is due at its first pass only.
    pub fn next_after<Tz: TimeZone>(&self, after: &DateTime<Tz>) -> Option<DateTime<Tz>> {
        let zone = after.timezone();
        let minute = after.naive_local().with_second(0)?.with_nanosecond(0)?;
        let mut wall = minute.checked_add_signed(Duration::minutes(1))?;
        let last_year = wall.year() + SEARCH_YEARS;
        loop {
            wall = self.first_match_from(wall, last_year)?;
            let due = match zone.from_local_datetime(&wall) {
                LocalResult::Single(due) => Some(due),
                LocalResult::Ambiguous(first, _) => Some(first),
                LocalResult::None => None,
            };
            if let Some(due) = due
                && due > *after
            {
                return Some(due);
            }
            wall = wall.checked_add_signed(Duration::minutes(1))?;
        }
    }

    /// The last due time in the window after `after` and not after `until`
    /// (in the time zone of `after`), or `None` when there is none: what a
    /// timer that was not looking for a while takes as the due time it
    /// missed by the least.
    pub fn latest_due_between<Tz: TimeZone>(
        &self,
        after: &DateTime<Tz>,
        until: &DateTime<Tz>,
    ) -> Option<DateTime<Tz>> {
        let mut latest = None;
        let mut from = after.clone();
        while let Some(due) = self.next_after(&from) {
            if due > *until {
                break;
            }
            from = due.clone();
            latest = Some(due);
        }
        latest
    }

    /// The first wall-clock minute at or after `from` that the fields allow.
    fn first_match_from(&self, from: NaiveDateTime, last_year: i32) -> Option<NaiveDateTime> {
        let mut at = from;
        while at.year() <= last_year {
            let date = at.date();
            if self.months >> date.month() & 1 == 0 {
                at = first_of_next_month(date)?.and_hms_opt(0, 0, 0)?;
            } else if !self.day_matches(date) {
                at = date.succ_opt()?.and_hms_opt(0, 0, 0)?;
            } else if self.hours >> at.hour() & 1 == 0 {
                at = date
                    .and_hms_opt(at.hour(), 0, 0)?
                    .checked_add_signed(Duration::hours(1))?;
            } else if self.minutes >> at.minute() & 1 == 0 {
                at = at.checked_add_signed(Duration::minutes(1))?;
            } else {
                return Some(at);
            }
        }
        None
    }

    /// Vixie's day rule.
    fn day_matches(&self, date: NaiveDate) -> bool {
        let day = self.days >> date.day() & 1 == 1;
        let weekday = self.weekdays >> date.weekday().num_days_from_sunday() & 1 == 1;
        if self.days_star || self.weekdays_star {
            day && weekday
        } else {
            day || weekday
        }
    }

    /// Whether some month the expression allows has a day it allows (the
    /// 29th of February counts).
    fn has_a_calendar_day(&self) -> bool {
        (1..=12u32)
            .filter(|month| self.months >> month & 1 == 1)
            .any(|month| {
                let longest = match month {
                    2 => 29,
                    4 | 6 | 9 | 11 => 30,
                    _ => 31,
                };
                (1..=longest).any(|day| self.days >> day & 1 == 1)
            })
    }
}

fn first_of_next_month(date: NaiveDate) -> Option<NaiveDate> {
    if date.month() == 12 {
        NaiveDate::from_ymd_opt(date.year() + 1, 1, 1)
    } else {
        NaiveDate::from_ymd_opt(date.year(), date.month() + 1, 1)
    }
}

/// The occurrence key of a cron due time: RFC 3339 with its UTC offset, to
/// the second. Two passes of a repeated hour have two keys.
pub fn due_key<Tz: TimeZone>(due: &DateTime<Tz>) -> String
where
    Tz::Offset: Display,
{
    due.to_rfc3339_opts(SecondsFormat::Secs, false)
}

/// The `{{scheduled-at}}` value of a cron due time: `YYYY-MM-DD HH:MM` on
/// the wall clock of its time zone.
pub fn scheduled_at<Tz: TimeZone>(due: &DateTime<Tz>) -> String
where
    Tz::Offset: Display,
{
    due.format("%Y-%m-%d %H:%M").to_string()
}
