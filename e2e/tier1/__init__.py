from __future__ import annotations

import json
import os
import re
import sqlite3
import subprocess
import threading
import time
import urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Any, Callable, Optional, TypeVar

from helpers import (
    AxProbe,
    IpcClient,
    IsolatedTetherEnv,
    McpStdioClient,
    MockAntigravityServer,
    MockCodexEnv,
)

__all__ = [
    "IsolatedTetherEnv",
    "LocalHttpServer",
    "McpStdioClient",
    "MockAntigravityServer",
    "MockCodexEnv",
    "ax_trusted_probe",
    "extract_all_texts",
    "find_project",
    "find_rule",
    "find_session",
    "find_task",
    "find_wild_session",
    "get_session_urls",
    "legacy_repo_regex",
    "poll_until",
    "press_key_code",
    "read_sqlite_readonly",
    "require_project",
    "require_session",
    "require_task",
    "require_wild_session",
    "seed_bound_session",
    "seed_project",
    "seed_task",
]

T = TypeVar("T")


def poll_until(
    predicate: Callable[[], T],
    *,
    timeout: float = 6.0,
    interval: float = 0.05,
    description: str = "condition",
) -> T:
    """Poll `predicate` until it returns a truthy value or raise AssertionError."""
    deadline = time.monotonic() + float(timeout)
    last_exc: Optional[BaseException] = None
    last_val: Any = None
    while time.monotonic() < deadline:
        try:
            val = predicate()
            last_val = val
            if val:
                return val
            last_exc = None
        except Exception as exc:  # noqa: BLE001
            last_exc = exc
        time.sleep(interval)
    detail = f" (last_exc={last_exc!r}, last_val={last_val!r})" if (last_exc or last_val is not None) else ""
    raise AssertionError(f"Timed out after {timeout:.1f}s waiting for {description}{detail}")


def find_project(
    snapshot: dict[str, Any],
    *,
    name: Optional[str] = None,
    project_id: Optional[str] = None,
) -> Optional[dict[str, Any]]:
    for proj in snapshot.get("projects", []):
        if project_id is not None and proj.get("id") == project_id:
            return proj
        if name is not None and proj.get("name") == name:
            return proj
    return None


def require_project(
    snapshot: dict[str, Any],
    *,
    name: Optional[str] = None,
    project_id: Optional[str] = None,
) -> dict[str, Any]:
    proj = find_project(snapshot, name=name, project_id=project_id)
    if proj is None:
        raise AssertionError(
            f"Project not found (name={name!r}, project_id={project_id!r}); "
            f"projects={snapshot.get('projects', [])!r}"
        )
    return proj


def find_task(
    snapshot: dict[str, Any],
    *,
    title: Optional[str] = None,
    task_id: Optional[str] = None,
) -> Optional[dict[str, Any]]:
    for task in snapshot.get("tasks", []):
        if task_id is not None and task.get("id") == task_id:
            return task
        if title is not None and task.get("title") == title:
            return task
    return None


def require_task(
    snapshot: dict[str, Any],
    *,
    title: Optional[str] = None,
    task_id: Optional[str] = None,
) -> dict[str, Any]:
    task = find_task(snapshot, title=title, task_id=task_id)
    if task is None:
        raise AssertionError(
            f"Task not found (title={title!r}, task_id={task_id!r}); "
            f"tasks={snapshot.get('tasks', [])!r}"
        )
    return task


def find_session(
    snapshot: dict[str, Any],
    *,
    external_session_id: Optional[str] = None,
    session_id: Optional[str] = None,
    bound_only: bool = False,
) -> Optional[dict[str, Any]]:
    for sess in snapshot.get("sessions", []):
        if bound_only and sess.get("task_id") is None:
            continue
        if session_id is not None and sess.get("id") == session_id:
            return sess
        if external_session_id is not None and sess.get("external_session_id") == external_session_id:
            return sess
    return None


def require_session(
    snapshot: dict[str, Any],
    *,
    external_session_id: Optional[str] = None,
    session_id: Optional[str] = None,
    bound_only: bool = False,
) -> dict[str, Any]:
    sess = find_session(
        snapshot,
        external_session_id=external_session_id,
        session_id=session_id,
        bound_only=bound_only,
    )
    if sess is None:
        raise AssertionError(
            f"Session not found (external_session_id={external_session_id!r}, session_id={session_id!r}, bound_only={bound_only!r}); "
            f"sessions={snapshot.get('sessions', [])!r}"
        )
    return sess


def find_rule(
    snapshot: dict[str, Any],
    *,
    scope: Optional[str] = None,
    scope_id: Optional[str] = None,
    trigger_event: Optional[str] = None,
) -> Optional[dict[str, Any]]:
    for rule in snapshot.get("rules", []):
        if scope is not None and rule.get("scope") != scope:
            continue
        if scope_id is not None and rule.get("scope_id") != scope_id:
            continue
        if trigger_event is not None and rule.get("trigger_event") != trigger_event:
            continue
        return rule
    return None


def seed_project(
    ipc: IpcClient,
    name: str,
    *,
    pinned: bool = False,
    post_actions: Optional[dict[str, Any]] = None,
    color_or_icon: str = "folder",
) -> dict[str, Any]:
    existing = find_project(ipc.get_snapshot(), name=name)
    if existing is not None:
        return existing
    params: dict[str, Any] = {
        "name": name,
        "pinned": pinned,
        "color_or_icon": color_or_icon,
    }
    if post_actions is not None:
        params["post_actions"] = post_actions
    resp = ipc.call("create_project", params, raise_on_error=True)
    return dict(resp["result"])


def seed_task(
    ipc: IpcClient,
    title: str,
    *,
    project_name: Optional[str] = None,
    project_id: Optional[str] = None,
    priority: str = "p2",
    description: str = "",
    tags: Optional[list[str]] = None,
    post_actions: Optional[dict[str, Any]] = None,
    reuse_existing: bool = True,
) -> dict[str, Any]:
    resolved_project_id = project_id
    if resolved_project_id is None and project_name is not None:
        resolved_project_id = seed_project(ipc, project_name)["id"]

    if reuse_existing:
        snap = ipc.get_snapshot()
        for task in snap.get("tasks", []):
            if task.get("title") != title:
                continue
            if resolved_project_id is None and task.get("project_id") is None:
                return task
            if resolved_project_id is not None and task.get("project_id") == resolved_project_id:
                return task

    params: dict[str, Any] = {
        "title": title,
        "priority": priority,
        "description": description,
    }
    if resolved_project_id is not None:
        params["project_id"] = resolved_project_id
    if tags is not None:
        params["tags"] = tags
    if post_actions is not None:
        params["post_actions"] = post_actions
    resp = ipc.call("create_todo", params, raise_on_error=True)
    return dict(resp["result"])


def seed_bound_session(
    ipc: IpcClient,
    task_title: str,
    external_session_id: str,
    agent_type: str,
    *,
    project_name: Optional[str] = None,
    project_id: Optional[str] = None,
    workspace_path: Optional[str] = None,
    ssh_host: Optional[str] = None,
    environment_mode: Optional[str] = None,
    label: Optional[str] = None,
) -> dict[str, Any]:
    task = seed_task(ipc, task_title, project_name=project_name, project_id=project_id)
    return ipc.mcp_bind_session(
        task["id"],
        external_session_id,
        agent_type,
        workspace_path=workspace_path,
        ssh_host=ssh_host,
        environment_mode=environment_mode,
        label=label,
        project_name=project_name,
    )


def find_wild_session(
    snapshot: dict[str, Any],
    *,
    external_session_id: Optional[str] = None,
    title: Optional[str] = None,
) -> Optional[dict[str, Any]]:
    for ws in snapshot.get("wild_sessions", []):
        if external_session_id is not None and ws.get("external_session_id") == external_session_id:
            return ws
        if title is not None and ws.get("title") == title:
            return ws
    return None


def require_wild_session(
    snapshot: dict[str, Any],
    *,
    external_session_id: Optional[str] = None,
    title: Optional[str] = None,
) -> dict[str, Any]:
    ws = find_wild_session(snapshot, external_session_id=external_session_id, title=title)
    if ws is None:
        raise AssertionError(
            f"Wild session not found (external_session_id={external_session_id!r}, title={title!r}); "
            f"wild_sessions={snapshot.get('wild_sessions', [])!r}"
        )
    return ws


def get_session_urls(session: dict[str, Any]) -> list[str]:
    urls = session.get("extracted_urls")
    if isinstance(urls, list):
        return [str(u) for u in urls]
    return []


def ax_trusted_probe(env: IsolatedTetherEnv) -> AxProbe:
    """Return an AxProbe bound to `env.app_process` after asserting Accessibility trust."""
    probe = env.ax_probe()
    trust = probe.check_trusted(strict=True)
    if not trust.get("trusted"):
        raise AssertionError(f"Accessibility permission is not granted for E2E UI probe: {trust!r}")
    return probe


def extract_all_texts(items: list[dict[str, Any]]) -> list[str]:
    """Flatten title/value/description strings from AxProbe.dump_texts()."""
    out: list[str] = []
    for item in items:
        for key in ("title", "value", "description", "text"):
            val = item.get(key)
            if isinstance(val, str) and val.strip():
                out.append(val.strip())
    return out


def read_sqlite_readonly(db_path: Path) -> sqlite3.Connection:
    """Open an isolated SQLite DB strictly in read-only URI mode."""
    quoted = urllib.parse.quote(str(db_path))
    return sqlite3.connect(f"file:{quoted}?mode=ro", uri=True, timeout=5.0)


def press_key_code(key_code: int, modifiers: Optional[list[str]] = None) -> None:
    """Send a synthetic keystroke via System Events AppleScript."""
    no_activate = os.environ.get("TETHER_TEST_NO_ACTIVATE", "").strip().lower()
    if no_activate in ("1", "true", "yes"):
        raise AssertionError(
            f"press_key_code({key_code}) is disabled when TETHER_TEST_NO_ACTIVATE=1; use AXUIElement actions instead"
        )
    if modifiers:
        using_clause = " using {" + ", ".join(f"{m} down" for m in modifiers) + "}"
    else:
        using_clause = ""
    script = f'tell application "System Events" to key code {int(key_code)}{using_clause}'
    proc = subprocess.run(
        ["osascript", "-e", script],
        capture_output=True,
        text=True,
        timeout=5.0,
        check=False,
    )
    if proc.returncode != 0:
        raise RuntimeError(f"osascript key code {key_code} failed: {proc.stderr.strip()}")


def legacy_repo_regex() -> re.Pattern[str]:
    """Construct clean-room regex dynamically without embedding literal forbidden repo path."""
    legacy_dir = "".join(["Tet", "her"])
    base = "/".join(["", "Users", "dev", "repos", legacy_dir])
    return re.compile(re.escape(base) + r"(?!-new)(?:/|\x00|\s|$)")


class LocalHttpServer:
    """Ephemeral 127.0.0.1 HTTP server for F13-F15 local URL handoff verification."""

    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._server: Optional[ThreadingHTTPServer] = None
        self._thread: Optional[threading.Thread] = None
        self.port: int = 0
        self.requests: list[dict[str, Any]] = []

    def __enter__(self) -> LocalHttpServer:
        return self.start()

    def __exit__(self, exc_type: Any, exc: Any, tb: Any) -> None:
        self.stop()

    def start(self) -> LocalHttpServer:
        parent = self

        class _Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, format: str, *args: Any) -> None:  # noqa: A002
                return

            def do_GET(self) -> None:  # noqa: N802
                with parent._lock:
                    parent.requests.append(
                        {
                            "method": "GET",
                            "path": self.path,
                            "headers": {k.lower(): v for k, v in self.headers.items()},
                            "timestamp": time.monotonic(),
                        }
                    )
                body = json.dumps({"ok": True, "path": self.path}).encode("utf-8")
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

        self._server = ThreadingHTTPServer(("127.0.0.1", 0), _Handler)
        self.port = int(self._server.server_address[1])
        self._thread = threading.Thread(target=self._server.serve_forever, daemon=True)
        self._thread.start()
        return self

    def stop(self) -> None:
        if self._server is not None:
            self._server.shutdown()
            self._server.server_close()
            self._server = None
        if self._thread is not None:
            self._thread.join(timeout=2.0)
            self._thread = None

    def url(self, path: str = "/") -> str:
        norm = path if path.startswith("/") else f"/{path}"
        return f"http://127.0.0.1:{self.port}{norm}"

    def hits(self, path_prefix: Optional[str] = None) -> list[dict[str, Any]]:
        with self._lock:
            if path_prefix is None:
                return list(self.requests)
            return [r for r in self.requests if str(r.get("path", "")).startswith(path_prefix)]

    def clear(self) -> None:
        with self._lock:
            self.requests.clear()
