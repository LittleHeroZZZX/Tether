use regex::Regex;
use std::collections::HashSet;
use std::sync::OnceLock;
use url::Url;

pub struct UrlExtractor;

fn raw_url_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        // Linear-time pattern (Rust regex guarantees O(n)) matching Swift URLExtractor.
        Regex::new(
            "(?i)https?://[^\\s<>\"'`\u{1100}-\u{11FF}\u{2014}\u{2015}\u{2018}\u{2019}\u{201C}\u{201D}\u{3000}-\u{303F}\u{3040}-\u{309F}\u{30A0}-\u{30FF}\u{3130}-\u{318F}\u{31F0}-\u{31FF}\u{3400}-\u{4DBF}\u{4E00}-\u{9FFF}\u{A960}-\u{A97F}\u{AC00}-\u{D7AF}\u{D7B0}-\u{D7FF}\u{F900}-\u{FAFF}\u{FF00}-\u{FFEF}\u{20000}-\u{2FA1F}\u{30000}-\u{323AF}]+",
        )
        .expect("valid URL regex")
    })
}

fn is_trailing_punctuation(ch: char) -> bool {
    matches!(
        ch,
        '.' | ','
            | ';'
            | ':'
            | '!'
            | '?'
            | '\''
            | '"'
            | '`'
            | '*'
            | '_'
            | '~'
            | '>'
            | '|'
            | '\u{201D}'
            | '\u{2019}'
            | '\u{2014}'
            | '\u{2015}'
            | '\u{2026}'
    )
}

impl UrlExtractor {
    /// Track A: Validates and normalizes an explicit URL string (http/https only).
    /// Returns the normalized URL string (lowercased scheme, preserving host casing like URLComponents)
    /// or None if invalid.
    pub fn validate_explicit_url(raw: &str) -> Option<String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }

        // Reject embedded whitespace or control characters
        if trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return None;
        }

        // Reject obvious truncated placeholder suffixes or unencoded Unicode ellipsis
        if trimmed.contains('\u{2026}')
            || trimmed.ends_with("/...")
            || trimmed.ends_with("/\u{2026}")
        {
            return None;
        }

        let scheme_sep = trimmed.find("://")?;
        let scheme = trimmed[..scheme_sep].to_ascii_lowercase();
        if scheme != "http" && scheme != "https" {
            return None;
        }

        if !has_valid_authority_port(trimmed) {
            return None;
        }

        // Parse with `url::Url` to verify overall RFC 3986 validity
        let parsed = Url::parse(trimmed).ok()?;
        let host_str = parsed.host_str()?;
        if host_str.is_empty() {
            return None;
        }

        // Check path segments for "..." or "…"
        if parsed.path().split('/').any(|seg| seg == "..." || seg == "\u{2026}") {
            return None;
        }

        if host_str == "."
            || host_str.contains("..")
            || host_str.starts_with('.')
            || host_str.ends_with('.')
        {
            return None;
        }

        let lower_host = host_str.to_ascii_lowercase();
        let has_explicit_port = extract_explicit_port(trimmed).is_some();
        let is_valid_host = if lower_host == "localhost" {
            true
        } else if lower_host.contains(':') {
            // IPv6 literal host
            true
        } else if lower_host.contains('.') {
            // Domain name or IPv4 address
            true
        } else {
            // Intranet hostname with explicit port (e.g. http://ci-box:8080/build)
            has_explicit_port
        };

        if !is_valid_host {
            return None;
        }

        // Lowercase scheme only while preserving original authority/path casing (matches Swift URLComponents)
        let mut normalized = String::with_capacity(trimmed.len());
        normalized.push_str(&scheme);
        normalized.push_str(&trimmed[scheme_sep..]);
        Some(normalized)
    }

    /// Track A batch validation + order-preserving deduplication.
    pub fn validate_explicit_urls(raws: &[String]) -> Vec<String> {
        let mut result = Vec::new();
        let mut seen = HashSet::new();
        for raw in raws {
            if let Some(valid) = Self::validate_explicit_url(raw) {
                let key = Self::canonical_key(&valid);
                if seen.insert(key) {
                    result.push(valid);
                }
            }
        }
        result
    }

    /// Track B: Extracts http/https URLs from free-form text (e.g. TurnDone output).
    pub fn extract_urls(text: &str) -> Vec<String> {
        if text.is_empty() {
            return Vec::new();
        }
        let mut candidates = Vec::new();
        for m in raw_url_regex().find_iter(text) {
            let raw = m.as_str();
            for token in split_adjacent_urls(raw) {
                if let Some(cleaned) = strip_and_check_truncation(&token) {
                    if let Some(valid) = Self::validate_explicit_url(&cleaned) {
                        candidates.push(valid);
                    }
                }
            }
        }
        deduplicate(candidates)
    }

    /// Combines explicit URLs and text-extracted URLs, preserving order and deduplicating.
    pub fn merge_and_deduplicate(lists: &[&[String]]) -> Vec<String> {
        let mut combined = Vec::new();
        for list in lists {
            for item in *list {
                if let Some(valid) = Self::validate_explicit_url(item) {
                    combined.push(valid);
                }
            }
        }
        deduplicate(combined)
    }

    pub fn canonical_key(url_str: &str) -> String {
        let Some(scheme_sep) = url_str.find("://") else {
            return url_str.to_ascii_lowercase();
        };
        let scheme = url_str[..scheme_sep].to_ascii_lowercase();
        let rest = &url_str[scheme_sep + 3..];
        let auth_end = rest
            .find(['/', '?', '#'])
            .unwrap_or(rest.len());
        let authority = &rest[..auth_end];
        let tail = &rest[auth_end..];

        // Split optional userinfo@host[:port]
        let (userinfo_prefix, host_port) = match authority.rfind('@') {
            Some(at) => (&authority[..=at], &authority[at + 1..]),
            None => ("", authority),
        };
        let lower_host_port = host_port.to_ascii_lowercase();
        // Match Swift URLComponents where empty path stays "" (not forced to "/")
        format!("{scheme}://{userinfo_prefix}{lower_host_port}{tail}")
    }
}

fn extract_explicit_port(url_str: &str) -> Option<u16> {
    let scheme_end = url_str.find("://")? + 3;
    let after = &url_str[scheme_end..];
    let authority_end = after.find(['/', '?', '#']).unwrap_or(after.len());
    let authority = &after[..authority_end];
    let host_port = match authority.rfind('@') {
        Some(at) => &authority[at + 1..],
        None => authority,
    };
    if let Some(stripped) = host_port.strip_prefix('[') {
        let close = stripped.find(']')?;
        let after_bracket = &stripped[close + 1..];
        let port_str = after_bracket.strip_prefix(':')?;
        if port_str.is_empty() || !port_str.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let port: u32 = port_str.parse().ok()?;
        (1..=65535).contains(&port).then_some(port as u16)
    } else {
        let colon = host_port.find(':')?;
        let port_str = &host_port[colon + 1..];
        if port_str.is_empty() || !port_str.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let port: u32 = port_str.parse().ok()?;
        (1..=65535).contains(&port).then_some(port as u16)
    }
}

fn has_valid_authority_port(url_str: &str) -> bool {
    let Some(scheme_sep) = url_str.find("://") else {
        return false;
    };
    let after = &url_str[scheme_sep + 3..];
    let authority_end = after.find(['/', '?', '#']).unwrap_or(after.len());
    let authority = &after[..authority_end];
    let host_port = match authority.rfind('@') {
        Some(at) => &authority[at + 1..],
        None => authority,
    };

    if let Some(stripped) = host_port.strip_prefix('[') {
        let Some(close) = stripped.find(']') else {
            return false;
        };
        let after_bracket = &stripped[close + 1..];
        if after_bracket.is_empty() {
            return true;
        }
        let Some(port_str) = after_bracket.strip_prefix(':') else {
            return false;
        };
        if port_str.is_empty() || !port_str.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        return port_str
            .parse::<u32>()
            .map(|p| (1..=65535).contains(&p))
            .unwrap_or(false);
    }

    if let Some(colon) = host_port.find(':') {
        let port_str = &host_port[colon + 1..];
        if port_str.is_empty() || !port_str.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        return port_str
            .parse::<u32>()
            .map(|p| (1..=65535).contains(&p))
            .unwrap_or(false);
    }

    true
}

fn split_adjacent_urls(raw: &str) -> Vec<String> {
    let bytes = raw.as_bytes();
    let count = bytes.len();
    if count <= 8 {
        return vec![raw.to_string()];
    }

    let is_scheme_start = |idx: usize| -> bool {
        if idx + 7 > count {
            return false;
        }
        let h = bytes[idx] | 0x20;
        let t1 = bytes[idx + 1] | 0x20;
        let t2 = bytes[idx + 2] | 0x20;
        let p = bytes[idx + 3] | 0x20;
        if h != b'h' || t1 != b't' || t2 != b't' || p != b'p' {
            return false;
        }
        let next = bytes[idx + 4];
        if next == b':' {
            return idx + 7 <= count && bytes[idx + 5] == b'/' && bytes[idx + 6] == b'/';
        }
        if (next | 0x20) == b's' {
            return idx + 8 <= count
                && bytes[idx + 5] == b':'
                && bytes[idx + 6] == b'/'
                && bytes[idx + 7] == b'/';
        }
        false
    };

    let mut results = Vec::new();
    let mut chunk_start = 0usize;
    let mut i = 1usize;
    while i < count {
        if is_scheme_start(i) {
            let prev = bytes[i - 1];
            let is_opening_or_sep = matches!(prev, b'(' | b'[' | b'{' | b',' | b';' | b'|');
            let is_closing = matches!(prev, b')' | b']' | b'}');
            if is_opening_or_sep || is_closing {
                let chunk_end = if is_opening_or_sep { i - 1 } else { i };
                if chunk_end > chunk_start {
                    if let Ok(piece) = std::str::from_utf8(&bytes[chunk_start..chunk_end]) {
                        results.push(piece.to_string());
                    }
                }
                chunk_start = i;
                i += 7;
                continue;
            }
        }
        i += 1;
    }

    if chunk_start == 0 {
        return vec![raw.to_string()];
    }
    if chunk_start < count {
        if let Ok(tail) = std::str::from_utf8(&bytes[chunk_start..count]) {
            results.push(tail.to_string());
        }
    }
    results
}

fn strip_and_check_truncation(raw: &str) -> Option<String> {
    let mut candidate = raw.to_string();
    let mut open_paren = 0usize;
    let mut close_paren = 0usize;
    let mut open_bracket = 0usize;
    let mut close_bracket = 0usize;
    let mut open_brace = 0usize;
    let mut close_brace = 0usize;

    for ch in candidate.chars() {
        match ch {
            '(' => open_paren += 1,
            ')' => close_paren += 1,
            '[' => open_bracket += 1,
            ']' => close_bracket += 1,
            '{' => open_brace += 1,
            '}' => close_brace += 1,
            _ => {}
        }
    }

    while let Some(last) = candidate.chars().last() {
        if candidate.ends_with("/...") || candidate.ends_with("/\u{2026}") {
            return None;
        }
        if is_trailing_punctuation(last) {
            candidate.pop();
            continue;
        }
        if last == ')' && close_paren > open_paren {
            close_paren -= 1;
            candidate.pop();
            continue;
        }
        if last == '(' && open_paren > close_paren {
            open_paren -= 1;
            candidate.pop();
            continue;
        }
        if last == ']' && close_bracket > open_bracket {
            close_bracket -= 1;
            candidate.pop();
            continue;
        }
        if last == '[' && open_bracket > close_bracket {
            open_bracket -= 1;
            candidate.pop();
            continue;
        }
        if last == '}' && close_brace > open_brace {
            close_brace -= 1;
            candidate.pop();
            continue;
        }
        if last == '{' && open_brace > close_brace {
            open_brace -= 1;
            candidate.pop();
            continue;
        }
        break;
    }

    if candidate.ends_with("/...") || candidate.ends_with("/\u{2026}") {
        return None;
    }
    Some(candidate)
}

fn deduplicate(urls: Vec<String>) -> Vec<String> {
    let mut result = Vec::new();
    let mut seen = HashSet::new();
    for url in urls {
        let key = UrlExtractor::canonical_key(&url);
        if seen.insert(key) {
            result.push(url);
        }
    }
    result
}
