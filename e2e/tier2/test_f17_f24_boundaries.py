from __future__ import annotations

import json
import os
import re
import shutil
import socket
import subprocess
import threading
import time
from concurrent.futures import ThreadPoolExecutor

from tier2 import (
    E2E_DIR,
    IsolatedTetherEnv,
    McpStdioClient,
    MockCodexEnv,
    Tier2TestCase,
    find_session,
    find_task,
    find_wild_session,
    has_forbidden_legacy_reference,
    poll_until,
    seed_task,
)

_RAW_KEY_RE = re.compile(r"^[a-z][a-z0-9_]*\.[a-z][a-z0-9_.]*$")


class TestF17CodexAdapterBoundaries(Tier2TestCase):
    """F17: Codex Adapter (Local & Client-SSH) — boundary & error tests."""

    def test_f17_install_codex_hooks_refuses_to_overwrite_malformed_hooks_json_without_backup(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=False, need_cli=True)
            codex = MockCodexEnv(env.home_dir, bin_dir=env.bin_dir).init_all(include_third_party_hooks=False)
            codex.write_raw_hooks("{invalid-json")
            res = env.run_cli(["install-codex-hooks", "--hooks-path", str(codex.hooks_path)])

            if res.returncode != 0:
                self.assertEqual(codex.hooks_path.read_text(encoding="utf-8"), "{invalid-json")
            else:
                backups = codex.list_hook_backups()
                self.assertGreaterEqual(len(backups), 1, "Modifying malformed hooks.json without backup is forbidden")
                self.assertEqual(backups[0].read_text(encoding="utf-8"), "{invalid-json")

    def test_f17_install_codex_hooks_creates_missing_codex_dir_and_hooks_file(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=False, need_cli=True)
            codex = MockCodexEnv(env.home_dir, bin_dir=env.bin_dir)
            shutil.rmtree(codex.codex_dir, ignore_errors=True)
            self.assertFalse(codex.codex_dir.exists())

            res = env.run_cli(["install-codex-hooks", "--hooks-path", str(codex.hooks_path)])
            self.assertEqual(res.returncode, 0, f"stderr={res.stderr}")
            self.assertTrue(codex.hooks_path.is_file())
            parsed = codex.read_hooks_json()
            self.assertIn("hooks", parsed)
            serialized = json.dumps(parsed)
            self.assertIn("hook --agent codex", serialized)
            self.assertRegex(serialized, r"tether['\"]?\s+hook --agent codex")

    def test_f17_discovers_codex_db_excluding_archived_threads_and_handles_missing_rollout(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            codex = MockCodexEnv(env.home_dir, bin_dir=env.bin_dir).init_all(include_third_party_hooks=False)
            codex.add_thread("arch-1", "/tmp/repo-a", "Archived Thread", archived=1)
            codex.add_thread("active-no-rollout", "/tmp/repo-b", "Active Missing Rollout", archived=0, write_rollout=False)
            env.start_app()

            snap = poll_until(
                lambda: env.ipc_client().get_snapshot()
                if find_wild_session(env.ipc_client().get_snapshot(), external_session_id="active-no-rollout")
                else None,
                timeout=6.0,
                description="active Codex thread without rollout file discovered",
            )
            self.assertIsNone(find_wild_session(snap, external_session_id="arch-1"))
            self.assertIsNotNone(find_wild_session(snap, external_session_id="active-no-rollout"))

    def test_f17_dispatch_handles_nonzero_exit_from_codex_cli_without_crash(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            codex = MockCodexEnv(env.home_dir, bin_dir=env.bin_dir).init_all(include_third_party_hooks=False)
            codex.add_local_project("cdx-fail-p", "CodexFailProj", ["/tmp/cdx-fail"])
            codex.install_mock_codex_cli(exit_code=1, stdout_text="codex error")
            env.start_app()

            probe = env.ax_probe()
            self.wait_main_window(probe)
            probe.click(any_match="Settings|设置", timeout=3.0)
            probe.click(any_match="Import|Sync|导入|同步", timeout=3.0, check=False)
            probe.click(any_match="CodexFailProj", timeout=3.0, check=False)
            probe.click(any_match="New Task|New TODO|Add Task|新建任务", timeout=3.0)
            probe.set_value("Codex Nonzero Exit", role="AXTextField", any_match="Title|标题", timeout=3.0)
            probe.click(any_match="Create|Add|Save|创建|添加|保存", timeout=3.0)
            probe.click(any_match="Codex Nonzero Exit", timeout=3.0)
            probe.click(any_match="New Session|Dispatch|新建会话|派发", timeout=3.0)

            ipc = env.ipc_client()
            self.assertIn("version", ipc.ping())
            task = find_task(ipc.get_snapshot(), title="Codex Nonzero Exit")
            self.assertIsNotNone(task)
            assert task is not None
            self.assertNotEqual(task.get("status"), "in_progress")

    def test_f17_corrupted_session_index_jsonl_line_skips_bad_line_keeps_valid_entries(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            codex = MockCodexEnv(env.home_dir, bin_dir=env.bin_dir).init_all(include_third_party_hooks=False)
            codex.session_index_path.write_text("{bad jsonl line before\n", encoding="utf-8")
            codex.add_thread("cdx-valid-after-bad", "/tmp/repo-ok", "Valid Thread", write_index=True)
            with codex.session_index_path.open("a", encoding="utf-8") as fh:
                fh.write("{bad jsonl line after\n")
            env.start_app()

            snap = poll_until(
                lambda: env.ipc_client().get_snapshot()
                if find_wild_session(env.ipc_client().get_snapshot(), external_session_id="cdx-valid-after-bad")
                else None,
                timeout=6.0,
                description="valid entry kept despite bad JSONL lines",
            )
            self.assertIsNotNone(find_wild_session(snap, external_session_id="cdx-valid-after-bad"))


class TestF18CliAndMcpBoundaries(Tier2TestCase):
    """F18: Companion Hook CLI & MCP Server — boundary & error tests."""

    def test_f18_hook_cli_exits_0_in_under_300ms_when_daemon_socket_down(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=False, need_cli=True)
            self.assertFalse(env.socket_path.exists())
            payload = json.dumps({"hook_event_name": "Stop", "session_id": "s-down", "cwd": "/tmp"})
            res = env.run_cli(["hook", "--agent", "codex"], stdin_data=payload, timeout=3.0)
            self.assertEqual(res.returncode, 0)
            self.assertLess(res.elapsed_ms, 300.0)

    def test_f18_hook_cli_exits_0_quickly_on_malformed_or_empty_stdin(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            # First with daemon stopped
            r_empty_down = env.run_cli(["hook", "--agent", "codex"], stdin_data="", timeout=3.0)
            r_bad_down = env.run_cli(["hook", "--agent", "codex"], stdin_data="{not-json", timeout=3.0)
            self.assertEqual(r_empty_down.returncode, 0)
            self.assertEqual(r_bad_down.returncode, 0)
            self.assertLess(r_empty_down.elapsed_ms, 300.0)
            self.assertLess(r_bad_down.elapsed_ms, 300.0)

            # Then with live daemon
            env.start_app()
            r_empty_up = env.run_cli(["hook", "--agent", "codex"], stdin_data="", timeout=3.0)
            r_bad_up = env.run_cli(["hook", "--agent", "codex"], stdin_data="{not-json", timeout=3.0)
            self.assertEqual(r_empty_up.returncode, 0)
            self.assertEqual(r_bad_up.returncode, 0)
            self.assertLess(r_empty_up.elapsed_ms, 300.0)
            self.assertLess(r_bad_up.elapsed_ms, 300.0)
            self.assertIn("version", env.ipc_client().ping())

    def test_f18_hook_cli_exits_0_quickly_when_socket_is_unresponsive_hung_listener(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=False, need_cli=True)
            env.socket_path.unlink(missing_ok=True)
            srv_sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            srv_sock.bind(str(env.socket_path))
            srv_sock.listen(4)
            srv_sock.settimeout(0.1)
            stop_evt = threading.Event()
            conns: list[socket.socket] = []

            def hang_accept() -> None:
                while not stop_evt.is_set():
                    try:
                        conn, _ = srv_sock.accept()
                        conns.append(conn)  # Accept and never read/reply
                    except socket.timeout:
                        continue
                    except OSError:
                        break

            t = threading.Thread(target=hang_accept, daemon=True)
            t.start()
            try:
                payload = json.dumps({"hook_event_name": "PermissionRequest", "session_id": "s-hung", "cwd": "/tmp"})
                res = env.run_cli(["hook", "--agent", "codex"], stdin_data=payload, timeout=3.0)
            finally:
                stop_evt.set()
                t.join(timeout=1.0)
                for c in conns:
                    try:
                        c.close()
                    except OSError:
                        pass
                srv_sock.close()
                env.socket_path.unlink(missing_ok=True)

            self.assertEqual(res.returncode, 0)
            self.assertLess(res.elapsed_ms, 500.0)

    def test_f18_mcp_rejects_done_status_and_unknown_tool_and_malformed_json(self) -> None:
        with IsolatedTetherEnv() as env:
            bins = env.require_binaries(need_app=True, need_cli=True)
            assert bins.cli_path is not None
            env.start_app()
            ipc = env.ipc_client()
            seed_task(ipc, "MCP Boundary Task")
            ipc.mcp_bind_session("MCP Boundary Task", "s-mcp-b", "codex")

            with McpStdioClient(bins.cli_path, env=env.env()) as mcp:
                mcp.initialize()
                mcp.send_initialized()

                bad_resp = mcp.send_raw_json("{bad json", expect_response=True)
                self.assertIsNotNone(bad_resp)
                assert bad_resp is not None
                self.assertIn("error", bad_resp)
                self.assertEqual(bad_resp["error"].get("code"), -32700)

                unknown_res = mcp.call_tool("unknown_tool_xyz", {}, check_error=False)
                self.assertTrue(unknown_res.get("isError"))

                done_res = mcp.call_tool(
                    "tether_report_status",
                    {"external_session_id": "s-mcp-b", "agent_type": "codex", "state": "done"},
                    check_error=False,
                )
                self.assertTrue(done_res.get("isError"))

    def test_f18_mcp_handles_closed_daemon_socket_gracefully_without_hanging(self) -> None:
        with IsolatedTetherEnv() as env:
            bins = env.require_binaries(need_app=False, need_cli=True)
            assert bins.cli_path is not None
            self.assertFalse(env.socket_path.exists())

            with McpStdioClient(bins.cli_path, env=env.env(), timeout=3.0) as mcp:
                init = mcp.initialize()
                self.assertIn("protocolVersion", init)
                mcp.send_initialized()
                tools = mcp.list_tools()
                self.assertEqual(len(tools), 3)

                t0 = time.monotonic()
                res = mcp.call_tool("tether_list_todos", {}, check_error=False)
                elapsed = time.monotonic() - t0
                self.assertTrue(res.get("isError"), f"Expected tool error when daemon down: {res}")
                self.assertLess(elapsed, 2.5)


class TestF19HubDaemonBoundaries(Tier2TestCase):
    """F19: Local Hub Daemon & Concurrency Safety — boundary & error tests."""

    def test_f19_uds_handles_malformed_json_empty_line_and_unknown_method(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()

            raw_bad = ipc.send_raw(b"{not valid json\n", read_response=True)
            if raw_bad.strip():
                parsed = json.loads(raw_bad.decode("utf-8").splitlines()[0])
                self.assertFalse(parsed.get("ok"))

            ipc.send_raw(b"\n", read_response=False)

            unknown_resp = ipc.call("nonexistent_method_xyz", raise_on_error=False)
            self.assertFalse(unknown_resp.get("ok"))
            self.assertTrue(bool(unknown_resp.get("error")))

            self.assertIn("version", ipc.ping())

    def test_f19_uds_handles_half_closed_abrupt_client_disconnect(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            sock.settimeout(2.0)
            sock.connect(str(env.socket_path))
            sock.sendall(b'{"id":"half-1","method":"ping"')  # No newline, incomplete JSON
            sock.close()

            self.assertIn("version", env.ipc_client().ping())
            self.assertIsNone(env.app_process.poll() if env.app_process else None)

    def test_f19_concurrent_mixed_mcp_hook_and_snapshot_stress_50_threads(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            for i in range(5):
                seed_task(ipc, f"Stress Task {i}")

            def run_op(idx: int) -> None:
                c = env.ipc_client(timeout=5.0)
                sid = f"stress-{idx % 5}"
                c.mcp_bind_session(f"Stress Task {idx % 5}", sid, "codex", workspace_path="/tmp/stress")
                c.ingest_hook_event("codex", "UserPromptSubmit", sid, "/tmp/stress", hint=f"op-{idx}")
                c.mcp_report_status(sid, "codex", "turn_done" if idx % 2 == 0 else "running")
                c.mcp_list_todos()
                snap = c.get_snapshot()
                self.assertIn("tasks", snap)

            with ThreadPoolExecutor(max_workers=12) as pool:
                list(pool.map(run_op, range(50)))

            self.assertIsNone(env.app_process.poll() if env.app_process else None)
            final_snap = env.ipc_client().get_snapshot()
            self.assertGreaterEqual(len(final_snap.get("tasks", [])), 5)

    def test_f19_rejects_missing_required_fields_on_ipc_methods(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_task(ipc, "Valid For Status")

            r_bind = ipc.mcp_bind_session("Valid For Status", "", "codex", check=False)
            self.assertFalse(r_bind.get("ok"), f"Empty external_session_id must fail: {r_bind}")

            ipc.mcp_bind_session("Valid For Status", "s-req-field", "codex")
            r_state = ipc.mcp_report_status("s-req-field", "codex", "bogus_state_xyz", check=False)
            self.assertFalse(r_state.get("ok"), f"Invalid state must fail: {r_state}")
            self.assertEqual(len(ipc.get_snapshot().get("sessions", [])), 1)

    def test_f19_stale_socket_file_at_startup_replaced_cleanly(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.socket_path.unlink(missing_ok=True)
            stale_sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            stale_sock.bind(str(env.socket_path))
            stale_sock.close()
            self.assertTrue(env.socket_path.exists())
            env.start_app()
            self.assertIn("version", env.ipc_client().ping())


class TestF20MenuBarAndPopoverBoundaries(Tier2TestCase):
    """F20: Menu Bar Tray Capsule & Quick Inbox Popover — boundary & error tests."""

    def test_f20_popover_empty_state_when_zero_attention_and_in_review_tasks(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = env.ax_probe()
            self.wait_main_window(probe)
            mb = probe.menubar_status(timeout=5.0)
            self.assertTrue(mb.get("found"), f"Menu bar item missing: {mb}")
            probe.click_menubar()
            bounds = probe.check_bounds()
            self.assertTrue(bounds.get("ok"), f"Popover empty state clipped: {bounds}")

    def test_f20_popover_long_task_titles_and_many_items_do_not_clip_controls(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            for idx in range(12):
                long_title = f"边界长标题_{idx:02d}_" + ("LongTaskName" * 7)
                sid = f"s-pop-long-{idx:02d}"
                seed_task(ipc, long_title)
                ipc.mcp_bind_session(long_title, sid, "codex")
                ipc.mcp_report_status(sid, "codex", "waiting_input" if idx % 2 == 0 else "turn_done")

            probe = env.ax_probe()
            self.wait_main_window(probe)
            probe.click_menubar()
            bounds = probe.check_bounds()
            self.assertTrue(bounds.get("ok"), f"Popover bounds failed: {bounds}")
            self.assertEqual(bounds.get("clipped_count", 0), 0, f"Popover clipped controls: {bounds}")
            self.assertIn("version", ipc.ping())

    def test_f20_repeated_menubar_toggle_clicks_do_not_leak_or_orphan_windows(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = env.ax_probe()
            self.wait_main_window(probe)
            base_windows = len(probe.list_windows())
            for _ in range(6):
                probe.click_menubar()
                time.sleep(0.1)
            self.assertIn("version", env.ipc_client().ping())
            after_windows = len(probe.list_windows())
            self.assertLessEqual(after_windows, base_windows + 1)

    def test_f20_capsule_counts_exclude_ignored_and_done_and_archived_tasks(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_task(ipc, "Active Attention")
            ipc.mcp_bind_session("Active Attention", "s-cap-act", "codex")
            ipc.mcp_report_status("s-cap-act", "codex", "waiting_input")

            seed_task(ipc, "Ignored Attention")
            ipc.mcp_bind_session("Ignored Attention", "s-cap-ign", "codex")
            ipc.mcp_report_status("s-cap-ign", "codex", "waiting_input")

            seed_task(ipc, "Done Excluded")
            ipc.mcp_bind_session("Done Excluded", "s-cap-done", "codex")
            ipc.mcp_report_status("s-cap-done", "codex", "turn_done")

            seed_task(ipc, "Archived Excluded")
            ipc.mcp_bind_session("Archived Excluded", "s-cap-arch", "codex")

            probe = env.ax_probe()
            self.wait_main_window(probe)
            probe.click(any_match="Ignored Attention", timeout=3.0)
            probe.click(any_match="Ignore|忽略", timeout=3.0)
            probe.click(any_match="Done Excluded", timeout=3.0)
            probe.click(any_match="Mark Done|标为完成|验收通过", timeout=3.0)
            probe.click(any_match="Archived Excluded", timeout=3.0)
            probe.click(any_match="Archive|归档", timeout=3.0)

            snap = poll_until(
                lambda: env.ipc_client().get_snapshot()
                if env.ipc_client().get_snapshot().get("counts", {}).get("attention") == 1
                and env.ipc_client().get_snapshot().get("counts", {}).get("in_review") == 0
                else None,
                timeout=5.0,
                description="counts exclude ignored/done/archived",
            )
            self.assertEqual(snap["counts"]["attention"], 1)
            self.assertEqual(snap["counts"]["in_review"], 0)

    def test_f20_popover_updates_live_without_reopening_when_state_changes(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_task(ipc, "Live Popover Task")
            ipc.mcp_bind_session("Live Popover Task", "s-live-pop", "codex")
            ipc.mcp_report_status("s-live-pop", "codex", "running")

            probe = env.ax_probe()
            self.wait_main_window(probe)
            probe.click_menubar()
            ipc.mcp_report_status("s-live-pop", "codex", "waiting_input", hint="Needs user")

            poll_until(
                lambda: "Live Popover Task" in " ".join(self.dump_all_text_values(probe)),
                timeout=5.0,
                description="Live Popover Task appears in open popover",
            )


class TestF21MainWindowBoundaries(Tier2TestCase):
    """F21: Three-Column Main Window — boundary & error tests."""

    def test_f21_empty_database_all_sidebar_tabs_render_cleanly(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = env.ax_probe()
            self.wait_main_window(probe)

            for tab in (
                "Attention|待介入",
                "In Review|待验收",
                "Inbox|收件箱",
                "Wild Sessions|野生会话",
                "Settings|设置",
            ):
                probe.click(any_match=tab, timeout=3.0)
                bounds = probe.check_bounds()
                self.assertTrue(bounds.get("ok"), f"Tab {tab} bounds failed: {bounds}")
                self.assertEqual(bounds.get("clipped_count", 0), 0, f"Tab {tab} clipped: {bounds}")

    def test_f21_window_resize_to_minimum_bounds_retains_zero_clipped_interactive_controls(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_task(ipc, "Resize Task")
            ipc.mcp_bind_session("Resize Task", "s-resz-1", "codex")
            ipc.mcp_report_status("s-resz-1", "codex", "waiting_input")

            probe = env.ax_probe()
            self.wait_main_window(probe)
            assert env.app_process is not None
            self.resize_front_window(env.app_process.pid, 760, 520)
            time.sleep(0.2)
            bounds = probe.check_bounds()
            self.assertTrue(bounds.get("ok"), f"Resized main window bounds failed: {bounds}")
            self.assertEqual(bounds.get("clipped_count", 0), 0, f"Resized main window clipped: {bounds}")
            self.assertIn("version", ipc.ping())

    def test_f21_closing_main_window_keeps_menubar_daemon_alive_and_reopenable(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = env.ax_probe()
            self.wait_main_window(probe)
            assert env.app_process is not None
            self.close_front_window(env.app_process.pid)
            time.sleep(0.3)

            self.assertIn("version", env.ipc_client().ping())
            mb = probe.menubar_status(timeout=5.0)
            self.assertTrue(mb.get("found"))

            probe.click_menubar()
            probe.click(any_match="Open Main Window|Show Window|打开主窗口|主窗口", timeout=3.0, check=False)
            self.assertIn("version", env.ipc_client().ping())

    def test_f21_1_to_n_ten_parallel_sessions_on_single_task_scrolls_and_renders(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_task(ipc, "10x Parallel Task")
            for idx in range(10):
                ipc.mcp_bind_session("10x Parallel Task", f"s-10x-{idx}", "codex", label=f"role-{idx}")
                ipc.mcp_report_status(f"s-10x-{idx}", "codex", "running" if idx % 2 == 0 else "turn_done")

            probe = env.ax_probe()
            self.wait_main_window(probe)
            probe.click(any_match="10x Parallel Task", timeout=3.0)
            snap = ipc.get_snapshot()
            task = find_task(snap, title="10x Parallel Task")
            self.assertIsNotNone(task)
            assert task is not None
            attached = [s for s in snap.get("sessions", []) if s.get("task_id") == task["id"]]
            self.assertEqual(len(attached), 10)
            bounds = probe.check_bounds()
            self.assertTrue(bounds.get("ok"), f"10-session detail bounds failed: {bounds}")
            self.assertEqual(bounds.get("clipped_count", 0), 0, f"10-session detail view clipped: {bounds}")

    def test_f21_extremely_long_markdown_description_and_unicode_tags_render_safely(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = env.ax_probe()
            self.wait_main_window(probe)
            title = "🚀 边界测试 — 验证长文本"
            body = "# Heading\n" + ("Long markdown paragraph with `code` and **bold** text.\n" * 80)

            probe.click(any_match="New Task|New TODO|Add Task|新建任务", timeout=3.0)
            probe.set_value(title, role="AXTextField", any_match="Title|标题", timeout=3.0)
            probe.set_value(body, role="AXTextArea", any_match="Description|描述", timeout=2.0, check=False)
            probe.set_value("alpha, beta, 中文标签, p0, macos, e2e, swift, ui", role="AXTextField", any_match="Tags|标签", timeout=2.0, check=False)
            probe.click(any_match="Create|Add|Save|创建|添加|保存", timeout=3.0)

            probe.click(any_match=title, timeout=3.0)
            bounds = probe.check_bounds()
            self.assertTrue(bounds.get("ok"), f"Long markdown detail bounds failed: {bounds}")
            self.assertEqual(bounds.get("clipped_count", 0), 0, f"Long markdown detail clipped: {bounds}")
            self.assertIsNotNone(find_task(env.ipc_client().get_snapshot(), title=title))


class TestF22QuickAddBoundaries(Tier2TestCase):
    """F22: Global Quick Add Shortcut — boundary & error tests."""

    def test_f22_empty_or_whitespace_only_title_rejected_on_submit(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = env.ax_probe()
            self.wait_main_window(probe)
            ipc = env.ipc_client()
            before = len(ipc.get_snapshot().get("tasks", []))

            probe.click(any_match="Quick Add|快速录入", timeout=3.0)
            probe.set_value("   ", role="AXTextField", any_match="Title|标题|Task", timeout=3.0, check=False)
            probe.click(any_match="Create|创建|添加", timeout=2.0, check=False)
            after = len(ipc.get_snapshot().get("tasks", []))
            self.assertEqual(after, before, "Blank Quick Add submission must not create task")

    def test_f22_invalid_post_action_url_in_quick_add_handled_safely(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = env.ax_probe()
            self.wait_main_window(probe)
            probe.click(any_match="Quick Add|快速录入", timeout=3.0)
            probe.set_value("QA Invalid URL Task", role="AXTextField", any_match="Title|标题|Task", timeout=3.0)
            probe.set_value(
                "not a url :::",
                role="AXTextField",
                any_match="URL|Post Action|后续页面|链接",
                timeout=2.0,
                check=False,
            )
            probe.click(any_match="Create|创建|添加", timeout=2.0, check=False)
            self.assertIn("version", env.ipc_client().ping())

    def test_f22_dispatch_without_workspace_target_falls_back_or_disables_dispatch(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = env.ax_probe()
            self.wait_main_window(probe)
            probe.click(any_match="Quick Add|快速录入", timeout=3.0)
            probe.set_value("QA No Target Dispatch", role="AXTextField", any_match="Title|标题|Task", timeout=3.0)
            disp_btn = probe.find(any_match="Create & Dispatch|创建并派发", timeout=2.0, check=False)
            if isinstance(disp_btn, dict) and disp_btn.get("role"):
                if disp_btn.get("enabled", True):
                    probe.click(any_match="Create & Dispatch|创建并派发", check=False)
            snap = env.ipc_client().get_snapshot()
            self.assertEqual(snap.get("sessions", []), [], "Must not create orphan session without target")

    def test_f22_rapid_open_close_open_quick_add_resets_form_state(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = env.ax_probe()
            self.wait_main_window(probe)

            probe.click(any_match="Quick Add|快速录入", timeout=3.0)
            probe.set_value("Stale Draft Text", role="AXTextField", any_match="Title|标题|Task", timeout=3.0)
            probe.click(ax_id="tether.quick_add.cancel", any_match="Cancel|取消", timeout=3.0)
            time.sleep(0.2)

            probe.click(any_match="Quick Add|快速录入", timeout=3.0)
            texts = " ".join(self.dump_all_text_values(probe))
            self.assertNotIn("Stale Draft Text", texts, "Reopened Quick Add should reset stale draft text")
            self.assertIn("version", env.ipc_client().ping())

    def test_f22_cjk_and_special_characters_in_quick_add_title_persist_verbatim(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = env.ax_probe()
            self.wait_main_window(probe)
            special_title = "修复登录鉴权 [P0] — 'quotes' & \"double\" 🚀"

            probe.click(any_match="Quick Add|快速录入", timeout=3.0)
            probe.set_value(special_title, role="AXTextField", any_match="Title|标题|Task", timeout=3.0)
            probe.click(any_match="Create|创建|添加", timeout=3.0)

            env.restart_app()
            task = find_task(env.ipc_client().get_snapshot(), title=special_title)
            self.assertIsNotNone(task, f"Special title did not persist verbatim: {env.ipc_client().get_snapshot()}")


class TestF23ThemeAndI18nBoundaries(Tier2TestCase):
    """F23: Light/Dark Mode & `zh-CN` / `en-US` Bilingual i18n — boundary & error tests."""

    def test_f23_rapid_locale_toggling_ten_times_causes_zero_leaks_or_untranslated_keys(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = env.ax_probe()
            self.wait_main_window(probe)
            probe.click(any_match="Settings|设置", timeout=3.0)

            for idx in range(10):
                target = "中文|zh-CN|简体中文" if idx % 2 == 0 else "English|en-US"
                probe.click(any_match=target, timeout=2.0, check=False)

            texts = self.dump_all_text_values(probe, include_menubar=True)
            raw_keys = [t for t in texts if _RAW_KEY_RE.match(t)]
            self.assertEqual(raw_keys, [], f"Untranslated localization keys found: {raw_keys}")
            self.assertIn("version", env.ipc_client().ping())

    def test_f23_zh_cn_long_cjk_labels_and_badges_zero_clipping_in_all_windows(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_task(ipc, "长中文任务标题验证界面不截断测试甲")
            ipc.mcp_bind_session("长中文任务标题验证界面不截断测试甲", "s-zh-1", "codex")
            ipc.mcp_report_status("s-zh-1", "codex", "waiting_input")
            seed_task(ipc, "长中文任务标题验证界面不截断测试乙")
            ipc.mcp_bind_session("长中文任务标题验证界面不截断测试乙", "s-zh-2", "codex")
            ipc.mcp_report_status("s-zh-2", "codex", "turn_done")

            probe = env.ax_probe()
            self.wait_main_window(probe)
            probe.click(any_match="Settings|设置", timeout=3.0)
            probe.click(any_match="中文|zh-CN|简体中文", timeout=3.0)
            main_bounds = probe.check_bounds()
            self.assertTrue(main_bounds.get("ok"), f"Main window clipped in zh-CN: {main_bounds}")

            probe.click_menubar()
            pop_bounds = probe.check_bounds()
            self.assertTrue(pop_bounds.get("ok"), f"Popover clipped in zh-CN: {pop_bounds}")

    def test_f23_en_us_bounds_check_under_narrow_main_window_width(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = env.ax_probe()
            self.wait_main_window(probe)
            probe.click(any_match="Settings|设置", timeout=3.0)
            probe.click(any_match="English|en-US", timeout=3.0)

            assert env.app_process is not None
            self.resize_front_window(env.app_process.pid, 720, 560)
            time.sleep(0.2)
            bounds = probe.check_bounds()
            self.assertTrue(bounds.get("ok"), f"Narrow en-US window bounds failed: {bounds}")
            self.assertEqual(bounds.get("clipped_count", 0), 0, f"Narrow en-US window clipped: {bounds}")

    def test_f23_fallback_when_unsupported_apple_languages_env_set(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app(extra_env={"LANG": "fr_FR.UTF-8", "LC_ALL": "fr_FR.UTF-8"})
            probe = env.ax_probe()
            self.wait_main_window(probe)
            texts = self.dump_all_text_values(probe)
            raw_keys = [t for t in texts if _RAW_KEY_RE.match(t)]
            self.assertEqual(raw_keys, [], f"Unsupported locale leaked raw keys: {raw_keys}")
            joined = " ".join(texts)
            self.assertTrue(
                any(tok in joined for tok in ("Attention", "待介入", "Inbox", "收件箱")),
                f"Expected fallback en-US or zh-CN copy, got: {texts[:20]}",
            )

    def test_f23_dark_mode_and_zh_cn_simultaneous_combination_across_restart(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = env.ax_probe()
            self.wait_main_window(probe)
            probe.click(any_match="Settings|设置", timeout=3.0)
            probe.click(any_match="中文|zh-CN|简体中文", timeout=3.0)
            probe.click(any_match="Dark|深色", timeout=3.0)

            env.restart_app()
            probe2 = env.ax_probe()
            self.wait_main_window(probe2)
            texts = " ".join(self.dump_all_text_values(probe2, include_menubar=True))
            self.assertTrue(
                any(tok in texts for tok in ("待介入", "收件箱", "设置")),
                f"zh-CN did not persist across restart: {texts[:300]}",
            )
            bounds = probe2.check_bounds()
            self.assertTrue(bounds.get("ok"), f"Dark+zh-CN restart bounds failed: {bounds}")
            self.assertEqual(bounds.get("clipped_count", 0), 0, f"Dark+zh-CN restart clipped: {bounds}")


class TestF24ScopeGuardrailsBoundaries(Tier2TestCase):
    """F24: Scope Guardrails (Non-Goals & V0.2 Deferrals) — boundary & error tests."""

    def test_f24_ipc_and_mcp_reject_v02_agent_types_claude_code_opencode_tmux(self) -> None:
        with IsolatedTetherEnv() as env:
            bins = env.require_binaries(need_app=True, need_cli=True)
            assert bins.cli_path is not None
            env.start_app()
            ipc = env.ipc_client()
            seed_task(ipc, "V02 Task")
            seed_task(ipc, "V02 MCP Task")

            for v02_agent in ("claude_code", "opencode", "tmux"):
                r_ipc = ipc.mcp_bind_session("V02 Task", f"s-{v02_agent}", v02_agent, check=False)
                self.assertFalse(r_ipc.get("ok"), f"IPC must reject V0.2 agent {v02_agent}: {r_ipc}")
                self.assertIn("agent_type", str(r_ipc.get("error", "")).lower())

            with McpStdioClient(bins.cli_path, env=env.env()) as mcp:
                mcp.initialize()
                mcp.send_initialized()
                for v02_agent in ("claude_code", "opencode", "tmux"):
                    r_mcp = mcp.call_tool(
                        "tether_bind_session",
                        {
                            "task_id_or_title": "V02 MCP Task",
                            "external_session_id": f"s-mcp-{v02_agent}",
                            "agent_type": v02_agent,
                        },
                        check_error=False,
                    )
                    self.assertTrue(r_mcp.get("isError"), f"MCP must reject V0.2 agent {v02_agent}: {r_mcp}")
                    self.assertIn("agent_type", json.dumps(r_mcp).lower())

            self.assertEqual(ipc.get_snapshot().get("sessions", []), [])

    def test_f24_hook_cli_rejects_unsupported_agent_flag_cleanly(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            payload = json.dumps({"hook_event_name": "Stop", "session_id": "s-v02-hook", "cwd": "/tmp"})
            res = env.run_cli(["hook", "--agent", "claude-code"], stdin_data=payload, timeout=3.0)
            self.assertLess(res.elapsed_ms, 500.0)
            snap = env.ipc_client().get_snapshot()
            self.assertEqual(snap.get("sessions", []), [])
            self.assertEqual(snap.get("wild_sessions", []), [])

    def test_f24_oversized_64kb_conversation_transcript_in_hook_is_bounded_or_rejected(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_task(ipc, "Bounded Transcript Task")
            ipc.mcp_bind_session("Bounded Transcript Task", "s-64k", "codex")
            transcript = ("User: explain architecture\nAssistant: working...\n" * 1300) + " https://example.com/pr/88"
            self.assertGreater(len(transcript.encode("utf-8")), 60000)

            payload = json.dumps(
                {
                    "hook_event_name": "Stop",
                    "session_id": "s-64k",
                    "cwd": str(env.home_dir),
                    "last_assistant_message": transcript,
                }
            )
            res = env.run_cli(["hook", "--agent", "codex"], stdin_data=payload, timeout=3.0)
            self.assertEqual(res.returncode, 0)
            self.assertIn("version", ipc.ping())
            sess = find_session(ipc.get_snapshot(), external_session_id="s-64k")
            self.assertIsNotNone(sess)
            assert sess is not None
            hint_val = str(sess.get("last_hint") or sess.get("hint") or "")
            self.assertLessEqual(len(hint_val), 512, "Session hint must be bounded, never storing 64KB transcript")

    def test_f24_ipc_and_mcp_reject_arbitrary_dag_workflow_or_ssh_tunnel_params(self) -> None:
        with IsolatedTetherEnv() as env:
            bins = env.require_binaries(need_app=True, need_cli=True)
            assert bins.cli_path is not None
            env.start_app()
            ipc = env.ipc_client()

            r_ipc_tunnel = ipc.call("create_ssh_tunnel", {"local_port": 8080, "remote_port": 80}, raise_on_error=False)
            r_ipc_dag = ipc.call("create_workflow_dag", {"nodes": ["a", "b"]}, raise_on_error=False)
            self.assertFalse(r_ipc_tunnel.get("ok"))
            self.assertFalse(r_ipc_dag.get("ok"))

            with McpStdioClient(bins.cli_path, env=env.env()) as mcp:
                mcp.initialize()
                mcp.send_initialized()
                r_mcp_dag = mcp.call_tool("tether_create_dag", {"edges": []}, check_error=False)
                r_mcp_pty = mcp.call_tool("tether_open_terminal", {"cmd": "zsh"}, check_error=False)
                self.assertTrue(r_mcp_dag.get("isError"))
                self.assertTrue(r_mcp_pty.get("isError"))

    def test_f24_clean_room_e2e_and_build_artifacts_contain_zero_forbidden_repo_refs(self) -> None:
        with IsolatedTetherEnv() as env:
            bins = env.require_binaries(need_app=True, need_cli=True)
            assert bins.app_bundle is not None and bins.app_executable is not None and bins.cli_path is not None

            for ext in ("*.py", "*.swift", "*.sh"):
                for path in sorted(E2E_DIR.rglob(ext)):
                    text = path.read_text(encoding="utf-8", errors="replace")
                    self.assertFalse(
                        has_forbidden_legacy_reference(text),
                        f"Clean-room violation detected in {path}",
                    )

            plist_path = bins.app_bundle / "Contents" / "Info.plist"
            if plist_path.is_file():
                self.assertFalse(
                    has_forbidden_legacy_reference(plist_path.read_text(encoding="utf-8", errors="replace")),
                    f"Clean-room violation in {plist_path}",
                )

            for bin_path in (bins.app_executable, bins.cli_path):
                otool_proc = subprocess.run(
                    ["otool", "-L", str(bin_path)],
                    capture_output=True,
                    text=True,
                    timeout=5.0,
                    check=False,
                )
                self.assertEqual(otool_proc.returncode, 0)
                self.assertFalse(
                    has_forbidden_legacy_reference(otool_proc.stdout),
                    f"Forbidden repo linkage in {bin_path}: {otool_proc.stdout}",
                )
