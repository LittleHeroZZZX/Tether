from __future__ import annotations

import json
import os
import queue
import re
import shutil
import subprocess
import tempfile
import threading
import time
from pathlib import Path
from typing import Any, Optional, Union


class McpError(RuntimeError):
    """Raised when an MCP JSON-RPC request or tool call fails."""

    def __init__(
        self,
        message: str,
        code: Optional[int] = None,
        data: Any = None,
        response: Optional[dict[str, Any]] = None,
    ) -> None:
        self.code = code
        self.data = data
        self.response = response
        super().__init__(message)


class McpStdioClient:
    """Stdio JSON-RPC 2.0 client for `tether mcp` / `tether-mcp`."""

    def __init__(
        self,
        cli_path: Union[str, Path],
        env: Optional[dict[str, str]] = None,
        timeout: float = 5.0,
        use_argv0_alias: bool = False,
        args: Optional[list[str]] = None,
    ) -> None:
        self.cli_path = Path(cli_path)
        self.env = dict(env) if env is not None else os.environ.copy()
        self.timeout = float(timeout)
        self.use_argv0_alias = use_argv0_alias
        self.args = list(args) if args is not None else None
        self.process: Optional[subprocess.Popen[bytes]] = None
        self._msg_queue: queue.Queue[Union[dict[str, Any], BaseException, None]] = queue.Queue()
        self._stderr_lines: list[str] = []
        self._stderr_lock = threading.Lock()
        self._stdout_thread: Optional[threading.Thread] = None
        self._stderr_thread: Optional[threading.Thread] = None
        self._next_id = 1
        self._buffered_responses: dict[str, dict[str, Any]] = {}
        self.notifications: list[dict[str, Any]] = []
        self._alias_tmpdir: Optional[Path] = None

    def __enter__(self) -> McpStdioClient:
        return self.start()

    def __exit__(self, exc_type: Any, exc: Any, tb: Any) -> None:
        self.close()

    def start(self) -> McpStdioClient:
        if self.process is not None:
            return self

        if self.use_argv0_alias:
            sibling = self.cli_path.parent / "tether-mcp"
            extra = self.args or []
            if sibling.is_file() and os.access(sibling, os.X_OK):
                cmd = [str(sibling), *extra]
            else:
                self._alias_tmpdir = Path(tempfile.mkdtemp(prefix="te2e_mcp_alias_"))
                alias_link = self._alias_tmpdir / "tether-mcp"
                alias_link.symlink_to(self.cli_path.resolve())
                cmd = [str(alias_link), *extra]
        else:
            sub_args = self.args if self.args is not None else ["mcp"]
            cmd = [str(self.cli_path), *sub_args]

        self.process = subprocess.Popen(
            cmd,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            env=self.env,
            bufsize=0,
        )
        self._stdout_thread = threading.Thread(target=self._read_stdout_loop, daemon=True)
        self._stderr_thread = threading.Thread(target=self._read_stderr_loop, daemon=True)
        self._stdout_thread.start()
        self._stderr_thread.start()
        return self

    def close(self) -> None:
        proc = self.process
        if proc is None:
            return
        try:
            if proc.stdin and not proc.stdin.closed:
                proc.stdin.close()
        except OSError:
            pass
        try:
            proc.wait(timeout=2.0)
        except subprocess.TimeoutExpired:
            proc.terminate()
            try:
                proc.wait(timeout=2.0)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait(timeout=2.0)
        if self._stdout_thread is not None:
            self._stdout_thread.join(timeout=1.0)
        if self._stderr_thread is not None:
            self._stderr_thread.join(timeout=1.0)
        for stream in (proc.stdout, proc.stderr):
            if stream is not None:
                try:
                    stream.close()
                except OSError:
                    pass
        if self._alias_tmpdir is not None:
            shutil.rmtree(self._alias_tmpdir, ignore_errors=True)
            self._alias_tmpdir = None
        self.process = None

    def _read_stderr_loop(self) -> None:
        assert self.process is not None and self.process.stderr is not None
        try:
            while True:
                line = self.process.stderr.readline()
                if not line:
                    break
                decoded = line.decode("utf-8", errors="replace")
                with self._stderr_lock:
                    self._stderr_lines.append(decoded)
        except OSError:
            pass

    def _read_stdout_loop(self) -> None:
        assert self.process is not None and self.process.stdout is not None
        stdout = self.process.stdout
        try:
            while True:
                line = stdout.readline()
                if not line:
                    self._msg_queue.put(None)
                    break
                stripped = line.strip()
                if not stripped:
                    continue

                if re.match(rb"^[A-Za-z][A-Za-z0-9-]*\s*:", stripped):
                    headers: dict[bytes, bytes] = {}
                    first_k, first_v = stripped.split(b":", 1)
                    headers[first_k.strip().lower()] = first_v.strip()
                    eof_in_headers = False
                    while True:
                        hdr = stdout.readline()
                        if not hdr:
                            eof_in_headers = True
                            break
                        if hdr in (b"\r\n", b"\n") or not hdr.strip():
                            break
                        hdr_stripped = hdr.strip()
                        if b":" in hdr_stripped:
                            k, v = hdr_stripped.split(b":", 1)
                            headers[k.strip().lower()] = v.strip()

                    if eof_in_headers:
                        self._msg_queue.put(McpError("Unexpected EOF reading MCP headers"))
                        self._msg_queue.put(None)
                        break

                    length_raw = headers.get(b"content-length")
                    if length_raw is None:
                        self._msg_queue.put(McpError("Missing Content-Length header in framed MCP message"))
                        continue
                    try:
                        content_length = int(length_raw)
                    except ValueError:
                        self._msg_queue.put(McpError(f"Malformed Content-Length header: {length_raw!r}"))
                        continue
                    if content_length < 0:
                        self._msg_queue.put(McpError(f"Malformed Content-Length header (negative): {content_length}"))
                        continue

                    payload = self._read_exact(stdout, content_length)
                    if len(payload) < content_length:
                        self._msg_queue.put(McpError("Unexpected EOF reading Content-Length body"))
                        self._msg_queue.put(None)
                        break
                    text = payload.decode("utf-8")
                else:
                    text = stripped.decode("utf-8")

                try:
                    msg = json.loads(text)
                except json.JSONDecodeError as exc:
                    self._msg_queue.put(McpError(f"Invalid JSON from MCP server: {exc}: {text!r}"))
                    continue

                if not isinstance(msg, dict):
                    self._msg_queue.put(McpError(f"Expected JSON object from MCP server, got {type(msg).__name__}"))
                    continue
                self._msg_queue.put(msg)
        except Exception as exc:  # pragma: no cover - defensive reader guard
            self._msg_queue.put(exc)

    @staticmethod
    def _read_exact(stream: Any, length: int) -> bytes:
        chunks: list[bytes] = []
        remaining = length
        while remaining > 0:
            chunk = stream.read(remaining)
            if not chunk:
                break
            chunks.append(chunk)
            remaining -= len(chunk)
        return b"".join(chunks)

    def _write_raw_line(self, text: str) -> None:
        if self.process is None or self.process.stdin is None:
            raise McpError("MCP process is not running")
        line = text if text.endswith("\n") else (text + "\n")
        try:
            self.process.stdin.write(line.encode("utf-8"))
            self.process.stdin.flush()
        except OSError as exc:
            raise McpError(f"Failed writing to MCP stdin: {exc}") from exc

    def _write_json(self, obj: dict[str, Any]) -> None:
        self._write_raw_line(json.dumps(obj, separators=(",", ":")))

    def _read_message(self, timeout: Optional[float] = None) -> dict[str, Any]:
        eff_timeout = self.timeout if timeout is None else float(timeout)
        try:
            item = self._msg_queue.get(timeout=eff_timeout)
        except queue.Empty as exc:
            stderr_tail = self.stderr_output().strip()
            detail = f" (stderr: {stderr_tail})" if stderr_tail else ""
            raise McpError(f"Timed out waiting for MCP message after {eff_timeout}s{detail}") from exc

        if item is None:
            stderr_tail = self.stderr_output().strip()
            detail = f" (stderr: {stderr_tail})" if stderr_tail else ""
            raise McpError(f"MCP server closed stdout unexpectedly{detail}")
        if isinstance(item, BaseException):
            if isinstance(item, McpError):
                raise item
            raise McpError(str(item)) from item
        return item

    def request(
        self,
        method: str,
        params: Optional[dict[str, Any]] = None,
        req_id: Optional[Union[int, str]] = None,
        timeout: Optional[float] = None,
    ) -> dict[str, Any]:
        if req_id is None:
            req_id = self._next_id
            self._next_id += 1
        req_key = json.dumps(req_id)

        payload: dict[str, Any] = {
            "jsonrpc": "2.0",
            "id": req_id,
            "method": method,
        }
        if params is not None:
            payload["params"] = params
        self._write_json(payload)

        if req_key in self._buffered_responses:
            return self._buffered_responses.pop(req_key)

        deadline = time.monotonic() + (self.timeout if timeout is None else float(timeout))
        while True:
            remaining = max(0.01, deadline - time.monotonic())
            msg = self._read_message(timeout=remaining)
            if "id" not in msg or msg["id"] is None:
                # Server notification or error response without id
                if "error" in msg:
                    return msg
                self.notifications.append(msg)
                continue
            if msg["id"] == req_id:
                return msg
            self._buffered_responses[json.dumps(msg["id"])] = msg

    def notify(self, method: str, params: Optional[dict[str, Any]] = None) -> None:
        payload: dict[str, Any] = {
            "jsonrpc": "2.0",
            "method": method,
        }
        if params is not None:
            payload["params"] = params
        self._write_json(payload)

    def send_raw_json(
        self,
        obj_or_str: Union[dict[str, Any], str],
        expect_response: bool = True,
        timeout: Optional[float] = None,
    ) -> Optional[dict[str, Any]]:
        raw = (
            json.dumps(obj_or_str, separators=(",", ":"))
            if isinstance(obj_or_str, dict)
            else str(obj_or_str)
        )
        self._write_raw_line(raw)
        if not expect_response:
            return None
        return self._read_message(timeout=timeout)

    def initialize(
        self,
        protocol_version: str = "2024-11-05",
        client_name: str = "tether-e2e",
        client_version: str = "0.1.0",
    ) -> dict[str, Any]:
        resp = self.request(
            "initialize",
            params={
                "protocolVersion": protocol_version,
                "capabilities": {},
                "clientInfo": {
                    "name": client_name,
                    "version": client_version,
                },
            },
        )
        if "error" in resp:
            err = resp["error"]
            raise McpError(
                f"initialize failed: {err}",
                code=err.get("code") if isinstance(err, dict) else None,
                data=err.get("data") if isinstance(err, dict) else None,
                response=resp,
            )
        result = resp.get("result")
        return result if isinstance(result, dict) else {}

    def send_initialized(self) -> None:
        self.notify("notifications/initialized")

    def list_tools(self) -> list[dict[str, Any]]:
        resp = self.request("tools/list", params={})
        if "error" in resp:
            err = resp["error"]
            raise McpError(
                f"tools/list failed: {err}",
                code=err.get("code") if isinstance(err, dict) else None,
                data=err.get("data") if isinstance(err, dict) else None,
                response=resp,
            )
        result = resp.get("result") or {}
        tools = result.get("tools", [])
        return list(tools)

    def call_tool(
        self,
        name: str,
        arguments: Optional[dict[str, Any]] = None,
        check_error: bool = False,
    ) -> dict[str, Any]:
        resp = self.request(
            "tools/call",
            params={
                "name": name,
                "arguments": arguments if arguments is not None else {},
            },
        )
        if "error" in resp:
            err = resp["error"]
            if check_error:
                raise McpError(
                    f"tools/call {name} returned JSON-RPC error: {err}",
                    code=err.get("code") if isinstance(err, dict) else None,
                    data=err.get("data") if isinstance(err, dict) else None,
                    response=resp,
                )
            return {
                "isError": True,
                "error": err,
                "content": [],
                "jsonrpc_error": resp,
            }

        result = resp.get("result")
        if not isinstance(result, dict):
            result = {"value": result}
        if check_error and result.get("isError"):
            raise McpError(
                f"tools/call {name} returned tool error: {result}",
                response=resp,
            )
        return result

    def stderr_output(self) -> str:
        with self._stderr_lock:
            return "".join(self._stderr_lines)
