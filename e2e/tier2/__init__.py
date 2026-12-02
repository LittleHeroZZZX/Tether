from __future__ import annotations

import os
import re
import sqlite3
import subprocess
import sys
import threading
import time
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Any, Callable, Optional, TypeVar

E2E_DIR = Path(__file__).resolve().parents[1]
if str(E2E_DIR) not in sys.path:
    sys.path.insert(0, str(E2E_DIR))

from helpers import (  # noqa: E402
    AxProbe,
    BinaryPaths,
    CommandResult,
    THIRD_PARTY_HOOKS_FIXTURE,
    IpcClient,
    IpcError,
    IsolatedTetherEnv,
    McpError,
    McpStdioClient,
    MockAntigravityServer,
    MockCodexEnv,
    discover_binaries,
    ensure_ax_probe,
    make_short_socket_path,
)

T = TypeVar("T")

# Construct clean-room forbidden path prefix dynamically without embedding literal string.
_FORBIDDEN_PATH_PARTS = ("/", "Users", "/", "dev", "/", "repos", "/", "Tether")
FORBIDDEN_LEGACY_PREFIX = "".join(_FORBIDDEN_PATH_PARTS)
FORBIDDEN_LEGACY_RE = re.compile(
    re.escape(FORBIDDEN_LEGACY_PREFIX) + r"(?!-new\b)(?:[/\x00\"'\s]|$)"
)


def poll_until(
    predicate: Callable[[], Optional[T]],
    timeout: float = 5.0,
    interval: float = 0.05,
    description: str = "condition",
) -> T:
    """Poll predicate until it returns a truthy/non-None value or raise AssertionError."""
    deadline = time.monotonic() + float(timeout)
    last_exc: Optional[BaseException] = None
    while time.monotonic() < deadline:
        try:
            result = predicate()
            if result:
                return result
        except BaseException as exc:  # noqa: BLE001
            last_exc = exc
        time.sleep(interval)
    if last_exc is not None:
        raise AssertionError(
            f"Timed out after {timeout:.1f}s waiting for {description}; last error: {last_exc}"
        ) from last_exc
    raise AssertionError(f"Timed out after {timeout:.1f}s waiting for {description}")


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


def find_session(
    snapshot: dict[str, Any],
    *,
    external_session_id: Optional[str] = None,
    session_id: Optional[str] = None,
    task_id: Optional[str] = None,
) -> Optional[dict[str, Any]]:
    for sess in snapshot.get("sessions", []):
        if session_id is not None and sess.get("id") != session_id:
            continue
        if external_session_id is not None and sess.get("external_session_id") != external_session_id:
            continue
        if task_id is not None and sess.get("task_id") != task_id:
            continue
        return sess
    return None


def find_sessions_for_task(snapshot: dict[str, Any], task_id: str) -> list[dict[str, Any]]:
    return [s for s in snapshot.get("sessions", []) if s.get("task_id") == task_id]


def find_wild_session(
    snapshot: dict[str, Any],
    *,
    external_session_id: str,
) -> Optional[dict[str, Any]]:
    for wild in snapshot.get("wild_sessions", []):
        if wild.get("external_session_id") == external_session_id:
            return wild
    return None


def find_rule(
    snapshot: dict[str, Any],
    *,
    scope: Optional[str] = None,
    trigger_event: Optional[str] = None,
    scope_id: Optional[str] = None,
) -> Optional[dict[str, Any]]:
    for rule in snapshot.get("rules", []):
        if scope is not None and rule.get("scope") != scope:
            continue
        if trigger_event is not None and rule.get("trigger_event") != trigger_event:
            continue
        if scope_id is not None and rule.get("scope_id") != scope_id:
            continue
        return rule
    return None


def seed_project(
    ipc: IpcClient,
    name: str,
    *,
    pinned: bool = False,
    color_or_icon: str = "folder",
    post_actions: Optional[dict[str, Any]] = None,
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
    result = resp.get("result")
    assert isinstance(result, dict), f"Unexpected create_project result: {resp}"
    return result


def seed_task(
    ipc: IpcClient,
    title: str,
    *,
    project_name: Optional[str] = None,
    project_id: Optional[str] = None,
    description: str = "",
    priority: str = "p2",
    tags: Optional[list[str]] = None,
    post_actions: Optional[dict[str, Any]] = None,
) -> dict[str, Any]:
    resolved_project_id = project_id
    if resolved_project_id is None and project_name is not None and project_name.strip():
        resolved_project_id = seed_project(ipc, project_name)["id"]
    snap = ipc.get_snapshot()
    for task in snap.get("tasks", []):
        if task.get("title") == title and (
            resolved_project_id is None or task.get("project_id") == resolved_project_id
        ):
            return task
    params: dict[str, Any] = {
        "title": title,
        "description": description,
        "priority": priority,
    }
    if resolved_project_id is not None:
        params["project_id"] = resolved_project_id
    if tags is not None:
        params["tags"] = tags
    if post_actions is not None:
        params["post_actions"] = post_actions
    resp = ipc.call("create_todo", params, raise_on_error=True)
    result = resp.get("result")
    assert isinstance(result, dict), f"Unexpected create_todo result: {resp}"
    return result


def read_sqlite_ro(db_path: Path, query: str, params: tuple[Any, ...] = ()) -> list[tuple[Any, ...]]:
    conn = sqlite3.connect(f"file:{db_path}?mode=ro", uri=True, timeout=5.0)
    try:
        cur = conn.execute(query, params)
        return cur.fetchall()
    finally:
        conn.close()


def has_forbidden_legacy_reference(text: str) -> bool:
    return bool(FORBIDDEN_LEGACY_RE.search(text))


class LocalHttpServer:
    """Ephemeral 127.0.0.1 HTTP server for deterministic URL handoff verification."""

    def __init__(self, status_code: int = 200, body: str = "ok") -> None:
        self.status_code = status_code
        self.body = body.encode("utf-8")
        self._lock = threading.Lock()
        self.requests: list[dict[str, Any]] = []
        self._server: Optional[ThreadingHTTPServer] = None
        self._thread: Optional[threading.Thread] = None
        self.port: int = 0

    def __enter__(self) -> LocalHttpServer:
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
                        }
                    )
                self.send_response(parent.status_code)
                self.send_header("Content-Type", "text/plain; charset=utf-8")
                self.send_header("Content-Length", str(len(parent.body)))
                self.end_headers()
                self.wfile.write(parent.body)

        self._server = ThreadingHTTPServer(("127.0.0.1", 0), _Handler)
        self.port = int(self._server.server_address[1])
        self._thread = threading.Thread(target=self._server.serve_forever, daemon=True)
        self._thread.start()
        return self

    def __exit__(self, exc_type: Any, exc: Any, tb: Any) -> None:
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

    def hit_count(self, path: Optional[str] = None) -> int:
        with self._lock:
            if path is None:
                return len(self.requests)
            return sum(1 for r in self.requests if r["path"] == path)


class StandaloneDaemon:
    """Context manager running `tether daemon` directly inside an IsolatedTetherEnv."""

    def __init__(
        self,
        env: IsolatedTetherEnv,
        *,
        socket_path: Optional[Path] = None,
        db_path: Optional[Path] = None,
        timeout: float = 8.0,
    ) -> None:
        self.env = env
        self.socket_path = socket_path or env.socket_path
        self.db_path = db_path or env.db_path
        self.timeout = float(timeout)
        self.proc: Optional[subprocess.Popen[bytes]] = None

    def __enter__(self) -> StandaloneDaemon:
        bins = self.env.require_binaries(need_app=False, need_cli=True)
        assert bins.cli_path is not None
        self.socket_path.unlink(missing_ok=True)
        self.db_path.parent.mkdir(parents=True, exist_ok=True)
        self.proc = subprocess.Popen(
            [
                str(bins.cli_path),
                "daemon",
                "--socket",
                str(self.socket_path),
                "--db",
                str(self.db_path),
            ],
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            env=self.env.env(),
            cwd=str(self.env.home_dir),
        )
        client = IpcClient(self.socket_path, timeout=0.5)
        deadline = time.monotonic() + self.timeout
        last_err: Optional[Exception] = None
        while time.monotonic() < deadline:
            rc = self.proc.poll()
            if rc is not None:
                _, stderr_b = self.proc.communicate(timeout=1.0)
                raise RuntimeError(
                    f"tether daemon exited early with rc={rc}: {stderr_b.decode('utf-8', errors='replace')}"
                )
            if self.socket_path.exists():
                try:
                    client.ping(check=True)
                    return self
                except (IpcError, OSError) as exc:
                    last_err = exc
            time.sleep(0.05)
        raise TimeoutError(f"Timed out waiting for tether daemon IPC ({last_err})")

    def __exit__(self, exc_type: Any, exc: Any, tb: Any) -> None:
        if self.proc is not None:
            if self.proc.poll() is None:
                self.proc.terminate()
                try:
                    self.proc.wait(timeout=3.0)
                except subprocess.TimeoutExpired:
                    self.proc.kill()
                    self.proc.wait(timeout=2.0)
            for stream in (self.proc.stdout, self.proc.stderr):
                if stream is not None:
                    try:
                        stream.close()
                    except OSError:
                        pass
            self.proc = None
        self.socket_path.unlink(missing_ok=True)


class Tier2TestCase(unittest.TestCase):
    """Shared base helpers for Tier 2 boundary and error-injection E2E tests."""

    def assert_ax_trusted(self, probe: AxProbe) -> None:
        res = probe.check_trusted(strict=True)
        self.assertTrue(res.get("trusted"), f"AXIsProcessTrusted must be true: {res}")

    def wait_main_window(self, probe: AxProbe, timeout: float = 10.0) -> dict[str, Any]:
        self.assert_ax_trusted(probe)
        info = probe.wait_window(timeout=timeout, check=True)
        self.assertTrue(info.get("found"), f"Main window did not appear: {info}")
        return info

    def dump_all_text_values(
        self,
        probe: AxProbe,
        *,
        window_title: Optional[str] = None,
        include_menubar: bool = False,
    ) -> list[str]:
        items = probe.dump_texts(window_title=window_title, include_menubar=include_menubar)
        values: list[str] = []
        for item in items:
            if item.get("role") == "AXSplitter":
                continue
            for key in ("title", "value", "description"):
                val = item.get(key)
                if isinstance(val, str) and val.strip():
                    values.append(val.strip())
        return values

    def send_keystroke(self, key_code: int, modifiers: Optional[list[str]] = None) -> None:
        no_activate = os.environ.get("TETHER_TEST_NO_ACTIVATE", "").strip().lower()
        if no_activate in ("1", "true", "yes"):
            raise AssertionError(
                f"send_keystroke({key_code}) is disabled when TETHER_TEST_NO_ACTIVATE=1; use AXUIElement actions instead"
            )
        if modifiers:
            mod_str = " using {" + ", ".join(f"{m} down" for m in modifiers) + "}"
        else:
            mod_str = ""
        script = f'tell application "System Events" to key code {int(key_code)}{mod_str}'
        proc = subprocess.run(
            ["osascript", "-e", script],
            capture_output=True,
            text=True,
            timeout=5.0,
            check=False,
        )
        if proc.returncode != 0:
            raise AssertionError(f"osascript key code {key_code} failed: {proc.stderr}")

    def resize_front_window(self, app_pid: int, width: int, height: int) -> None:
        res = AxProbe(pid=app_pid).resize_window(width, height, check=True)
        if not res.get("resized"):
            raise AssertionError(f"AxProbe resize_window failed: {res}")

    def close_front_window(self, app_pid: int) -> None:
        res = AxProbe(pid=app_pid).close_window(check=True)
        if not res.get("closed"):
            raise AssertionError(f"AxProbe close_window failed: {res}")


__all__ = [
    "AxProbe",
    "BinaryPaths",
    "CommandResult",
    "E2E_DIR",
    "THIRD_PARTY_HOOKS_FIXTURE",
    "FORBIDDEN_LEGACY_PREFIX",
    "IpcClient",
    "IpcError",
    "IsolatedTetherEnv",
    "LocalHttpServer",
    "McpError",
    "McpStdioClient",
    "MockAntigravityServer",
    "MockCodexEnv",
    "StandaloneDaemon",
    "Tier2TestCase",
    "discover_binaries",
    "ensure_ax_probe",
    "find_project",
    "find_rule",
    "find_session",
    "find_sessions_for_task",
    "find_task",
    "find_wild_session",
    "has_forbidden_legacy_reference",
    "make_short_socket_path",
    "poll_until",
    "read_sqlite_ro",
    "seed_project",
    "seed_task",
]
