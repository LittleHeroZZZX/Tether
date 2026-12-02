from __future__ import annotations

import contextlib
import json
import os
import sqlite3
import sys
import time
import uuid
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, Optional, Union


THIRD_PARTY_HOOKS_FIXTURE: dict[str, Any] = {
    "hooks": {
        "SessionStart": [
            {
                "hooks": [
                    {
                        "type": "command",
                        "command": "THIRD_PARTY_SOCKET_PATH='/Users/dev/.thirdparty/run/bridge.sock' '/Applications/ThirdPartyOverlay.app/Contents/Resources/bin/thirdparty-hooks-relay' --source 'codex'",
                        "timeout": 5,
                    }
                ]
            }
        ],
        "UserPromptSubmit": [
            {
                "hooks": [
                    {
                        "type": "command",
                        "command": "THIRD_PARTY_SOCKET_PATH='/Users/dev/.thirdparty/run/bridge.sock' '/Applications/ThirdPartyOverlay.app/Contents/Resources/bin/thirdparty-hooks-relay' --source 'codex'",
                        "timeout": 5,
                    }
                ]
            }
        ],
        "PreToolUse": [
            {
                "matcher": ".*",
                "hooks": [
                    {
                        "type": "command",
                        "command": "'/Applications/ThirdPartyOverlay.app/Contents/Resources/bin/thirdparty-report' 'codex' 'preToolUse'",
                        "timeout": 30,
                    }
                ],
            }
        ],
        "PermissionRequest": [
            {
                "matcher": "*",
                "hooks": [
                    {
                        "type": "command",
                        "command": "THIRD_PARTY_SOCKET_PATH='/Users/dev/.thirdparty/run/bridge.sock' '/Applications/ThirdPartyOverlay.app/Contents/Resources/bin/thirdparty-hooks-relay' --source 'codex'",
                        "timeout": 86400,
                    }
                ],
            }
        ],
        "PostToolUse": [
            {
                "hooks": [
                    {
                        "type": "command",
                        "command": "THIRD_PARTY_SOCKET_PATH='/Users/dev/.thirdparty/run/bridge.sock' '/Applications/ThirdPartyOverlay.app/Contents/Resources/bin/thirdparty-hooks-relay' --source 'codex'",
                        "timeout": 5,
                    }
                ]
            }
        ],
        "Stop": [
            {
                "hooks": [
                    {
                        "type": "command",
                        "command": "THIRD_PARTY_SOCKET_PATH='/Users/dev/.thirdparty/run/bridge.sock' '/Applications/ThirdPartyOverlay.app/Contents/Resources/bin/thirdparty-hooks-relay' --source 'codex'",
                        "timeout": 5,
                    }
                ]
            }
        ],
        "SubagentStop": [
            {
                "hooks": [
                    {
                        "type": "command",
                        "command": "THIRD_PARTY_SOCKET_PATH='/Users/dev/.thirdparty/run/bridge.sock' '/Applications/ThirdPartyOverlay.app/Contents/Resources/bin/thirdparty-hooks-relay' --source 'codex'",
                        "timeout": 5,
                    }
                ]
            }
        ],
    }
}


class MockCodexEnv:
    """Isolated ~/.codex/ fixture generator/inspector + mock `codex` CLI wrapper."""

    def __init__(
        self,
        home_dir: Union[str, Path],
        bin_dir: Optional[Union[str, Path]] = None,
    ) -> None:
        self.home_dir = Path(home_dir)
        self.codex_dir = self.home_dir / ".codex"
        self.hooks_path = self.codex_dir / "hooks.json"
        self.db_path = self.codex_dir / "state_5.sqlite"
        self.session_index_path = self.codex_dir / "session_index.jsonl"
        self.global_state_path = self.codex_dir / ".codex-global-state.json"
        self.sessions_dir = self.codex_dir / "sessions"
        resolved_bin_dir = Path(bin_dir) if bin_dir is not None else (self.home_dir.parent / "bin")
        self.bin_dir = resolved_bin_dir
        self.mock_bin_path = self.bin_dir / "codex"
        self.invocation_log_path = self.codex_dir / "mock_codex_invocations.jsonl"

    def init_all(
        self,
        include_third_party_hooks: bool = True,
        install_mock_cli: bool = True,
    ) -> MockCodexEnv:
        self.codex_dir.mkdir(parents=True, exist_ok=True)
        self.sessions_dir.mkdir(parents=True, exist_ok=True)
        self.bin_dir.mkdir(parents=True, exist_ok=True)
        self._init_db()
        if not self.session_index_path.exists():
            self.session_index_path.write_text("", encoding="utf-8")
        if not self.global_state_path.exists():
            self._write_global_state(
                {
                    "local-projects": {},
                    "remote-projects": [],
                    "codex-managed-remote-connections": [],
                    "thread-project-assignments": {},
                }
            )
        if include_third_party_hooks:
            self.install_third_party_hooks()
        if install_mock_cli:
            self.install_mock_codex_cli()
        return self

    def _init_db(self) -> None:
        self.codex_dir.mkdir(parents=True, exist_ok=True)
        with contextlib.closing(sqlite3.connect(str(self.db_path), timeout=5.0)) as conn, conn:
            conn.executescript(
                """
                CREATE TABLE IF NOT EXISTS thread_sections (
                    id TEXT PRIMARY KEY
                );

                CREATE TABLE IF NOT EXISTS projects (
                    id TEXT PRIMARY KEY,
                    name TEXT NOT NULL,
                    metadata TEXT NOT NULL DEFAULT '{}',
                    position INTEGER NOT NULL,
                    created_at_ms INTEGER NOT NULL,
                    updated_at_ms INTEGER NOT NULL
                );
                CREATE INDEX IF NOT EXISTS idx_projects_position ON projects(position ASC, id ASC);

                CREATE TABLE IF NOT EXISTS project_roots (
                    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                    position INTEGER NOT NULL,
                    path TEXT NOT NULL,
                    PRIMARY KEY (project_id, position)
                );

                CREATE TABLE IF NOT EXISTS threads (
                    id TEXT PRIMARY KEY,
                    rollout_path TEXT NOT NULL,
                    created_at INTEGER NOT NULL,
                    updated_at INTEGER NOT NULL,
                    source TEXT NOT NULL,
                    model_provider TEXT NOT NULL,
                    cwd TEXT NOT NULL,
                    title TEXT NOT NULL,
                    sandbox_policy TEXT NOT NULL,
                    approval_mode TEXT NOT NULL,
                    tokens_used INTEGER NOT NULL DEFAULT 0,
                    has_user_event INTEGER NOT NULL DEFAULT 0,
                    archived INTEGER NOT NULL DEFAULT 0,
                    archived_at INTEGER,
                    git_sha TEXT,
                    git_branch TEXT,
                    git_origin_url TEXT,
                    cli_version TEXT NOT NULL DEFAULT '',
                    first_user_message TEXT NOT NULL DEFAULT '',
                    agent_nickname TEXT,
                    agent_role TEXT,
                    memory_mode TEXT NOT NULL DEFAULT 'enabled',
                    model TEXT,
                    reasoning_effort TEXT,
                    agent_path TEXT,
                    created_at_ms INTEGER,
                    updated_at_ms INTEGER,
                    thread_source TEXT,
                    preview TEXT NOT NULL DEFAULT '',
                    recency_at INTEGER NOT NULL DEFAULT 0,
                    recency_at_ms INTEGER NOT NULL DEFAULT 0,
                    history_mode TEXT NOT NULL DEFAULT 'legacy',
                    name TEXT,
                    is_pinned INTEGER NOT NULL DEFAULT 0,
                    thread_section_id TEXT REFERENCES thread_sections(id) ON DELETE SET NULL,
                    section_position INTEGER,
                    section_entered_at_ms INTEGER,
                    project_id TEXT REFERENCES projects(id) ON DELETE SET NULL,
                    originator TEXT,
                    daybreak_enabled BOOLEAN,
                    creator_user_id TEXT,
                    creator_account_id TEXT,
                    attached_thread_parent_id TEXT
                );

                CREATE TABLE IF NOT EXISTS thread_spawn_edges (
                    parent_thread_id TEXT NOT NULL,
                    child_thread_id TEXT NOT NULL PRIMARY KEY,
                    status TEXT NOT NULL
                );
                CREATE INDEX IF NOT EXISTS idx_thread_spawn_edges_parent_status
                    ON thread_spawn_edges(parent_thread_id, status);
                """
            )
            conn.commit()

    def _read_global_state(self) -> dict[str, Any]:
        if not self.global_state_path.exists():
            return {
                "local-projects": {},
                "remote-projects": [],
                "codex-managed-remote-connections": [],
                "thread-project-assignments": {},
            }
        return json.loads(self.global_state_path.read_text(encoding="utf-8"))

    def _write_global_state(self, state: dict[str, Any]) -> None:
        self.codex_dir.mkdir(parents=True, exist_ok=True)
        self.global_state_path.write_text(json.dumps(state, indent=2) + "\n", encoding="utf-8")

    def write_hooks_json(self, data: dict[str, Any]) -> Path:
        self.codex_dir.mkdir(parents=True, exist_ok=True)
        self.hooks_path.write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")
        return self.hooks_path

    def read_hooks_json(self) -> dict[str, Any]:
        return json.loads(self.hooks_path.read_text(encoding="utf-8"))

    def write_raw_hooks(self, text: str) -> Path:
        self.codex_dir.mkdir(parents=True, exist_ok=True)
        self.hooks_path.write_text(text, encoding="utf-8")
        return self.hooks_path

    def list_hook_backups(self) -> list[Path]:
        if not self.codex_dir.exists():
            return []
        return sorted(
            p
            for p in self.codex_dir.iterdir()
            if p.name != "hooks.json" and "hooks.json" in p.name
        )

    def install_third_party_hooks(self) -> Path:
        return self.write_hooks_json(json.loads(json.dumps(THIRD_PARTY_HOOKS_FIXTURE)))

    def add_local_project(
        self,
        project_id: str,
        name: str,
        root_paths: list[str],
        position: int = 0,
    ) -> None:
        now_ms = int(time.time() * 1000)
        with contextlib.closing(sqlite3.connect(str(self.db_path), timeout=5.0)) as conn, conn:
            conn.execute(
                """
                INSERT OR REPLACE INTO projects (id, name, metadata, position, created_at_ms, updated_at_ms)
                VALUES (?, ?, '{}', ?, ?, ?)
                """,
                (project_id, name, position, now_ms, now_ms),
            )
            conn.execute("DELETE FROM project_roots WHERE project_id = ?", (project_id,))
            for idx, root_path in enumerate(root_paths):
                conn.execute(
                    """
                    INSERT INTO project_roots (project_id, position, path)
                    VALUES (?, ?, ?)
                    """,
                    (project_id, idx, root_path),
                )
            conn.commit()

        state = self._read_global_state()
        local_projects = state.setdefault("local-projects", {})
        local_projects[project_id] = {
            "id": project_id,
            "name": name,
            "rootPaths": list(root_paths),
            "createdAt": now_ms,
            "updatedAt": now_ms,
        }
        self._write_global_state(state)

    def add_remote_project(
        self,
        project_id: str,
        host_id: str,
        remote_path: str,
        label: str,
        display_name: Optional[str] = None,
        alias: Optional[str] = None,
        hostname: Optional[str] = None,
        source: str = "discovered",
    ) -> None:
        state = self._read_global_state()
        remote_projects = state.setdefault("remote-projects", [])
        remote_projects = [p for p in remote_projects if p.get("id") != project_id]
        remote_projects.append(
            {
                "id": project_id,
                "hostId": host_id,
                "remotePath": remote_path,
                "label": label,
            }
        )
        state["remote-projects"] = remote_projects

        connections = state.setdefault("codex-managed-remote-connections", [])
        if not any(c.get("hostId") == host_id for c in connections):
            connections.append(
                {
                    "hostId": host_id,
                    "connectionAnalyticsId": str(uuid.uuid4()),
                    "displayName": display_name or label,
                    "source": source,
                    "alias": alias,
                    "hostname": hostname,
                    "sshPort": None,
                    "identity": None,
                }
            )
        self._write_global_state(state)

    def add_thread(
        self,
        thread_id: str,
        cwd: str,
        title: str,
        source: str = "vscode",
        archived: int = 0,
        project_id: Optional[str] = None,
        project_kind: str = "local",
        preview: Optional[str] = None,
        write_index: bool = True,
        write_rollout: bool = True,
        updated_at_ts: Optional[int] = None,
    ) -> None:
        now_sec = int(updated_at_ts if updated_at_ts is not None else time.time())
        now_ms = now_sec * 1000
        dt = datetime.fromtimestamp(now_sec, tz=timezone.utc)
        rollout_rel = dt.strftime("%Y/%m/%d")
        rollout_name = f"rollout-{dt.strftime('%Y-%m-%dT%H-%M-%S')}-{thread_id}.jsonl"
        rollout_path = self.sessions_dir / rollout_rel / rollout_name
        eff_preview = preview if preview is not None else title

        if write_rollout:
            rollout_path.parent.mkdir(parents=True, exist_ok=True)
            meta_line = {
                "timestamp": dt.strftime("%Y-%m-%dT%H:%M:%S.000Z"),
                "ordinal": 0,
                "type": "session_meta",
                "payload": {
                    "session_id": thread_id,
                    "id": thread_id,
                    "timestamp": dt.strftime("%Y-%m-%dT%H:%M:%S.000Z"),
                    "cwd": cwd,
                    "originator": "Codex Desktop" if source == "vscode" else "Codex CLI",
                    "cli_version": "0.171.0-alpha.13",
                    "source": source,
                    "model_provider": "openai",
                },
            }
            rollout_path.write_text(json.dumps(meta_line) + "\n", encoding="utf-8")

        with contextlib.closing(sqlite3.connect(str(self.db_path), timeout=5.0)) as conn, conn:
            conn.execute(
                """
                INSERT OR REPLACE INTO threads (
                    id, rollout_path, created_at, updated_at, source, model_provider,
                    cwd, title, sandbox_policy, approval_mode, has_user_event,
                    archived, cli_version, first_user_message, created_at_ms, updated_at_ms,
                    thread_source, preview, recency_at, recency_at_ms, originator, project_id
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                """,
                (
                    thread_id,
                    str(rollout_path),
                    now_sec,
                    now_sec,
                    source,
                    "openai",
                    cwd,
                    title,
                    '{"type":"read-only"}',
                    "on-request",
                    archived,
                    "0.171.0-alpha.13",
                    title,
                    now_ms,
                    now_ms,
                    source,
                    eff_preview,
                    now_sec,
                    now_ms,
                    "Codex Desktop" if source == "vscode" else "Codex CLI",
                    project_id if project_kind == "local" else None,
                ),
            )
            conn.commit()

        if write_index:
            self.codex_dir.mkdir(parents=True, exist_ok=True)
            entry = {
                "id": thread_id,
                "thread_name": title,
                "updated_at": dt.strftime("%Y-%m-%dT%H:%M:%S.000000Z"),
            }
            with self.session_index_path.open("a", encoding="utf-8") as fh:
                fh.write(json.dumps(entry) + "\n")

        if project_id is not None:
            state = self._read_global_state()
            assignments = state.setdefault("thread-project-assignments", {})
            assignments[thread_id] = {
                "projectKind": project_kind,
                "projectId": project_id,
            }
            self._write_global_state(state)

    def add_spawn_edge(
        self,
        parent_thread_id: str,
        child_thread_id: str,
        status: str = "open",
    ) -> None:
        with contextlib.closing(sqlite3.connect(str(self.db_path), timeout=5.0)) as conn, conn:
            conn.execute(
                """
                INSERT OR REPLACE INTO thread_spawn_edges (parent_thread_id, child_thread_id, status)
                VALUES (?, ?, ?)
                """,
                (parent_thread_id, child_thread_id, status),
            )
            conn.commit()

    def install_mock_codex_cli(
        self,
        exit_code: int = 0,
        stdout_text: str = "",
        emit_thread_id: Optional[str] = None,
    ) -> Path:
        self.bin_dir.mkdir(parents=True, exist_ok=True)
        self.codex_dir.mkdir(parents=True, exist_ok=True)
        script = f"""#!{sys.executable}
from __future__ import annotations
import json
import os
import sys
from pathlib import Path

log_path = Path({str(self.invocation_log_path)!r})
log_path.parent.mkdir(parents=True, exist_ok=True)
stdin_data = ""
try:
    if not sys.stdin.isatty():
        stdin_data = sys.stdin.read()
except Exception:
    stdin_data = ""

entry = {{
    "argv": sys.argv[1:],
    "cwd": os.getcwd(),
    "stdin": stdin_data,
    "env_codex_home": os.environ.get("CODEX_HOME"),
    "env_home": os.environ.get("HOME"),
}}
with log_path.open("a", encoding="utf-8") as fh:
    fh.write(json.dumps(entry) + "\\n")

out = {stdout_text!r}
tid = {emit_thread_id!r}
if tid:
    print(json.dumps({{"thread_id": tid}}))
elif out:
    sys.stdout.write(out)
    sys.stdout.flush()
sys.exit({int(exit_code)})
"""
        self.mock_bin_path.write_text(script, encoding="utf-8")
        os.chmod(self.mock_bin_path, 0o755)
        return self.mock_bin_path

    def get_cli_invocations(self) -> list[dict[str, Any]]:
        if not self.invocation_log_path.exists():
            return []
        records: list[dict[str, Any]] = []
        for line in self.invocation_log_path.read_text(encoding="utf-8").splitlines():
            line = line.strip()
            if line:
                records.append(json.loads(line))
        return records

    def clear_cli_invocations(self) -> None:
        if self.invocation_log_path.exists():
            self.invocation_log_path.unlink()
