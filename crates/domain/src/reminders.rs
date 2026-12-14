//! Calendar arithmetic is anchored to the offset shown at confirmation.
//! If a host was asleep, deliver one catch-up and skip all missed duplicates.
use crate::{Invalid, Result};
use agent_protocol::reminders::{Repeat, Timing};
use time::{Date, Duration, Month, OffsetDateTime, Weekday};

const BAD: Invalid = Invalid("请检查提醒时间和时区。");

fn local(ms: i64, offset: i32) -> Result<OffsetDateTime> {
    if !(-720..=840).contains(&offset) {
        return Err(BAD);
    }
    OffsetDateTime::from_unix_timestamp_nanos(
        (i128::from(ms) + i128::from(offset) * 60_000) * 1_000_000,
    )
    .map_err(|_| BAD)
}
pub fn validate(when: &Timing) -> Result<u8> {
    let title = when.title.trim();
    if title.is_empty() || title.chars().count() > 280 || title.chars().any(char::is_control) {
        return Err(Invalid("请填写 1 到 280 字的提醒内容。"));
    }
    let date = local(when.due, when.offset_minutes)?;
    if !(1970..=9998).contains(&date.year()) {
        return Err(BAD);
    }
    if when.repeat == Repeat::Weekdays
        && matches!(date.weekday(), Weekday::Saturday | Weekday::Sunday)
    {
        return Err(Invalid("工作日提醒请选择周一至周五的日期。"));
    }
    Ok(date.day())
}

pub fn label(when: &Timing) -> Result<String> {
    let at = local(when.due, when.offset_minutes)?;
    let offset = when.offset_minutes.unsigned_abs();
    let zone = if when.offset_minutes < 0 { "-" } else { "+" };
    let repeat = match when.repeat {
        Repeat::Once => "",
        Repeat::Daily => " · 每天",
        Repeat::Weekly => " · 每周",
        Repeat::Weekdays => " · 周一至周五",
        Repeat::Monthly => " · 每月",
    };
    Ok(format!(
        "{} {:02}:{:02} (UTC{zone}{:02}:{:02}){repeat}",
        at.date(),
        at.hour(),
        at.minute(),
        offset / 60,
        offset % 60
    ))
}

fn month_day(year: i32, month: Month, day: u8) -> Result<Date> {
    (1..=day.min(31))
        .rev()
        .find_map(|n| Date::from_calendar_date(year, month, n).ok())
        .ok_or(BAD)
}
pub fn next(when: &Timing, anchor: u8, now: i64) -> Result<Option<i64>> {
    if when.repeat == Repeat::Once {
        return Ok(None);
    }
    if now < when.due {
        return Ok(Some(when.due));
    }
    let start = local(when.due, when.offset_minutes)?;
    let today = local(now, when.offset_minutes)?;
    let mut date = today.date();
    let later = today.time() < start.time();
    match when.repeat {
        Repeat::Once => unreachable!(),
        Repeat::Monthly => {
            date = month_day(today.year(), today.month(), anchor)?;
            if date < today.date() || (date == today.date() && !later) {
                let y = today.year() + i32::from(today.month() == Month::December);
                date = month_day(y, today.month().next(), anchor)?;
            }
        }
        Repeat::Weekly => {
            let days = (start.weekday().number_from_monday() + 7
                - today.weekday().number_from_monday())
                % 7;
            date = date
                .checked_add(Duration::days(if days == 0 && !later {
                    7
                } else {
                    days.into()
                }))
                .ok_or(BAD)?;
        }
        Repeat::Daily | Repeat::Weekdays => {
            if !later {
                date = date.next_day().ok_or(BAD)?
            }
            while when.repeat == Repeat::Weekdays
                && matches!(date.weekday(), Weekday::Saturday | Weekday::Sunday)
            {
                date = date.next_day().ok_or(BAD)?
            }
        }
    }
    if date.year() > 9998 {
        return Ok(None);
    }
    let clock = date
        .with_time(start.time())
        .assume_utc()
        .unix_timestamp_nanos()
        / 1_000_000;
    Ok(Some(clock as i64 - i64::from(when.offset_minutes) * 60_000))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn utc(y: i32, m: u8, d: u8) -> i64 {
        Date::from_calendar_date(y, Month::try_from(m).unwrap(), d)
            .unwrap()
            .midnight()
            .assume_utc()
            .unix_timestamp()
            * 1000
    }
    #[test]
    fn february_keeps_original_month_day_and_weekdays_skip_weekend() {
        let mut t = Timing {
            brief: None,
            title: "喝水".into(),
            due: utc(2028, 1, 31),
            offset_minutes: 480,
            repeat: Repeat::Monthly,
        };
        let anchor = validate(&t).unwrap();
        t.due = next(&t, anchor, t.due).unwrap().unwrap();
        assert_eq!(t.due, utc(2028, 2, 29));
        assert_eq!(next(&t, anchor, t.due).unwrap(), Some(utc(2028, 3, 31)));
        t.due = utc(2026, 12, 11);
        t.repeat = Repeat::Weekdays;
        assert_eq!(next(&t, anchor, t.due).unwrap(), Some(utc(2026, 12, 14)));
        t.repeat = Repeat::Weekly;
        assert_eq!(
            next(&t, anchor, utc(2027, 1, 4)).unwrap(),
            Some(utc(2027, 1, 8))
        );
        t.repeat = Repeat::Daily;
        assert_eq!(
            next(&t, anchor, utc(2027, 1, 4) - 1).unwrap(),
            Some(utc(2027, 1, 4))
        );
        assert_eq!(
            next(&t, anchor, utc(2027, 1, 4)).unwrap(),
            Some(utc(2027, 1, 5))
        );
    }
}
