from __future__ import annotations

import json
import socket
import uuid
from pathlib import Path
from typing import Any, Optional, Union


class IpcError(RuntimeError):
    """Raised when a Tether UDS IPC call fails or returns ok=false."""

    def __init__(
        self,
        method: Optional[str],
        error: str,
        response: Optional[dict[str, Any]] = None,
    ) -> None:
        self.method = method
        self.error = error
        self.response = response
        prefix = f"[{method}] " if method else ""
        super().__init__(f"{prefix}{error}")


class IpcClient:
    """Newline-delimited JSON client over Tether's AF_UNIX socket."""

    def __init__(self, socket_path: Union[str, Path], timeout: float = 3.0) -> None:
        self.socket_path = Path(socket_path)
        self.timeout = float(timeout)

    def _connect(self) -> socket.socket:
        sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        sock.settimeout(self.timeout)
        sock.connect(str(self.socket_path))
        return sock

    @staticmethod
    def _read_line_or_eof(sock: socket.socket) -> bytes:
        chunks: list[bytes] = []
        while True:
            chunk = sock.recv(65536)
            if not chunk:
                break
            nl_idx = chunk.find(b"\n")
            if nl_idx != -1:
                chunks.append(chunk[:nl_idx])
                break
            chunks.append(chunk)
        return b"".join(chunks)

    def send_raw(self, raw_bytes: bytes, read_response: bool = True) -> bytes:
        """Send arbitrary bytes over UDS (for boundary and malformed-payload tests)."""
        with self._connect() as sock:
            sock.sendall(raw_bytes)
            if not read_response:
                return b""
            chunks: list[bytes] = []
            while True:
                try:
                    chunk = sock.recv(65536)
                except socket.timeout:
                    break
                if not chunk:
                    break
                chunks.append(chunk)
                if b"\n" in chunk:
                    break
            return b"".join(chunks)

    def call(
        self,
        method: str,
        params: Optional[dict[str, Any]] = None,
        req_id: Optional[str] = None,
        raise_on_error: bool = False,
    ) -> dict[str, Any]:
        """Send one JSON-line request and return the parsed JSON response envelope."""
        request_obj = {
            "id": req_id or str(uuid.uuid4()),
            "method": method,
            "params": params if params is not None else {},
        }
        payload = (json.dumps(request_obj, separators=(",", ":")) + "\n").encode("utf-8")
        try:
            with self._connect() as sock:
                sock.sendall(payload)
                raw_line = self._read_line_or_eof(sock)
        except OSError as exc:
            raise IpcError(method, f"UDS transport error: {exc}") from exc

        if not raw_line.strip():
            raise IpcError(method, "Empty response from IPC server")

        try:
            resp = json.loads(raw_line.decode("utf-8"))
        except (UnicodeDecodeError, json.JSONDecodeError) as exc:
            raise IpcError(method, f"Invalid JSON response: {exc}") from exc

        if not isinstance(resp, dict):
            raise IpcError(method, f"Expected JSON object response, got {type(resp).__name__}")

        if raise_on_error and not resp.get("ok"):
            raise IpcError(method, str(resp.get("error") or "IPC error"), resp)

        return resp

    def _call_checked(
        self,
        method: str,
        params: Optional[dict[str, Any]] = None,
        *,
        check: bool = True,
    ) -> dict[str, Any]:
        resp = self.call(method, params=params, raise_on_error=check)
        if not check:
            return resp
        result = resp.get("result")
        if result is None:
            return {}
        if isinstance(result, dict):
            return result
        return {"value": result}

    def ping(self, check: bool = True) -> dict[str, Any]:
        return self._call_checked("ping", check=check)

    def ingest_hook_event(
        self,
        agent_type: str,
        event_name: str,
        external_session_id: str,
        cwd: str,
        ssh_host: Optional[str] = None,
        hint: Optional[str] = None,
        last_assistant_message: Optional[str] = None,
        event_ts: Optional[str] = None,
        raw_payload: Optional[dict[str, Any]] = None,
        check: bool = True,
    ) -> dict[str, Any]:
        params: dict[str, Any] = {
            "agent_type": agent_type,
            "event_name": event_name,
            "external_session_id": external_session_id,
            "cwd": cwd,
        }
        if ssh_host is not None:
            params["ssh_host"] = ssh_host
        if hint is not None:
            params["hint"] = hint
        if last_assistant_message is not None:
            params["last_assistant_message"] = last_assistant_message
        if event_ts is not None:
            params["event_ts"] = event_ts
        if raw_payload is not None:
            params["raw_payload"] = raw_payload
        return self._call_checked("ingest_hook_event", params, check=check)

    def mcp_list_todos(
        self,
        project: Optional[str] = None,
        include_done: bool = False,
        check: bool = True,
    ) -> dict[str, Any]:
        params: dict[str, Any] = {"include_done": include_done}
        if project is not None:
            params["project"] = project
        return self._call_checked("mcp_list_todos", params, check=check)

    def mcp_bind_session(
        self,
        task_id_or_title: str,
        external_session_id: str,
        agent_type: str,
        workspace_path: Optional[str] = None,
        ssh_host: Optional[str] = None,
        environment_mode: Optional[str] = None,
        label: Optional[str] = None,
        project_name: Optional[str] = None,
        check: bool = True,
    ) -> dict[str, Any]:
        params: dict[str, Any] = {
            "task_id_or_title": task_id_or_title,
            "external_session_id": external_session_id,
            "agent_type": agent_type,
        }
        if workspace_path is not None:
            params["workspace_path"] = workspace_path
        if ssh_host is not None:
            params["ssh_host"] = ssh_host
        if environment_mode is not None:
            params["environment_mode"] = environment_mode
        if label is not None:
            params["label"] = label
        if project_name is not None:
            params["project_name"] = project_name
        return self._call_checked("mcp_bind_session", params, check=check)

    def mcp_report_status(
        self,
        external_session_id: str,
        agent_type: str,
        state: str,
        hint: Optional[str] = None,
        urls: Optional[list[str]] = None,
        workspace_path: Optional[str] = None,
        ssh_host: Optional[str] = None,
        check: bool = True,
    ) -> dict[str, Any]:
        params: dict[str, Any] = {
            "external_session_id": external_session_id,
            "agent_type": agent_type,
            "state": state,
        }
        if hint is not None:
            params["hint"] = hint
        if urls is not None:
            params["urls"] = urls
        if workspace_path is not None:
            params["workspace_path"] = workspace_path
        if ssh_host is not None:
            params["ssh_host"] = ssh_host
        return self._call_checked("mcp_report_status", params, check=check)

    def get_snapshot(self, check: bool = True) -> dict[str, Any]:
        return self._call_checked("get_snapshot", check=check)
