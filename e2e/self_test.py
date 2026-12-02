from __future__ import annotations

import ast
from concurrent.futures import ThreadPoolExecutor
import json
import os
import shutil
import socket
import sqlite3
import subprocess
import sys
import tempfile
import threading
import unittest
from unittest import mock
import urllib.error
import urllib.request
from pathlib import Path
from typing import Any, Optional


E2E_DIR = Path(__file__).resolve().parent
if str(E2E_DIR) not in sys.path:
    sys.path.insert(0, str(E2E_DIR))

from helpers import (  # noqa: E402
    AxProbe,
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


class _EphemeralUdsServer:
    """In-process AF_UNIX JSON-line server used strictly inside self_test.py."""

    def __init__(self, socket_path: Path) -> None:
        self.socket_path = socket_path
        self.received: list[dict[str, Any]] = []
        self.raw_received: list[bytes] = []
        self._stop_event = threading.Event()
        self._sock: Optional[socket.socket] = None
        self._thread: Optional[threading.Thread] = None

    def __enter__(self) -> _EphemeralUdsServer:
        self.socket_path.unlink(missing_ok=True)
        self._sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self._sock.bind(str(self.socket_path))
        self._sock.listen(16)
        self._sock.settimeout(0.1)
        self._thread = threading.Thread(target=self._serve, daemon=True)
        self._thread.start()
        return self

    def __exit__(self, exc_type: Any, exc: Any, tb: Any) -> None:
        self._stop_event.set()
        if self._thread is not None:
            self._thread.join(timeout=2.0)
        if self._sock is not None:
            try:
                self._sock.close()
            except OSError:
                pass
        self.socket_path.unlink(missing_ok=True)

    def _serve(self) -> None:
        assert self._sock is not None
        while not self._stop_event.is_set():
            try:
                conn, _ = self._sock.accept()
            except socket.timeout:
                continue
            except OSError:
                break
            with conn:
                data = conn.recv(65536)
                if not data:
                    continue
                self.raw_received.append(data)
                line = data.split(b"\n", 1)[0]
                try:
                    req = json.loads(line.decode("utf-8"))
                except (UnicodeDecodeError, json.JSONDecodeError):
                    resp = {"id": None, "ok": False, "result": None, "error": "invalid_json"}
                    conn.sendall((json.dumps(resp) + "\n").encode("utf-8"))
                    continue

                self.received.append(req)
                method = req.get("method")
                params = req.get("params") or {}
                req_id = req.get("id")

                if method == "ping":
                    resp = {"id": req_id, "ok": True, "result": {"version": "0.1.0", "pid": os.getpid()}, "error": None}
                elif method == "ingest_hook_event":
                    resp = {"id": req_id, "ok": True, "result": {"accepted": True, "event_name": params.get("event_name")}, "error": None}
                elif method == "mcp_list_todos":
                    resp = {"id": req_id, "ok": True, "result": {"todos": [{"id": "t1", "title": "Sample TODO"}]}, "error": None}
                elif method == "mcp_bind_session":
                    resp = {"id": req_id, "ok": True, "result": {"bound": True, "session_id": params.get("external_session_id")}, "error": None}
                elif method == "mcp_report_status":
                    if params.get("state") == "done":
                        resp = {"id": req_id, "ok": False, "result": None, "error": "human_only_done"}
                    else:
                        resp = {"id": req_id, "ok": True, "result": {"state": params.get("state")}, "error": None}
                elif method == "get_snapshot":
                    resp = {
                        "id": req_id,
                        "ok": True,
                        "result": {
                            "counts": {"attention": 1, "running": 2, "in_review": 0},
                            "projects": [],
                            "tasks": [],
                            "sessions": [],
                            "wild_sessions": [],
                            "rules": [],
                        },
                        "error": None,
                    }
                else:
                    resp = {"id": req_id, "ok": False, "result": None, "error": f"unknown_method:{method}"}

                conn.sendall((json.dumps(resp) + "\n").encode("utf-8"))


_EPHEMERAL_MCP_SCRIPT = r"""#!/usr/bin/env python3
from __future__ import annotations
import json
import os
import sys

def emit(obj, content_length=False, content_type_first=False, override_content_length=None):
    raw = json.dumps(obj, separators=(",", ":"))
    if content_length or content_type_first or override_content_length is not None:
        payload = raw.encode("utf-8")
        length_val = len(payload) if override_content_length is None else override_content_length
        if content_type_first:
            sys.stdout.write(
                f"Content-Type: application/vscode-jsonrpc; charset=utf-8\r\n"
                f"Content-Length: {length_val}\r\n\r\n"
            )
        else:
            sys.stdout.write(f"Content-Length: {length_val}\r\n\r\n")
        sys.stdout.flush()
        if override_content_length is None:
            sys.stdout.buffer.write(payload)
            sys.stdout.buffer.flush()
    else:
        sys.stdout.write(raw + "\n")
        sys.stdout.flush()

argv0 = os.path.basename(sys.argv[0])
if argv0 != "tether-mcp" and (len(sys.argv) < 2 or sys.argv[1] != "mcp"):
    sys.stderr.write("Expected mcp subcommand or tether-mcp argv[0]\n")
    sys.exit(2)

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    try:
        msg = json.loads(line)
    except json.JSONDecodeError:
        emit({"jsonrpc": "2.0", "id": None, "error": {"code": -32700, "message": "Parse error"}})
        continue
    method = msg.get("method")
    req_id = msg.get("id")
    params = msg.get("params") or {}
    if method == "initialize":
        emit({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": params.get("protocolVersion", "2024-11-05"),
                "serverInfo": {"name": "ephemeral-tether-mcp", "version": "0.1.0"},
                "capabilities": {"tools": {}},
            },
        })
    elif method == "notifications/initialized":
        continue
    elif method == "tools/list":
        emit({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "tools": [
                    {"name": "tether_bind_session", "description": "Bind session"},
                    {"name": "tether_report_status", "description": "Report status"},
                    {"name": "tether_list_todos", "description": "List todos"},
                ]
            },
        })
    elif method == "tools/call":
        name = params.get("name")
        args = params.get("arguments") or {}
        if name == "tether_report_status" and args.get("state") == "done":
            emit({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {"isError": True, "content": [{"type": "text", "text": "done is human-only"}]},
            })
        elif name in ("tether_bind_session", "tether_report_status", "tether_list_todos"):
            emit(
                {
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": {
                        "isError": False,
                        "content": [{"type": "text", "text": json.dumps({"tool": name, "args": args, "argv0": argv0})}],
                    },
                },
                content_length=(name == "tether_list_todos"),
                content_type_first=bool(args.get("content_type_first")),
                override_content_length=args.get("override_content_length"),
            )
        else:
            emit({"jsonrpc": "2.0", "id": req_id, "error": {"code": -32601, "message": f"Unknown tool: {name}"}})
    else:
        emit({"jsonrpc": "2.0", "id": req_id, "error": {"code": -32601, "message": f"Method not found: {method}"}})
"""


class TestIpcClientWithEphemeralUdsServer(unittest.TestCase):
    def test_all_ipc_methods_and_raw_error_paths(self) -> None:
        sock_path = make_short_socket_path("te2e_st")
        self.assertLess(len(str(sock_path).encode("utf-8")), 96)

        with _EphemeralUdsServer(sock_path) as server:
            client = IpcClient(sock_path, timeout=2.0)

            ping_res = client.ping()
            self.assertEqual(ping_res["version"], "0.1.0")

            hook_res = client.ingest_hook_event(
                agent_type="codex",
                event_name="Stop",
                external_session_id="sess-1",
                cwd="/tmp/repo",
                last_assistant_message="Opened https://github.com/org/repo/pull/42",
            )
            self.assertTrue(hook_res["accepted"])

            todos_res = client.mcp_list_todos(project="Tether", include_done=False)
            self.assertEqual(todos_res["todos"][0]["id"], "t1")

            bind_res = client.mcp_bind_session(
                task_id_or_title="t1",
                external_session_id="sess-1",
                agent_type="codex",
                workspace_path="/tmp/repo",
                environment_mode="local",
                label="backend",
            )
            self.assertTrue(bind_res["bound"])

            status_res = client.mcp_report_status(
                external_session_id="sess-1",
                agent_type="codex",
                state="turn_done",
                urls=["https://github.com/org/repo/pull/42"],
            )
            self.assertEqual(status_res["state"], "turn_done")

            err_env = client.mcp_report_status(
                external_session_id="sess-1",
                agent_type="codex",
                state="done",
                check=False,
            )
            self.assertFalse(err_env["ok"])
            self.assertEqual(err_env["error"], "human_only_done")

            with self.assertRaises(IpcError):
                client.mcp_report_status(
                    external_session_id="sess-1",
                    agent_type="codex",
                    state="done",
                    check=True,
                )

            snap = client.get_snapshot()
            self.assertEqual(snap["counts"]["attention"], 1)

            raw_resp = client.send_raw(b"{malformed-json\n")
            self.assertIn(b"invalid_json", raw_resp)
            self.assertGreaterEqual(len(server.received), 6)

        self.assertFalse(sock_path.exists())


class TestMcpStdioClientWithEphemeralScript(unittest.TestCase):
    def test_mcp_stdio_and_argv0_alias(self) -> None:
        with tempfile.TemporaryDirectory(prefix="te2e_st_mcp_") as tmp_dir:
            script_path = Path(tmp_dir) / "tether"
            script_path.write_text(_EPHEMERAL_MCP_SCRIPT, encoding="utf-8")
            os.chmod(script_path, 0o755)

            with McpStdioClient(script_path, timeout=3.0) as client:
                init_res = client.initialize()
                self.assertEqual(init_res["serverInfo"]["name"], "ephemeral-tether-mcp")
                client.send_initialized()

                tools = client.list_tools()
                names = {t["name"] for t in tools}
                self.assertEqual(
                    names,
                    {"tether_bind_session", "tether_report_status", "tether_list_todos"},
                )

                bind_res = client.call_tool(
                    "tether_bind_session",
                    {"task_id_or_title": "Fix bug", "external_session_id": "s-1", "agent_type": "codex"},
                    check_error=True,
                )
                self.assertFalse(bind_res["isError"])

                # Content-Length framed response test
                list_res = client.call_tool("tether_list_todos", {"include_done": False}, check_error=True)
                self.assertIn("tether_list_todos", list_res["content"][0]["text"])

                with self.assertRaises(McpError):
                    client.call_tool(
                        "tether_report_status",
                        {"external_session_id": "s-1", "agent_type": "codex", "state": "done"},
                        check_error=True,
                    )

                malformed_resp = client.send_raw_json("{bad json")
                self.assertIsNotNone(malformed_resp)
                assert malformed_resp is not None
                self.assertEqual(malformed_resp["error"]["code"], -32700)

            with McpStdioClient(script_path, timeout=3.0, use_argv0_alias=True) as alias_client:
                alias_client.initialize()
                alias_client.send_initialized()
                res = alias_client.call_tool("tether_list_todos", {}, check_error=True)
                payload = json.loads(res["content"][0]["text"])
                self.assertEqual(payload["argv0"], "tether-mcp")

    def test_mcp_header_order_and_negative_content_length(self) -> None:
        with tempfile.TemporaryDirectory(prefix="te2e_st_mcp_hdr_") as tmp_dir:
            script_path = Path(tmp_dir) / "tether"
            script_path.write_text(_EPHEMERAL_MCP_SCRIPT, encoding="utf-8")
            os.chmod(script_path, 0o755)

            with McpStdioClient(script_path, timeout=3.0) as client:
                client.initialize()
                client.send_initialized()

                ct_first = client.call_tool(
                    "tether_list_todos",
                    {"content_type_first": True},
                    check_error=True,
                )
                ct_payload = json.loads(ct_first["content"][0]["text"])
                self.assertTrue(ct_payload["args"]["content_type_first"])

                with self.assertRaises(McpError) as ctx:
                    client.call_tool(
                        "tether_list_todos",
                        {"content_type_first": True, "override_content_length": -5},
                        check_error=True,
                    )
                self.assertIn("Malformed Content-Length", str(ctx.exception))


class TestIsolatedTetherEnv(unittest.TestCase):
    def test_isolation_require_binaries_and_run_cli(self) -> None:
        with IsolatedTetherEnv(
            app_path="/nonexistent/Tether.app",
            cli_path="/nonexistent/tether",
        ) as env:
            sock_str = str(env.socket_path)
            self.assertLess(len(sock_str.encode("utf-8")), 96)
            self.assertNotEqual(env.home_dir, Path.home())
            self.assertTrue(env.home_dir.is_dir())
            self.assertTrue((env.home_dir / ".codex").is_dir())
            self.assertTrue((env.home_dir / ".gemini" / "antigravity" / "daemon").is_dir())

            env_map = env.env()
            self.assertEqual(env_map["HOME"], str(env.home_dir))
            self.assertEqual(env_map["TETHER_DB_PATH"], str(env.db_path))
            self.assertEqual(env_map["TETHER_SOCKET_PATH"], str(env.socket_path))

            with self.assertRaises(AssertionError):
                env.require_binaries(need_app=True, need_cli=False)
            with self.assertRaises(AssertionError):
                env.require_binaries(need_app=False, need_cli=True)

            root_dir = env.root_dir
            sock_path = env.socket_path

        self.assertFalse(root_dir.exists())
        self.assertFalse(sock_path.exists())

        with tempfile.TemporaryDirectory(prefix="te2e_st_cli_") as tmp_dir:
            fake_cli = Path(tmp_dir) / "tether"
            fake_cli.write_text(
                f"#!{sys.executable}\n"
                "import os, sys\n"
                "print(os.environ.get('TETHER_SOCKET_PATH', ''))\n"
                "sys.stderr.write(os.path.basename(sys.argv[0]))\n",
                encoding="utf-8",
            )
            os.chmod(fake_cli, 0o755)
            with IsolatedTetherEnv(app_path="/nonexistent/Tether.app", cli_path=fake_cli) as env2:
                rc, out, err, elapsed_ms = env2.run_cli(["status"], argv0_alias="tether-ctl")
                self.assertEqual(rc, 0)
                self.assertEqual(out.strip(), str(env2.socket_path))
                self.assertEqual(err.strip(), "tether-ctl")
                self.assertGreater(elapsed_ms, 0.0)

                non_exec_ctl = Path(tmp_dir) / "tether-ctl"
                non_exec_ctl.write_text("#!/bin/sh\n", encoding="utf-8")
                os.chmod(non_exec_ctl, 0o644)
                bins_non_exec = discover_binaries(app_path="/nonexistent/Tether.app", cli_path=fake_cli)
                self.assertIsNone(bins_non_exec.ctl_path)

                os.chmod(non_exec_ctl, 0o755)
                bins_exec = discover_binaries(app_path="/nonexistent/Tether.app", cli_path=fake_cli)
                self.assertEqual(bins_exec.ctl_path, non_exec_ctl)

    def test_discover_binaries_standalone_executable_sibling(self) -> None:
        with tempfile.TemporaryDirectory(prefix="te2e_st_standalone_") as tmp_dir:
            tmp_root = Path(tmp_dir)
            empty_repo = tmp_root / "repo"
            empty_repo.mkdir()
            direct_bin = tmp_root / "direct_bin"
            direct_bin.mkdir()
            standalone_app = direct_bin / "TetherApp"
            sibling_cli = direct_bin / "tether"
            standalone_app.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
            sibling_cli.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
            os.chmod(standalone_app, 0o755)
            os.chmod(sibling_cli, 0o755)

            bins = discover_binaries(repo_root=empty_repo, app_path=standalone_app, use_env=False)
            self.assertIsNone(bins.app_bundle)
            self.assertEqual(bins.app_executable, standalone_app)
            self.assertEqual(bins.cli_path, sibling_cli)

            # Standalone "Tether" without a distinct "tether" must not collide on APFS
            collide_dir = tmp_root / "collide_bin"
            collide_dir.mkdir()
            tether_app_exe = collide_dir / "Tether"
            tether_app_exe.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
            os.chmod(tether_app_exe, 0o755)
            bins_no_cli = discover_binaries(repo_root=empty_repo, app_path=tether_app_exe, use_env=False)
            self.assertIsNone(bins_no_cli.cli_path)

    def test_apfs_case_insensitive_bundle_collision_discovery_and_runner(self) -> None:
        with tempfile.TemporaryDirectory(prefix="te2e_st_apfs_") as tmp_dir:
            repo_dir = Path(tmp_dir)
            macos_dir = repo_dir / "build" / "Tether.app" / "Contents" / "MacOS"
            bin_dir = repo_dir / "build" / "bin"
            macos_dir.mkdir(parents=True)
            bin_dir.mkdir(parents=True)

            app_exec = macos_dir / "Tether"
            app_exec.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
            os.chmod(app_exec, 0o755)

            # Without build/bin/tether, Contents/MacOS/tether must NOT collide with Contents/MacOS/Tether
            bins_missing_cli = discover_binaries(repo_root=repo_dir, use_env=False)
            self.assertEqual(bins_missing_cli.app_executable, app_exec)
            self.assertIsNone(bins_missing_cli.cli_path)
            with IsolatedTetherEnv(repo_root=repo_dir, use_env=False) as env_missing:
                with self.assertRaises(AssertionError):
                    env_missing.require_binaries(need_app=True, need_cli=True)

            cli_exec = bin_dir / "tether"
            ctl_exec = bin_dir / "tether-ctl"
            mcp_exec = bin_dir / "tether-mcp"
            for tool in (cli_exec, ctl_exec, mcp_exec):
                tool.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
                os.chmod(tool, 0o755)

            bins = discover_binaries(repo_root=repo_dir, use_env=False)
            self.assertEqual(bins.app_bundle, repo_dir / "build" / "Tether.app")
            self.assertEqual(bins.app_executable, app_exec)
            self.assertEqual(bins.cli_path, cli_exec)
            self.assertEqual(bins.ctl_path, ctl_exec)
            self.assertEqual(bins.mcp_path, mcp_exec)
            self.assertIsNotNone(bins.cli_path)
            assert bins.cli_path is not None
            self.assertFalse(os.path.samefile(bins.cli_path, app_exec))

            # Verify run_e2e.sh resolves TETHER_CLI_PATH to build/bin/tether (not Contents/MacOS/tether)
            tmp_e2e = repo_dir / "e2e"
            tmp_tier1 = tmp_e2e / "tier1"
            tmp_tier1.mkdir(parents=True)
            tmp_runner = tmp_e2e / "run_e2e.sh"
            shutil.copy2(E2E_DIR / "run_e2e.sh", tmp_runner)
            os.chmod(tmp_runner, 0o755)
            (tmp_tier1 / "__init__.py").write_text("", encoding="utf-8")
            (tmp_tier1 / "test_cli_resolution.py").write_text(
                "import os, unittest\n"
                "class TestCliRes(unittest.TestCase):\n"
                "    def test_resolved_cli(self):\n"
                f"        self.assertEqual(os.environ.get('TETHER_CLI_PATH'), {str(cli_exec)!r})\n"
                f"        self.assertFalse(os.path.samefile(os.environ['TETHER_CLI_PATH'], {str(app_exec)!r}))\n",
                encoding="utf-8",
            )

            clean_env = {
                k: v
                for k, v in os.environ.items()
                if k not in ("TETHER_APP_PATH", "TETHER_E2E_APP_PATH", "TETHER_CLI_PATH", "TETHER_E2E_CLI_PATH")
            }
            runner_ok = subprocess.run(
                [str(tmp_runner), "--tier", "1", "-v"],
                capture_output=True,
                text=True,
                env=clean_env,
                check=False,
            )
            self.assertEqual(
                runner_ok.returncode,
                0,
                msg=f"run_e2e.sh failed:\nstdout:\n{runner_ok.stdout}\nstderr:\n{runner_ok.stderr}",
            )
            self.assertIn(f"Tether CLI: {cli_exec}", runner_ok.stdout)

            # Contents/Helpers/tether is also a valid distinct candidate inside .app
            helpers_dir = repo_dir / "build" / "Tether.app" / "Contents" / "Helpers"
            helpers_dir.mkdir(parents=True)
            helpers_cli = helpers_dir / "tether"
            helpers_cli.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
            os.chmod(helpers_cli, 0o755)
            bins_helpers = discover_binaries(repo_root=repo_dir, use_env=False)
            self.assertEqual(bins_helpers.cli_path, helpers_cli)

            # Removing both real CLIs must make run_e2e.sh fail rather than collide with Contents/MacOS/Tether
            helpers_cli.unlink()
            cli_exec.unlink()
            runner_missing = subprocess.run(
                [str(tmp_runner), "--tier", "1"],
                capture_output=True,
                text=True,
                env=clean_env,
                check=False,
            )
            self.assertNotEqual(runner_missing.returncode, 0)
            self.assertIn("Missing tether CLI binary", runner_missing.stderr)

    def test_discover_binaries_use_env_isolation_and_honoring(self) -> None:
        with tempfile.TemporaryDirectory(prefix="te2e_st_env_") as tmp_dir:
            tmp_root = Path(tmp_dir)
            synthetic_repo = tmp_root / "synthetic_repo"
            syn_app_exec = synthetic_repo / "build" / "Tether.app" / "Contents" / "MacOS" / "Tether"
            syn_app_exec.parent.mkdir(parents=True)
            syn_app_exec.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
            os.chmod(syn_app_exec, 0o755)

            env_override_dir = tmp_root / "env_override"
            env_app_bundle = env_override_dir / "Custom.app"
            env_app_exec = env_app_bundle / "Contents" / "MacOS" / "Tether"
            env_app_exec.parent.mkdir(parents=True)
            env_app_exec.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
            os.chmod(env_app_exec, 0o755)

            env_cli = env_override_dir / "bin" / "tether"
            env_cli.parent.mkdir(parents=True)
            env_cli.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
            os.chmod(env_cli, 0o755)

            explicit_cli = tmp_root / "explicit" / "tether"
            explicit_cli.parent.mkdir(parents=True)
            explicit_cli.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
            os.chmod(explicit_cli, 0o755)

            exported_vars = {
                "TETHER_APP_PATH": str(env_app_bundle),
                "TETHER_E2E_APP_PATH": str(env_app_bundle),
                "TETHER_CLI_PATH": str(env_cli),
                "TETHER_E2E_CLI_PATH": str(env_cli),
            }
            with mock.patch.dict(os.environ, exported_vars, clear=False):
                # Synthetic repo with use_env=False ignores all 4 exported TETHER_*_PATH vars
                syn_bins = discover_binaries(repo_root=synthetic_repo, use_env=False)
                self.assertEqual(syn_bins.app_bundle, synthetic_repo / "build" / "Tether.app")
                self.assertEqual(syn_bins.app_executable, syn_app_exec)
                self.assertIsNone(syn_bins.cli_path)

                # Explicit arguments still take effect when use_env=False
                syn_explicit = discover_binaries(
                    repo_root=synthetic_repo,
                    cli_path=explicit_cli,
                    use_env=False,
                )
                self.assertEqual(syn_explicit.cli_path, explicit_cli)

                # IsolatedTetherEnv(repo_root=...) defaults use_env to False
                with IsolatedTetherEnv(repo_root=synthetic_repo) as syn_env:
                    self.assertEqual(syn_env.binaries.app_executable, syn_app_exec)
                    self.assertIsNone(syn_env.binaries.cli_path)
                    with self.assertRaises(AssertionError):
                        syn_env.require_binaries(need_app=True, need_cli=True)

                # Default discover_binaries() (repo_root=None, use_env=True) honors exported env vars
                default_bins = discover_binaries()
                self.assertEqual(default_bins.app_bundle, env_app_bundle)
                self.assertEqual(default_bins.app_executable, env_app_exec)
                self.assertEqual(default_bins.cli_path, env_cli)

                # Default IsolatedTetherEnv() (repo_root=None) continues honoring exported env vars
                with IsolatedTetherEnv() as default_env:
                    self.assertEqual(default_env.binaries.app_bundle, env_app_bundle)
                    self.assertEqual(default_env.binaries.app_executable, env_app_exec)
                    self.assertEqual(default_env.binaries.cli_path, env_cli)


class TestMockAntigravityServer(unittest.TestCase):
    def _post_rpc(
        self,
        port: int,
        method: str,
        body: dict[str, Any],
        csrf_token: str,
    ) -> tuple[int, dict[str, Any]]:
        url = f"http://127.0.0.1:{port}/exa.language_server_pb.LanguageServerService/{method}"
        req = urllib.request.Request(
            url,
            data=json.dumps(body).encode("utf-8"),
            headers={
                "Content-Type": "application/json",
                "x-codeium-csrf-token": csrf_token,
            },
            method="POST",
        )
        try:
            with urllib.request.urlopen(req, timeout=3.0) as resp:
                return resp.status, json.loads(resp.read().decode("utf-8"))
        except urllib.error.HTTPError as err:
            return err.code, json.loads(err.read().decode("utf-8"))

    def test_connect_rpc_db_and_app_storage(self) -> None:
        with IsolatedTetherEnv() as env:
            with MockAntigravityServer(env.home_dir) as srv:
                self.assertTrue(srv.hub_path.is_file())
                hub_data = json.loads(srv.hub_path.read_text(encoding="utf-8"))
                self.assertEqual(hub_data["httpPort"], srv.port)
                self.assertEqual(hub_data["csrfToken"], srv.csrf_token)

                stale_path = srv.write_stale_hub(dead_pid=999998, dead_port=1)
                self.assertTrue(stale_path.is_file())

                srv.add_project("proj-1", "Tether", ["file:///tmp/tether"])
                srv.add_environment("env-ssh", ["file:///workspace/tether"], warning="")
                srv.add_trajectory(
                    conversation_id="conv-1",
                    title="Existing Cascade",
                    status="CASCADE_RUN_STATUS_IDLE",
                    workspace_uris=["file:///tmp/tether"],
                    project_id="proj-1",
                    write_lock=True,
                )
                srv.write_ssh_windows(["gpu-dev-l40s-container"])

                # Verify 9-table WAL conversation_summaries.db readable via ?mode=ro
                with sqlite3.connect(f"file:{srv.db_path}?mode=ro", uri=True) as conn:
                    tables = {
                        row[0]
                        for row in conn.execute("SELECT name FROM sqlite_master WHERE type='table'").fetchall()
                    }
                    self.assertEqual(len(tables), 9)
                    self.assertIn("conversation_summaries", tables)
                    self.assertIn("conversation_parents", tables)
                    self.assertIn("conversations_fts", tables)
                    self.assertIn("search_schema_version", tables)
                    row = conn.execute(
                        "SELECT title, status FROM conversation_summaries WHERE conversation_id = 'conv-1'"
                    ).fetchone()
                    self.assertEqual(row, ("Existing Cascade", "CASCADE_RUN_STATUS_IDLE"))

                # Verify JSON-in-JSON app_storage.json quirk
                app_storage = json.loads(srv.app_storage_path.read_text(encoding="utf-8"))
                self.assertIsInstance(app_storage["projectsOrder"], str)
                self.assertEqual(json.loads(app_storage["projectsOrder"]), ["proj-1"])
                self.assertIsInstance(app_storage["ssh.recentHosts"], str)
                self.assertEqual(json.loads(app_storage["ssh.recentHosts"]), ["gpu-dev-l40s-container"])

                # Verify CSRF rejection
                status_unauth, _ = self._post_rpc(srv.port, "ListProjects", {}, "wrong-token")
                self.assertEqual(status_unauth, 401)

                # Verify all Connect-RPC endpoints
                s1, r1 = self._post_rpc(srv.port, "ListProjects", {}, srv.csrf_token)
                self.assertEqual(s1, 200)
                self.assertIn("proj-1", r1["projectIds"])

                s1b, r1b = self._post_rpc(srv.port, "ReadProjects", {"ids": ["proj-1"]}, srv.csrf_token)
                self.assertEqual(s1b, 200)
                self.assertEqual(r1b["projects"][0]["name"], "Tether")

                s2, r2 = self._post_rpc(
                    srv.port,
                    "ListEnvironments",
                    {"backend": "BACKEND_TYPE_REMOTE_AICODE"},
                    srv.csrf_token,
                )
                self.assertEqual(s2, 200)
                self.assertEqual(r2["environments"][0]["environmentId"], "env-ssh")

                s3, r3 = self._post_rpc(
                    srv.port,
                    "StartCascade",
                    {"workspaceUris": ["file:///tmp/tether"], "projectEnvConfig": {"projectId": "proj-1"}},
                    srv.csrf_token,
                )
                self.assertEqual(s3, 200)
                cid = r3["cascadeId"]

                s4, _ = self._post_rpc(
                    srv.port,
                    "SendUserCascadeMessage",
                    {"cascadeId": cid, "items": [{"text": "Implement tests"}]},
                    srv.csrf_token,
                )
                self.assertEqual(s4, 200)

                s5, r5 = self._post_rpc(srv.port, "GetAllCascadeTrajectories", {}, srv.csrf_token)
                self.assertEqual(s5, 200)
                self.assertEqual(r5["trajectorySummaries"][cid]["status"], "CASCADE_RUN_STATUS_RUNNING")

                s6, _ = self._post_rpc(srv.port, "SmartFocusConversation", {"cascadeId": cid}, srv.csrf_token)
                self.assertEqual(s6, 200)

                srv.set_method_error("ListEnvironments", 501, "Not Implemented")
                s_err, _ = self._post_rpc(srv.port, "ListEnvironments", {}, srv.csrf_token)
                self.assertEqual(s_err, 501)

                self.assertGreaterEqual(len(srv.get_requests("SmartFocusConversation")), 1)

            # Verify include_https_port=False, unknown_cascade_404=True, and stop(remove_hub=True)
            srv_opts = MockAntigravityServer(
                env.home_dir,
                pid=os.getpid() + 100000,
                include_https_port=False,
                unknown_cascade_404=True,
            ).start()
            try:
                hub_no_https = json.loads(srv_opts.hub_path.read_text(encoding="utf-8"))
                self.assertNotIn("httpsPort", hub_no_https)
                self.assertEqual(hub_no_https["httpPort"], srv_opts.port)
                s_unknown, r_unknown = self._post_rpc(
                    srv_opts.port,
                    "SendUserCascadeMessage",
                    {"cascadeId": "missing-cascade", "items": [{"text": "hi"}]},
                    srv_opts.csrf_token,
                )
                self.assertEqual(s_unknown, 404)
                self.assertEqual(r_unknown["code"], "not_found")
            finally:
                srv_opts.stop(remove_hub=True)
            self.assertFalse(srv_opts.hub_path.exists())

    def test_concurrent_list_projects_burst(self) -> None:
        with IsolatedTetherEnv() as env:
            with MockAntigravityServer(env.home_dir) as srv:
                srv.add_project("proj-burst", "Burst", ["file:///tmp/burst"])

                def _call_once(_: int) -> tuple[int, dict[str, Any]]:
                    return self._post_rpc(srv.port, "ListProjects", {}, srv.csrf_token)

                with ThreadPoolExecutor(max_workers=12) as pool:
                    results = list(pool.map(_call_once, range(30)))

                self.assertEqual(len(results), 30)
                for status, payload in results:
                    self.assertEqual(status, 200)
                    self.assertIn("proj-burst", payload["projectIds"])

    def test_concurrent_trajectory_status_and_get_all_trajectories(self) -> None:
        with IsolatedTetherEnv() as env:
            with MockAntigravityServer(env.home_dir) as srv:
                conv_ids = [f"conv-race-{i}" for i in range(6)]
                for cid in conv_ids:
                    srv.add_trajectory(
                        conversation_id=cid,
                        title=f"Race {cid}",
                        status="CASCADE_RUN_STATUS_IDLE",
                        workspace_uris=["file:///tmp/race"],
                        waiting_steps=[{"step": 1}],
                        write_to_db=False,
                    )

                errors: list[Exception] = []
                stop_writers = threading.Event()

                def _writer(worker_idx: int) -> None:
                    try:
                        for step in range(80):
                            if stop_writers.is_set():
                                break
                            cid = conv_ids[(worker_idx + step) % len(conv_ids)]
                            if step % 2 == 0:
                                srv.set_trajectory_status(
                                    cid,
                                    "CASCADE_RUN_STATUS_WAITING_FOR_USER",
                                    waiting_steps=[{"step": step, "worker": worker_idx}],
                                    update_db=False,
                                )
                            else:
                                srv.set_trajectory_status(
                                    cid,
                                    "CASCADE_RUN_STATUS_RUNNING",
                                    waiting_steps=None,
                                    update_db=False,
                                )
                    except Exception as exc:  # noqa: BLE001
                        errors.append(exc)

                def _reader(_: int) -> tuple[int, dict[str, Any]]:
                    return self._post_rpc(srv.port, "GetAllCascadeTrajectories", {}, srv.csrf_token)

                writer_threads = [threading.Thread(target=_writer, args=(idx,)) for idx in range(3)]
                for t in writer_threads:
                    t.start()
                try:
                    with ThreadPoolExecutor(max_workers=8) as pool:
                        results = list(pool.map(_reader, range(80)))
                finally:
                    stop_writers.set()
                    for t in writer_threads:
                        t.join(timeout=5.0)

                self.assertEqual(errors, [])
                self.assertEqual(len(results), 80)
                for status, payload in results:
                    self.assertEqual(status, 200)
                    summaries = payload["trajectorySummaries"]
                    self.assertEqual(set(summaries.keys()), set(conv_ids))


class TestMockCodexEnv(unittest.TestCase):
    def test_codex_fixtures_and_cli_wrapper(self) -> None:
        with IsolatedTetherEnv() as env:
            codex = MockCodexEnv(env.home_dir, bin_dir=env.bin_dir).init_all(include_third_party_hooks=True)

            hooks = codex.read_hooks_json()
            self.assertEqual(
                set(hooks["hooks"].keys()),
                set(THIRD_PARTY_HOOKS_FIXTURE["hooks"].keys()),
            )

            codex.add_local_project("local-p1", "repos", ["/Users/dev/repos"])
            codex.add_remote_project(
                "remote-p1",
                "remote-ssh-discovered:dev-box",
                "/workspace/proj",
                "proj",
                alias="dev-box",
            )
            codex.add_thread(
                thread_id="019eafac-4cc1-7382-bd2a-094287488307",
                cwd="/Users/dev/repos",
                title="Analyze performance",
                project_id="local-p1",
            )
            codex.add_spawn_edge("019eafac-4cc1-7382-bd2a-094287488307", "child-1", status="open")

            with sqlite3.connect(f"file:{codex.db_path}?immutable=1", uri=True) as conn:
                tables = {
                    row[0]
                    for row in conn.execute("SELECT name FROM sqlite_master WHERE type='table'").fetchall()
                }
                self.assertTrue({"threads", "projects", "project_roots", "thread_spawn_edges", "thread_sections"}.issubset(tables))
                row = conn.execute("SELECT title, project_id FROM threads").fetchone()
                self.assertEqual(row, ("Analyze performance", "local-p1"))

            proc = subprocess.run(
                [str(codex.mock_bin_path), "exec", "--json", "hello"],
                input="prompt body",
                capture_output=True,
                text=True,
                env=env.env(),
                check=False,
            )
            self.assertEqual(proc.returncode, 0)
            invocations = codex.get_cli_invocations()
            self.assertEqual(len(invocations), 1)
            self.assertEqual(invocations[0]["argv"], ["exec", "--json", "hello"])
            self.assertEqual(invocations[0]["stdin"], "prompt body")

        with IsolatedTetherEnv() as env_no_cli:
            codex_no_cli = MockCodexEnv(env_no_cli.home_dir, bin_dir=env_no_cli.bin_dir).init_all(
                include_third_party_hooks=False,
                install_mock_cli=False,
            )
            self.assertTrue(codex_no_cli.db_path.is_file())
            self.assertTrue(codex_no_cli.global_state_path.is_file())
            self.assertFalse(codex_no_cli.hooks_path.exists())
            self.assertFalse(codex_no_cli.mock_bin_path.exists())


class TestAxProbeCompileAndTrusted(unittest.TestCase):
    def test_ax_probe_compile_swift6_and_check_trusted(self) -> None:
        probe_bin = ensure_ax_probe(force_rebuild=True)
        self.assertTrue(probe_bin.is_file())
        self.assertTrue(os.access(probe_bin, os.X_OK))

        probe = AxProbe(binary_path=probe_bin)
        trusted = probe.check_trusted()
        self.assertIn("trusted", trusted)
        self.assertIsInstance(trusted["trusted"], bool)

        # Verify dead-PID resolution fails cleanly instead of returning a bogus handle
        dead_proc = subprocess.Popen(["/usr/bin/true"])
        dead_proc.wait(timeout=5.0)
        dead_probe = AxProbe(pid=dead_proc.pid, binary_path=probe_bin)
        self.assertEqual(dead_probe.list_windows(check=False), [])
        with self.assertRaises(RuntimeError):
            dead_probe.list_windows(check=True)

        # Verify Swift 6 strict compilation with zero warnings
        src = E2E_DIR / "helpers" / "ax_probe.swift"
        with tempfile.TemporaryDirectory(prefix="te2e_ax_s6_") as tmp_dir:
            out_bin = Path(tmp_dir) / "ax_probe_s6"
            proc = subprocess.run(
                ["swiftc", "-O", "-swift-version", "6", str(src), "-o", str(out_bin)],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(proc.returncode, 0, msg=f"swiftc failed:\n{proc.stderr}")
            self.assertEqual(proc.stderr.strip(), "", msg=f"Unexpected swiftc warnings:\n{proc.stderr}")

    def test_ax_probe_help_and_unknown_subcommand_exit_codes(self) -> None:
        probe_bin = ensure_ax_probe()

        for help_flag in ("--help", "-h"):
            help_proc = subprocess.run(
                [str(probe_bin), help_flag],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(help_proc.returncode, 0, msg=f"{help_flag} stderr:\n{help_proc.stderr}")
            self.assertIn("check-trusted", help_proc.stdout)

        unknown_proc = subprocess.run(
            [str(probe_bin), "nonexistent-subcmd", "--bundle-id", "com.tether.nonexistent.e2e"],
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(unknown_proc.returncode, 2)
        self.assertIn("Unknown subcommand: nonexistent-subcmd", unknown_proc.stderr)

        for help_flag in ("--help", "-h"):
            unknown_help_proc = subprocess.run(
                [str(probe_bin), "unknown-subcmd", help_flag],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(unknown_help_proc.returncode, 2)
            self.assertIn("Unknown subcommand: unknown-subcmd", unknown_help_proc.stderr)

            valid_help_proc = subprocess.run(
                [str(probe_bin), "list-windows", help_flag],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(valid_help_proc.returncode, 0)
            self.assertIn("check-trusted", valid_help_proc.stdout)


class TestRunE2eCliFlags(unittest.TestCase):
    def test_runner_cli_flags_and_missing_binary_gate(self) -> None:
        runner = E2E_DIR / "run_e2e.sh"

        help_res = subprocess.run([str(runner), "--help"], capture_output=True, text=True, check=False)
        self.assertEqual(help_res.returncode, 0)
        self.assertIn("--self-test", help_res.stdout)
        self.assertIn("--require-full-suite", help_res.stdout)

        list_res = subprocess.run([str(runner), "--list"], capture_output=True, text=True, check=False)
        self.assertEqual(list_res.returncode, 0)
        self.assertIn("Total discovered tests:", list_res.stdout)

        if not (E2E_DIR / "tier1").is_dir():
            full_self_res = subprocess.run(
                [str(runner), "--self-test", "--require-full-suite"],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertNotEqual(full_self_res.returncode, 0)
            self.assertIn("[FAIL]", full_self_res.stderr)

            full_list_res = subprocess.run(
                [str(runner), "--list", "--require-full-suite"],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertNotEqual(full_list_res.returncode, 0)
            self.assertIn("[FAIL]", full_list_res.stderr)

            full_tier1_res = subprocess.run(
                [str(runner), "--tier", "1", "--require-full-suite"],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertNotEqual(full_tier1_res.returncode, 0)
            self.assertIn("[FAIL]", full_tier1_res.stderr)

        missing_res = subprocess.run(
            [
                str(runner),
                "--tier",
                "1",
                "--app-path",
                "/nonexistent/Tether.app",
                "--cli-path",
                "/nonexistent/tether",
            ],
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertNotEqual(missing_res.returncode, 0)
        self.assertIn("Missing Tether.app", missing_res.stderr)

        conflict_res = subprocess.run(
            [str(runner), "--only-self-contained", "--include-real-clients"],
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertNotEqual(conflict_res.returncode, 0)

        unknown_res = subprocess.run(
            [str(runner), "--unknown-e2e-flag"],
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertNotEqual(unknown_res.returncode, 0)


def _validate_tiers(strict_counts: bool) -> None:
    thresholds = {1: 120, 2: 120, 3: 24, 4: 12}
    loader = unittest.TestLoader()
    total = 0

    for tier, min_count in thresholds.items():
        tier_dir = E2E_DIR / f"tier{tier}"
        if not tier_dir.is_dir():
            if strict_counts:
                raise SystemExit(f"[FAIL] Missing tier directory: {tier_dir}")
            continue

        py_files = sorted(tier_dir.glob("test_*.py"))
        for py_file in py_files:
            ast.parse(py_file.read_text(encoding="utf-8"), filename=str(py_file))

        suite = loader.discover(start_dir=str(tier_dir), pattern="test_*.py", top_level_dir=str(E2E_DIR))
        if loader.errors:
            raise SystemExit(f"[FAIL] Tier {tier} discovery errors: {loader.errors}")
        count = suite.countTestCases()
        total += count
        print(f"[TIER CHECK] tier{tier}: {count} test(s) (minimum {min_count})")
        if strict_counts and count < min_count:
            raise SystemExit(f"[FAIL] tier{tier} has {count} tests, expected >= {min_count}")

    if strict_counts and total < 276:
        raise SystemExit(f"[FAIL] Total tests {total} < 276")


if __name__ == "__main__":
    strict_tiers = False
    remaining_args = [sys.argv[0]]
    for arg in sys.argv[1:]:
        if arg == "--check-tiers":
            strict_tiers = True
        else:
            remaining_args.append(arg)

    _validate_tiers(strict_counts=strict_tiers)
    sys.argv = remaining_args
    unittest.main()
