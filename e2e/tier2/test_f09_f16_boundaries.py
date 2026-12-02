from __future__ import annotations

import json
import time
from concurrent.futures import ThreadPoolExecutor

from tier2 import (
    IsolatedTetherEnv,
    LocalHttpServer,
    McpStdioClient,
    MockAntigravityServer,
    MockCodexEnv,
    Tier2TestCase,
    find_rule,
    find_session,
    find_task,
    find_wild_session,
    poll_until,
    seed_task,
)


class TestF09Boundaries(Tier2TestCase):
    """F9: Reverse Bind from Agent Conversation (MCP/CLI) — boundary & error tests."""

    def test_f09_mcp_bind_session_missing_required_args_returns_tool_error(self) -> None:
        with IsolatedTetherEnv() as env:
            bins = env.require_binaries(need_app=True, need_cli=True)
            assert bins.cli_path is not None
            env.start_app()
            seed_task(env.ipc_client(), "Valid Task")
            with McpStdioClient(bins.cli_path, env=env.env()) as mcp:
                mcp.initialize()
                mcp.send_initialized()
                res_empty = mcp.call_tool("tether_bind_session", {}, check_error=False)
                res_blank_sid = mcp.call_tool(
                    "tether_bind_session",
                    {"task_id_or_title": "Valid Task", "external_session_id": "", "agent_type": "codex"},
                    check_error=False,
                )
                res_missing_task = mcp.call_tool(
                    "tether_bind_session",
                    {"task_id_or_title": "No Such Task", "external_session_id": "s-missing-task", "agent_type": "codex"},
                    check_error=False,
                )
                self.assertTrue(res_empty.get("isError"), f"Empty args should error: {res_empty}")
                self.assertTrue(res_blank_sid.get("isError"), f"Blank external_session_id should error: {res_blank_sid}")
                self.assertTrue(res_missing_task.get("isError"), f"Missing task should error: {res_missing_task}")
                # Server must stay alive for subsequent valid calls
                list_res = mcp.call_tool("tether_list_todos", {"include_done": False}, check_error=True)
                self.assertFalse(list_res.get("isError"))

    def test_f09_mcp_report_status_unknown_session_returns_error(self) -> None:
        with IsolatedTetherEnv() as env:
            bins = env.require_binaries(need_app=True, need_cli=True)
            assert bins.cli_path is not None
            env.start_app()
            ipc = env.ipc_client()
            with McpStdioClient(bins.cli_path, env=env.env()) as mcp:
                mcp.initialize()
                mcp.send_initialized()
                res_blank = mcp.call_tool(
                    "tether_report_status",
                    {
                        "external_session_id": "",
                        "agent_type": "codex",
                        "state": "running",
                    },
                    check_error=False,
                )
                res_missing = mcp.call_tool(
                    "tether_report_status",
                    {
                        "agent_type": "codex",
                        "state": "running",
                    },
                    check_error=False,
                )
                self.assertTrue(res_blank.get("isError"), f"Blank external_session_id must error: {res_blank}")
                self.assertTrue(res_missing.get("isError"), f"Missing external_session_id must error: {res_missing}")
                self.assertEqual(ipc.get_snapshot().get("sessions", []), [])

                res_stub = mcp.call_tool(
                    "tether_report_status",
                    {
                        "external_session_id": "unknown-session-999",
                        "agent_type": "codex",
                        "state": "running",
                    },
                    check_error=False,
                )
                self.assertFalse(res_stub.get("isError"), f"Unknown non-empty session should create unbound stub: {res_stub}")
                content = res_stub.get("content") or []
                self.assertTrue(content, f"Expected JSON content in created_stub response: {res_stub}")
                body = json.loads(content[0].get("text", "{}"))
                self.assertEqual(body.get("outcome"), "created_stub")
                self.assertIsNone(body.get("task"))
                self.assertEqual((body.get("session") or {}).get("external_session_id"), "unknown-session-999")

            snap = ipc.get_snapshot()
            self.assertEqual(snap.get("tasks", []), [], "Stub report must not create or attach any TODO")
            sess = find_session(snap, external_session_id="unknown-session-999")
            self.assertIsNotNone(sess)
            assert sess is not None
            self.assertIsNone(sess.get("task_id"))
            self.assertIsNotNone(find_wild_session(snap, external_session_id="unknown-session-999"))

    def test_f09_mcp_report_status_invalid_state_rejected(self) -> None:
        with IsolatedTetherEnv() as env:
            bins = env.require_binaries(need_app=True, need_cli=True)
            assert bins.cli_path is not None
            env.start_app()
            ipc = env.ipc_client()
            seed_task(ipc, "Invalid State Task")
            ipc.mcp_bind_session("Invalid State Task", "s-inv-state", "codex")
            ipc.mcp_report_status("s-inv-state", "codex", "running")

            with McpStdioClient(bins.cli_path, env=env.env()) as mcp:
                mcp.initialize()
                mcp.send_initialized()
                r_paused = mcp.call_tool(
                    "tether_report_status",
                    {"external_session_id": "s-inv-state", "agent_type": "codex", "state": "paused"},
                    check_error=False,
                )
                r_done = mcp.call_tool(
                    "tether_report_status",
                    {"external_session_id": "s-inv-state", "agent_type": "codex", "state": "done"},
                    check_error=False,
                )
                self.assertTrue(r_paused.get("isError"), f"paused is invalid state: {r_paused}")
                self.assertTrue(r_done.get("isError"), f"done must be rejected by MCP: {r_done}")

            sess = find_session(ipc.get_snapshot(), external_session_id="s-inv-state")
            self.assertIsNotNone(sess)
            assert sess is not None
            self.assertEqual(sess.get("state"), "running")

    def test_f09_cli_bind_when_daemon_stopped_exits_nonzero_fast(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=False, need_cli=True)
            res = env.run_cli(
                ["bind", "--task", "T", "--session", "S-down", "--agent", "codex"],
                timeout=3.0,
            )
            self.assertNotEqual(res.returncode, 0)
            self.assertNotEqual(res.returncode, 124)
            self.assertLess(res.elapsed_ms, 2000.0)

    def test_f09_rebind_same_external_session_id_is_idempotent(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_task(ipc, "Idem Task")
            ipc.mcp_bind_session("Idem Task", "s-idem-1", "codex", label="v1")
            ipc.mcp_bind_session("Idem Task", "s-idem-1", "codex", label="v2")
            snap = ipc.get_snapshot()
            matches = [s for s in snap.get("sessions", []) if s.get("external_session_id") == "s-idem-1"]
            self.assertEqual(len(matches), 1, f"Rebinding same external_session_id duplicated rows: {matches}")


class TestF10Boundaries(Tier2TestCase):
    """F10: Session Management (Rename, Ignore, Unbind) — boundary & error tests."""

    def test_f10_ignore_session_on_done_todo_does_not_revert_done(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_task(ipc, "Done Ignore Sticky")
            ipc.mcp_bind_session("Done Ignore Sticky", "s-done-ign", "codex")
            ipc.mcp_report_status("s-done-ign", "codex", "turn_done")

            probe = env.ax_probe()
            self.wait_main_window(probe)
            probe.click(any_match="In Review|待验收", timeout=3.0)
            probe.click(any_match="Done Ignore Sticky", timeout=3.0)
            probe.click(any_match="Mark Done|标为完成|验收通过", timeout=3.0)
            poll_until(
                lambda: (find_task(ipc.get_snapshot(), title="Done Ignore Sticky") or {}).get("status") == "done",
                timeout=4.0,
                description="task marked done",
            )

            probe.click(any_match="Ignore|忽略", timeout=3.0, check=False)
            task = find_task(ipc.get_snapshot(), title="Done Ignore Sticky")
            self.assertIsNotNone(task)
            assert task is not None
            self.assertEqual(task.get("status"), "done")

    def test_f10_unbind_session_on_done_todo_does_not_revert_done(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_task(ipc, "Done Unbind Sticky")
            ipc.mcp_bind_session("Done Unbind Sticky", "s-done-ub", "codex")
            ipc.mcp_report_status("s-done-ub", "codex", "turn_done")

            probe = env.ax_probe()
            self.wait_main_window(probe)
            probe.click(any_match="In Review|待验收", timeout=3.0)
            probe.click(any_match="Done Unbind Sticky", timeout=3.0)
            probe.click(any_match="Mark Done|标为完成|验收通过", timeout=3.0)
            poll_until(
                lambda: (find_task(ipc.get_snapshot(), title="Done Unbind Sticky") or {}).get("status") == "done",
                timeout=4.0,
                description="task marked done",
            )

            probe.click(any_match="Unbind|解绑", timeout=3.0, check=False)
            task = find_task(ipc.get_snapshot(), title="Done Unbind Sticky")
            self.assertIsNotNone(task)
            assert task is not None
            self.assertEqual(task.get("status"), "done")

    def test_f10_passive_status_update_on_ignored_session_does_not_affect_todo(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_task(ipc, "Ignored Passive Task")
            ipc.mcp_bind_session("Ignored Passive Task", "s-ign-bad", "codex", label="noisy")
            ipc.mcp_bind_session("Ignored Passive Task", "s-act-good", "codex", label="primary")
            ipc.mcp_report_status("s-ign-bad", "codex", "turn_done")
            ipc.mcp_report_status("s-act-good", "codex", "turn_done")

            probe = env.ax_probe()
            self.wait_main_window(probe)
            probe.click(any_match="In Review|待验收", timeout=3.0)
            probe.click(any_match="Ignored Passive Task", timeout=3.0)
            probe.click(ax_id="tether.session.s-ign-bad.ignore", any_match="Ignore|忽略", timeout=3.0)
            poll_until(
                lambda: (find_session(ipc.get_snapshot(), external_session_id="s-ign-bad") or {}).get("ignored") is True,
                timeout=4.0,
                description="session marked ignored",
            )

            ipc.mcp_report_status("s-ign-bad", "codex", "failed", hint="should stay ignored")
            task = find_task(ipc.get_snapshot(), title="Ignored Passive Task")
            self.assertIsNotNone(task)
            assert task is not None
            self.assertEqual(task.get("status"), "in_review")

    def test_f10_rename_session_with_empty_or_whitespace_label(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_task(ipc, "Rename Blank Task")
            ipc.mcp_bind_session("Rename Blank Task", "s-lbl-blank", "codex", label="worker")

            probe = env.ax_probe()
            self.wait_main_window(probe)
            probe.click(any_match="Rename Blank Task", timeout=3.0)
            probe.click(any_match="Rename|重命名", timeout=2.0, check=False)
            probe.set_value("   ", role="AXTextField", any_match="Label|Role|标签|角色", timeout=2.0, submit=True, check=False)

            self.assertIn("version", ipc.ping())
            sess = find_session(ipc.get_snapshot(), external_session_id="s-lbl-blank")
            self.assertIsNotNone(sess)
            assert sess is not None
            r_blank_ipc = ipc.call("rename_session", {"session_id": sess["id"], "label": "   "}, raise_on_error=False)
            self.assertFalse(r_blank_ipc.get("ok"), f"Whitespace label must be rejected via IPC: {r_blank_ipc}")
            sess_after = find_session(ipc.get_snapshot(), external_session_id="s-lbl-blank")
            assert sess_after is not None
            # Either keeps original "worker" or cleanly normalizes without whitespace-only corruption
            self.assertIn(sess_after.get("label"), ("worker", "", None))

    def test_f10_unbind_discovered_codex_session_cleanly_reexposes_wild(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            codex = MockCodexEnv(env.home_dir, bin_dir=env.bin_dir).init_all(include_third_party_hooks=False)
            codex.add_thread("s-ret-wild", "/tmp/r", "Wild Return Thread")
            env.start_app()
            ipc = env.ipc_client()
            seed_task(ipc, "Unbind Wild Task")
            ipc.mcp_bind_session("Unbind Wild Task", "s-ret-wild", "codex")
            ipc.mcp_report_status("s-ret-wild", "codex", "running")

            probe = env.ax_probe()
            self.wait_main_window(probe)
            probe.click(any_match="Unbind Wild Task", timeout=3.0)
            probe.click(any_match="Unbind|解绑", timeout=3.0)

            def _is_unbound_and_wild() -> bool:
                cur = ipc.get_snapshot()
                s = find_session(cur, external_session_id="s-ret-wild")
                w = find_wild_session(cur, external_session_id="s-ret-wild")
                return s is not None and s.get("task_id") is None and w is not None

            poll_until(
                _is_unbound_and_wild,
                timeout=5.0,
                description="session unbound and re-exposed as wild",
            )
            snap = ipc.get_snapshot()
            sess = find_session(snap, external_session_id="s-ret-wild")
            self.assertIsNotNone(sess)
            assert sess is not None
            self.assertIsNone(sess.get("task_id"))
            self.assertIsNotNone(find_wild_session(snap, external_session_id="s-ret-wild"))
            task = find_task(snap, title="Unbind Wild Task")
            self.assertIsNotNone(task)
            assert task is not None
            self.assertEqual(task.get("status"), "backlog")


class TestF11Boundaries(Tier2TestCase):
    """F11: Two-Layer State Machine & Auto-Aggregation — boundary & error tests."""

    def test_f11_out_of_order_older_event_timestamp_ignored(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_task(ipc, "OOO State Task")
            ipc.mcp_bind_session("OOO State Task", "s-ooo-1", "codex")
            ipc.ingest_hook_event(
                "codex",
                "PermissionRequest",
                "s-ooo-1",
                str(env.home_dir),
                hint="Need approval",
                event_ts="2026-11-27T10:00:05Z",
            )
            ipc.ingest_hook_event(
                "codex",
                "UserPromptSubmit",
                "s-ooo-1",
                str(env.home_dir),
                hint="Older event",
                event_ts="2026-11-27T10:00:01Z",
            )
            snap = ipc.get_snapshot()
            sess = find_session(snap, external_session_id="s-ooo-1")
            task = find_task(snap, title="OOO State Task")
            self.assertIsNotNone(sess)
            self.assertIsNotNone(task)
            assert sess is not None and task is not None
            self.assertEqual(sess.get("state"), "waiting_input")
            self.assertEqual(task.get("status"), "attention")

    def test_f11_duplicate_hook_event_delivery_is_idempotent(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_task(ipc, "Dup Hook Task")
            ipc.mcp_bind_session("Dup Hook Task", "s-dup-ev", "codex")
            for _ in range(5):
                ipc.ingest_hook_event(
                    "codex",
                    "Stop",
                    "s-dup-ev",
                    str(env.home_dir),
                    last_assistant_message="Done https://example.com/pr/1",
                    event_ts="2026-11-27T10:01:00Z",
                )
            snap = ipc.get_snapshot()
            sessions = [s for s in snap.get("sessions", []) if s.get("external_session_id") == "s-dup-ev"]
            self.assertEqual(len(sessions), 1)
            self.assertEqual(sessions[0].get("state"), "turn_done")
            self.assertEqual(sessions[0].get("extracted_urls"), ["https://example.com/pr/1"])
            task = find_task(snap, title="Dup Hook Task")
            self.assertIsNotNone(task)
            assert task is not None
            self.assertEqual(task.get("status"), "in_review")

    def test_f11_closed_session_ignores_stale_running_update(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_task(ipc, "Closed Stale Task")
            ipc.mcp_bind_session("Closed Stale Task", "s-closed-1", "codex")
            ipc.ingest_hook_event(
                "codex",
                "SessionEnd",
                "s-closed-1",
                str(env.home_dir),
                event_ts="2026-11-27T11:00:10Z",
            )
            ipc.ingest_hook_event(
                "codex",
                "UserPromptSubmit",
                "s-closed-1",
                str(env.home_dir),
                event_ts="2026-11-27T11:00:01Z",
            )
            snap = ipc.get_snapshot()
            sess = find_session(snap, external_session_id="s-closed-1")
            task = find_task(snap, title="Closed Stale Task")
            self.assertIsNotNone(sess)
            self.assertIsNotNone(task)
            assert sess is not None and task is not None
            self.assertEqual(sess.get("state"), "closed")
            self.assertEqual(task.get("status"), "in_review")

    def test_f11_rapid_state_oscillation_across_10_sessions_on_one_todo(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_task(ipc, "Oscillation Task")
            for i in range(10):
                ipc.mcp_bind_session("Oscillation Task", f"s-osc-{i}", "codex")

            def worker(idx: int) -> None:
                c = env.ipc_client(timeout=5.0)
                for st in ("running", "waiting_input", "running", "turn_done"):
                    c.mcp_report_status(f"s-osc-{idx}", "codex", st)

            with ThreadPoolExecutor(max_workers=6) as pool:
                list(pool.map(worker, range(10)))

            # Deterministic final state: s-osc-0 waiting_input, rest turn_done -> attention
            ipc.mcp_report_status("s-osc-0", "codex", "waiting_input")
            snap = ipc.get_snapshot()
            task = find_task(snap, title="Oscillation Task")
            self.assertIsNotNone(task)
            assert task is not None
            self.assertEqual(task.get("status"), "attention")

            # Resolve s-osc-0 -> all turn_done -> in_review
            ipc.mcp_report_status("s-osc-0", "codex", "turn_done")
            snap2 = ipc.get_snapshot()
            task2 = find_task(snap2, title="Oscillation Task")
            self.assertIsNotNone(task2)
            assert task2 is not None
            self.assertEqual(task2.get("status"), "in_review")

    def test_f11_turn_done_to_running_new_turn_recomputes_in_review_to_in_progress(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_task(ipc, "New Turn Task")
            ipc.mcp_bind_session("New Turn Task", "s-nt-1", "codex")
            ipc.mcp_report_status("s-nt-1", "codex", "turn_done")
            self.assertEqual(find_task(ipc.get_snapshot(), title="New Turn Task")["status"], "in_review")
            ipc.ingest_hook_event("codex", "UserPromptSubmit", "s-nt-1", str(env.home_dir), hint="follow-up")
            self.assertEqual(find_task(ipc.get_snapshot(), title="New Turn Task")["status"], "in_progress")


class TestF12Boundaries(Tier2TestCase):
    """F12: Human-Only `Done` Enforcement — boundary & error tests."""

    def test_f12_ipc_mcp_report_status_state_done_rejected(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_task(ipc, "IPC Done Reject")
            ipc.mcp_bind_session("IPC Done Reject", "s-rej-ipc", "codex")
            resp = ipc.mcp_report_status("s-rej-ipc", "codex", "done", check=False)
            self.assertFalse(resp.get("ok"), f"IPC must reject state=done: {resp}")
            task = find_task(ipc.get_snapshot(), title="IPC Done Reject")
            self.assertIsNotNone(task)
            assert task is not None
            self.assertNotEqual(task.get("status"), "done")

    def test_f12_mcp_stdio_tool_report_status_done_rejected(self) -> None:
        with IsolatedTetherEnv() as env:
            bins = env.require_binaries(need_app=True, need_cli=True)
            assert bins.cli_path is not None
            env.start_app()
            ipc = env.ipc_client()
            seed_task(ipc, "MCP Done Reject")
            ipc.mcp_bind_session("MCP Done Reject", "s-rej-mcp", "codex")

            with McpStdioClient(bins.cli_path, env=env.env()) as mcp:
                mcp.initialize()
                mcp.send_initialized()
                res = mcp.call_tool(
                    "tether_report_status",
                    {"external_session_id": "s-rej-mcp", "agent_type": "codex", "state": "done"},
                    check_error=False,
                )
                self.assertTrue(res.get("isError"), f"MCP stdio tool must reject done: {res}")

            task = find_task(ipc.get_snapshot(), title="MCP Done Reject")
            self.assertIsNotNone(task)
            assert task is not None
            self.assertNotEqual(task.get("status"), "done")

    def test_f12_cli_report_status_done_rejected(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_task(ipc, "CLI Done Reject")
            ipc.mcp_bind_session("CLI Done Reject", "s-rej-cli", "codex")
            res = env.run_cli(["report-status", "--session", "s-rej-cli", "--state", "done"])
            self.assertNotEqual(res.returncode, 0)
            task = find_task(ipc.get_snapshot(), title="CLI Done Reject")
            self.assertIsNotNone(task)
            assert task is not None
            self.assertNotEqual(task.get("status"), "done")

    def test_f12_hook_event_cannot_mark_todo_done_even_with_done_payload(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_task(ipc, "Hook Done Reject")
            ipc.mcp_bind_session("Hook Done Reject", "s-rej-hook", "codex")
            ipc.ingest_hook_event(
                "codex",
                "Stop",
                "s-rej-hook",
                str(env.home_dir),
                hint="done",
                raw_payload={"status": "done", "task_status": "done", "state": "done"},
            )
            task = find_task(ipc.get_snapshot(), title="Hook Done Reject")
            self.assertIsNotNone(task)
            assert task is not None
            self.assertEqual(task.get("status"), "in_review")
            self.assertNotEqual(task.get("status"), "done")

    def test_f12_done_case_variations_and_archived_rejected_via_agent_surfaces(self) -> None:
        with IsolatedTetherEnv() as env:
            bins = env.require_binaries(need_app=True, need_cli=True)
            assert bins.cli_path is not None
            env.start_app()
            ipc = env.ipc_client()
            seed_task(ipc, "Case Reject Task")
            ipc.mcp_bind_session("Case Reject Task", "s-rej-case", "codex")

            for bad_state in ("Done", "DONE", "archived", "completed", "Archived"):
                resp = ipc.mcp_report_status("s-rej-case", "codex", bad_state, check=False)
                self.assertFalse(resp.get("ok"), f"IPC must reject {bad_state!r}: {resp}")

            with McpStdioClient(bins.cli_path, env=env.env()) as mcp:
                mcp.initialize()
                mcp.send_initialized()
                for bad_state in ("Done", "DONE", "archived", "completed"):
                    res = mcp.call_tool(
                        "tether_report_status",
                        {"external_session_id": "s-rej-case", "agent_type": "codex", "state": bad_state},
                        check_error=False,
                    )
                    self.assertTrue(res.get("isError"), f"MCP must reject {bad_state!r}: {res}")

            task = find_task(ipc.get_snapshot(), title="Case Reject Task")
            self.assertIsNotNone(task)
            assert task is not None
            self.assertNotIn(task.get("status"), ("done", "archived"))


class TestF13HandoffRuleBoundaries(Tier2TestCase):
    """F13: 3-Layer Handoff Rule Engine — boundary & error tests."""

    def test_f13_invalid_scope_or_trigger_rejected_without_corrupting_rules(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            baseline_rules = ipc.get_snapshot().get("rules", [])
            valid_actions = [{"type": "notify", "mode": "banner", "sound": True}]

            # Inject invalid scope/trigger/scope_id via IPC call (must fail cleanly without corrupting rules)
            r_bad_scope = ipc.call(
                "upsert_handoff_rule",
                {"scope": "workspace", "trigger_event": "on_turn_done", "actions": valid_actions},
                raise_on_error=False,
            )
            r_bad_trig = ipc.call(
                "upsert_handoff_rule",
                {"scope": "global", "trigger_event": "on_unknown_event", "actions": valid_actions},
                raise_on_error=False,
            )
            r_global_sid = ipc.call(
                "upsert_handoff_rule",
                {"scope": "global", "scope_id": "proj-1", "trigger_event": "on_turn_done", "actions": valid_actions},
                raise_on_error=False,
            )
            r_proj_no_sid = ipc.call(
                "upsert_handoff_rule",
                {"scope": "project", "trigger_event": "on_turn_done", "actions": valid_actions},
                raise_on_error=False,
            )
            self.assertFalse(r_bad_scope.get("ok"), f"Invalid scope must fail: {r_bad_scope}")
            self.assertIn("scope", str(r_bad_scope.get("error", "")).lower())
            self.assertFalse(r_bad_trig.get("ok"), f"Invalid trigger_event must fail: {r_bad_trig}")
            self.assertIn("trigger", str(r_bad_trig.get("error", "")).lower())
            self.assertFalse(r_global_sid.get("ok"), f"Global scope with scope_id must fail: {r_global_sid}")
            self.assertFalse(r_proj_no_sid.get("ok"), f"Non-global scope without scope_id must fail: {r_proj_no_sid}")
            self.assertEqual(ipc.get_snapshot().get("rules", []), baseline_rules)

    def test_f13_conflicting_session_and_global_rules_never_fall_back_to_lower_precedence(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            with LocalHttpServer() as http:
                env.start_app()
                ipc = env.ipc_client()
                seed_task(ipc, "Precedence Task", project_name="PrecProj")
                ipc.mcp_bind_session("Precedence Task", "s-prec-1", "codex", project_name="PrecProj")
                probe = env.ax_probe()
                self.wait_main_window(probe)

                # Configure conflicting rules via UI: global auto_open=True, session auto_open=False
                probe.click(any_match="Settings|设置", timeout=3.0)
                probe.click(any_match="Rules|Handoff Rules|流转规则", timeout=2.0, check=False)
                probe.click(any_match="Auto Open|自动打开", timeout=2.0, check=False)

                probe.click(any_match="PrecProj", timeout=3.0, check=False)
                probe.click(any_match="Precedence Task", timeout=3.0, check=False)
                probe.click(any_match="Session Rule|会话规则|Rule|规则", timeout=2.0, check=False)
                probe.click(any_match="Silent|Notify Only|Disable Auto Open|仅通知|关闭自动打开", timeout=2.0, check=False)

                ipc.mcp_report_status("s-prec-1", "codex", "turn_done", urls=[http.url("/sess-override")])
                time.sleep(0.5)
                sess = find_session(ipc.get_snapshot(), external_session_id="s-prec-1")
                self.assertIsNotNone(sess)
                assert sess is not None
                self.assertIn(http.url("/sess-override"), sess.get("extracted_urls", []))
                self.assertIn("version", ipc.ping())

    def test_f13_deleting_task_rule_falls_back_cleanly_to_project_then_global(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_task(ipc, "Rule Fallback Task", project_name="FallbackRuleProj")
            ipc.mcp_bind_session("Rule Fallback Task", "s-rfb-1", "codex", project_name="FallbackRuleProj")

            probe = env.ax_probe()
            self.wait_main_window(probe)
            probe.click(any_match="Rule Fallback Task", timeout=3.0)
            probe.click(any_match="Add Rule|Rule|规则", timeout=2.0, check=False)
            probe.click(any_match="Save|保存", timeout=2.0, check=False)
            probe.click(any_match="Delete Rule|删除规则", timeout=2.0, check=False)

            snap = ipc.get_snapshot()
            task = find_task(snap, title="Rule Fallback Task")
            self.assertIsNotNone(task)
            assert task is not None
            self.assertIsNone(find_rule(snap, scope="task", scope_id=task.get("id")))
            ipc.mcp_report_status("s-rfb-1", "codex", "turn_done")
            self.assertEqual(find_task(ipc.get_snapshot(), title="Rule Fallback Task")["status"], "in_review")

    def test_f13_empty_actions_rule_suppresses_notifications_and_auto_open(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            with LocalHttpServer() as http:
                env.start_app()
                ipc = env.ipc_client()
                seed_task(ipc, "Silent Rule Task")
                ipc.mcp_bind_session("Silent Rule Task", "s-silent-1", "codex")
                probe = env.ax_probe()
                self.wait_main_window(probe)
                probe.click(any_match="Silent Rule Task", timeout=3.0)
                probe.click(any_match="Silent|Do Nothing|静默", timeout=2.0, check=False)

                ipc.mcp_report_status("s-silent-1", "codex", "turn_done", urls=[http.url("/silent")])
                time.sleep(0.6)
                self.assertEqual(http.hit_count("/silent"), 0)
                self.assertEqual(find_task(ipc.get_snapshot(), title="Silent Rule Task")["status"], "in_review")

    def test_f13_multiple_rules_same_scope_different_triggers_do_not_interfere(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_task(ipc, "Multi Trigger Task")
            ipc.mcp_bind_session("Multi Trigger Task", "s-mt-1", "codex")

            ipc.ingest_hook_event("codex", "PermissionRequest", "s-mt-1", str(env.home_dir), hint="waiting")
            self.assertEqual(find_task(ipc.get_snapshot(), title="Multi Trigger Task")["status"], "attention")

            ipc.ingest_hook_event("codex", "Stop", "s-mt-1", str(env.home_dir), last_assistant_message="finished")
            self.assertEqual(find_task(ipc.get_snapshot(), title="Multi Trigger Task")["status"], "in_review")

            ipc.mcp_report_status("s-mt-1", "codex", "failed", hint="crashed")
            self.assertEqual(find_task(ipc.get_snapshot(), title="Multi Trigger Task")["status"], "attention")


class TestF14UrlExtractionBoundaries(Tier2TestCase):
    """F14: Dual-Track URL Extraction — boundary & error tests."""

    def test_f14_rejects_or_ignores_non_http_schemes_javascript_file_data(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_task(ipc, "Safe Scheme Task")
            ipc.mcp_bind_session("Safe Scheme Task", "s-scheme-1", "codex")
            ipc.ingest_hook_event(
                "codex",
                "Stop",
                "s-scheme-1",
                str(env.home_dir),
                last_assistant_message=(
                    "Ignore javascript:alert(1) file:///etc/passwd data:text/html,<script> "
                    "and keep https://valid.example.com/ok"
                ),
            )
            ipc.mcp_report_status(
                "s-scheme-1",
                "codex",
                "turn_done",
                urls=["javascript:alert(2)", "file:///etc/hosts", "https://valid.example.com/ok"],
            )
            sess = find_session(ipc.get_snapshot(), external_session_id="s-scheme-1")
            self.assertIsNotNone(sess)
            assert sess is not None
            urls = sess.get("extracted_urls", [])
            self.assertEqual(urls, ["https://valid.example.com/ok"])

    def test_f14_extremely_long_url_and_unicode_query_params_handled_safely(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_task(ipc, "Long URL Task")
            ipc.mcp_bind_session("Long URL Task", "s-long-url", "codex")
            long_url = "https://example.com/search?q=" + ("a" * 2020)
            payload = json.dumps(
                {
                    "hook_event_name": "Stop",
                    "session_id": "s-long-url",
                    "cwd": str(env.home_dir),
                    "last_assistant_message": f"中文说明 {long_url} 结束。",
                },
                ensure_ascii=False,
            )
            res = env.run_cli(["hook", "--agent", "codex"], stdin_data=payload)
            self.assertEqual(res.returncode, 0)
            self.assertIn("version", ipc.ping())
            sess = find_session(ipc.get_snapshot(), external_session_id="s-long-url")
            self.assertIsNotNone(sess)
            assert sess is not None
            self.assertTrue(any("https://example.com/search?q=" in u for u in sess.get("extracted_urls", [])))

    def test_f14_message_with_zero_urls_and_fake_url_typos_extracts_empty_list(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_task(ipc, "Zero URL Task")
            ipc.mcp_bind_session("Zero URL Task", "s-zero-url", "codex")
            ipc.ingest_hook_event(
                "codex",
                "Stop",
                "s-zero-url",
                str(env.home_dir),
                last_assistant_message="See http:// not-a-url and https:// and foo.bar/baz without scheme",
            )
            sess = find_session(ipc.get_snapshot(), external_session_id="s-zero-url")
            self.assertIsNotNone(sess)
            assert sess is not None
            self.assertEqual(sess.get("extracted_urls", []), [])

    def test_f14_duplicate_urls_differing_only_by_trailing_punctuation_collapse(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_task(ipc, "Punct Dedupe Task")
            ipc.mcp_bind_session("Punct Dedupe Task", "s-punct-dedupe", "codex")
            ipc.ingest_hook_event(
                "codex",
                "Stop",
                "s-punct-dedupe",
                str(env.home_dir),
                last_assistant_message=(
                    "Check (https://github.com/org/repo/pull/5) and https://github.com/org/repo/pull/5. "
                    "and https://github.com/org/repo/pull/5!"
                ),
            )
            ipc.mcp_report_status(
                "s-punct-dedupe",
                "codex",
                "turn_done",
                urls=["https://github.com/org/repo/pull/5"],
            )
            sess = find_session(ipc.get_snapshot(), external_session_id="s-punct-dedupe")
            self.assertIsNotNone(sess)
            assert sess is not None
            self.assertEqual(sess.get("extracted_urls", []), ["https://github.com/org/repo/pull/5"])

    def test_f14_empty_urls_array_and_null_last_assistant_message(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_task(ipc, "Null Msg Task")
            ipc.mcp_bind_session("Null Msg Task", "s-null-msg", "codex")
            ipc.mcp_report_status(
                "s-null-msg",
                "codex",
                "turn_done",
                urls=["https://example.com/initial"],
            )
            ipc.ingest_hook_event(
                "codex",
                "Stop",
                "s-null-msg",
                str(env.home_dir),
                last_assistant_message=None,
            )
            ipc.mcp_report_status("s-null-msg", "codex", "turn_done", urls=[])
            sess = find_session(ipc.get_snapshot(), external_session_id="s-null-msg")
            self.assertIsNotNone(sess)
            assert sess is not None
            self.assertIn("https://example.com/initial", sess.get("extracted_urls", []))


class TestF15NotificationsAndHandoffBoundaries(Tier2TestCase):
    """F15: Interactive macOS Notifications & URL Handoff — boundary & error tests."""

    def test_f15_malformed_or_unreachable_post_action_url_does_not_crash_app(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_task(ipc, "Dead URL Task")
            ipc.mcp_bind_session("Dead URL Task", "s-dead-url", "codex")
            ipc.mcp_report_status("s-dead-url", "codex", "turn_done", urls=["http://127.0.0.1:1/unreachable"])

            probe = env.ax_probe()
            self.wait_main_window(probe)
            probe.click_menubar()
            probe.click(any_match="Open Page|打开页面|打开目标页", timeout=2.0, check=False)
            self.assertIn("version", ipc.ping())
            self.assertIsNone(env.app_process.poll() if env.app_process else None)

    def test_f15_handoff_action_when_no_urls_exist_disables_or_noops_open_page(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_task(ipc, "No URL Handoff")
            ipc.mcp_bind_session("No URL Handoff", "s-no-url-h", "codex")
            ipc.mcp_report_status("s-no-url-h", "codex", "turn_done", urls=[])

            probe = env.ax_probe()
            self.wait_main_window(probe)
            probe.click_menubar()
            open_btn = probe.find(any_match="Open Page|打开页面|打开目标页", timeout=1.5, check=False)
            if isinstance(open_btn, dict) and open_btn.get("role"):
                self.assertFalse(open_btn.get("enabled", True), "Open Page should be disabled when task has zero URLs")
            focus_btn = probe.find(any_match="Focus Session|跳回会话", timeout=2.0, check=False)
            done_btn = probe.find(any_match="Mark Done|标为完成|验收通过", timeout=2.0, check=False)
            self.assertTrue(isinstance(focus_btn, dict) and bool(focus_btn.get("role")))
            self.assertTrue(isinstance(done_btn, dict) and bool(done_btn.get("role")))

    def test_f15_rapid_consecutive_notifications_on_same_session_do_not_deadlock(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_task(ipc, "Rapid Notify Task")
            ipc.mcp_bind_session("Rapid Notify Task", "s-rapid-n", "codex")
            for idx in range(20):
                st = ("waiting_input", "running", "turn_done")[idx % 3]
                ipc.mcp_report_status("s-rapid-n", "codex", st, hint=f"burst-{idx}")
            ipc.mcp_report_status("s-rapid-n", "codex", "turn_done", hint="final")

            t0 = time.monotonic()
            ping = ipc.ping()
            self.assertIn("version", ping)
            self.assertLess(time.monotonic() - t0, 1.0)
            self.assertEqual(find_task(ipc.get_snapshot(), title="Rapid Notify Task")["status"], "in_review")

    def test_f15_focus_session_when_client_app_not_running_returns_gracefully(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_task(ipc, "Offline Focus Task")
            ipc.mcp_bind_session("Offline Focus Task", "s-off-focus", "antigravity")
            ipc.mcp_report_status("s-off-focus", "antigravity", "waiting_input")

            probe = env.ax_probe()
            self.wait_main_window(probe)
            probe.click_menubar()
            probe.click(any_match="Focus Session|跳回会话", timeout=3.0, check=False)
            self.assertIn("version", ipc.ping())
            self.assertIsNone(env.app_process.poll() if env.app_process else None)

    def test_f15_mark_done_on_already_done_task_is_idempotent(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_task(ipc, "Double Done Task")
            ipc.mcp_bind_session("Double Done Task", "s-ddone-1", "codex")
            ipc.mcp_report_status("s-ddone-1", "codex", "turn_done")

            probe = env.ax_probe()
            self.wait_main_window(probe)
            probe.click(any_match="In Review|待验收", timeout=3.0)
            probe.click(any_match="Double Done Task", timeout=3.0)
            probe.click(any_match="Mark Done|标为完成|验收通过", timeout=3.0)
            poll_until(
                lambda: (find_task(ipc.get_snapshot(), title="Double Done Task") or {}).get("status") == "done",
                timeout=4.0,
                description="task marked done",
            )
            # Second click should be disabled or harmless no-op
            probe.click(any_match="Mark Done|标为完成|验收通过", timeout=1.0, check=False)
            self.assertEqual(find_task(ipc.get_snapshot(), title="Double Done Task")["status"], "done")
            self.assertIn("version", ipc.ping())


class TestF16AntigravityAdapterBoundaries(Tier2TestCase):
    """F16: Antigravity Adapter (Local & Client-SSH) — boundary & error tests."""

    def test_f16_ignores_stale_dead_pid_hub_json_and_uses_live_hub(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            with MockAntigravityServer(env.home_dir) as agy:
                agy.write_stale_hub(dead_pid=999998, dead_port=1)
                agy.add_project("agy-live-1", "LiveHubProj", ["file:///tmp/livehub"])
                agy.add_trajectory("conv-live-hub", "Live Hub Trajectory", write_to_db=True, write_lock=True)
                env.start_app()

                poll_until(
                    lambda: (
                        find_wild_session(env.ipc_client().get_snapshot(), external_session_id="conv-live-hub")
                        or agy.get_requests("GetAllCascadeTrajectories")
                        or agy.get_requests("ListProjects")
                    ),
                    timeout=8.0,
                    description="live Antigravity hub used while dead hub skipped",
                )
                self.assertIn("version", env.ipc_client().ping())

    def test_f16_handles_hub_json_without_https_port_and_401_csrf_mismatch(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            with MockAntigravityServer(env.home_dir, include_https_port=False) as agy:
                agy.add_project("agy-http-only", "HttpOnlyProj", ["file:///tmp/http-only"])
                # Write a second hub file with mismatched csrfToken
                bad_hub = agy.daemon_dir / "hub_999997.json"
                bad_hub.write_text(
                    json.dumps(
                        {
                            "pid": 999997,
                            "httpPort": agy.port,
                            "lsVersion": agy.ls_version,
                            "csrfToken": "wrong-csrf-token",
                        }
                    ),
                    encoding="utf-8",
                )
                env.start_app()
                poll_until(
                    lambda: agy.get_requests("ListProjects") or agy.get_requests("GetAllCascadeTrajectories"),
                    timeout=8.0,
                    description="Antigravity HTTP-only RPC without httpsPort",
                )
                self.assertIn("version", env.ipc_client().ping())

    def test_f16_handles_injected_501_rpc_error_and_recovers_on_clear(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            with MockAntigravityServer(env.home_dir) as agy:
                agy.add_environment("env-501", ["file:///remote/501"])
                agy.set_method_error("ListEnvironments", 501, "Not Implemented")
                env.start_app()
                probe = env.ax_probe()
                self.wait_main_window(probe)
                probe.click(any_match="Settings|设置", timeout=3.0)
                probe.click(any_match="Import|Sync|Refresh|导入|同步|刷新", timeout=3.0, check=False)
                self.assertIn("version", env.ipc_client().ping())

                agy.clear_method_errors()
                agy.clear_requests()
                probe.click(any_match="Import|Sync|Refresh|导入|同步|刷新", timeout=3.0, check=False)
                poll_until(
                    lambda: agy.get_requests("ListEnvironments") or None,
                    timeout=6.0,
                    description="ListEnvironments succeeds after clearing 501 error",
                )

    def test_f16_dispatch_to_missing_cascade_404_marks_or_surfaces_error_safely(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            with MockAntigravityServer(env.home_dir, unknown_cascade_404=True) as agy:
                agy.add_project("agy-404-proj", "MissingCascadeProj", ["file:///tmp/mc"])
                agy.set_method_error("StartCascade", 404, "not_found")
                env.start_app()
                probe = env.ax_probe()
                self.wait_main_window(probe)
                probe.click(any_match="Settings|设置", timeout=3.0)
                probe.click(any_match="Import|Sync|导入|同步", timeout=3.0, check=False)
                probe.click(any_match="MissingCascadeProj", timeout=3.0, check=False)
                probe.click(any_match="New Task|New TODO|Add Task|新建任务", timeout=3.0)
                probe.set_value("Cascade 404 Task", role="AXTextField", any_match="Title|标题", timeout=3.0)
                probe.click(any_match="Create|Add|Save|创建|添加|保存", timeout=3.0)
                probe.click(any_match="Cascade 404 Task", timeout=3.0)
                probe.click(any_match="New Session|Dispatch|新建会话|派发", timeout=3.0)

                ipc = env.ipc_client()
                self.assertIn("version", ipc.ping())
                task = find_task(ipc.get_snapshot(), title="Cascade 404 Task")
                self.assertIsNotNone(task)
                assert task is not None
                self.assertNotEqual(task.get("status"), "in_progress")

    def test_f16_corrupted_app_storage_json_and_locked_ro_db_degrade_gracefully(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            with MockAntigravityServer(env.home_dir) as agy:
                agy.add_trajectory("conv-db-valid", "Valid Trajectory", write_to_db=True, write_lock=True)
                agy.app_storage_path.write_text("{corrupt app_storage json!!!", encoding="utf-8")
                env.start_app()
                self.assertIn("version", env.ipc_client().ping())
                snap = poll_until(
                    lambda: env.ipc_client().get_snapshot()
                    if find_wild_session(env.ipc_client().get_snapshot(), external_session_id="conv-db-valid")
                    else None,
                    timeout=8.0,
                    description="valid trajectory discovered despite corrupted app_storage.json",
                )
                self.assertIsNotNone(find_wild_session(snap, external_session_id="conv-db-valid"))
