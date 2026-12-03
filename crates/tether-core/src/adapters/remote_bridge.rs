use crate::adapters::antigravity::{ssh_control_socket_path, ssh_multiplex_args};
use crate::adapters::types::{ssh_executable_path, ProcessRunning, TokioProcessRunner};
use crate::domain::{TetherTime, Timestamp};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::process::Command;
use tokio::sync::Notify;
use tokio::task::JoinHandle;

pub const REMOTE_BRIDGE_VERSION: &str = "3";

/// Single-file, zero-dependency Python 3 bridge installed on remote SSH hosts at
/// `~/.tether/tether-bridge.py`.
///
/// Serves both:
/// 1. `hook --agent <antigravity|codex> --event <ev> --ssh-host <host>`
///    - <= 180ms non-blocking deadline, ALWAYS exits 0 even if reverse tunnel is offline.
///    - Forwards hook payload to Mac Tether over reverse-forwarded `~/.tether/tether.sock`.
///    - Passes back `injectSteps` (Antigravity) or `hookSpecificOutput` (Codex) context injection.
/// 2. `mcp --ssh-host <host>`
///    - Full MCP JSON-RPC 2.0 stdio server (Content-Length & newline framing).
///    - Reconnects per tool call with automatic retry so tunnel sleep/wake recovery is seamless.
pub const TETHER_REMOTE_BRIDGE_PY: &str = r##"#!/usr/bin/env python3
# tether-bridge-version: 3
import errno
import fcntl
import json
import os
import select
import socket
import sys
import time
import uuid

DEFAULT_SOCK = os.path.expanduser("~/.tether/tether.sock")


def resolve_socket_path(explicit=None):
    if explicit:
        return os.path.expanduser(explicit)
    env = os.environ.get("TETHER_SOCKET_PATH", "").strip()
    if env:
        return os.path.expanduser(env)
    return DEFAULT_SOCK


def send_ipc(method, params, socket_path=None, timeout_sec=2.0, retries=0):
    sock_path = resolve_socket_path(socket_path)
    req_obj = {
        "id": str(uuid.uuid4()),
        "method": method,
        "params": params,
    }
    payload = (json.dumps(req_obj, ensure_ascii=False) + "\n").encode("utf-8")
    last_err = None
    for attempt in range(retries + 1):
        s = None
        try:
            s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            s.settimeout(max(0.02, timeout_sec))
            s.connect(sock_path)
            s.sendall(payload)
            buf = bytearray()
            while len(buf) < 4 * 1024 * 1024:
                chunk = s.recv(16384)
                if not chunk:
                    break
                nl = chunk.find(b"\n")
                if nl >= 0:
                    buf.extend(chunk[:nl])
                    break
                buf.extend(chunk)
            if not buf:
                raise RuntimeError("Empty IPC response from Tether hub")
            return json.loads(buf.decode("utf-8", "replace"))
        except Exception as exc:
            last_err = exc
            if attempt < retries:
                time.sleep(0.15)
        finally:
            if s is not None:
                try:
                    s.close()
                except Exception:
                    pass
    raise last_err if last_err is not None else RuntimeError("IPC failed")


def read_bounded_stdin(max_wait_sec=0.05, max_bytes=1048576):
    try:
        fd = sys.stdin.fileno()
        if os.isatty(fd):
            return b""
        orig_flags = fcntl.fcntl(fd, fcntl.F_GETFL)
        fcntl.fcntl(fd, fcntl.F_SETFL, orig_flags | os.O_NONBLOCK)
    except Exception:
        return b""

    deadline = time.monotonic() + max_wait_sec
    buf = bytearray()
    try:
        while len(buf) < max_bytes:
            try:
                chunk = os.read(fd, min(16384, max_bytes - len(buf)))
                if not chunk:
                    break
                buf.extend(chunk)
            except BlockingIOError:
                rem = deadline - time.monotonic()
                if rem <= 0:
                    break
                r, _, _ = select.select([fd], [], [], rem)
                if not r:
                    break
            except OSError as e:
                if e.errno == errno.EINTR:
                    continue
                break
    finally:
        try:
            fcntl.fcntl(fd, fcntl.F_SETFL, orig_flags)
        except Exception:
            pass
    return bytes(buf)


def first_non_empty(candidates):
    for val in candidates:
        if isinstance(val, str):
            s = val.strip()
            if s:
                return s
    return None


def extract_last_assistant_reply_from_transcript(transcript_path):
    if not transcript_path or not isinstance(transcript_path, str):
        return None
    candidates = []
    if os.path.basename(transcript_path) == "transcript_full.jsonl":
        compact = os.path.join(os.path.dirname(transcript_path), "transcript.jsonl")
        if os.path.isfile(compact):
            candidates.append(compact)
    candidates.append(transcript_path)
    max_tail = 131072
    max_chars = 16384
    for cand in candidates:
        try:
            sz = os.path.getsize(cand)
            with open(cand, "rb") as fp:
                if sz > max_tail:
                    fp.seek(sz - max_tail)
                data = fp.read().decode("utf-8", "replace")
            for line in reversed(data.splitlines()):
                line = line.strip()
                if not line.startswith("{"):
                    continue
                try:
                    entry = json.loads(line)
                except Exception:
                    continue
                if not isinstance(entry, dict):
                    continue
                step_type = entry.get("type") or ""
                if step_type == "USER_INPUT":
                    return None
                role = entry.get("role") or ""
                if step_type == "PLANNER_RESPONSE" or (isinstance(role, str) and role.lower() == "assistant"):
                    content = entry.get("content")
                    if isinstance(content, str):
                        trimmed = content.strip()
                        if trimmed:
                            return trimmed[:max_chars]
        except Exception:
            continue
    return None


def run_hook(argv):
    deadline = time.monotonic() + 0.18
    agent = "codex"
    event_flag = None
    ssh_host = None
    sock_flag = None

    i = 0
    while i < len(argv):
        a = argv[i]
        if a == "--agent" and i + 1 < len(argv):
            agent = argv[i + 1]
            i += 2
        elif a.startswith("--agent="):
            agent = a.split("=", 1)[1]
            i += 1
        elif a == "--event" and i + 1 < len(argv):
            event_flag = argv[i + 1]
            i += 2
        elif a.startswith("--event="):
            event_flag = a.split("=", 1)[1]
            i += 1
        elif a == "--ssh-host" and i + 1 < len(argv):
            ssh_host = argv[i + 1]
            i += 2
        elif a.startswith("--ssh-host="):
            ssh_host = a.split("=", 1)[1]
            i += 1
        elif a == "--socket" and i + 1 < len(argv):
            sock_flag = argv[i + 1]
            i += 2
        elif a.startswith("--socket="):
            sock_flag = a.split("=", 1)[1]
            i += 1
        else:
            i += 1

    is_agy = agent.lower() == "antigravity"

    def finish(out_obj=None):
        if out_obj is not None:
            sys.stdout.write(json.dumps(out_obj, ensure_ascii=False) + "\n")
            sys.stdout.flush()
        elif is_agy:
            sys.stdout.write("{}\n")
            sys.stdout.flush()
        return 0

    raw = read_bounded_stdin(0.05, 1048576)
    if not raw:
        return finish()
    try:
        obj = json.loads(raw.decode("utf-8", "replace"))
    except Exception:
        return finish()
    if not isinstance(obj, dict):
        return finish()

    event_name = first_non_empty([
        obj.get("hookEventName"),
        obj.get("hook_event_name"),
        obj.get("event_name"),
        obj.get("event"),
        event_flag,
    ])
    if not event_name:
        return finish()

    agy_error = first_non_empty([obj.get("error")])
    agy_term = first_non_empty([obj.get("terminationReason")])
    if is_agy and event_name.lower() == "stop" and (
        agy_error or (agy_term and agy_term.lower() == "error")
    ):
        event_name = "failed"

    ext_id = first_non_empty([
        obj.get("conversationId"),
        obj.get("conversation_id"),
        obj.get("session_id"),
        obj.get("thread_id"),
        obj.get("threadId"),
        obj.get("sessionId"),
        obj.get("external_session_id"),
    ]) or f"{agent.lower()}-unknown"

    params = {
        "agent_type": agent.lower(),
        "event_name": event_name,
        "external_session_id": ext_id,
    }
    if ssh_host:
        params["ssh_host"] = ssh_host
        params["environment_mode"] = "client_ssh"

    ws_paths = obj.get("workspacePaths")
    first_ws = ws_paths[0] if isinstance(ws_paths, list) and ws_paths else None
    cwd = first_non_empty([
        obj.get("cwd"),
        first_ws,
        obj.get("workspace_path"),
        obj.get("workspacePath"),
    ])
    if cwd:
        params["cwd"] = cwd

    is_stop_event = event_name.lower() in ("stop", "turn_done")
    last_msg = first_non_empty([
        obj.get("last_assistant_message"),
        obj.get("turn_done_output_text"),
        obj.get("message"),
    ])
    if not last_msg and is_agy and is_stop_event and (deadline - time.monotonic()) > 0.06:
        tp = first_non_empty([obj.get("transcriptPath"), obj.get("transcript_path")])
        if tp:
            last_msg = extract_last_assistant_reply_from_transcript(tp)
    if last_msg:
        params["last_assistant_message"] = last_msg

    tool_call = obj.get("toolCall") if isinstance(obj.get("toolCall"), dict) else {}
    tool_name = first_non_empty([
        obj.get("tool_name"),
        obj.get("toolName"),
        tool_call.get("name"),
    ])
    if is_stop_event:
        hint = first_non_empty([
            agy_error,
            obj.get("hint"),
            last_msg,
            obj.get("notification_type"),
            obj.get("title"),
            obj.get("lastUserInput"),
        ])
    else:
        hint = first_non_empty([
            agy_error,
            obj.get("hint"),
            obj.get("notification_type"),
            obj.get("title"),
            obj.get("lastUserInput"),
        ])
    if hint:
        params["hint"] = hint
    elif tool_name:
        params["hint"] = f"Tool: {tool_name}"

    eid = first_non_empty([obj.get("event_id"), obj.get("id")])
    if eid:
        params["event_id"] = eid
    ik = first_non_empty([obj.get("idempotency_key")])
    if ik:
        params["idempotency_key"] = ik
    if "event_seq" in obj or "seq" in obj:
        params["event_seq"] = obj.get("event_seq", obj.get("seq"))
    if "event_ts" in obj or "timestamp" in obj:
        params["event_ts"] = obj.get("event_ts", obj.get("timestamp"))
    if "urls" in obj:
        params["urls"] = obj["urls"]
    params["raw_payload"] = raw.decode("utf-8", "replace")

    rem = max(0.02, min(0.18, deadline - time.monotonic()))
    try:
        resp = send_ipc("ingest_hook_event", params, socket_path=sock_flag, timeout_sec=rem, retries=0)
        if resp.get("ok") and isinstance(resp.get("result"), dict):
            ctx = resp["result"].get("tether_context")
            if isinstance(ctx, dict) and ctx.get("should_inject"):
                prompt = ctx.get("context_prompt")
                if isinstance(prompt, str) and prompt.strip():
                    if is_agy:
                        return finish({
                            "injectSteps": [
                                {"systemMessage": {"systemMessage": prompt}}
                            ]
                        })
                    else:
                        return finish({
                            "hookSpecificOutput": {
                                "hookEventName": event_flag or "UserPromptSubmit",
                                "additionalContext": prompt,
                            }
                        })
    except Exception:
        pass
    return finish()


TOOL_DEFS = [
    {
        "name": "tether_get_session_context",
        "description": "Check whether the current agent conversation/session is bound to Tether TODO task(s), and return all bound tasks with their IDs, titles, descriptions, milestones, checklists, and current states.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "external_session_id": {"type": "string", "description": "Current agent conversation/session/thread ID."},
                "agent_type": {"type": "string", "enum": ["codex", "antigravity"]},
            },
            "required": ["external_session_id"],
        },
    },
    {
        "name": "tether_bind_session",
        "description": "Bind the current agent session to an existing Tether TODO task by ID or title. A single session can be bound to multiple tasks.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "task_id_or_title": {"type": "string"},
                "external_session_id": {"type": "string"},
                "agent_type": {"type": "string", "enum": ["codex", "antigravity"]},
                "workspace_path": {"type": "string"},
                "ssh_host": {"type": "string"},
                "environment_mode": {"type": "string", "enum": ["local", "client_ssh"]},
                "label": {"type": "string"},
                "project_name": {"type": "string"},
            },
            "required": ["task_id_or_title", "external_session_id", "agent_type"],
        },
    },
    {
        "name": "tether_report_status",
        "description": "Report execution state for the current session or specific bound task(s). Use 'blocked' when waiting long-term on external results (CI, training jobs, reviews) so it stays distinct from 'running' and 'turn_done'. Pass optional 'task_id' or 'task_updates' when multiple tasks share this session. You may also pass optional 'milestones' when reaching a meaningful milestone. Note: 'done' is human-only and will be rejected.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "external_session_id": {"type": "string"},
                "agent_type": {"type": "string", "enum": ["codex", "antigravity"]},
                "state": {"type": "string", "enum": ["running", "waiting_input", "blocked", "turn_done", "failed"]},
                "task_id": {"type": "string"},
                "task_updates": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "task_id": {"type": "string"},
                            "state": {"type": "string", "enum": ["running", "waiting_input", "blocked", "turn_done", "failed"]},
                            "hint": {"type": "string", "description": "Concise 1-sentence plain-text summary shown in Tether desktop notifications (no markdown/XML)."},
                            "urls": {"type": "array", "items": {"type": "string"}},
                            "milestones": {"type": "string"},
                            "milestones_mode": {"type": "string", "enum": ["replace", "append"]},
                        },
                        "required": ["task_id", "state"],
                    },
                },
                "hint": {"type": "string", "description": "Concise 1-sentence plain-text summary shown in Tether desktop notifications (no markdown/XML)."},
                "label": {"type": "string", "description": "Optional short topic title for this session (shown in notification title when unbound)."},
                "milestones": {"type": "string"},
                "milestones_mode": {"type": "string", "enum": ["replace", "append"]},
                "urls": {"type": "array", "items": {"type": "string"}},
                "workspace_path": {"type": "string"},
                "ssh_host": {"type": "string"},
            },
            "required": ["external_session_id", "agent_type"],
        },
    },
    {
        "name": "tether_update_milestones",
        "description": "Write or revise a Tether TODO task's milestone summary ('milestones'). Do NOT wait until the entire task is completely finished, and do NOT update on every trivial step — update primarily at meaningful milestones (e.g. root cause confirmed, design/plan locked in, key implementation/experiment landed, PR/verification result ready). Use mode='replace' (default) to keep a clean consolidated summary, or mode='append' to add a new milestone entry.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "milestones": {"type": "string"},
                "task_id": {"type": "string"},
                "external_session_id": {"type": "string"},
                "agent_type": {"type": "string", "enum": ["codex", "antigravity"]},
                "mode": {"type": "string", "enum": ["replace", "append"]},
            },
            "required": ["milestones"],
        },
    },
    {
        "name": "tether_list_todos",
        "description": "List TODO tasks in Tether, optionally filtered by project or including completed tasks.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "project": {"type": "string"},
                "include_done": {"type": "boolean"},
            },
        },
    },
]

TOOL_TO_IPC = {
    "tether_get_session_context": "mcp_get_session_context",
    "tether_bind_session": "mcp_bind_session",
    "tether_report_status": "mcp_report_status",
    "tether_update_milestones": "mcp_update_milestones",
    "tether_list_todos": "mcp_list_todos",
}


def run_mcp(argv):
    ssh_host = None
    sock_flag = None
    i = 0
    while i < len(argv):
        a = argv[i]
        if a == "--ssh-host" and i + 1 < len(argv):
            ssh_host = argv[i + 1]
            i += 2
        elif a.startswith("--ssh-host="):
            ssh_host = a.split("=", 1)[1]
            i += 1
        elif a == "--socket" and i + 1 < len(argv):
            sock_flag = argv[i + 1]
            i += 2
        elif a.startswith("--socket="):
            sock_flag = a.split("=", 1)[1]
            i += 1
        else:
            i += 1

    stdin_buf = sys.stdin.buffer
    stdout_buf = sys.stdout.buffer

    def write_resp(obj, use_cl):
        data = json.dumps(obj, ensure_ascii=False).encode("utf-8")
        if use_cl:
            stdout_buf.write(f"Content-Length: {len(data)}\r\n\r\n".encode("ascii"))
            stdout_buf.write(data)
        else:
            stdout_buf.write(data + b"\n")
        stdout_buf.flush()

    def handle_payload(raw_bytes, use_cl):
        try:
            msg = json.loads(raw_bytes.decode("utf-8", "replace"))
        except Exception as exc:
            write_resp({"jsonrpc": "2.0", "id": None, "error": {"code": -32700, "message": f"Parse error: {exc}"}}, use_cl)
            return
        if not isinstance(msg, dict):
            return
        method = msg.get("method")
        if "id" not in msg or not isinstance(method, str) or method.startswith("notifications/"):
            return
        req_id = msg["id"]
        params = msg.get("params") if isinstance(msg.get("params"), dict) else {}

        if method == "initialize":
            ver = params.get("protocolVersion") or "2024-11-05"
            write_resp({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "protocolVersion": ver,
                    "capabilities": {"tools": {"listChanged": False}},
                    "serverInfo": {"name": "tether-mcp-remote", "version": "0.1.0"},
                },
            }, use_cl)
        elif method == "ping":
            write_resp({"jsonrpc": "2.0", "id": req_id, "result": {}}, use_cl)
        elif method == "tools/list":
            write_resp({"jsonrpc": "2.0", "id": req_id, "result": {"tools": TOOL_DEFS}}, use_cl)
        elif method == "tools/call":
            tname = params.get("name", "")
            targs = dict(params.get("arguments") or {})
            ipc_method = TOOL_TO_IPC.get(tname)
            if not ipc_method:
                write_resp({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": {"content": [{"type": "text", "text": f"Unknown tool: {tname}"}], "isError": True},
                }, use_cl)
                return
            if ssh_host and tname in ("tether_bind_session", "tether_report_status"):
                targs.setdefault("ssh_host", ssh_host)
                targs.setdefault("environment_mode", "client_ssh")
            try:
                resp = send_ipc(ipc_method, targs, socket_path=sock_flag, timeout_sec=2.5, retries=1)
                if resp.get("ok"):
                    text = json.dumps(resp.get("result", {}), ensure_ascii=False, indent=2)
                    write_resp({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "result": {"content": [{"type": "text", "text": text}], "isError": False},
                    }, use_cl)
                else:
                    write_resp({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "result": {"content": [{"type": "text", "text": str(resp.get("error") or "Tether hub error")}], "isError": True},
                    }, use_cl)
            except Exception as exc:
                write_resp({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": {
                        "content": [{"type": "text", "text": f"Tether remote bridge disconnected (will auto-recover when Tether reconnects): {exc}"}],
                        "isError": True,
                    },
                }, use_cl)
        else:
            write_resp({"jsonrpc": "2.0", "id": req_id, "error": {"code": -32601, "message": f"Method not found: {method}"}}, use_cl)

    while True:
        line = stdin_buf.readline()
        if not line:
            break
        stripped = line.strip()
        if not stripped:
            continue
        low = stripped.lower()
        if low.startswith(b"content-length:"):
            try:
                clen = int(stripped.split(b":", 1)[1].strip())
            except Exception:
                continue
            while True:
                hdr = stdin_buf.readline()
                if not hdr or hdr in (b"\r\n", b"\n"):
                    break
            body = stdin_buf.read(clen)
            if not body:
                break
            handle_payload(body, True)
        else:
            handle_payload(stripped, False)
    return 0


def main():
    if len(sys.argv) < 2:
        sys.stderr.write("Usage: tether-bridge.py <hook|mcp> [args...]\n")
        return 2
    cmd = sys.argv[1]
    if cmd == "hook":
        return run_hook(sys.argv[2:])
    if cmd == "mcp":
        return run_mcp(sys.argv[2:])
    if cmd == "version":
        sys.stdout.write("2\n")
        return 0
    return 2


if __name__ == "__main__":
    sys.exit(main())
"##;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SshTunnelState {
    Disconnected,
    Connecting,
    Connected,
    Reconnecting,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SshTunnelInfo {
    pub host: String,
    pub state: SshTunnelState,
    pub reconnect_attempts: u32,
    #[serde(default, with = "crate::domain::serde_opt_timestamp")]
    pub connected_since: Option<Timestamp>,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteHostIntegrationStatus {
    pub host: String,
    pub reachable: bool,
    pub remote_home: Option<String>,
    pub bridge_installed: bool,
    pub bridge_version: Option<String>,
    pub bridge_up_to_date: bool,
    pub antigravity_hooks_installed: bool,
    pub antigravity_hooks_missing: Vec<String>,
    pub antigravity_mcp_installed: bool,
    pub codex_present: bool,
    pub codex_hooks_installed: bool,
    pub remote_socket_present: bool,
    pub tunnel_state: SshTunnelState,
    pub tunnel_reconnect_attempts: u32,
    pub tunnel_last_error: Option<String>,
    pub error_message: Option<String>,
}

impl RemoteHostIntegrationStatus {
    pub fn is_fully_installed(&self) -> bool {
        self.bridge_up_to_date
            && self.antigravity_hooks_installed
            && self.antigravity_mcp_installed
            && (!self.codex_present || self.codex_hooks_installed)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteHostInstallResult {
    pub host: String,
    pub bridge_path: String,
    pub changed: bool,
    pub antigravity_hooks_updated: bool,
    pub antigravity_mcp_updated: bool,
    pub codex_hooks_updated: bool,
    pub backups: Vec<String>,
    pub error_message: Option<String>,
}

pub struct RemoteSshBridgeInstaller {
    process_runner: Arc<dyn ProcessRunning>,
    environment: HashMap<String, String>,
}

impl Default for RemoteSshBridgeInstaller {
    fn default() -> Self {
        Self::new(Arc::new(TokioProcessRunner), std::env::vars().collect())
    }
}

impl RemoteSshBridgeInstaller {
    pub fn new(
        process_runner: Arc<dyn ProcessRunning>,
        environment: HashMap<String, String>,
    ) -> Self {
        Self {
            process_runner,
            environment,
        }
    }

    async fn run_ssh_checked(
        &self,
        host: &str,
        remote_command: String,
        timeout_ms: u64,
    ) -> Result<crate::adapters::types::ProcessOutput, String> {
        let ssh_bin = ssh_executable_path();
        #[cfg(windows)]
        let use_cm = false;
        #[cfg(not(windows))]
        let use_cm = self.process_runner.is_production_runner();
        let build = |cm: bool| {
            let mut args = ssh_multiplex_args(host, 5, cm);
            args.push(host.to_string());
            args.push(remote_command.clone());
            args
        };
        let first = self
            .process_runner
            .run(&ssh_bin, &build(use_cm), &self.environment, None, timeout_ms)
            .await?;
        if use_cm && first.exit_code == 255 {
            let ctl = ssh_control_socket_path(host);
            if ctl.exists() {
                let _ = fs::remove_file(&ctl);
            }
            return self
                .process_runner
                .run(&ssh_bin, &build(true), &self.environment, None, timeout_ms)
                .await;
        }
        Ok(first)
    }

    pub async fn inspect_host(
        &self,
        host: &str,
        tunnel_info: Option<&SshTunnelInfo>,
    ) -> RemoteHostIntegrationStatus {
        let t_state = tunnel_info
            .map(|t| t.state)
            .unwrap_or(SshTunnelState::Disconnected);
        let t_attempts = tunnel_info.map(|t| t.reconnect_attempts).unwrap_or(0);
        let t_err = tunnel_info.and_then(|t| t.last_error.clone());

        if self
            .environment
            .get("TETHER_E2E_ISOLATED")
            .is_some_and(|v| v.trim() == "1")
        {
            return RemoteHostIntegrationStatus {
                host: host.to_string(),
                reachable: false,
                remote_home: None,
                bridge_installed: false,
                bridge_version: None,
                bridge_up_to_date: false,
                antigravity_hooks_installed: false,
                antigravity_hooks_missing: vec![
                    "SessionStart".to_string(),
                    "PreInvocation".to_string(),
                    "Stop".to_string(),
                ],
                antigravity_mcp_installed: false,
                codex_present: false,
                codex_hooks_installed: false,
                remote_socket_present: false,
                tunnel_state: t_state,
                tunnel_reconnect_attempts: t_attempts,
                tunnel_last_error: t_err,
                error_message: Some("Disabled in isolated E2E mode".to_string()),
            };
        }

        const INSPECT_PY: &str = r##"import json, os, pathlib, stat, sys
host = sys.argv[1]
home = pathlib.Path.home()
bridge = home / ".tether" / "tether-bridge.py"
sock = home / ".tether" / "tether.sock"
bridge_installed = bridge.is_file()
bridge_version = None
if bridge_installed:
    try:
        for line in bridge.read_text(encoding="utf-8", errors="replace").splitlines()[:5]:
            if line.startswith("# tether-bridge-version:"):
                bridge_version = line.split(":", 1)[1].strip()
                break
    except Exception:
        pass

sock_present = False
try:
    st = os.lstat(sock)
    sock_present = stat.S_ISSOCK(st.st_mode)
except Exception:
    pass

agy_events = ["SessionStart", "PreInvocation", "Stop"]
agy_missing = list(agy_events)
hooks_file = home / ".gemini" / "config" / "hooks.json"
if hooks_file.is_file():
    try:
        root = json.loads(hooks_file.read_text(encoding="utf-8"))
        entry = root.get("tether-sync") if isinstance(root, dict) else None
        if isinstance(entry, dict) and entry.get("enabled", True):
            agy_missing = []
            for ev in agy_events:
                arr = entry.get(ev)
                ok = isinstance(arr, list) and any(
                    isinstance(item, dict)
                    and "tether-bridge.py" in str(item.get("command", ""))
                    and f"--event {ev}" in str(item.get("command", ""))
                    for item in arr
                )
                if not ok:
                    agy_missing.append(ev)
    except Exception:
        pass

mcp_installed = False
mcp_file = home / ".gemini" / "config" / "mcp_config.json"
if mcp_file.is_file():
    try:
        mroot = json.loads(mcp_file.read_text(encoding="utf-8"))
        srv = mroot.get("mcpServers", {}).get("tether") if isinstance(mroot, dict) else None
        if isinstance(srv, dict):
            args = srv.get("args") or []
            mcp_installed = any("tether-bridge.py" in str(a) for a in args) and ("mcp" in args)
    except Exception:
        pass

codex_dir = home / ".codex"
codex_present = codex_dir.is_dir()
codex_hooks_installed = False
if codex_present:
    ch = codex_dir / "hooks.json"
    if ch.is_file():
        try:
            croot = json.loads(ch.read_text(encoding="utf-8"))
            hmap = croot.get("hooks") if isinstance(croot, dict) else None
            if isinstance(hmap, dict):
                needed = ["SessionStart", "UserPromptSubmit", "PermissionRequest", "PostToolUse", "Stop"]
                codex_hooks_installed = all(
                    isinstance(hmap.get(ev), list) and any(
                        isinstance(g, dict) and any(
                            isinstance(h, dict) and "tether-bridge.py" in str(h.get("command", ""))
                            for h in (g.get("hooks") or [])
                        )
                        for g in hmap.get(ev, [])
                    )
                    for ev in needed
                )
        except Exception:
            pass

print(json.dumps({
    "remote_home": str(home),
    "bridge_installed": bridge_installed,
    "bridge_version": bridge_version,
    "antigravity_hooks_installed": len(agy_missing) == 0,
    "antigravity_hooks_missing": agy_missing,
    "antigravity_mcp_installed": mcp_installed,
    "codex_present": codex_present,
    "codex_hooks_installed": codex_hooks_installed,
    "remote_socket_present": sock_present,
}, ensure_ascii=False))"##;

        let host_hex: String = host.as_bytes().iter().map(|b| format!("{b:02x}")).collect();
        let cmd = format!(
            "python3 -c '{}' $(python3 -c 'import sys; print(bytes.fromhex(sys.argv[1]).decode())' {})",
            INSPECT_PY.replace('\'', "'\"'\"'"),
            host_hex
        );

        let res = match self.run_ssh_checked(host, cmd, 8_000).await {
            Ok(o) => o,
            Err(err) => {
                return RemoteHostIntegrationStatus {
                    host: host.to_string(),
                    reachable: false,
                    remote_home: None,
                    bridge_installed: false,
                    bridge_version: None,
                    bridge_up_to_date: false,
                    antigravity_hooks_installed: false,
                    antigravity_hooks_missing: vec![
                        "SessionStart".to_string(),
                        "PreInvocation".to_string(),
                        "Stop".to_string(),
                    ],
                    antigravity_mcp_installed: false,
                    codex_present: false,
                    codex_hooks_installed: false,
                    remote_socket_present: false,
                    tunnel_state: t_state,
                    tunnel_reconnect_attempts: t_attempts,
                    tunnel_last_error: t_err,
                    error_message: Some(err),
                };
            }
        };

        if res.exit_code != 0 {
            let stderr = String::from_utf8_lossy(&res.stderr).trim().to_string();
            return RemoteHostIntegrationStatus {
                host: host.to_string(),
                reachable: false,
                remote_home: None,
                bridge_installed: false,
                bridge_version: None,
                bridge_up_to_date: false,
                antigravity_hooks_installed: false,
                antigravity_hooks_missing: vec![
                    "SessionStart".to_string(),
                    "PreInvocation".to_string(),
                    "Stop".to_string(),
                ],
                antigravity_mcp_installed: false,
                codex_present: false,
                codex_hooks_installed: false,
                remote_socket_present: false,
                tunnel_state: t_state,
                tunnel_reconnect_attempts: t_attempts,
                tunnel_last_error: t_err,
                error_message: Some(if stderr.is_empty() {
                    format!("SSH exit {}", res.exit_code)
                } else {
                    stderr
                }),
            };
        }

        let stdout = String::from_utf8_lossy(&res.stdout);
        let parsed: Value = match serde_json::from_str(stdout.trim()) {
            Ok(v) => v,
            Err(e) => {
                return RemoteHostIntegrationStatus {
                    host: host.to_string(),
                    reachable: true,
                    remote_home: None,
                    bridge_installed: false,
                    bridge_version: None,
                    bridge_up_to_date: false,
                    antigravity_hooks_installed: false,
                    antigravity_hooks_missing: vec![
                        "SessionStart".to_string(),
                        "PreInvocation".to_string(),
                        "Stop".to_string(),
                    ],
                    antigravity_mcp_installed: false,
                    codex_present: false,
                    codex_hooks_installed: false,
                    remote_socket_present: false,
                    tunnel_state: t_state,
                    tunnel_reconnect_attempts: t_attempts,
                    tunnel_last_error: t_err,
                    error_message: Some(format!("Malformed inspect JSON: {e}")),
                };
            }
        };

        let bridge_ver = parsed
            .get("bridge_version")
            .and_then(Value::as_str)
            .map(str::to_string);
        let bridge_installed = parsed
            .get("bridge_installed")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let bridge_up_to_date =
            bridge_installed && bridge_ver.as_deref() == Some(REMOTE_BRIDGE_VERSION);

        RemoteHostIntegrationStatus {
            host: host.to_string(),
            reachable: true,
            remote_home: parsed
                .get("remote_home")
                .and_then(Value::as_str)
                .map(str::to_string),
            bridge_installed,
            bridge_version: bridge_ver,
            bridge_up_to_date,
            antigravity_hooks_installed: parsed
                .get("antigravity_hooks_installed")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            antigravity_hooks_missing: parsed
                .get("antigravity_hooks_missing")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default(),
            antigravity_mcp_installed: parsed
                .get("antigravity_mcp_installed")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            codex_present: parsed
                .get("codex_present")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            codex_hooks_installed: parsed
                .get("codex_hooks_installed")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            remote_socket_present: parsed
                .get("remote_socket_present")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            tunnel_state: t_state,
            tunnel_reconnect_attempts: t_attempts,
            tunnel_last_error: t_err,
            error_message: None,
        }
    }

    pub async fn install_host(&self, host: &str) -> Result<RemoteHostInstallResult, String> {
        let script_hex: String = TETHER_REMOTE_BRIDGE_PY
            .as_bytes()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let host_hex: String = host.as_bytes().iter().map(|b| format!("{b:02x}")).collect();

        const INSTALL_PY: &str = r#"import datetime, json, os, pathlib, shlex, sys, uuid
host = bytes.fromhex(sys.argv[1]).decode("utf-8")
script_bytes = bytes.fromhex(sys.argv[2])
home = pathlib.Path.home()
tether_dir = home / ".tether"
tether_dir.mkdir(parents=True, exist_ok=True)
bridge = tether_dir / "tether-bridge.py"
bridge_str = str(bridge)

def atomic_write(path, data_bytes, mode=None):
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.parent / f".{path.name}.tmp.{uuid.uuid4().hex[:8]}"
    tmp.write_bytes(data_bytes)
    if mode is not None:
        os.chmod(tmp, mode)
    os.replace(tmp, path)

def backup_file(path, existing_bytes, backups):
    if existing_bytes:
        stamp = datetime.datetime.now(datetime.timezone.utc).strftime("%Y%m%dT%H%M%SZ")
        bk = pathlib.Path(f"{path}.bak.{stamp}")
        bk.write_bytes(existing_bytes)
        backups.append(str(bk))

backups = []
changed = False

existing_bridge = bridge.read_bytes() if bridge.is_file() else b""
if existing_bridge != script_bytes:
    atomic_write(bridge, script_bytes, mode=0o755)
    changed = True
else:
    try:
        os.chmod(bridge, 0o755)
    except Exception:
        pass

# 1. Antigravity ~/.gemini/config/hooks.json (non-destructive merge of "tether-sync")
agy_hooks_updated = False
hooks_path = home / ".gemini" / "config" / "hooks.json"
existing_hooks_bytes = hooks_path.read_bytes() if hooks_path.is_file() else b""
hooks_root = {}
if existing_hooks_bytes.strip():
    parsed = json.loads(existing_hooks_bytes.decode("utf-8"))
    if not isinstance(parsed, dict):
        raise RuntimeError("Remote hooks.json top-level must be a JSON object")
    hooks_root = parsed

quoted_bridge = shlex.quote(bridge_str)
quoted_host = shlex.quote(host)
desired_agy_hook = {"enabled": True}
for ev in ("SessionStart", "PreInvocation", "Stop"):
    desired_agy_hook[ev] = [{
        "type": "command",
        "command": f"python3 {quoted_bridge} hook --agent antigravity --event {ev} --ssh-host {quoted_host}",
        "timeout": 5,
    }]

if hooks_root.get("tether-sync") != desired_agy_hook or not hooks_path.is_file():
    backup_file(hooks_path, existing_hooks_bytes, backups)
    hooks_root["tether-sync"] = desired_agy_hook
    atomic_write(hooks_path, (json.dumps(hooks_root, indent=2, ensure_ascii=False) + "\n").encode("utf-8"))
    agy_hooks_updated = True
    changed = True

# 2. Antigravity ~/.gemini/config/mcp_config.json (non-destructive merge of mcpServers.tether)
agy_mcp_updated = False
mcp_path = home / ".gemini" / "config" / "mcp_config.json"
existing_mcp_bytes = mcp_path.read_bytes() if mcp_path.is_file() else b""
mcp_root = {}
if existing_mcp_bytes.strip():
    parsed = json.loads(existing_mcp_bytes.decode("utf-8"))
    if not isinstance(parsed, dict):
        raise RuntimeError("Remote mcp_config.json top-level must be a JSON object")
    mcp_root = parsed

servers = mcp_root.setdefault("mcpServers", {})
if not isinstance(servers, dict):
    raise RuntimeError("Remote mcpServers must be a JSON object")

desired_mcp = {
    "command": "python3",
    "args": [bridge_str, "mcp", "--ssh-host", host],
}
if servers.get("tether") != desired_mcp or not mcp_path.is_file():
    backup_file(mcp_path, existing_mcp_bytes, backups)
    servers["tether"] = desired_mcp
    atomic_write(mcp_path, (json.dumps(mcp_root, indent=2, ensure_ascii=False) + "\n").encode("utf-8"))
    agy_mcp_updated = True
    changed = True

# 3. Codex ~/.codex/hooks.json (if ~/.codex exists on remote host)
codex_hooks_updated = False
codex_dir = home / ".codex"
if codex_dir.is_dir():
    ch_path = codex_dir / "hooks.json"
    ex_ch_bytes = ch_path.read_bytes() if ch_path.is_file() else b""
    ch_root = {}
    if ex_ch_bytes.strip():
        parsed = json.loads(ex_ch_bytes.decode("utf-8"))
        if isinstance(parsed, dict):
            ch_root = parsed
    hmap = ch_root.setdefault("hooks", {})
    if isinstance(hmap, dict):
        specs = [
            ("SessionStart", None),
            ("UserPromptSubmit", None),
            ("PermissionRequest", "*"),
            ("PostToolUse", None),
            ("Stop", None),
        ]
        ch_changed = False
        for ev, matcher in specs:
            cmd_str = f"python3 {quoted_bridge} hook --agent codex --event {ev} --ssh-host {quoted_host}"
            desired_handler = {"type": "command", "command": cmd_str, "timeout": 5}
            groups = hmap.get(ev)
            if not isinstance(groups, list):
                groups = []
            # Remove any stale tether-bridge entries first
            cleaned_groups = []
            already_exact = False
            for g in groups:
                if not isinstance(g, dict):
                    continue
                gh = g.get("hooks")
                if not isinstance(gh, list):
                    cleaned_groups.append(g)
                    continue
                new_gh = []
                for item in gh:
                    c = str(item.get("command", "")) if isinstance(item, dict) else ""
                    if "tether-bridge.py" in c:
                        if item == desired_handler and g.get("matcher") == matcher:
                            already_exact = True
                            new_gh.append(item)
                        continue
                    new_gh.append(item)
                if new_gh:
                    ng = dict(g)
                    ng["hooks"] = new_gh
                    cleaned_groups.append(ng)
            if not already_exact:
                new_group = {"hooks": [desired_handler]}
                if matcher is not None:
                    new_group["matcher"] = matcher
                cleaned_groups.append(new_group)
                ch_changed = True
            hmap[ev] = cleaned_groups
        if ch_changed or not ch_path.is_file():
            backup_file(ch_path, ex_ch_bytes, backups)
            atomic_write(ch_path, (json.dumps(ch_root, indent=2, ensure_ascii=False) + "\n").encode("utf-8"))
            codex_hooks_updated = True
            changed = True

print(json.dumps({
    "host": host,
    "bridge_path": bridge_str,
    "changed": changed,
    "antigravity_hooks_updated": agy_hooks_updated,
    "antigravity_mcp_updated": agy_mcp_updated,
    "codex_hooks_updated": codex_hooks_updated,
    "backups": backups,
}, ensure_ascii=False))"#;

        let cmd = format!(
            "python3 -c '{}' {} {}",
            INSTALL_PY.replace('\'', "'\"'\"'"),
            host_hex,
            script_hex
        );

        let out = self.run_ssh_checked(host, cmd, 15_000).await?;
        if out.exit_code != 0 {
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(if stderr.is_empty() {
                format!("Remote bridge install failed on '{host}' (exit {})", out.exit_code)
            } else {
                stderr
            });
        }

        let stdout = String::from_utf8_lossy(&out.stdout);
        let parsed: Value = serde_json::from_str(stdout.trim())
            .map_err(|e| format!("Failed to parse remote install output: {e}"))?;

        Ok(RemoteHostInstallResult {
            host: host.to_string(),
            bridge_path: parsed
                .get("bridge_path")
                .and_then(Value::as_str)
                .unwrap_or("~/.tether/tether-bridge.py")
                .to_string(),
            changed: parsed
                .get("changed")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            antigravity_hooks_updated: parsed
                .get("antigravity_hooks_updated")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            antigravity_mcp_updated: parsed
                .get("antigravity_mcp_updated")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            codex_hooks_updated: parsed
                .get("codex_hooks_updated")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            backups: parsed
                .get("backups")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default(),
            error_message: None,
        })
    }
}

struct ManagedTunnelEntry {
    info: SshTunnelInfo,
    wake_notify: Arc<Notify>,
    stop_flag: Arc<std::sync::atomic::AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

/// Self-healing background supervisor for SSH reverse Unix-socket tunnels
/// (`remote:~/.tether/tether.sock -> local:tether.sock`).
///
/// Recovery properties:
/// - Cleans stale remote `~/.tether/tether.sock` before each `ssh -N -R` bind so
///   servers without `StreamLocalBindUnlink=yes` never get stuck after sleep/crash.
/// - `ExitOnForwardFailure=yes` + `ServerAliveInterval=15` + `ServerAliveCountMax=3`
///   detect dead/half-open connections after macOS sleep/wake or network switches.
/// - Exponential backoff (2s -> 4s -> 8s -> 15s -> 30s) with instant wake-up via
///   `nudge_host(host)` whenever polling sees the host is reachable again.
/// - Cleanly kills all child `ssh` processes on `stop_all()` / `Drop`.
pub struct SshTunnelManager {
    local_socket_path: String,
    entries: Arc<Mutex<HashMap<String, ManagedTunnelEntry>>>,
    on_state_change: Arc<Mutex<Option<Arc<dyn Fn() + Send + Sync>>>>,
}

impl SshTunnelManager {
    pub fn new(local_socket_path: impl Into<String>) -> Arc<Self> {
        Arc::new(Self {
            local_socket_path: local_socket_path.into(),
            entries: Arc::new(Mutex::new(HashMap::new())),
            on_state_change: Arc::new(Mutex::new(None)),
        })
    }

    pub fn set_on_state_change(&self, cb: Arc<dyn Fn() + Send + Sync>) {
        *self.on_state_change.lock().unwrap() = Some(cb);
    }

    fn emit_change(&self) {
        if let Some(cb) = self.on_state_change.lock().unwrap().as_ref().cloned() {
            cb();
        }
    }

    pub fn list_tunnel_infos(&self) -> Vec<SshTunnelInfo> {
        let guard = self.entries.lock().unwrap();
        let mut out: Vec<SshTunnelInfo> = guard.values().map(|e| e.info.clone()).collect();
        out.sort_by(|a, b| a.host.cmp(&b.host));
        out
    }

    pub fn get_tunnel_info(&self, host: &str) -> Option<SshTunnelInfo> {
        self.entries
            .lock()
            .unwrap()
            .get(host)
            .map(|e| e.info.clone())
    }

    /// Ensure a self-healing reverse tunnel supervisor is running for `host`.
    pub fn ensure_tunnel(self: &Arc<Self>, host: &str) {
        let clean = host.trim();
        if clean.is_empty() {
            return;
        }
        if std::env::var("TETHER_E2E_ISOLATED")
            .ok()
            .is_some_and(|v| v.trim() == "1")
        {
            return;
        }

        let mut guard = self.entries.lock().unwrap();
        if let Some(existing) = guard.get(clean) {
            if !existing.stop_flag.load(std::sync::atomic::Ordering::Relaxed)
                && existing
                    .handle
                    .as_ref()
                    .is_some_and(|h| !h.is_finished())
            {
                return;
            }
        }

        let wake_notify = Arc::new(Notify::new());
        let stop_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let info = SshTunnelInfo {
            host: clean.to_string(),
            state: SshTunnelState::Connecting,
            reconnect_attempts: 0,
            connected_since: None,
            last_error: None,
        };

        let mgr = Arc::clone(self);
        let host_owned = clean.to_string();
        let local_sock = self.local_socket_path.clone();
        let wake_clone = Arc::clone(&wake_notify);
        let stop_clone = Arc::clone(&stop_flag);

        let handle = tokio::spawn(async move {
            Self::supervisor_loop(mgr, host_owned, local_sock, wake_clone, stop_clone).await;
        });

        guard.insert(
            clean.to_string(),
            ManagedTunnelEntry {
                info,
                wake_notify,
                stop_flag,
                handle: Some(handle),
            },
        );
    }

    /// Immediately wake a reconnecting tunnel to retry right away (e.g. after sleep/wake
    /// or when polling confirms the SSH host is reachable again).
    pub fn nudge_host(&self, host: &str) {
        let clean = host.trim();
        let guard = self.entries.lock().unwrap();
        if let Some(entry) = guard.get(clean) {
            if matches!(
                entry.info.state,
                SshTunnelState::Reconnecting | SshTunnelState::Disconnected
            ) {
                entry.wake_notify.notify_one();
            }
        }
    }

    /// Force-restart a host's tunnel immediately (used by UI "Reconnect Tunnel" button).
    pub fn restart_host(self: &Arc<Self>, host: &str) {
        self.stop_host(host);
        self.ensure_tunnel(host);
    }

    pub fn stop_host(&self, host: &str) {
        let clean = host.trim();
        let mut guard = self.entries.lock().unwrap();
        if let Some(mut entry) = guard.remove(clean) {
            entry
                .stop_flag
                .store(true, std::sync::atomic::Ordering::Relaxed);
            entry.wake_notify.notify_one();
            if let Some(h) = entry.handle.take() {
                h.abort();
            }
        }
    }

    pub fn stop_all(&self) {
        let mut guard = self.entries.lock().unwrap();
        for (_, mut entry) in guard.drain() {
            entry
                .stop_flag
                .store(true, std::sync::atomic::Ordering::Relaxed);
            entry.wake_notify.notify_one();
            if let Some(h) = entry.handle.take() {
                h.abort();
            }
        }
    }

    fn update_info<F>(&self, host: &str, f: F)
    where
        F: FnOnce(&mut SshTunnelInfo),
    {
        let changed = {
            let mut guard = self.entries.lock().unwrap();
            if let Some(entry) = guard.get_mut(host) {
                let before = entry.info.clone();
                f(&mut entry.info);
                entry.info != before
            } else {
                false
            }
        };
        if changed {
            self.emit_change();
        }
    }

    async fn supervisor_loop(
        mgr: Arc<Self>,
        host: String,
        local_sock: String,
        wake_notify: Arc<Notify>,
        stop_flag: Arc<std::sync::atomic::AtomicBool>,
    ) {
        let mut backoff_secs: u64 = 2;
        let mut attempts: u32 = 0;

        loop {
            if stop_flag.load(std::sync::atomic::Ordering::Relaxed) {
                break;
            }

            mgr.update_info(&host, |info| {
                info.state = if attempts == 0 {
                    SshTunnelState::Connecting
                } else {
                    SshTunnelState::Reconnecting
                };
                info.reconnect_attempts = attempts;
            });

            // Step 1: Resolve remote $HOME and remove any stale `~/.tether/tether.sock`
            // so `ssh -R` binds reliably even without sshd StreamLocalBindUnlink=yes.
            let ssh_bin = ssh_executable_path();
            let mut prep_cmd = Command::new(&ssh_bin);
            prep_cmd.args([
                "-o",
                "BatchMode=yes",
                "-o",
                "ConnectTimeout=5",
            ]);
            #[cfg(not(windows))]
            prep_cmd.args(["-o", "ControlMaster=no"]);
            prep_cmd.args([
                &host,
                "mkdir -p ~/.tether && rm -f ~/.tether/tether.sock && printf '%s' \"$HOME\"",
            ]);
            #[cfg(windows)]
            prep_cmd.creation_flags(0x0800_0000);
            let prep = prep_cmd.output().await;

            let remote_home = match prep {
                Ok(out) if out.status.success() => {
                    let h = String::from_utf8_lossy(&out.stdout).trim().to_string();
                    if h.is_empty() {
                        Err("Remote $HOME was empty".to_string())
                    } else {
                        Ok(h)
                    }
                }
                Ok(out) => {
                    let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                    Err(if err.is_empty() {
                        format!("SSH prep failed (exit {:?})", out.status.code())
                    } else {
                        err
                    })
                }
                Err(e) => Err(format!("Failed to launch ssh: {e}")),
            };

            let remote_home = match remote_home {
                Ok(h) => h,
                Err(err_msg) => {
                    attempts = attempts.saturating_add(1);
                    mgr.update_info(&host, |info| {
                        info.state = SshTunnelState::Reconnecting;
                        info.reconnect_attempts = attempts;
                        info.connected_since = None;
                        info.last_error = Some(err_msg);
                    });
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_secs(backoff_secs)) => {}
                        _ = wake_notify.notified() => {}
                    }
                    backoff_secs = (backoff_secs * 2).min(30);
                    continue;
                }
            };

            if stop_flag.load(std::sync::atomic::Ordering::Relaxed) {
                break;
            }

            let remote_sock = format!("{remote_home}/.tether/tether.sock");
            let forward_spec = format!("{remote_sock}:{local_sock}");

            // Step 2: Spawn dedicated reverse-forward SSH process with kill_on_drop(true)
            let mut tunnel_cmd = Command::new(&ssh_bin);
            tunnel_cmd.args([
                "-N",
                "-T",
                "-o",
                "BatchMode=yes",
                "-o",
                "ExitOnForwardFailure=yes",
                "-o",
                "ServerAliveInterval=15",
                "-o",
                "ServerAliveCountMax=3",
                "-o",
                "ConnectTimeout=6",
            ]);
            #[cfg(not(windows))]
            tunnel_cmd.args(["-o", "ControlMaster=no"]);
            tunnel_cmd
                .args(["-R", &forward_spec, &host])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::piped())
                .kill_on_drop(true);
            #[cfg(windows)]
            tunnel_cmd.creation_flags(0x0800_0000);
            let spawn_res = tunnel_cmd.spawn();

            let mut child = match spawn_res {
                Ok(c) => c,
                Err(e) => {
                    attempts = attempts.saturating_add(1);
                    mgr.update_info(&host, |info| {
                        info.state = SshTunnelState::Reconnecting;
                        info.reconnect_attempts = attempts;
                        info.connected_since = None;
                        info.last_error = Some(format!("SSH tunnel spawn failed: {e}"));
                    });
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_secs(backoff_secs)) => {}
                        _ = wake_notify.notified() => {}
                    }
                    backoff_secs = (backoff_secs * 2).min(30);
                    continue;
                }
            };

            // Wait up to 1.5s to confirm ExitOnForwardFailure did not immediately reject the bind
            let started_at = tokio::time::Instant::now();
            let mut exited_early: Option<String> = None;
            tokio::select! {
                status = child.wait() => {
                    exited_early = Some(match status {
                        Ok(s) => format!("SSH tunnel exited early ({s})"),
                        Err(e) => format!("SSH tunnel wait error: {e}"),
                    });
                }
                _ = tokio::time::sleep(Duration::from_millis(1500)) => {
                    // Alive past startup window -> tunnel is connected!
                    attempts = 0;
                    backoff_secs = 2;
                    mgr.update_info(&host, |info| {
                        info.state = SshTunnelState::Connected;
                        info.reconnect_attempts = 0;
                        info.connected_since = Some(TetherTime::now());
                        info.last_error = None;
                    });
                }
                _ = wake_notify.notified() => {
                    if stop_flag.load(std::sync::atomic::Ordering::Relaxed) {
                        let _ = child.kill().await;
                        break;
                    }
                }
            }

            if let Some(err_msg) = exited_early {
                attempts = attempts.saturating_add(1);
                mgr.update_info(&host, |info| {
                    info.state = SshTunnelState::Reconnecting;
                    info.reconnect_attempts = attempts;
                    info.connected_since = None;
                    info.last_error = Some(err_msg);
                });
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(backoff_secs)) => {}
                    _ = wake_notify.notified() => {}
                }
                backoff_secs = (backoff_secs * 2).min(30);
                continue;
            }

            // Wait until the tunnel drops OR stop is requested
            let exit_err = loop {
                tokio::select! {
                    status = child.wait() => {
                        let msg = match status {
                            Ok(s) => format!("SSH tunnel disconnected ({s})"),
                            Err(e) => format!("SSH tunnel error: {e}"),
                        };
                        break msg;
                    }
                    _ = wake_notify.notified() => {
                        if stop_flag.load(std::sync::atomic::Ordering::Relaxed) {
                            let _ = child.kill().await;
                            return;
                        }
                    }
                }
            };

            if stop_flag.load(std::sync::atomic::Ordering::Relaxed) {
                break;
            }

            // If tunnel stayed connected for > 30s, reset backoff for quick recovery after wake/blip
            if started_at.elapsed() > Duration::from_secs(30) {
                backoff_secs = 2;
            }
            attempts = attempts.saturating_add(1);
            mgr.update_info(&host, |info| {
                info.state = SshTunnelState::Reconnecting;
                info.reconnect_attempts = attempts;
                info.connected_since = None;
                info.last_error = Some(exit_err);
            });

            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(backoff_secs)) => {}
                _ = wake_notify.notified() => {}
            }
            backoff_secs = (backoff_secs * 2).min(30);
        }
    }
}

impl Drop for SshTunnelManager {
    fn drop(&mut self) {
        self.stop_all();
    }
}
