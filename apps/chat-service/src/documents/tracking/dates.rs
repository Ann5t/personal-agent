use super::*;

// Resolve the owner's actual words at registration, never on every restart.
// An explicit time is a local service time, a day alone is an upper bound.
pub(super) fn end(db: &Connection, prompt: &str, v: &Value) -> Result<(i64, String)> {
    let now = db.query_row("SELECT unixepoch()", [], |r| r.get::<_, i64>(0))?;
    resolve(db, prompt, v, now)
}
pub(crate) fn resolve(db: &Connection, prompt: &str, v: &Value, now: i64) -> Result<(i64, String)> {
    let day = text(v, "day", 12)?;
    let clock = v["time"].as_str().unwrap_or("");
    ensure!(
        prompt.contains(day) && prompt.contains(clock),
        "use date and time from the request"
    );
    let base: String = db.query_row("SELECT date(?1,'unixepoch','localtime')", [now], |r| {
        r.get(0)
    })?;
    let date = if day.len() == 10
        && day.is_ascii()
        && day.as_bytes()[4] == b'-'
        && day.as_bytes()[7] == b'-'
    {
        ensure!(
            db.query_row("SELECT date(?1,'+0 days') IS ?1", [day], |r| r
                .get::<_, bool>(0))?,
            "invalid date"
        );
        day.to_string()
    } else {
        let delta = match day {
            "今天" => 0,
            "明天" => 1,
            "后天" => 2,
            _ => {
                let weekday = day.strip_prefix(['本', '这', '下']).unwrap_or(day);
                let weekday = weekday
                    .strip_prefix("星期")
                    .or_else(|| weekday.strip_prefix("周"))
                    .context("weekday")?;
                let target = ["一", "二", "三", "四", "五", "六", "日"]
                    .iter()
                    .position(|d| *d == weekday || *d == "日" && weekday == "天")
                    .context("weekday")? as i64;
                let today = db.query_row(
                    "SELECT (CAST(strftime('%w',?) AS INTEGER)+6)%7",
                    [&base],
                    |r| r.get::<_, i64>(0),
                )?;
                if day.starts_with('下') {
                    7 + target - today
                } else if day.starts_with(['本', '这']) {
                    target - today
                } else {
                    (target - today).rem_euclid(7)
                }
            }
        };
        db.query_row("SELECT date(?1,?2||' days')", params![base, delta], |r| {
            r.get(0)
        })?
    };
    let clock = if clock.is_empty() {
        "23:59:59".to_owned()
    } else {
        let (h, m) = clock.split_once([':', '：']).context("time")?;
        let h = h.parse::<u8>()?;
        let m = m.parse::<u8>()?;
        ensure!(h < 24 && m < 60, "time");
        format!("{h:02}:{m:02}:00")
    };
    let date_time = format!("{date} {clock}");
    let end = db.query_row("SELECT unixepoch(?1,'utc')", [&date_time], |r| {
        r.get::<_, i64>(0)
    })?;
    ensure!(end > now, "occasion has already ended");
    Ok((end, format!("{day}（{}）", &date_time[..16])))
}
