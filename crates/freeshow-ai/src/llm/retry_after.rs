use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::Value;

pub(super) fn header(value: &str) -> Option<u64> {
    let value = value.trim();
    if let Ok(seconds) = value.parse() {
        return Some(seconds);
    }

    let deadline = http_date(value)?;
    let remaining = deadline
        .duration_since(SystemTime::now())
        .unwrap_or_default();
    Some(round_up_seconds(remaining))
}

pub(super) fn body(data: &Value, message: Option<&str>) -> Option<u64> {
    for fields in [&data["error"], data] {
        for name in ["retry_after", "retryAfter"] {
            let value = &fields[name];
            if let Some(seconds) = value.as_u64() {
                return Some(seconds);
            }
            if let Some(seconds) = value.as_f64() {
                if let Ok(delay) = Duration::try_from_secs_f64(seconds) {
                    return Some(round_up_seconds(delay));
                }
            }
            if let Some(seconds) = value.as_str().and_then(header) {
                return Some(seconds);
            }
        }
        if let Some(details) = fields["details"].as_array() {
            for detail in details {
                if detail["@type"] == "type.googleapis.com/google.rpc.RetryInfo" {
                    if let Some(delay) = detail["retryDelay"].as_str().and_then(provider_duration) {
                        return Some(delay);
                    }
                }
            }
        }
    }

    // OpenAI may include a delay in its error message instead of a retry field.
    let (_, delay) = message?.split_once("try again in ")?;
    provider_duration(
        delay
            .split_whitespace()
            .next()?
            .trim_end_matches(['.', ',', ';']),
    )
}

fn provider_duration(mut value: &str) -> Option<u64> {
    if value.is_empty() {
        return None;
    }

    let mut total = Duration::ZERO;
    while !value.is_empty() {
        let (count, suffix) = value.split_at(value.find(|c: char| c.is_ascii_alphabetic())?);
        let end = suffix
            .find(|c: char| !c.is_ascii_alphabetic())
            .unwrap_or(suffix.len());
        let (unit, rest) = suffix.split_at(end);
        let factor = match unit {
            "ms" => 0.001,
            "s" => 1.0,
            "m" => 60.0,
            "h" => 3600.0,
            _ => return None,
        };
        let duration = Duration::try_from_secs_f64(count.parse::<f64>().ok()? * factor).ok()?;
        total = total.checked_add(duration)?;
        value = rest;
    }
    Some(round_up_seconds(total))
}

fn round_up_seconds(duration: Duration) -> u64 {
    duration
        .as_secs()
        .saturating_add(u64::from(duration.subsec_nanos() != 0))
}

// The IMF-fixdate form of Retry-After uses an absolute UTC deadline.
fn http_date(value: &str) -> Option<SystemTime> {
    let (_, date) = value.split_once(", ")?;
    let fields: Vec<_> = date.split_ascii_whitespace().collect();
    let [day, month, year, time, "GMT"] = fields.as_slice() else {
        return None;
    };
    let month = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ]
    .iter()
    .position(|name| name == month)?;
    let day: u64 = day.parse().ok()?;
    let year: u16 = year.parse().ok()?;
    let year = i64::from(year);
    let days_before_year = |year| {
        let previous = year - 1;
        previous * 365 + previous / 4 - previous / 100 + previous / 400
    };
    let leap = u64::from(days_before_year(year + 1) - days_before_year(year) == 366);
    let month_lengths = [31, 28 + leap, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    if day == 0 || day > month_lengths[month] {
        return None;
    }
    let (hour, rest) = time.split_once(':')?;
    let (minute, second) = rest.split_once(':')?;
    let (hour, minute, second): (u64, u64, u64) = (
        hour.parse().ok()?,
        minute.parse().ok()?,
        second.parse().ok()?,
    );
    if hour >= 24 || minute >= 60 || second >= 60 {
        return None;
    }

    let day_of_year = month_lengths[..month].iter().sum::<u64>() + day - 1;
    let days_since_epoch = days_before_year(year) - days_before_year(1970) + day_of_year as i64;
    let seconds = days_since_epoch * 86_400 + (hour * 3600 + minute * 60 + second) as i64;
    if seconds < 0 {
        UNIX_EPOCH.checked_sub(Duration::from_secs(seconds.unsigned_abs()))
    } else {
        UNIX_EPOCH.checked_add(Duration::from_secs(seconds as u64))
    }
}
