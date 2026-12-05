//! Time, hashing, and token helpers shared by both panel engines.
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{Datelike, TimeZone, Timelike};

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn random_u64() -> u64 {
    let mut h = RandomState::new().build_hasher();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    h.write_u128(nanos);
    h.write_u32(std::process::id());
    h.finish()
}

/// A random token using letters and digits that can't be confused for each
/// other when read aloud or typed on a phone.
pub fn random_token(len: usize) -> String {
    const ALPHABET: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
    let mut out = String::with_capacity(len);
    while out.len() < len {
        let mut v = random_u64();
        for _ in 0..10 {
            if out.len() >= len {
                break;
            }
            out.push(ALPHABET[(v % ALPHABET.len() as u64) as usize] as char);
            v /= ALPHABET.len() as u64;
        }
    }
    out
}

pub fn sha256_hex(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(data);
    let mut s = String::with_capacity(64);
    for b in digest.iter() {
        s.push_str(&format!("{:02x}", b));
    }
    s
}

/// Codes and passcodes are only ever stored salted and hashed.
pub fn hash_secret(salt: &str, secret: &str) -> String {
    sha256_hex(format!("roomguard|{}|{}", salt, secret).as_bytes())
}

pub fn local(ms: i64) -> chrono::DateTime<chrono::Local> {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|d| d.with_timezone(&chrono::Local))
        .unwrap_or_else(chrono::Local::now)
}

pub fn fmt_clock(ms: i64) -> String {
    local(ms).format("%-I:%M %p").to_string()
}

pub fn fmt_stamp(ms: i64) -> String {
    local(ms).format("%b %-d, %-I:%M:%S %p").to_string()
}

/// The time alone for today, otherwise the date and time.
pub fn fmt_when(ms: i64) -> String {
    let d = local(ms);
    if d.date_naive() == chrono::Local::now().date_naive() {
        d.format("%-I:%M %p").to_string()
    } else {
        d.format("%b %-d, %-I:%M %p").to_string()
    }
}

pub fn file_stamp(ms: i64) -> String {
    local(ms).format("%Y-%m-%d_%H-%M-%S").to_string()
}

#[derive(Clone, Copy, Debug)]
pub struct LocalParts {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    pub ordinal: u32,
}

pub fn parts(ms: i64) -> LocalParts {
    let d = local(ms);
    LocalParts {
        year: d.year(),
        month: d.month(),
        day: d.day(),
        hour: d.hour(),
        minute: d.minute(),
        second: d.second(),
        ordinal: d.ordinal(),
    }
}

/// How far to shift the panel clock so it reads `hour:minute` right now.
pub fn offset_to_time(now_ms: i64, hour: u32, minute: u32) -> i64 {
    let p = parts(now_ms);
    let cur = (p.hour * 3600 + p.minute * 60 + p.second) as i64;
    let want = (hour * 3600 + minute * 60) as i64;
    let mut d = want - cur;
    if d > 43_200 {
        d -= 86_400;
    }
    if d < -43_200 {
        d += 86_400;
    }
    d * 1000
}

/// Day of week index matching VISTA-20P SMTWTFS order (0=Sun .. 6=Sat).
pub fn weekday_idx(ms: i64) -> u8 {
    local(ms).weekday().num_days_from_sunday() as u8
}

/// 3-letter uppercase weekday matching the 6160V TIME/DATE display.
pub fn weekday_abbr(ms: i64) -> &'static str {
    match weekday_idx(ms) {
        0 => "SUN",
        1 => "MON",
        2 => "TUE",
        3 => "WED",
        4 => "THU",
        5 => "FRI",
        _ => "SAT",
    }
}

/// Authentic VISTA-20P 6160V Time/Date display lines:
/// Line 1: `TIME/DATE   THU`
/// Line 2: `10:12PM 07/11/19`
pub fn fmt_vista_time_date(ms: i64) -> (String, String) {
    let p = parts(ms);
    let (h12, ampm) = match p.hour {
        0 => (12, "AM"),
        1..=11 => (p.hour, "AM"),
        12 => (12, "PM"),
        _ => (p.hour - 12, "PM"),
    };
    let l1 = format!("TIME/DATE   {}", weekday_abbr(ms));
    let l2 = format!("{:02}:{:02}{} {:02}/{:02}/{:02}", h12, p.minute, ampm, p.month, p.day, p.year.rem_euclid(100));
    (l1, l2)
}

/// Authentic VISTA-20P `#60` Event Log timestamp line: `12:34AM 01/02/00`.
pub fn fmt_vista_event_time(ms: i64) -> String {
    fmt_vista_time_date(ms).1
}

/// How far to shift the panel clock so it reads the exact local date and time right now.
/// Returns `None` if the calendar date or time is invalid (e.g. Feb 30).
pub fn offset_to_datetime(now_ms: i64, year: i32, month: u32, day: u32, hour24: u32, minute: u32) -> Option<i64> {
    let date = chrono::NaiveDate::from_ymd_opt(year, month, day)?;
    let dt = date.and_hms_opt(hour24, minute, 0)?;
    let local_dt = chrono::Local.from_local_datetime(&dt).earliest()?;
    Some(local_dt.timestamp_millis() - now_ms)
}
