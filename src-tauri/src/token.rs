//! The Mac-local token file (ax-kit `docs/APP-PROTOCOL.md` §1).
//!
//! ax-kit writes `~/.ax-kit/desktop.token` every time the server starts:
//! `{"v":1,"baseUrl":"http://127.0.0.1:47617","token":"…","issuedAt":"…"}`.
//! The token only works from loopback, so we refuse any other address. The token never leaves this process
//! (the webview only ever sees the host name).

use serde::Deserialize;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;
use url::{Host, Url};

#[derive(Clone, PartialEq, Eq)]
pub struct Credentials {
    pub base: Url,
    pub token: String,
    pub cf_client_id: Option<String>,
    pub cf_client_secret: Option<String>,
}

impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Credentials")
            .field("base", &self.base)
            .field("token", &"[REDACTED]")
            .field("cf_client_id", &self.cf_client_id.as_deref().map(|_| "[SET]"))
            .field("cf_client_secret", &self.cf_client_secret.as_deref().map(|_| "[REDACTED]"))
            .finish()
    }
}

impl Credentials {
    /// "127.0.0.1:47617" — safe to show.
    pub fn display_host(&self) -> String {
        match (self.base.host_str(), self.base.port()) {
            (Some(h), Some(p)) => format!("{h}:{p}"),
            (Some(h), None) => h.to_string(),
            _ => self.base.to_string(),
        }
    }

    /// Attach Bearer auth and optional Cloudflare Access service-token headers.
    pub fn apply_auth(&self, req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        let mut req = req.bearer_auth(&self.token);
        if let (Some(id), Some(secret)) = (self.cf_client_id.as_deref(), self.cf_client_secret.as_deref()) {
            req = req
                .header("CF-Access-Client-Id", id)
                .header("CF-Access-Client-Secret", secret);
        }
        req
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TokenFile {
    v: Option<u32>,
    base_url: String,
    token: String,
    updated_at: Option<String>,
    issued_at: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum TokenError {
    /// No file: the ax-kit server has not run on this Mac yet (or is another user's).
    Missing,
    Unreadable,
    /// Not JSON, an unknown version, or an empty token.
    Malformed,
    /// The file names an address that is not this Mac.
    NotLoopback,
}

impl TokenError {
    /// Plain Korean for the screen.
    pub fn words(&self) -> &'static str {
        match self {
            TokenError::Missing => "맥의 ax-kit가 아직 켜지지 않았어요. ax-kit를 켜면 바로 붙어요.",
            TokenError::Unreadable => "연결 파일을 읽지 못했어요. 파일 권한을 확인해 주세요.",
            TokenError::Malformed => "연결 파일 내용이 이상해요. ax-kit를 다시 켜 주세요.",
            TokenError::NotLoopback => "연결 파일의 주소가 이 맥이 아니에요. 안전을 위해 붙지 않았어요.",
        }
    }
}

/// Parse an ISO-8601 timestamp (`YYYY-MM-DDTHH:MM:SS(.frac)?(Z|+HH:MM|-HH:MM)`) into Unix milliseconds.
fn parse_iso8601_ms(s: &str) -> Option<i128> {
    let s = s.trim();
    let b = s.as_bytes();
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || (b[10] != b'T' && b[10] != b' ') || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let year: i64 = s.get(0..4)?.parse().ok()?;
    let month: u32 = s.get(5..7)?.parse().ok()?;
    let day: u32 = s.get(8..10)?.parse().ok()?;
    let hour: u32 = s.get(11..13)?.parse().ok()?;
    let min: u32 = s.get(14..16)?.parse().ok()?;
    let sec: u32 = s.get(17..19)?.parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || min > 59 || sec > 60 {
        return None;
    }
    let mut rest = &s[19..];
    let mut millis: i64 = 0;
    if let Some(after_dot) = rest.strip_prefix('.') {
        let digits: String = after_dot.chars().take_while(|c| c.is_ascii_digit()).collect();
        if digits.is_empty() {
            return None;
        }
        rest = &after_dot[digits.len()..];
        let mut padded = digits.chars().take(3).collect::<String>();
        while padded.len() < 3 {
            padded.push('0');
        }
        millis = padded.parse().ok()?;
    }
    let tz_offset_secs: i64 = if rest == "Z" || rest == "z" {
        0
    } else if (rest.starts_with('+') || rest.starts_with('-')) && rest.len() == 6 && rest.as_bytes()[3] == b':' {
        let sign = if rest.starts_with('-') { -1 } else { 1 };
        let th: i64 = rest.get(1..3)?.parse().ok()?;
        let tm: i64 = rest.get(4..6)?.parse().ok()?;
        sign * (th * 3600 + tm * 60)
    } else {
        return None;
    };
    // Howard Hinnant's civil-from-days inverse (days since 1970-01-01).
    let y = year - if month <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m = month as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + day as u64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era as i128 * 146_097 + doe as i128 - 719_468;
    let secs = days * 86_400 + hour as i128 * 3600 + min as i128 * 60 + sec as i128 - tz_offset_secs as i128;
    Some(secs * 1000 + millis as i128)
}

/// Freshness in Unix ms for a valid token file (`updatedAt` / `issuedAt`, falling back to filesystem mtime).
/// Returns `None` if the file does not exist or cannot be parsed as valid loopback credentials.
fn file_freshness_ms(path: &Path) -> Option<i128> {
    let text = std::fs::read_to_string(path).ok()?;
    if parse(&text).is_err() {
        return None;
    }
    let file: TokenFile = serde_json::from_str(&text).ok()?;
    let json_ts = file
        .updated_at
        .as_deref()
        .and_then(parse_iso8601_ms)
        .or_else(|| file.issued_at.as_deref().and_then(parse_iso8601_ms));
    let mtime_ms = std::fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i128);
    json_ts.or(mtime_ms).or(Some(0))
}

/// Order candidate token file paths: valid files newest-first (by `updatedAt`/`issuedAt`/mtime), then any remaining paths.
pub fn order_candidates(candidates: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut ranked: Vec<(usize, bool, i128, PathBuf)> = candidates
        .into_iter()
        .enumerate()
        .map(|(idx, p)| match file_freshness_ms(&p) {
            Some(ts) => (idx, true, ts, p),
            None => (idx, false, i128::MIN, p),
        })
        .collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.2.cmp(&a.2)).then_with(|| a.0.cmp(&b.0)));
    ranked.into_iter().map(|(_, _, _, p)| p).collect()
}

/// Candidate local token files in priority order. `AXKIT_TOKEN_FILE` wins exclusively when set;
/// otherwise both `~/.ax-kit/desktop.token` and `~/.ax-hq/desktop.token` are considered newest-first.
pub fn candidate_paths() -> Vec<PathBuf> {
    if let Ok(p) = std::env::var("AXKIT_TOKEN_FILE") {
        if !p.is_empty() {
            return vec![PathBuf::from(p)];
        }
    }
    let Some(home) = dirs::home_dir() else {
        return vec![];
    };
    let kit = home.join(".ax-kit").join("desktop.token");
    let hq = home.join(".ax-hq").join("desktop.token");
    order_candidates(vec![kit, hq])
}

/// The highest-priority local token file path.
pub fn default_path() -> Option<PathBuf> {
    candidate_paths().into_iter().next()
}

/// Only this Mac: 127.0.0.0/8, ::1 or localhost, over http or https.
pub fn is_loopback(url: &Url) -> bool {
    if url.scheme() != "http" && url.scheme() != "https" {
        return false;
    }
    if !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    match url.host() {
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        Some(Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
        None => false,
    }
}

/// Base URL with a trailing slash so `join("m/v1/app/…")` keeps any path prefix.
pub fn normalize_base(raw: &str) -> Option<Url> {
    let mut url = Url::parse(raw.trim()).ok()?;
    url.set_query(None);
    url.set_fragment(None);
    if !url.path().ends_with('/') {
        let p = format!("{}/", url.path());
        url.set_path(&p);
    }
    Some(url)
}

pub fn parse(text: &str) -> Result<Credentials, TokenError> {
    let file: TokenFile = serde_json::from_str(text).map_err(|_| TokenError::Malformed)?;
    if let Some(v) = file.v {
        if v != 1 {
            return Err(TokenError::Malformed);
        }
    }
    let token = file.token.trim().to_string();
    if token.is_empty() || token.chars().any(|c| c.is_control() || c == ' ') {
        return Err(TokenError::Malformed);
    }
    let base = normalize_base(&file.base_url).ok_or(TokenError::Malformed)?;
    if !is_loopback(&base) {
        return Err(TokenError::NotLoopback);
    }
    Ok(Credentials { base, token, cf_client_id: None, cf_client_secret: None })
}

pub fn read(path: &Path) -> Result<Credentials, TokenError> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(TokenError::Missing),
        Err(_) => return Err(TokenError::Unreadable),
    };
    parse(&text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_good_file() {
        let c = parse(r#"{"v":1,"baseUrl":"http://127.0.0.1:47617","token":"abc123","issuedAt":"2026-11-19T00:00:00Z"}"#).unwrap();
        assert_eq!(c.base.as_str(), "http://127.0.0.1:47617/");
        assert_eq!(c.token, "abc123");
        assert_eq!(c.display_host(), "127.0.0.1:47617");
        assert_eq!(c.base.join("m/v1/app/status").unwrap().as_str(), "http://127.0.0.1:47617/m/v1/app/status");
    }

    #[test]
    fn accepts_ipv6_and_localhost() {
        assert!(parse(r#"{"baseUrl":"http://[::1]:47617","token":"t"}"#).is_ok());
        assert!(parse(r#"{"baseUrl":"http://localhost:47617","token":"t"}"#).is_ok());
    }

    #[test]
    fn refuses_other_hosts() {
        for base in ["http://192.168.0.2:47617", "https://mac.ts.net", "http://100.64.0.1:47617", "http://127.0.0.1.evil.com", "file:///etc/passwd", "http://user:pw@127.0.0.1:1"] {
            let json = format!(r#"{{"v":1,"baseUrl":"{base}","token":"t"}}"#);
            assert!(parse(&json).is_err(), "{base} should be refused");
        }
    }

    #[test]
    fn refuses_bad_shapes() {
        assert_eq!(parse("nope"), Err(TokenError::Malformed));
        assert_eq!(parse(r#"{"v":2,"baseUrl":"http://127.0.0.1:1","token":"t"}"#), Err(TokenError::Malformed));
        assert_eq!(parse(r#"{"v":1,"baseUrl":"http://127.0.0.1:1","token":"  "}"#), Err(TokenError::Malformed));
        assert_eq!(parse(r#"{"v":1,"baseUrl":"http://127.0.0.1:1","token":"a\nb"}"#), Err(TokenError::Malformed));
    }

    #[test]
    fn missing_file_is_its_own_case() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read(&dir.path().join("desktop.token")), Err(TokenError::Missing));
        std::fs::write(dir.path().join("desktop.token"), r#"{"v":1,"baseUrl":"http://127.0.0.1:9","token":"x"}"#).unwrap();
        assert!(read(&dir.path().join("desktop.token")).is_ok());
    }

    #[test]
    fn orders_candidates_by_updated_at_and_validity() {
        let dir = tempfile::tempdir().unwrap();
        let kit = dir.path().join("kit.token");
        let hq = dir.path().join("hq.token");
        std::fs::write(&kit, r#"{"v":1,"baseUrl":"http://127.0.0.1:1","token":"old","updatedAt":"2026-11-01T00:00:00Z"}"#).unwrap();
        std::fs::write(&hq, r#"{"v":1,"baseUrl":"http://127.0.0.1:2","token":"new","updatedAt":"2026-12-01T06:00:00Z"}"#).unwrap();
        assert_eq!(order_candidates(vec![kit.clone(), hq.clone()]), vec![hq.clone(), kit.clone()]);
        // Malformed newer file loses to valid file.
        std::fs::write(&hq, "corrupt").unwrap();
        assert_eq!(order_candidates(vec![hq.clone(), kit.clone()]), vec![kit.clone(), hq.clone()]);
    }

    #[test]
    fn debug_redacts_secrets() {
        let mut c = parse(r#"{"v":1,"baseUrl":"http://127.0.0.1:47617","token":"super-secret-token"}"#).unwrap();
        c.cf_client_id = Some("cid-123".into());
        c.cf_client_secret = Some("csec-xyz".into());
        let dbg = format!("{c:?}");
        assert!(!dbg.contains("super-secret-token"));
        assert!(!dbg.contains("csec-xyz"));
        assert!(!dbg.contains("cid-123"));
    }
}
