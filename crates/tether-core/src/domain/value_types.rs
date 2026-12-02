use chrono::{DateTime, Datelike, NaiveDate, NaiveDateTime, NaiveTime, SecondsFormat, TimeZone, Timelike, Utc};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::HashMap;
use uuid::Uuid;

pub type Timestamp = DateTime<Utc>;

/// Millisecond-precision UTC timestamp utilities matching Swift TetherJSON.
pub struct TetherTime;

impl TetherTime {
    pub fn now() -> Timestamp {
        Self::truncate_ms(Utc::now())
    }

    pub fn truncate_ms(dt: Timestamp) -> Timestamp {
        let ms = dt.timestamp_millis();
        Utc.timestamp_millis_opt(ms).single().unwrap_or(dt)
    }

    pub fn from_millis(ms: i64) -> Timestamp {
        Utc.timestamp_millis_opt(ms)
            .single()
            .unwrap_or_else(Self::now)
    }

    pub fn format_iso8601(dt: Timestamp) -> String {
        let truncated = Self::truncate_ms(dt);
        truncated.to_rfc3339_opts(SecondsFormat::Millis, true)
    }

    pub fn parse_iso8601(raw: &str) -> Option<Timestamp> {
        let trimmed = raw.trim();
        if trimmed.is_empty() || !has_valid_gregorian_date_prefix(trimmed) {
            return None;
        }
        if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
            return Some(Self::truncate_ms(dt.with_timezone(&Utc)));
        }
        if let Some(normalized) = normalize_sqlite_utc_timestamp(trimmed) {
            if let Ok(dt) = DateTime::parse_from_rfc3339(&normalized) {
                return Some(Self::truncate_ms(dt.with_timezone(&Utc)));
            }
            if let Ok(dt) = DateTime::parse_from_str(&normalized, "%Y-%m-%dT%H:%M:%S%.f%z") {
                return Some(Self::truncate_ms(dt.with_timezone(&Utc)));
            }
            if let Ok(dt) = DateTime::parse_from_str(&normalized, "%Y-%m-%dT%H:%M:%S%z") {
                return Some(Self::truncate_ms(dt.with_timezone(&Utc)));
            }
        }
        // Fallback: RFC3339-like with +HHMM without colon
        if let Ok(dt) = DateTime::parse_from_str(trimmed, "%Y-%m-%dT%H:%M:%S%.f%z") {
            return Some(Self::truncate_ms(dt.with_timezone(&Utc)));
        }
        if let Ok(dt) = DateTime::parse_from_str(trimmed, "%Y-%m-%dT%H:%M:%S%z") {
            return Some(Self::truncate_ms(dt.with_timezone(&Utc)));
        }
        None
    }
}

fn has_valid_gregorian_date_prefix(value: &str) -> bool {
    let b = value.as_bytes();
    if b.len() < 10 {
        return false;
    }
    let digit = |i: usize| -> Option<u32> {
        let ch = b[i];
        if ch.is_ascii_digit() {
            Some((ch - b'0') as u32)
        } else {
            None
        }
    };
    if b[4] != b'-' || b[7] != b'-' {
        return false;
    }
    let (Some(y1), Some(y2), Some(y3), Some(y4)) = (digit(0), digit(1), digit(2), digit(3)) else {
        return false;
    };
    let (Some(m1), Some(m2)) = (digit(5), digit(6)) else {
        return false;
    };
    let (Some(d1), Some(d2)) = (digit(8), digit(9)) else {
        return false;
    };
    let year = (y1 * 1000 + y2 * 100 + y3 * 10 + y4) as i32;
    let month = m1 * 10 + m2;
    let day = d1 * 10 + d2;
    NaiveDate::from_ymd_opt(year, month, day).is_some()
}

fn normalize_sqlite_utc_timestamp(value: &str) -> Option<String> {
    let b = value.as_bytes();
    if b.len() < 19 {
        return None;
    }
    let is_d = |i: usize| b[i].is_ascii_digit();
    if !(is_d(0)
        && is_d(1)
        && is_d(2)
        && is_d(3)
        && b[4] == b'-'
        && is_d(5)
        && is_d(6)
        && b[7] == b'-'
        && is_d(8)
        && is_d(9)
        && b[10] == b' '
        && is_d(11)
        && is_d(12)
        && b[13] == b':'
        && is_d(14)
        && is_d(15)
        && b[16] == b':'
        && is_d(17)
        && is_d(18))
    {
        return None;
    }

    let mut idx = 19;
    if idx < b.len() && b[idx] == b'.' {
        idx += 1;
        let frac_start = idx;
        while idx < b.len() && b[idx].is_ascii_digit() {
            idx += 1;
        }
        if idx == frac_start {
            return None;
        }
    }

    let mut has_tz = false;
    if idx < b.len() {
        let tz = b[idx];
        if tz == b'Z' || tz == b'z' {
            if idx + 1 != b.len() {
                return None;
            }
            has_tz = true;
        } else if tz == b'+' || tz == b'-' {
            has_tz = true;
            let rem = b.len() - idx;
            if rem != 5 && rem != 6 {
                return None;
            }
            if !(is_d(idx + 1) && is_d(idx + 2)) {
                return None;
            }
            if rem == 6 {
                if !(b[idx + 3] == b':' && is_d(idx + 4) && is_d(idx + 5)) {
                    return None;
                }
            } else if !(is_d(idx + 3) && is_d(idx + 4)) {
                return None;
            }
        } else {
            return None;
        }
    }

    let mut out = b.to_vec();
    out[10] = b'T';
    if !has_tz {
        out.push(b'Z');
    } else if out.last() == Some(&b'z') {
        if let Some(last) = out.last_mut() {
            *last = b'Z';
        }
    }
    // Validate time portion too
    let s = String::from_utf8(out).ok()?;
    let h: u32 = s[11..13].parse().ok()?;
    let m: u32 = s[14..16].parse().ok()?;
    let sec: u32 = s[17..19].parse().ok()?;
    NaiveTime::from_hms_opt(h, m, sec)?;
    // Ensure date/time is valid
    let y: i32 = s[0..4].parse().ok()?;
    let mo: u32 = s[5..7].parse().ok()?;
    let d: u32 = s[8..10].parse().ok()?;
    let nd = NaiveDate::from_ymd_opt(y, mo, d)?;
    let _ = NaiveDateTime::new(nd, NaiveTime::from_hms_opt(h, m, sec)?);
    let _ = (nd.year(), nd.month(), nd.day(), h, m, sec);
    Some(s)
}

pub mod serde_timestamp {
    use super::*;

    pub fn serialize<S>(dt: &Timestamp, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&TetherTime::format_iso8601(*dt))
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Timestamp, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        TetherTime::parse_iso8601(&raw)
            .ok_or_else(|| serde::de::Error::custom(format!("Invalid ISO-8601 date string: {raw}")))
    }
}

pub mod serde_opt_timestamp {
    use super::*;

    pub fn serialize<S>(dt: &Option<Timestamp>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match dt {
            Some(v) => serializer.serialize_str(&TetherTime::format_iso8601(*v)),
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Option<Timestamp>, D::Error>
    where
        D: Deserializer<'de>,
    {
        let opt = Option::<String>::deserialize(deserializer)?;
        match opt {
            None => Ok(None),
            Some(raw) => TetherTime::parse_iso8601(&raw)
                .map(Some)
                .ok_or_else(|| serde::de::Error::custom(format!("Invalid ISO-8601 date string: {raw}"))),
        }
    }
}

pub fn new_uuid() -> String {
    Uuid::new_v4().to_string().to_lowercase()
}

pub fn format_backup_timestamp(dt: Timestamp) -> String {
    let dt = TetherTime::truncate_ms(dt);
    format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}-{:03}",
        dt.year(),
        dt.month(),
        dt.day(),
        dt.hour(),
        dt.minute(),
        dt.second(),
        dt.timestamp_subsec_millis()
    )
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PostActions {
    #[serde(default)]
    pub urls: Vec<String>,
    #[serde(default)]
    pub auto_open: bool,
}

impl PostActions {
    pub fn new(urls: Vec<String>, auto_open: bool) -> Self {
        Self { urls, auto_open }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ChecklistItem {
    #[serde(default = "new_uuid")]
    pub id: String,
    pub text: String,
    #[serde(default)]
    pub done: bool,
}

impl ChecklistItem {
    pub fn new(text: impl Into<String>, done: bool) -> Self {
        Self {
            id: new_uuid(),
            text: text.into(),
            done,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct HandoffConditions {
    #[serde(default)]
    pub dnd_respect: bool,
    #[serde(default)]
    pub only_background: bool,
}

impl HandoffConditions {
    pub fn new(dnd_respect: bool, only_background: bool) -> Self {
        Self {
            dnd_respect,
            only_background,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotifyMode {
    Silent,
    Banner,
    Persistent,
}

fn default_notify_mode() -> NotifyMode {
    NotifyMode::Banner
}

fn default_sound_true() -> bool {
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UrlTriggerMode {
    AutoOpen,
    ClickToOpen,
}

fn default_url_trigger_mode() -> UrlTriggerMode {
    UrlTriggerMode::ClickToOpen
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HandoffAction {
    Notify {
        #[serde(default = "default_notify_mode")]
        mode: NotifyMode,
        #[serde(default = "default_sound_true")]
        sound: bool,
    },
    FocusSession,
    OpenUrl,
    OpenExtractedUrl {
        #[serde(default = "default_url_trigger_mode")]
        trigger_mode: UrlTriggerMode,
    },
}

pub struct TestActivationGuard;

impl TestActivationGuard {
    pub fn is_suppressed() -> bool {
        Self::is_suppressed_in_env(&std::env::vars().collect())
    }

    pub fn is_suppressed_in_env(env: &HashMap<String, String>) -> bool {
        let Some(raw) = env.get("TETHER_TEST_NO_ACTIVATE") else {
            return false;
        };
        matches!(raw.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes")
    }
}
