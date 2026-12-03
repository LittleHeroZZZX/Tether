use crate::ipc::client::IpcClient;
use crate::ipc::protocol::{IpcError, IpcRequest, IpcResponse};
use serde_json::{json, Map, Value};
use std::io::{Read, Write};
use std::sync::Arc;

pub trait McpTransportClient: Send + Sync {
    fn send(&self, request: &IpcRequest) -> Result<IpcResponse, IpcError>;
}

pub struct SocketMcpTransportClient {
    pub socket_path: Option<String>,
    pub timeout_ms: u64,
}

impl Default for SocketMcpTransportClient {
    fn default() -> Self {
        Self {
            socket_path: None,
            timeout_ms: 2000,
        }
    }
}

impl McpTransportClient for SocketMcpTransportClient {
    fn send(&self, request: &IpcRequest) -> Result<IpcResponse, IpcError> {
        IpcClient::send_sync(request, self.socket_path.as_deref(), self.timeout_ms)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpFraming {
    Newline,
    ContentLength,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpFrame {
    pub framing: McpFraming,
    pub payload: Vec<u8>,
}

pub struct McpServer {
    client: Arc<dyn McpTransportClient>,
}

impl Default for McpServer {
    fn default() -> Self {
        Self::new(Arc::new(SocketMcpTransportClient::default()))
    }
}

impl McpServer {
    pub const SERVER_NAME: &'static str = "tether-mcp";
    pub const SERVER_VERSION: &'static str = env!("CARGO_PKG_VERSION");
    pub const DEFAULT_PROTOCOL_VERSION: &'static str = "2024-11-05";
    const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;
    const MAX_HEADER_BLOCK_BYTES: usize = 64 * 1024;
    const MAX_HEADER_LINES: usize = 128;

    pub fn new(client: Arc<dyn McpTransportClient>) -> Self {
        Self { client }
    }

    pub fn run_stdio(&self) {
        let stdin = std::io::stdin();
        let stdout = std::io::stdout();
        self.run_streams(&mut stdin.lock(), &mut stdout.lock());
    }

    pub fn run_streams<R: Read, W: Write>(&self, input: &mut R, output: &mut W) {
        let mut buffer: Vec<u8> = Vec::new();
        let mut chunk = [0u8; 16_384];
        let mut reached_eof = false;

        while !reached_eof {
            match input.read(&mut chunk) {
                Ok(0) => reached_eof = true,
                Ok(n) => buffer.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }

            while let Some(frame) = self.extract_next_frame(&mut buffer, reached_eof) {
                if let Some(resp_data) = self.handle_message_data(&frame.payload) {
                    let _ = write_framed_response(&resp_data, frame.framing, output);
                }
            }
        }
    }

    pub fn handle_message_data(&self, data: &[u8]) -> Option<Vec<u8>> {
        if let Some(&first) = data.iter().find(|&&b| !is_ascii_ws(b)) {
            let can_start_json = matches!(
                first,
                b'{' | b'[' | b'"' | b't' | b'f' | b'n' | b'-' | b'0'..=b'9'
            );
            if !can_start_json {
                return encode_jsonrpc_error(
                    Value::Null,
                    -32700,
                    "Parse error: Unexpected character",
                );
            }
        }

        let parsed: Value = match serde_json::from_slice(data) {
            Ok(v) => v,
            Err(e) => {
                return encode_jsonrpc_error(
                    Value::Null,
                    -32700,
                    &format!("Parse error: {e}"),
                );
            }
        };

        let Some(obj) = parsed.as_object() else {
            return encode_jsonrpc_error(
                Value::Null,
                -32600,
                "Invalid Request: expected JSON object",
            );
        };

        let request_id = obj.get("id").cloned();
        let Some(method) = obj.get("method").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
            return encode_jsonrpc_error(
                request_id.unwrap_or(Value::Null),
                -32600,
                "Invalid Request: missing method",
            );
        };

        // Notifications have no id or start with notifications/ -> zero stdout output
        let id = request_id?;
        if method.starts_with("notifications/") {
            return None;
        }

        let params = obj
            .get("params")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();

        match method {
            "initialize" => {
                let req_ver = params
                    .get("protocolVersion")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty());
                let negotiated = req_ver.unwrap_or(Self::DEFAULT_PROTOCOL_VERSION);
                encode_jsonrpc_result(
                    id,
                    json!({
                        "protocolVersion": negotiated,
                        "capabilities": {
                            "tools": {
                                "listChanged": false
                            }
                        },
                        "serverInfo": {
                            "name": Self::SERVER_NAME,
                            "version": Self::SERVER_VERSION
                        }
                    }),
                )
            }
            "notifications/initialized" => None,
            "ping" => encode_jsonrpc_result(id, json!({})),
            "tools/list" => encode_jsonrpc_result(
                id,
                json!({
                    "tools": tool_definitions()
                }),
            ),
            "tools/call" => self.handle_tool_call(id, &params),
            _ => encode_jsonrpc_error(id, -32601, &format!("Method not found: {method}")),
        }
    }

    fn handle_tool_call(&self, id: Value, params: &Map<String, Value>) -> Option<Vec<u8>> {
        let Some(tool_name) = params
            .get("name")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        else {
            return encode_jsonrpc_error(id, -32602, "Invalid params: missing tool name");
        };
        let arguments = params
            .get("arguments")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();

        let ipc_method = match tool_name {
            "tether_get_session_context" => "mcp_get_session_context",
            "tether_bind_session" => "mcp_bind_session",
            "tether_report_status" => "mcp_report_status",
            "tether_update_milestones" => "mcp_update_milestones",
            "tether_list_todos" => "mcp_list_todos",
            _ => return encode_tool_result(id, &format!("Unknown tool: {tool_name}"), true),
        };

        let ipc_req = IpcRequest::new(ipc_method, arguments);
        match self.client.send(&ipc_req) {
            Ok(resp) => {
                if resp.ok {
                    let val = resp.result.unwrap_or_else(|| json!({}));
                    let text = serde_json::to_string_pretty(&val).unwrap_or_else(|_| "{}".to_string());
                    encode_tool_result(id, &text, false)
                } else {
                    encode_tool_result(
                        id,
                        resp.error
                            .as_deref()
                            .unwrap_or("Tether hub returned an unknown error."),
                        true,
                    )
                }
            }
            Err(err) => encode_tool_result(
                id,
                &format!("Failed to communicate with Tether hub: {err}"),
                true,
            ),
        }
    }

    pub fn extract_next_frame(&self, buffer: &mut Vec<u8>, at_eof: bool) -> Option<McpFrame> {
        let mut scan_idx = 0usize;
        let result = loop {
            while scan_idx < buffer.len()
                && (buffer[scan_idx] == b'\n' || buffer[scan_idx] == b'\r')
            {
                scan_idx += 1;
            }
            if scan_idx >= buffer.len() {
                break None;
            }

            let view = &buffer[scan_idx..];
            match classify_buffer_for_header_framing(view, at_eof) {
                HeaderCheckResult::NeedMoreData => break None,
                HeaderCheckResult::HeaderBlock {
                    header_end,
                    body_start,
                } => {
                    let header_bytes = &view[..header_end];
                    let header_text = String::from_utf8_lossy(header_bytes);
                    let Some(content_len) = parse_content_length(&header_text) else {
                        scan_idx += body_start;
                        continue;
                    };
                    if content_len > Self::MAX_FRAME_BYTES {
                        scan_idx += body_start;
                        continue;
                    }
                    let abs_body_start = scan_idx + body_start;
                    if buffer.len() - abs_body_start < content_len {
                        break None;
                    }
                    let payload = buffer[abs_body_start..abs_body_start + content_len].to_vec();
                    scan_idx = abs_body_start + content_len;
                    break Some(McpFrame {
                        framing: McpFraming::ContentLength,
                        payload,
                    });
                }
                HeaderCheckResult::NotHeader => {}
            }

            if let Some(rel_nl) = view.iter().position(|&b| b == b'\n') {
                let mut line_end = rel_nl;
                if line_end > 0 && view[line_end - 1] == b'\r' {
                    line_end -= 1;
                }
                let line = &view[..line_end];
                scan_idx += rel_nl + 1;
                let trimmed = trim_ascii_bytes(line);
                if trimmed.is_empty() {
                    continue;
                }
                if trimmed.iter().all(|&b| b < 0x80) {
                    break Some(McpFrame {
                        framing: McpFraming::Newline,
                        payload: trimmed.to_vec(),
                    });
                }
                let s = std::str::from_utf8(trimmed).unwrap_or("").trim();
                if s.is_empty() {
                    continue;
                }
                break Some(McpFrame {
                    framing: McpFraming::Newline,
                    payload: s.as_bytes().to_vec(),
                });
            }

            if at_eof {
                let tail = &buffer[scan_idx..];
                scan_idx = buffer.len();
                let trimmed = trim_ascii_bytes(tail);
                if trimmed.is_empty() {
                    break None;
                }
                let s = std::str::from_utf8(trimmed).unwrap_or("").trim();
                if s.is_empty() {
                    break None;
                }
                break Some(McpFrame {
                    framing: McpFraming::Newline,
                    payload: s.as_bytes().to_vec(),
                });
            }

            break None;
        };

        if scan_idx > 0 {
            buffer.drain(..scan_idx);
        }
        result
    }
}

enum HeaderCheckResult {
    HeaderBlock { header_end: usize, body_start: usize },
    NeedMoreData,
    NotHeader,
}

fn is_ascii_ws(b: u8) -> bool {
    matches!(b, b'\t' | b'\n' | 0x0B | 0x0C | b'\r' | b' ')
}

fn trim_ascii_bytes(mut slice: &[u8]) -> &[u8] {
    while let Some(&first) = slice.first() {
        if is_ascii_ws(first) {
            slice = &slice[1..];
        } else {
            break;
        }
    }
    while let Some(&last) = slice.last() {
        if is_ascii_ws(last) {
            slice = &slice[..slice.len() - 1];
        } else {
            break;
        }
    }
    slice
}

fn is_valid_header_token_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-'
}

fn is_valid_header_value_byte(b: u8) -> bool {
    b == b'\t' || (b >= 0x20 && b != 0x7F)
}

fn matches_ascii_lower(slice: &[u8], target: &[u8]) -> bool {
    if slice.len() != target.len() {
        return false;
    }
    slice
        .iter()
        .zip(target.iter())
        .all(|(&a, &b)| a.to_ascii_lowercase() == b)
}

fn classify_buffer_for_header_framing(data: &[u8], at_eof: bool) -> HeaderCheckResult {
    let Some(&first) = data.first() else {
        return HeaderCheckResult::NotHeader;
    };
    if !is_valid_header_token_byte(first) {
        return HeaderCheckResult::NotHeader;
    }

    let scan_limit = data.len().min(McpServer::MAX_HEADER_BLOCK_BYTES);
    let mut line_start = 0usize;
    let mut complete_lines = 0usize;
    let mut saw_content_header = false;
    let mut prev_line_end = 0usize;

    while line_start < scan_limit {
        let Some(rel_nl) = data[line_start..scan_limit].iter().position(|&b| b == b'\n') else {
            break;
        };
        let idx = line_start + rel_nl;
        let mut line_end = idx;
        if line_end > line_start && data[line_end - 1] == b'\r' {
            line_end -= 1;
        }

        if complete_lines > 0 && line_end == line_start {
            return HeaderCheckResult::HeaderBlock {
                header_end: prev_line_end,
                body_start: idx + 1,
            };
        }
        if line_start >= line_end {
            return HeaderCheckResult::NotHeader;
        }

        let line = &data[line_start..line_end];
        let Some(colon) = line.iter().position(|&b| b == b':') else {
            return HeaderCheckResult::NotHeader;
        };
        if colon == 0 {
            return HeaderCheckResult::NotHeader;
        }
        if !line[..colon].iter().all(|&b| is_valid_header_token_byte(b)) {
            return HeaderCheckResult::NotHeader;
        }
        if !line[colon + 1..].iter().all(|&b| is_valid_header_value_byte(b)) {
            return HeaderCheckResult::NotHeader;
        }

        complete_lines += 1;
        if complete_lines > McpServer::MAX_HEADER_LINES {
            return HeaderCheckResult::NotHeader;
        }
        let name = &line[..colon];
        if matches_ascii_lower(name, b"content-length")
            || matches_ascii_lower(name, b"content-type")
        {
            saw_content_header = true;
        }

        prev_line_end = line_end;
        line_start = idx + 1;
    }

    if data.len() >= McpServer::MAX_HEADER_BLOCK_BYTES {
        return HeaderCheckResult::NotHeader;
    }

    if line_start < data.len() {
        let tail = &data[line_start..];
        if complete_lines > 0 && tail == b"\r" {
            return if at_eof && !saw_content_header {
                HeaderCheckResult::NotHeader
            } else {
                HeaderCheckResult::NeedMoreData
            };
        }
        if complete_lines >= McpServer::MAX_HEADER_LINES {
            return HeaderCheckResult::NotHeader;
        }
        if !is_valid_header_line_or_prefix(tail) {
            return HeaderCheckResult::NotHeader;
        }
        if let Some(colon) = tail.iter().position(|&b| b == b':') {
            let name = &tail[..colon];
            if matches_ascii_lower(name, b"content-length")
                || matches_ascii_lower(name, b"content-type")
            {
                saw_content_header = true;
            }
        }
    }

    if at_eof {
        if saw_content_header {
            HeaderCheckResult::NeedMoreData
        } else {
            HeaderCheckResult::NotHeader
        }
    } else {
        HeaderCheckResult::NeedMoreData
    }
}

fn is_valid_header_line_or_prefix(slice: &[u8]) -> bool {
    if slice.is_empty() {
        return false;
    }
    if let Some(colon) = slice.iter().position(|&b| b == b':') {
        if colon == 0 || !slice[..colon].iter().all(|&b| is_valid_header_token_byte(b)) {
            return false;
        }
        let mut value = &slice[colon + 1..];
        if value.last() == Some(&b'\r') {
            value = &value[..value.len() - 1];
        }
        return value.iter().all(|&b| is_valid_header_value_byte(b));
    }
    slice.iter().all(|&b| is_valid_header_token_byte(b))
}

fn parse_content_length(headers: &str) -> Option<usize> {
    let mut found: Option<usize> = None;
    for raw_line in headers.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some((name, val)) = trimmed.split_once(':') else {
            continue;
        };
        if !name.trim().eq_ignore_ascii_case("content-length") {
            continue;
        }
        let v_str = val.trim();
        if v_str.is_empty() || !v_str.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let value: usize = v_str.parse().ok()?;
        if let Some(existing) = found {
            if existing != value {
                return None;
            }
        }
        found = Some(value);
    }
    found
}

fn write_framed_response<W: Write>(
    data: &[u8],
    framing: McpFraming,
    out: &mut W,
) -> std::io::Result<()> {
    match framing {
        McpFraming::Newline => {
            out.write_all(data)?;
            out.write_all(b"\n")?;
        }
        McpFraming::ContentLength => {
            let header = format!("Content-Length: {}\r\n\r\n", data.len());
            out.write_all(header.as_bytes())?;
            out.write_all(data)?;
        }
    }
    out.flush()
}

fn encode_tool_result(id: Value, text: &str, is_error: bool) -> Option<Vec<u8>> {
    encode_jsonrpc_result(
        id,
        json!({
            "content": [
                {
                    "type": "text",
                    "text": text
                }
            ],
            "isError": is_error
        }),
    )
}

fn encode_jsonrpc_result(id: Value, result: Value) -> Option<Vec<u8>> {
    serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result
    }))
    .ok()
}

fn encode_jsonrpc_error(id: Value, code: i64, message: &str) -> Option<Vec<u8>> {
    serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message
        }
    }))
    .ok()
}

fn tool_definitions() -> Value {
    json!([
        {
            "name": "tether_get_session_context",
            "description": "Check whether the current agent conversation/session is bound to Tether TODO task(s), and return all bound tasks with their IDs, titles, descriptions, milestones, checklists, and current states.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "external_session_id": { "type": "string", "description": "Current agent conversation/session/thread ID." },
                    "agent_type": { "type": "string", "enum": ["codex", "antigravity"], "description": "Optional agent type; omit to match across all agent types." }
                },
                "required": ["external_session_id"]
            }
        },
        {
            "name": "tether_bind_session",
            "description": "Bind the current agent session to an existing Tether TODO task by ID or title. A single session can be bound to multiple tasks.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "task_id_or_title": { "type": "string", "description": "TODO task ID or exact title." },
                    "external_session_id": { "type": "string", "description": "Current agent session/thread ID." },
                    "agent_type": { "type": "string", "enum": ["codex", "antigravity"] },
                    "workspace_path": { "type": "string" },
                    "ssh_host": { "type": "string" },
                    "environment_mode": { "type": "string", "enum": ["local", "client_ssh"] },
                    "label": { "type": "string" },
                    "project_name": { "type": "string" }
                },
                "required": ["task_id_or_title", "external_session_id", "agent_type"]
            }
        },
        {
            "name": "tether_report_status",
            "description": "Report execution state for the current session or specific bound task(s). Use 'blocked' when waiting long-term on external results (CI, training jobs, reviews) so it stays distinct from 'running' and 'turn_done'. Pass optional 'task_id' (or 'task_updates') when multiple tasks share this session and need different states. You may also pass optional 'milestones' when reaching a meaningful milestone. Note: 'done' is human-only and will be rejected.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "external_session_id": { "type": "string" },
                    "agent_type": { "type": "string", "enum": ["codex", "antigravity"] },
                    "state": { "type": "string", "enum": ["running", "waiting_input", "blocked", "turn_done", "failed"], "description": "Target session/task execution state. Required unless 'task_updates' is provided." },
                    "task_id": { "type": "string", "description": "Optional bound TODO task ID (or exact title). When provided, updates only this task's independent state on the session without affecting other bound tasks." },
                    "task_updates": {
                        "type": "array",
                        "description": "Optional batch of per-task status updates when multiple tasks are bound to this session.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "task_id": { "type": "string" },
                                "state": { "type": "string", "enum": ["running", "waiting_input", "blocked", "turn_done", "failed"] },
                                "hint": { "type": "string" },
                                "urls": { "type": "array", "items": { "type": "string" } },
                                "milestones": { "type": "string", "description": "Optional milestone summary update for this task." },
                                "milestones_mode": { "type": "string", "enum": ["replace", "append"] }
                            },
                            "required": ["task_id", "state"]
                        }
                    },
                    "hint": { "type": "string", "description": "Concise 1-sentence human-readable plain-text summary of the outcome, blocker, or input needed (shown directly in Tether's macOS notification banner and session row; avoid raw XML or Markdown)." },
                    "label": { "type": "string", "description": "Optional short human-readable topic title for this session (used in notification title when unbound)." },
                    "milestones": { "type": "string", "description": "Optional milestone summary text to write/revise on the bound task at meaningful milestones." },
                    "milestones_mode": { "type": "string", "enum": ["replace", "append"], "description": "Whether 'milestones' replaces (default) or appends to existing milestone notes." },
                    "urls": { "type": "array", "items": { "type": "string" } },
                    "workspace_path": { "type": "string" },
                    "ssh_host": { "type": "string" }
                },
                "required": ["external_session_id", "agent_type"]
            }
        },
        {
            "name": "tether_update_milestones",
            "description": "Write or revise a Tether TODO task's milestone summary ('milestones'). Do NOT wait until the entire task is completely finished, and do NOT update on every trivial step — update primarily at meaningful milestones (e.g. root cause confirmed, design/plan locked in, key implementation/experiment landed, PR/verification result ready). Use mode='replace' (default) to keep a clean consolidated summary (inspect existing milestones via tether_get_session_context first so prior milestones aren't accidentally dropped), or mode='append' to add a new milestone entry.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "milestones": { "type": "string", "description": "Concise milestone summary / outcomes text (Markdown supported). Pass empty string with mode='replace' to clear." },
                    "task_id": { "type": "string", "description": "Target TODO task ID or exact title. Optional if external_session_id is provided and bound to a single active task." },
                    "external_session_id": { "type": "string", "description": "Current agent session/thread ID (used to auto-resolve the bound task when task_id is omitted)." },
                    "agent_type": { "type": "string", "enum": ["codex", "antigravity"], "description": "Optional agent type when resolving via external_session_id." },
                    "mode": { "type": "string", "enum": ["replace", "append"], "description": "'replace' (default) rewrites the consolidated milestone summary; 'append' adds a new milestone block below existing content." }
                },
                "required": ["milestones"]
            }
        },
        {
            "name": "tether_list_todos",
            "description": "List TODO tasks in Tether, optionally filtered by project or including completed tasks.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project": { "type": "string" },
                    "include_done": { "type": "boolean" }
                }
            }
        }
    ])
}
