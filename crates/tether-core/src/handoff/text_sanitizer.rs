use regex::Regex;
use std::sync::OnceLock;

const ENVELOPE_TAG_NAMES: &[&str] = &[
    "session_id",
    "botmux_formatting",
    "botmux_reminder",
    "message_location",
    "sender",
    "mentions",
    "mention",
    "system-reminder",
    "system_reminder",
    "system_instruction",
    "additional_metadata",
    "user_settings_change",
    "environment_context",
    "turn_aborted",
    "antigravity_context",
    "tether_context",
    "metadata",
    "instructions",
    "reminder",
    "formatting",
    "attachments",
    "attachment",
];

fn is_envelope_tag_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if ENVELOPE_TAG_NAMES.contains(&lower.as_str()) {
        return true;
    }
    // Wrapper tags with underscore/hyphen like `botmux_meta`, `system-note`
    (lower.contains('_') || lower.contains('-'))
        && lower
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Returns true if the text looks like an internal protobuf enum or sentinel token
/// rather than human-readable prose (e.g. `EXECUTOR_TERMINATION_REASON_NO_TOOL_CALL`,
/// `NO_TOOL_CALL`, `BOTMUX_NOTHING_TO_SEND`).
pub fn is_internal_enum_token(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return false;
    }
    trimmed.contains('_')
        && !trimmed.contains(' ')
        && !trimmed.contains('\n')
        && trimmed
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
}

/// Returns true if the text is a raw UUID string (e.g. `fae4c484-2e02-46b5-9e55-36366c8d142b`).
pub fn is_raw_uuid(text: &str) -> bool {
    let t = text.trim();
    if t.len() != 36 {
        return false;
    }
    let bytes = t.as_bytes();
    for (idx, &b) in bytes.iter().enumerate() {
        if matches!(idx, 8 | 13 | 18 | 23) {
            if b != b'-' {
                return false;
            }
        } else if !b.is_ascii_hexdigit() {
            return false;
        }
    }
    true
}

/// Extracts the inner text of `<user_message>...</user_message>` or
/// `<USER_REQUEST>...</USER_REQUEST>`, tolerating truncated closing tags at the end.
fn extract_primary_user_tag(input: &str) -> Option<String> {
    static OPEN_RE: OnceLock<Regex> = OnceLock::new();
    let open_re = OPEN_RE.get_or_init(|| {
        Regex::new(r"(?i)<(user_message|user_request)(?:\s+[^>]*)?>").unwrap()
    });

    let mat = open_re.find(input)?;
    let tag_name = open_re
        .captures(input)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_ascii_lowercase())?;
    let after_open = &input[mat.end()..];

    let close_pattern = format!(r"(?i)</{}>", regex::escape(&tag_name));
    let close_re = Regex::new(&close_pattern).ok()?;
    let inner = if let Some(close_mat) = close_re.find(after_open) {
        &after_open[..close_mat.start()]
    } else {
        // Handle truncated closing tag at end of string, e.g. `</user_mes`
        strip_trailing_truncated_tag(after_open)
    };

    let cleaned = inner.trim();
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned.to_string())
    }
}

fn strip_trailing_truncated_tag(s: &str) -> &str {
    static TRAILING_TAG_RE: OnceLock<Regex> = OnceLock::new();
    let re = TRAILING_TAG_RE
        .get_or_init(|| Regex::new(r"(?s)\s*</?[A-Za-z][A-Za-z0-9_-]*(?:\s[^>]*)?$").unwrap());
    if let Some(m) = re.find(s) {
        &s[..m.start()]
    } else {
        s
    }
}

/// Strips XML metadata/envelope blocks (paired `<tag ...>...</tag>` and self-closing `<tag ... />`)
/// while preserving ordinary prose and code tokens such as `Vec<String>` or `a < b`.
fn strip_xml_envelope_blocks(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0usize;
    let bytes = input.as_bytes();

    while cursor < input.len() {
        let Some(rel_lt) = input[cursor..].find('<') else {
            out.push_str(&input[cursor..]);
            break;
        };
        let lt_idx = cursor + rel_lt;
        out.push_str(&input[cursor..lt_idx]);

        let rest = &input[lt_idx..];
        let is_closing = rest.starts_with("</");
        let name_start = if is_closing { 2 } else { 1 };
        let name_bytes = &rest.as_bytes()[name_start..];

        // Parse tag name: must start with ASCII letter
        let mut name_len = 0usize;
        while name_len < name_bytes.len() {
            let b = name_bytes[name_len];
            if (name_len == 0 && b.is_ascii_alphabetic())
                || (name_len > 0 && (b.is_ascii_alphanumeric() || b == b'_' || b == b'-'))
            {
                name_len += 1;
            } else {
                break;
            }
        }

        if name_len == 0 {
            out.push('<');
            cursor = lt_idx + 1;
            continue;
        }

        let tag_name = &rest[name_start..name_start + name_len];
        let after_name_offset = name_start + name_len;
        let next_byte = rest.as_bytes().get(after_name_offset).copied();

        // Next character after tag name must be whitespace, '>', '/', or end-of-string (truncated tag)
        let valid_delim = matches!(next_byte, None | Some(b'>') | Some(b'/') | Some(b' ') | Some(b'\t') | Some(b'\n') | Some(b'\r'));
        if !valid_delim || !is_envelope_tag_name(tag_name) {
            out.push('<');
            cursor = lt_idx + 1;
            continue;
        }

        // Find closing '>' of this tag
        let Some(gt_rel) = rest[after_name_offset..].find('>') else {
            // Unclosed/truncated envelope tag at end of string -> drop the rest
            break;
        };
        let tag_end_rel = after_name_offset + gt_rel + 1;
        let tag_text = &rest[..tag_end_rel];
        let self_closing = tag_text[..tag_end_rel - 1].trim_end().ends_with('/');

        if is_closing || self_closing {
            cursor = lt_idx + tag_end_rel;
            continue;
        }

        // Paired opening envelope tag: skip through matching closing tag (case-insensitive)
        let body_start = lt_idx + tag_end_rel;
        let close_needle = format!("</{}>", tag_name.to_ascii_lowercase());
        let remaining_lower = input[body_start..].to_ascii_lowercase();
        if let Some(close_rel) = remaining_lower.find(&close_needle) {
            // ASCII tag name length matches byte length in both original and lowercased slices
            let mut close_end = body_start + close_rel + close_needle.len();
            if close_end > bytes.len() || !input.is_char_boundary(close_end) {
                close_end = input.len();
            }
            cursor = close_end;
        } else {
            // Unclosed envelope block (e.g. truncated at 512 chars): stop scanning
            break;
        }
    }

    strip_trailing_truncated_tag(&out).to_string()
}

/// Extracts human-readable text from a raw hook/session hint or user prompt.
/// Strips XML envelope wrappers (e.g. `<session_id>`, `<botmux_reminder>`, `<user_message>`),
/// filters internal protobuf enum names and raw UUIDs, and trims whitespace.
pub fn extract_human_text(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if is_internal_enum_token(trimmed) || is_raw_uuid(trimmed) {
        return String::new();
    }

    let extracted = extract_primary_user_tag(trimmed)
        .unwrap_or_else(|| strip_xml_envelope_blocks(trimmed));

    let cleaned = strip_xml_envelope_blocks(&extracted);
    let cleaned_trimmed = cleaned.trim();
    if cleaned_trimmed.is_empty()
        || is_internal_enum_token(cleaned_trimmed)
        || is_raw_uuid(cleaned_trimmed)
    {
        return String::new();
    }
    cleaned_trimmed.to_string()
}

/// Cleans Markdown syntax and extra whitespace for plain-text macOS notification banners.
pub fn format_notification_hint(raw: &str, max_chars: usize) -> String {
    let human = extract_human_text(raw);
    if human.is_empty() {
        return String::new();
    }

    static MD_LINK_RE: OnceLock<Regex> = OnceLock::new();
    static MD_IMAGE_RE: OnceLock<Regex> = OnceLock::new();
    static HEADING_RE: OnceLock<Regex> = OnceLock::new();
    static HR_RE: OnceLock<Regex> = OnceLock::new();
    static MULTI_SPACE_RE: OnceLock<Regex> = OnceLock::new();

    let md_image_re = MD_IMAGE_RE.get_or_init(|| Regex::new(r"!\[([^\]]*)\]\([^)]*\)").unwrap());
    let md_link_re = MD_LINK_RE.get_or_init(|| Regex::new(r"\[([^\]]+)\]\(([^)]+)\)").unwrap());
    let heading_re = HEADING_RE.get_or_init(|| Regex::new(r"^#{1,6}\s+").unwrap());
    let hr_re = HR_RE.get_or_init(|| Regex::new(r"^[-*_=]{3,}$").unwrap());
    let multi_space_re = MULTI_SPACE_RE.get_or_init(|| Regex::new(r"[ \t]{2,}").unwrap());

    let mut clean_lines: Vec<String> = Vec::new();
    let mut in_code_fence = false;

    for raw_line in human.lines() {
        let mut line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with("```") {
            in_code_fence = !in_code_fence;
            continue;
        }
        if hr_re.is_match(line) {
            continue;
        }

        // Strip blockquote prefixes
        while let Some(rest) = line.strip_prefix('>') {
            line = rest.trim_start();
        }
        if line.is_empty() {
            continue;
        }

        // Strip ATX heading markers
        let owned = heading_re.replace(line, "");
        let mut s = owned.as_ref().to_string();

        // Convert unordered bullet markers to a clean bullet glyph
        if let Some(rest) = s
            .strip_prefix("- ")
            .or_else(|| s.strip_prefix("* "))
            .or_else(|| s.strip_prefix("+ "))
        {
            s = format!("• {}", rest.trim_start());
        }

        // Replace Markdown images & links with readable label
        s = md_image_re.replace_all(&s, "$1").into_owned();
        s = md_link_re.replace_all(&s, "$1").into_owned();

        // Strip common inline Markdown wrappers
        if !in_code_fence {
            s = s.replace("**", "").replace("__", "").replace('`', "");
        }

        let collapsed = multi_space_re.replace_all(s.trim(), " ").into_owned();
        let final_line = collapsed.trim();
        if !final_line.is_empty() && !is_internal_enum_token(final_line) {
            clean_lines.push(final_line.to_string());
            if clean_lines.len() >= 3 {
                break;
            }
        }
    }

    if clean_lines.is_empty() {
        return String::new();
    }

    let joined = clean_lines.join("\n");
    truncate_with_ellipsis(&joined, max_chars)
}

fn truncate_with_ellipsis(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_string();
    }
    let keep = max_chars.saturating_sub(1);
    let prefix: String = text.chars().take(keep).collect();
    format!("{}…", prefix.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_botmux_user_message_even_when_truncated() {
        let raw = r#"<session_id>fae4c484-2e02-46b5-9e55-36366c8d142b</session_id>

<botmux_formatting>短进度优先纯文本；强调仅包短词。</botmux_formatting>

<botmux_reminder>需要回复的请求，结束前必须用 botmux send</botmux_reminder>

<message_location message_id="om_x100b7" placement="chat" />

<user_message>
这个实验配置跨机房调度 https://libra-sg.tiktok-row.net/libra/flight/72573504/report/main @鲁班零号
</user_mes"#;
        let out = extract_human_text(raw);
        assert_eq!(
            out,
            "这个实验配置跨机房调度 https://libra-sg.tiktok-row.net/libra/flight/72573504/report/main @鲁班零号"
        );
    }

    #[test]
    fn strips_envelope_tags_without_user_message_and_preserves_generics() {
        let raw = "<session_id>abc</session_id>\n<system-reminder>ignore</system-reminder>\nFixed Vec<String> bug in parser";
        assert_eq!(extract_human_text(raw), "Fixed Vec<String> bug in parser");
    }

    #[test]
    fn returns_empty_for_only_session_id_or_enum() {
        assert_eq!(
            extract_human_text("<session_id>fae4c484-2e02-46b5-9e55-36366c8d142b</session_id>"),
            ""
        );
        assert_eq!(
            extract_human_text("EXECUTOR_TERMINATION_REASON_NO_TOOL_CALL"),
            ""
        );
        assert_eq!(
            extract_human_text("fae4c484-2e02-46b5-9e55-36366c8d142b"),
            ""
        );
    }

    #[test]
    fn cleans_markdown_for_notification_banner() {
        let md = "**Tether v0.1.0 已经正式发布上线！**\n\n---\n### 线上链接一览\n- **项目主页**：[GitHub](https://github.com/LittleHeroZZZX/Tether)\n- 英文 README：`README.md`";
        let out = format_notification_hint(md, 220);
        assert_eq!(
            out,
            "Tether v0.1.0 已经正式发布上线！\n线上链接一览\n• 项目主页：GitHub"
        );
    }
}
