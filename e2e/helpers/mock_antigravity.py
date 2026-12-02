from __future__ import annotations

import contextlib
import copy
import json
import os
import sqlite3
import threading
import time
import uuid
from datetime import datetime, timezone
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Any, Optional, Union


_SERVICE_PREFIX = "/exa.language_server_pb.LanguageServerService/"


def _utc_iso_now() -> str:
    return datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.%fZ")


def _utc_sqlite_now() -> str:
    return datetime.now(timezone.utc).strftime("%Y-%m-%d %H:%M:%S.%f+00:00")


class _ReuseAddrThreadingHTTPServer(ThreadingHTTPServer):
    allow_reuse_address = True
    daemon_threads = True
    request_queue_size = 128


class MockAntigravityServer:
    """Local mock Antigravity LanguageServerService Connect-RPC + filesystem/SQLite fixture."""

    def __init__(
        self,
        home_dir: Union[str, Path],
        pid: Optional[int] = None,
        ls_version: str = "2.35.1",
        csrf_token: Optional[str] = None,
        include_https_port: bool = True,
        https_port: Optional[int] = None,
        unknown_cascade_404: bool = False,
    ) -> None:
        self.home_dir = Path(home_dir)
        self.pid = int(pid if pid is not None else os.getpid())
        self.ls_version = ls_version
        self.csrf_token = csrf_token or str(uuid.uuid4())
        self.include_https_port = include_https_port
        self.https_port = https_port
        self.unknown_cascade_404 = unknown_cascade_404

        self.agy_root = self.home_dir / ".gemini" / "antigravity"
        self.daemon_dir = self.agy_root / "daemon"
        self.db_path = self.agy_root / "conversation_summaries.db"
        self.presence_dir = self.agy_root / "presence"
        self.annotations_dir = self.agy_root / "annotations"
        self.app_support_dir = self.home_dir / "Library" / "Application Support" / "Antigravity"
        self.app_storage_path = self.app_support_dir / "app_storage.json"
        self.ssh_windows_path = self.app_support_dir / "ssh_windows.json"
        self.hub_path = self.daemon_dir / f"hub_{self.pid}.json"

        self._lock = threading.RLock()
        self._server: Optional[_ReuseAddrThreadingHTTPServer] = None
        self._thread: Optional[threading.Thread] = None
        self.port: int = 0

        self._projects: dict[str, dict[str, Any]] = {}
        self._environments: list[dict[str, Any]] = []
        self._trajectories: dict[str, dict[str, Any]] = {}
        self._messages: list[dict[str, Any]] = []
        self._requests: list[dict[str, Any]] = []
        self._method_errors: dict[str, tuple[int, str]] = {}
        self._ssh_hosts: list[str] = []
        self._require_csrf: bool = True

    def __enter__(self) -> MockAntigravityServer:
        return self.start()

    def __exit__(self, exc_type: Any, exc: Any, tb: Any) -> None:
        self.stop()

    def start(self) -> MockAntigravityServer:
        self.daemon_dir.mkdir(parents=True, exist_ok=True)
        self.presence_dir.mkdir(parents=True, exist_ok=True)
        self.annotations_dir.mkdir(parents=True, exist_ok=True)
        self.app_support_dir.mkdir(parents=True, exist_ok=True)

        self._init_db()
        self._write_app_storage_and_ssh()

        parent = self

        class _Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, format: str, *args: Any) -> None:  # noqa: A002
                return

            def _send_json(self, status_code: int, payload: dict[str, Any]) -> None:
                raw = json.dumps(payload).encode("utf-8")
                self.send_response(status_code)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(raw)))
                self.end_headers()
                self.wfile.write(raw)

            def do_POST(self) -> None:  # noqa: N802
                length_hdr = self.headers.get("Content-Length", "0")
                try:
                    content_len = max(0, int(length_hdr))
                except ValueError:
                    content_len = 0
                raw_body = self.rfile.read(content_len) if content_len > 0 else b"{}"
                try:
                    body = json.loads(raw_body.decode("utf-8") or "{}")
                except (UnicodeDecodeError, json.JSONDecodeError):
                    self._send_json(400, {"code": "invalid_argument", "message": "Invalid JSON body"})
                    return

                if not self.path.startswith(_SERVICE_PREFIX):
                    self._send_json(404, {"code": "not_found", "message": f"Unknown path: {self.path}"})
                    return

                method = self.path[len(_SERVICE_PREFIX) :].split("?", 1)[0]
                headers_dict = {k.lower(): v for k, v in self.headers.items()}
                parent._record_request(method, headers_dict, body)

                if parent._require_csrf:
                    token = headers_dict.get("x-codeium-csrf-token", "")
                    if token != parent.csrf_token:
                        self._send_json(401, {"code": "unauthenticated", "message": "Invalid CSRF token"})
                        return

                injected = parent._get_method_error(method)
                if injected is not None:
                    status_code, msg = injected
                    self._send_json(status_code, {"code": "error", "message": msg})
                    return

                status_code, resp_payload = parent._dispatch_rpc(method, body)
                self._send_json(status_code, resp_payload)

        self._server = _ReuseAddrThreadingHTTPServer(("127.0.0.1", 0), _Handler)
        self.port = int(self._server.server_address[1])
        self._write_hub_file()

        self._thread = threading.Thread(target=self._server.serve_forever, daemon=True)
        self._thread.start()
        return self

    def stop(self, remove_hub: bool = False) -> None:
        if self._server is not None:
            self._server.shutdown()
            self._server.server_close()
            self._server = None
        if self._thread is not None:
            self._thread.join(timeout=2.0)
            self._thread = None
        if remove_hub:
            try:
                self.hub_path.unlink(missing_ok=True)
            except OSError:
                pass

    def _write_hub_file(self) -> None:
        hub_data: dict[str, Any] = {
            "pid": self.pid,
            "httpPort": self.port,
            "lsVersion": self.ls_version,
            "csrfToken": self.csrf_token,
        }
        if self.include_https_port:
            hub_data["httpsPort"] = self.https_port if self.https_port is not None else self.port
        self.hub_path.write_text(json.dumps(hub_data, indent=2) + "\n", encoding="utf-8")

    def write_stale_hub(self, dead_pid: int = 999999, dead_port: int = 1) -> Path:
        self.daemon_dir.mkdir(parents=True, exist_ok=True)
        stale_path = self.daemon_dir / f"hub_{dead_pid}.json"
        stale_data = {
            "pid": dead_pid,
            "httpsPort": dead_port,
            "httpPort": dead_port,
            "lsVersion": self.ls_version,
            "csrfToken": "stale-token",
        }
        stale_path.write_text(json.dumps(stale_data, indent=2) + "\n", encoding="utf-8")
        return stale_path

    def _init_db(self) -> None:
        with contextlib.closing(sqlite3.connect(str(self.db_path), timeout=5.0)) as conn, conn:
            conn.execute("PRAGMA journal_mode=WAL;")
            conn.executescript(
                """
                CREATE TABLE IF NOT EXISTS conversation_parents (
                    conversation_id TEXT PRIMARY KEY,
                    parent_id TEXT NOT NULL
                ) WITHOUT ROWID;

                CREATE TABLE IF NOT EXISTS conversation_summaries (
                    conversation_id text,
                    title text NOT NULL DEFAULT "",
                    preview text NOT NULL DEFAULT "",
                    step_count integer NOT NULL DEFAULT 0,
                    last_modified_time datetime NOT NULL,
                    workspace_uris text NOT NULL,
                    status text NOT NULL DEFAULT "",
                    source text NOT NULL DEFAULT "",
                    project_id text NOT NULL DEFAULT "",
                    agent_name text NOT NULL DEFAULT "",
                    parent_conversation_id text NOT NULL DEFAULT "",
                    nesting_depth integer NOT NULL DEFAULT 0,
                    battle_id text NOT NULL DEFAULT "",
                    winning_conversation_id text NOT NULL DEFAULT "",
                    not_fully_idle numeric NOT NULL DEFAULT false,
                    killed numeric NOT NULL DEFAULT false,
                    last_user_input_time datetime NOT NULL,
                    last_user_input_step_index integer NOT NULL DEFAULT -1,
                    app_data_dir text NOT NULL DEFAULT "",
                    raw_summary blob,
                    group_id text NOT NULL DEFAULT "",
                    PRIMARY KEY (conversation_id)
                );

                CREATE INDEX IF NOT EXISTS idx_conversation_summaries_last_user_input_time
                    ON conversation_summaries(last_user_input_time);
                CREATE INDEX IF NOT EXISTS idx_conversation_summaries_last_modified_time
                    ON conversation_summaries(last_modified_time);

                CREATE VIRTUAL TABLE IF NOT EXISTS conversations_fts USING fts5(
                    conversation_id UNINDEXED,
                    chunk_index UNINDEXED,
                    chunk_first_step UNINDEXED,
                    chunk_last_step UNINDEXED,
                    last_modified_time UNINDEXED,
                    step_count UNINDEXED,
                    last_step_created_at UNINDEXED,
                    archived UNINDEXED,
                    user_step_byte_offsets UNINDEXED,
                    agent_step_byte_offsets UNINDEXED,
                    title,
                    workspace,
                    project,
                    user_body,
                    agent_body,
                    tokenize = 'unicode61 remove_diacritics 2',
                    prefix = '1 2 3'
                );

                CREATE TABLE IF NOT EXISTS search_schema_version (
                    version INTEGER PRIMARY KEY
                );
                INSERT OR IGNORE INTO search_schema_version(version) VALUES (3);
                """
            )
            conn.commit()

    def _write_app_storage_and_ssh(self) -> None:
        with self._lock:
            project_ids = list(self._projects.keys())
            recent_connections = [{"host": h} for h in self._ssh_hosts]
            app_storage = {
                "projectsOrder": json.dumps(project_ids),
                "ssh.recentConnections": json.dumps(recent_connections),
                "ssh.recentHosts": json.dumps(list(self._ssh_hosts)),
                "new-convo-selected-environments": json.dumps({"outside-of-project": {"type": "sot"}}),
            }
            if project_ids:
                app_storage["new-convo-last-selected-project"] = project_ids[0]
            self.app_storage_path.write_text(json.dumps(app_storage, indent=2) + "\n", encoding="utf-8")

            ssh_windows = {
                "version": 1,
                "windows": [
                    {
                        "host": host,
                        "bounds": {
                            "x": 80 + idx * 30,
                            "y": 60 + idx * 30,
                            "width": 1280,
                            "height": 840,
                            "isMaximized": False,
                            "isFullScreen": False,
                        },
                    }
                    for idx, host in enumerate(self._ssh_hosts)
                ],
            }
            self.ssh_windows_path.write_text(json.dumps(ssh_windows, indent=2) + "\n", encoding="utf-8")

    def add_project(self, project_id: str, name: str, folder_uris: list[str]) -> None:
        with self._lock:
            self._projects[project_id] = {
                "id": project_id,
                "name": name,
                "projectResources": {
                    "resources": [{"folderUri": uri} for uri in folder_uris],
                },
                "isWorkspaceOnly": False,
            }
            self._write_app_storage_and_ssh()

    def add_environment(
        self,
        environment_id: str,
        workspace_uris: list[str],
        warning: str = "",
    ) -> None:
        with self._lock:
            env_obj: dict[str, Any] = {
                "environmentId": environment_id,
                "workspaceUris": list(workspace_uris),
            }
            if warning:
                env_obj["warning"] = warning
            self._environments.append(env_obj)

    def add_trajectory(
        self,
        conversation_id: str,
        title: str,
        status: str = "CASCADE_RUN_STATUS_IDLE",
        workspace_uris: Optional[list[str]] = None,
        project_id: str = "outside-of-project",
        preview: str = "",
        step_count: int = 2,
        parent_conversation_id: str = "",
        killed: bool = False,
        write_to_db: bool = True,
        write_lock: bool = False,
        waiting_steps: Optional[list[dict[str, Any]]] = None,
    ) -> None:
        uris = list(workspace_uris) if workspace_uris is not None else []
        now_iso = _utc_iso_now()
        now_sql = _utc_sqlite_now()
        summary_obj: dict[str, Any] = {
            "summary": title,
            "stepCount": step_count,
            "lastModifiedTime": now_iso,
            "trajectoryId": conversation_id,
            "status": status,
            "createdTime": now_iso,
            "workspaces": [{"workspaceFolderAbsoluteUri": u} for u in uris],
            "trajectoryMetadata": {
                "projectId": project_id,
                "workspaceUris": uris,
            },
            "killed": killed,
        }
        if parent_conversation_id:
            summary_obj["trajectoryMetadata"]["parentConversationId"] = parent_conversation_id
        if waiting_steps is not None:
            summary_obj["waitingSteps"] = list(waiting_steps)

        with self._lock:
            self._trajectories[conversation_id] = summary_obj
            if write_to_db and self.db_path.exists():
                not_idle = 1 if status in ("CASCADE_RUN_STATUS_RUNNING", "CASCADE_RUN_STATUS_BUSY") else 0
                uris_json = json.dumps(uris) if uris else ""
                with contextlib.closing(sqlite3.connect(str(self.db_path), timeout=5.0)) as conn, conn:
                    conn.execute(
                        """
                        INSERT OR REPLACE INTO conversation_summaries (
                            conversation_id, title, preview, step_count,
                            last_modified_time, workspace_uris, status, source,
                            project_id, agent_name, parent_conversation_id,
                            nesting_depth, not_fully_idle, killed,
                            last_user_input_time, last_user_input_step_index,
                            app_data_dir
                        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                        """,
                        (
                            conversation_id,
                            title,
                            preview,
                            step_count,
                            now_sql,
                            uris_json,
                            status,
                            "CORTEX_TRAJECTORY_SOURCE_CASCADE_CLIENT",
                            project_id,
                            "antigravity",
                            parent_conversation_id,
                            1 if parent_conversation_id else 0,
                            not_idle,
                            1 if killed else 0,
                            now_sql,
                            0,
                            "antigravity",
                        ),
                    )
                    if parent_conversation_id:
                        conn.execute(
                            """
                            INSERT OR REPLACE INTO conversation_parents (conversation_id, parent_id)
                            VALUES (?, ?)
                            """,
                            (conversation_id, parent_conversation_id),
                        )
                    conn.execute(
                        "DELETE FROM conversations_fts WHERE conversation_id = ?",
                        (conversation_id,),
                    )
                    conn.execute(
                        """
                        INSERT INTO conversations_fts (
                            conversation_id, chunk_index, chunk_first_step, chunk_last_step,
                            last_modified_time, step_count, last_step_created_at, archived,
                            user_step_byte_offsets, agent_step_byte_offsets,
                            title, workspace, project, user_body, agent_body
                        ) VALUES (?, 0, 0, ?, ?, ?, ?, 0, '[]', '[]', ?, ?, ?, ?, ?)
                        """,
                        (
                            conversation_id,
                            step_count,
                            now_sql,
                            step_count,
                            now_sql,
                            title,
                            " ".join(uris),
                            project_id,
                            preview,
                            "",
                        ),
                    )
                    conn.commit()

            if write_lock:
                self.presence_dir.mkdir(parents=True, exist_ok=True)
                (self.presence_dir / f"{conversation_id}.lock").write_bytes(b"")
                self.annotations_dir.mkdir(parents=True, exist_ok=True)
                sec = int(time.time())
                escaped = title.replace('"', '\\"')
                (self.annotations_dir / f"{conversation_id}.pbtxt").write_text(
                    f'title:"{escaped}" last_user_view_time:{{seconds:{sec} nanos:0}}\n',
                    encoding="utf-8",
                )

    def set_trajectory_status(
        self,
        conversation_id: str,
        status: str,
        waiting_steps: Optional[list[dict[str, Any]]] = None,
        update_db: bool = True,
    ) -> None:
        with self._lock:
            traj = self._trajectories.get(conversation_id)
            if traj is None:
                raise KeyError(f"Unknown trajectory: {conversation_id}")
            traj["status"] = status
            traj["lastModifiedTime"] = _utc_iso_now()
            if waiting_steps is not None:
                traj["waitingSteps"] = list(waiting_steps)
            elif "waitingSteps" in traj:
                del traj["waitingSteps"]

            if update_db and self.db_path.exists():
                not_idle = 1 if status in ("CASCADE_RUN_STATUS_RUNNING", "CASCADE_RUN_STATUS_BUSY") else 0
                with contextlib.closing(sqlite3.connect(str(self.db_path), timeout=5.0)) as conn, conn:
                    conn.execute(
                        """
                        UPDATE conversation_summaries
                        SET status = ?, last_modified_time = ?, not_fully_idle = ?
                        WHERE conversation_id = ?
                        """,
                        (status, _utc_sqlite_now(), not_idle, conversation_id),
                    )
                    conn.commit()

    def write_ssh_windows(self, hosts: list[str]) -> None:
        with self._lock:
            self._ssh_hosts = list(hosts)
            self._write_app_storage_and_ssh()

    def set_method_error(self, method: str, status_code: int, message: str = "injected error") -> None:
        with self._lock:
            self._method_errors[method] = (int(status_code), message)

    def clear_method_errors(self) -> None:
        with self._lock:
            self._method_errors.clear()

    def _get_method_error(self, method: str) -> Optional[tuple[int, str]]:
        with self._lock:
            return self._method_errors.get(method)

    def _record_request(self, method: str, headers: dict[str, str], body: Any) -> None:
        with self._lock:
            self._requests.append(
                {
                    "method": method,
                    "headers": headers,
                    "body": body,
                    "timestamp": _utc_iso_now(),
                }
            )

    def get_requests(self, method: Optional[str] = None) -> list[dict[str, Any]]:
        with self._lock:
            if method is None:
                return list(self._requests)
            return [req for req in self._requests if req["method"] == method]

    def clear_requests(self) -> None:
        with self._lock:
            self._requests.clear()

    def get_sent_messages(self, cascade_id: Optional[str] = None) -> list[dict[str, Any]]:
        with self._lock:
            if cascade_id is None:
                return list(self._messages)
            return [m for m in self._messages if m["cascadeId"] == cascade_id]

    def _dispatch_rpc(self, method: str, body: dict[str, Any]) -> tuple[int, dict[str, Any]]:
        with self._lock:
            if method == "ListProjects":
                ids = list(self._projects.keys())
                if "outside-of-project" not in ids:
                    ids.append("outside-of-project")
                return 200, {"projectIds": ids}

            if method == "ReadProjects":
                req_ids = body.get("ids") or list(self._projects.keys())
                projects = [self._projects[pid] for pid in req_ids if pid in self._projects]
                return 200, {"projects": projects}

            if method == "ReadProject":
                pid = body.get("id") or body.get("projectId") or ""
                proj = self._projects.get(pid)
                if proj is None:
                    return 404, {"code": "not_found", "message": f"Unknown project: {pid}"}
                return 200, {"project": proj}

            if method == "ListEnvironments":
                return 200, {"environments": list(self._environments)}

            if method == "StartCascade":
                cascade_id = str(body.get("cascadeId") or body.get("cascade_id") or uuid.uuid4())
                uris = list(body.get("workspaceUris") or body.get("workspace_uris") or [])
                cfg = body.get("projectEnvConfig") or body.get("project_env_config") or {}
                project_id = str(cfg.get("projectId") or cfg.get("project_id") or "outside-of-project")
                env_id = cfg.get("environmentId") or cfg.get("environment_id")
                title = f"Cascade {cascade_id[:8]}"
                self.add_trajectory(
                    conversation_id=cascade_id,
                    title=title,
                    status="CASCADE_RUN_STATUS_IDLE",
                    workspace_uris=uris,
                    project_id=project_id,
                    step_count=0,
                    write_to_db=True,
                )
                resp: dict[str, Any] = {"cascadeId": cascade_id}
                if env_id or uris:
                    resp["projectEnvInfo"] = {
                        "environmentId": env_id or "",
                        "workspaceUris": uris,
                    }
                return 200, resp

            if method == "SendUserCascadeMessage":
                cascade_id = str(body.get("cascadeId") or body.get("cascade_id") or "")
                if self.unknown_cascade_404 and cascade_id not in self._trajectories:
                    return 404, {"code": "not_found", "message": f"Unknown cascadeId: {cascade_id}"}
                items = body.get("items") or []
                texts: list[str] = []
                for item in items:
                    if isinstance(item, dict):
                        if "text" in item:
                            texts.append(str(item["text"]))
                        elif isinstance(item.get("item"), dict) and "text" in item["item"]:
                            texts.append(str(item["item"]["text"]))
                self._messages.append(
                    {
                        "cascadeId": cascade_id,
                        "items": items,
                        "texts": texts,
                        "timestamp": _utc_iso_now(),
                    }
                )
                if cascade_id in self._trajectories:
                    self._trajectories[cascade_id]["stepCount"] = (
                        int(self._trajectories[cascade_id].get("stepCount", 0)) + 1
                    )
                    self.set_trajectory_status(cascade_id, "CASCADE_RUN_STATUS_RUNNING", update_db=True)
                return 200, {}

            if method == "GetAllCascadeTrajectories":
                return 200, {"trajectorySummaries": copy.deepcopy(self._trajectories)}

            if method == "SmartFocusConversation":
                return 200, {}

            if method == "GetWorkspaceInfos":
                infos = [
                    {
                        "workspaceUri": uri,
                        "projectId": proj["id"],
                    }
                    for proj in self._projects.values()
                    for r in proj.get("projectResources", {}).get("resources", [])
                    for uri in [r.get("folderUri", "")]
                    if uri
                ]
                return 200, {"workspaceInfos": infos}

            return 404, {"code": "unimplemented", "message": f"Unknown method: {method}"}
