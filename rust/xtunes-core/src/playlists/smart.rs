// SPDX-License-Identifier: AGPL-3.0-only
// Copyright © 2026 Sanjeeva Wijeyesakere

//! Smart playlist rules: stored as JSON, compiled to a parameterised SQL
//! WHERE clause, then limited (songs / minutes / hours / MB / GB) in Rust.

use rusqlite::types::Value;
use rusqlite::{params_from_iter, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SmartRules {
    #[serde(default = "yes")]
    pub match_all: bool,
    #[serde(default)]
    pub rules: Vec<Rule>,
    #[serde(default)]
    pub limit: Limit,
    #[serde(default = "yes")]
    pub live_update: bool,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rule {
    pub field: String,
    pub op: String,
    #[serde(default)]
    pub value: serde_json::Value,
    #[serde(default)]
    pub value2: serde_json::Value,
    #[serde(default)]
    pub unit: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Limit {
    pub enabled: bool,
    pub value: f64,
    pub unit: String,
    pub sort: String,
}

impl Default for Limit {
    fn default() -> Self {
        Limit { enabled: false, value: 25.0, unit: "songs".into(), sort: "random".into() }
    }
}

enum Kind {
    Text,
    Number,
    Date,
    Bool,
    Playlist,
}

fn field(name: &str) -> Option<(&'static str, Kind)> {
    use Kind::*;
    Some(match name {
        "title" => ("t.title", Text),
        "artist" => ("t.artist", Text),
        "albumArtist" => ("t.album_artist", Text),
        "album" => ("t.album", Text),
        "composer" => ("t.composer", Text),
        "genre" => ("t.genre", Text),
        "comment" => ("t.comment", Text),
        "kind" => ("t.codec", Text),
        "path" => ("t.path", Text),
        "year" => ("t.year", Number),
        "rating" => ("t.rating", Number),
        "playCount" => ("t.play_count", Number),
        "bitrate" => ("t.bitrate", Number),
        "sampleRate" => ("t.sample_rate", Number),
        "bpm" => ("t.bpm", Number),
        "trackNo" => ("t.track_no", Number),
        "discNo" => ("t.disc_no", Number),
        "time" => ("(t.duration_ms / 1000)", Number),
        "size" => ("(t.size / 1048576.0)", Number),
        "dateAdded" => ("t.date_added", Date),
        "lastPlayed" => ("t.last_played", Date),
        "compilation" => ("t.compilation", Bool),
        "playlist" => ("t.id", Playlist),
        _ => return None,
    })
}

fn as_text(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// Largest magnitude accepted for a rule's number: well past any real
/// value, small enough that date arithmetic can't overflow.
const MAX_NUM: f64 = 1e12;

fn as_num(v: &serde_json::Value) -> f64 {
    let n = match v {
        serde_json::Value::Number(n) => n.as_f64().unwrap_or(0.0),
        serde_json::Value::String(s) => s.trim().parse().unwrap_or(0.0),
        serde_json::Value::Bool(b) => *b as i64 as f64,
        _ => 0.0,
    };
    if n.is_finite() {
        n.clamp(-MAX_NUM, MAX_NUM)
    } else {
        0.0
    }
}

/// `now` minus `n` days/weeks/months, without overflow.
fn ago(now: i64, n: f64, unit: Option<&str>) -> i64 {
    now.saturating_sub((n as i64).saturating_mul(unit_secs(unit)))
}

/// Upper bound on a text rule's value.
pub const MAX_RULE_TEXT: usize = 1024;

impl SmartRules {
    /// Rejects rule sets the editor would never produce.
    pub fn validate(&self) -> Result<(), String> {
        if self.rules.len() > 100 {
            return Err("Too many rules (the limit is 100).".into());
        }
        let long = |v: &serde_json::Value| matches!(v, serde_json::Value::String(s) if s.chars().count() > MAX_RULE_TEXT);
        if self.rules.iter().any(|r| long(&r.value) || long(&r.value2) || r.field.len() > 64 || r.op.len() > 64) {
            return Err(format!("Rule values are limited to {MAX_RULE_TEXT} characters."));
        }
        if !self.limit.value.is_finite() || self.limit.value < 0.0 || self.limit.value > 1e9 {
            return Err("The limit is out of range.".into());
        }
        Ok(())
    }
}

/// Parses a date value given either as unix seconds or `YYYY-MM-DD`.
fn as_date(v: &serde_json::Value) -> i64 {
    if let serde_json::Value::String(s) = v {
        let parts: Vec<i64> = s.split('-').filter_map(|p| p.trim().parse().ok()).collect();
        if parts.len() == 3 && (-9999..=9999).contains(&parts[0]) {
            return days_from_civil(parts[0], parts[1].clamp(1, 12), parts[2].clamp(1, 31)) * 86400;
        }
    }
    as_num(v) as i64
}

/// Days since 1970-01-01 for a proleptic Gregorian date.
pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn like_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")
}

fn unit_secs(unit: Option<&str>) -> i64 {
    match unit.unwrap_or("days") {
        "weeks" => 7 * 86400,
        "months" => 30 * 86400,
        _ => 86400,
    }
}

fn compile_rule(conn: &Connection, r: &Rule, params: &mut Vec<Value>, depth: u8) -> Option<String> {
    let (col, kind) = field(&r.field)?;
    let op = r.op.as_str();
    Some(match kind {
        Kind::Text => {
            let s = as_text(&r.value);
            let (pat, neg) = match op {
                "contains" => (format!("%{}%", like_escape(&s)), false),
                "notContains" => (format!("%{}%", like_escape(&s)), true),
                "startsWith" => (format!("{}%", like_escape(&s)), false),
                "endsWith" => (format!("%{}", like_escape(&s)), false),
                "isNot" => (like_escape(&s), true),
                _ => (like_escape(&s), false),
            };
            params.push(Value::Text(pat));
            if neg {
                format!("COALESCE({col},'') NOT LIKE ? ESCAPE '\\'")
            } else {
                format!("COALESCE({col},'') LIKE ? ESCAPE '\\'")
            }
        }
        Kind::Number => {
            let a = as_num(&r.value);
            match op {
                "isNot" => {
                    params.push(Value::Real(a));
                    format!("COALESCE({col},0) <> ?")
                }
                "gt" => {
                    params.push(Value::Real(a));
                    format!("COALESCE({col},0) > ?")
                }
                "lt" => {
                    params.push(Value::Real(a));
                    format!("COALESCE({col},0) < ?")
                }
                "between" => {
                    let b = as_num(&r.value2);
                    params.push(Value::Real(a.min(b)));
                    params.push(Value::Real(a.max(b)));
                    format!("COALESCE({col},0) BETWEEN ? AND ?")
                }
                _ => {
                    params.push(Value::Real(a));
                    format!("COALESCE({col},0) = ?")
                }
            }
        }
        Kind::Date => {
            let now = crate::db::now_secs();
            match op {
                "after" => {
                    params.push(Value::Integer(as_date(&r.value).saturating_add(86400)));
                    format!("{col} >= ?")
                }
                "before" => {
                    params.push(Value::Integer(as_date(&r.value)));
                    format!("{col} < ?")
                }
                "notInLast" => {
                    params.push(Value::Integer(ago(now, as_num(&r.value), r.unit.as_deref())));
                    format!("({col} IS NULL OR {col} < ?)")
                }
                _ => {
                    params.push(Value::Integer(ago(now, as_num(&r.value), r.unit.as_deref())));
                    format!("{col} >= ?")
                }
            }
        }
        Kind::Bool => {
            if op == "isFalse" {
                format!("COALESCE({col},0) = 0")
            } else {
                format!("COALESCE({col},0) <> 0")
            }
        }
        Kind::Playlist => {
            let pid = as_num(&r.value) as i64;
            let ids = playlist_member_ids(conn, pid, depth + 1).unwrap_or_default();
            params.push(Value::Text(serde_json::to_string(&ids).unwrap_or_else(|_| "[]".into())));
            let neg = if op == "isNot" { "NOT " } else { "" };
            format!("t.id {neg}IN (SELECT value FROM json_each(?))")
        }
    })
}

/// Members of any playlist, following smart rules (with a recursion cap).
fn playlist_member_ids(conn: &Connection, pid: i64, depth: u8) -> rusqlite::Result<Vec<i64>> {
    if depth > 5 {
        return Ok(vec![]);
    }
    let row: Option<(String, Option<String>, i64)> = conn
        .query_row("SELECT kind, smart_rules, live_update FROM playlists WHERE id=?", [pid], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get::<_, Option<i64>>(2)?.unwrap_or(1)))
        })
        .optional()?;
    match row {
        Some((k, Some(rules), live)) if k == "smart" && live != 0 => {
            Ok(evaluate_depth(conn, &rules, depth).unwrap_or_default())
        }
        Some(_) => {
            let mut st =
                conn.prepare_cached("SELECT track_id FROM playlist_tracks WHERE playlist_id=? ORDER BY position")?;
            let v = st.query_map([pid], |r| r.get(0))?.collect::<rusqlite::Result<Vec<i64>>>()?;
            Ok(v)
        }
        None => Ok(vec![]),
    }
}

fn limit_order(sort: &str) -> &'static str {
    match sort {
        "mostPlayed" => "t.play_count DESC",
        "leastPlayed" => "t.play_count ASC",
        "highestRated" => "t.rating DESC, random()",
        "lowestRated" => "t.rating ASC, random()",
        "mostRecentlyAdded" => "t.date_added DESC",
        "leastRecentlyAdded" => "t.date_added ASC",
        "mostRecentlyPlayed" => "t.last_played DESC",
        "leastRecentlyPlayed" => "COALESCE(t.last_played,0) ASC",
        "album" => "t.sort_album, t.disc_no, t.track_no",
        "artist" => "t.sort_artist, t.sort_album, t.disc_no, t.track_no",
        "name" => "t.sort_title",
        _ => "random()",
    }
}

pub fn compile(conn: &Connection, rules: &SmartRules, depth: u8) -> (String, Vec<Value>) {
    let mut params = Vec::new();
    let parts: Vec<String> = rules
        .rules
        .iter()
        .filter_map(|r| compile_rule(conn, r, &mut params, depth))
        .map(|s| format!("({s})"))
        .collect();
    let cond =
        if parts.is_empty() { "1".to_string() } else { parts.join(if rules.match_all { " AND " } else { " OR " }) };
    (cond, params)
}

pub fn evaluate(conn: &Connection, rules_json: &str) -> Result<Vec<i64>, String> {
    evaluate_depth(conn, rules_json, 0)
}

fn evaluate_depth(conn: &Connection, rules_json: &str, depth: u8) -> Result<Vec<i64>, String> {
    let rules: SmartRules = serde_json::from_str(rules_json).map_err(|e| e.to_string())?;
    let (cond, params) = compile(conn, &rules, depth);
    let order = if rules.limit.enabled {
        limit_order(&rules.limit.sort)
    } else {
        "t.sort_artist, t.sort_album, t.disc_no, t.track_no"
    };
    let sql = format!(
        "SELECT t.id, COALESCE(t.duration_ms,0), COALESCE(t.size,0) FROM tracks t WHERE {cond} ORDER BY {order}"
    );
    let mut st = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let rows = st
        .query_map(params_from_iter(params.iter()), |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?))
        })
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    let lim = &rules.limit;
    let cap = match lim.unit.as_str() {
        "minutes" => lim.value * 60_000.0,
        "hours" => lim.value * 3_600_000.0,
        "MB" => lim.value * 1_048_576.0,
        "GB" => lim.value * 1_073_741_824.0,
        _ => lim.value,
    };
    let mut acc = 0.0;
    for r in rows {
        let (id, ms, size) = r.map_err(|e| e.to_string())?;
        if lim.enabled {
            let add = match lim.unit.as_str() {
                "minutes" | "hours" => ms as f64,
                "MB" | "GB" => size as f64,
                _ => 1.0,
            };
            if acc + add > cap {
                if lim.unit == "songs" {
                    break;
                }
                continue;
            }
            acc += add;
        }
        out.push(id);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;

    fn seeded() -> (Db, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("xt-smart-{}-{}", std::process::id(), rand::random::<u32>()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::open(&dir.join("t.db")).unwrap();
        db.with(|c| {
            for (i, (artist, genre, year, rating, plays)) in [
                ("Abba", "Pop", 1976, 5, 10),
                ("Beatles", "Rock", 1969, 4, 3),
                ("Beat Happening", "Indie", 1988, 0, 0),
                ("Coltrane", "Jazz", 1959, 5, 7),
            ]
            .iter()
            .enumerate()
            {
                c.execute(
                    "INSERT INTO tracks(path, folder_id, mtime, size, title, artist, genre, year, rating, play_count, duration_ms, date_added, sort_artist)
                     VALUES (?,1,0,1048576,?,?,?,?,?,?,180000,?, lower(?))",
                    rusqlite::params![format!("/m/{i}.mp3"), format!("Song {i}"), artist, genre, year, rating, plays, crate::db::now_secs() - i as i64 * 86400 * 10, artist],
                )?;
            }
            Ok(())
        })
        .unwrap();
        (db, dir)
    }

    fn run(db: &Db, json: serde_json::Value) -> Vec<i64> {
        db.with(|c| Ok(evaluate(c, &json.to_string()).unwrap())).unwrap()
    }

    #[test]
    fn rule_matrix() {
        let (db, dir) = seeded();
        let r = |field: &str, op: &str, value: serde_json::Value| serde_json::json!({"matchAll": true, "rules": [{"field": field, "op": op, "value": value}]});
        assert_eq!(run(&db, r("artist", "contains", "beat".into())).len(), 2);
        assert_eq!(run(&db, r("artist", "notContains", "beat".into())).len(), 2);
        assert_eq!(run(&db, r("artist", "is", "abba".into())).len(), 1);
        assert_eq!(run(&db, r("artist", "startsWith", "Co".into())).len(), 1);
        assert_eq!(run(&db, r("genre", "isNot", "Pop".into())).len(), 3);
        assert_eq!(run(&db, r("year", "lt", 1970.into())).len(), 2);
        assert_eq!(run(&db, r("rating", "is", 5.into())).len(), 2);
        assert_eq!(run(&db, r("playCount", "gt", 0.into())).len(), 3);
        assert_eq!(run(&db, r("dateAdded", "inLast", 15.into())).len(), 2);
        let between = serde_json::json!({"rules": [{"field": "year", "op": "between", "value": 1960, "value2": 1980}]});
        assert_eq!(run(&db, between).len(), 2);
        let any = serde_json::json!({"matchAll": false, "rules": [
            {"field": "genre", "op": "is", "value": "Jazz"}, {"field": "genre", "op": "is", "value": "Pop"}]});
        assert_eq!(run(&db, any).len(), 2);
        let limited = serde_json::json!({"rules": [], "limit": {"enabled": true, "value": 2, "unit": "songs", "sort": "mostPlayed"}});
        let ids = run(&db, limited);
        assert_eq!(ids, vec![1, 4]);
        let minutes =
            serde_json::json!({"rules": [], "limit": {"enabled": true, "value": 7, "unit": "minutes", "sort": "name"}});
        assert_eq!(run(&db, minutes).len(), 2);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn extreme_values_are_safe() {
        let (db, dir) = seeded();
        for v in [serde_json::json!(1e308), serde_json::json!("-9e300"), serde_json::json!("99999999999-1-1")] {
            for op in ["inLast", "notInLast", "after", "before"] {
                let rules = serde_json::json!({"rules": [{"field": "dateAdded", "op": op, "value": v, "unit": "months"}]});
                run(&db, rules);
            }
        }
        let bad: SmartRules = serde_json::from_value(serde_json::json!({
            "rules": [{"field": "title", "op": "is", "value": "x".repeat(MAX_RULE_TEXT + 1)}]})).unwrap();
        assert!(bad.validate().is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn civil_dates() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11017);
    }
}
