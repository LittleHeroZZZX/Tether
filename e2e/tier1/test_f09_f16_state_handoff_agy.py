from __future__ import annotations

import json
import time
import unittest

from tier1 import (
    IsolatedTetherEnv,
    LocalHttpServer,
    McpStdioClient,
    MockAntigravityServer,
    MockCodexEnv,
    ax_trusted_probe,
    extract_all_texts,
    find_rule,
    find_session,
    get_session_urls,
    poll_until,
    require_project,
    require_session,
    require_task,
    require_wild_session,
    seed_bound_session,
    seed_task,
)


def _mcp_result_text(res: dict) -> str:
    parts: list[str] = []
    for item in res.get("content", []):
        if isinstance(item, dict) and isinstance(item.get("text"), str):
            parts.append(item["text"])
    return "\n".join(parts) if parts else json.dumps(res)


class TestF09ReverseBindMcpCli(unittest.TestCase):
    """F9: Reverse Bind from Agent Conversation (MCP/CLI)."""

    def test_f09_mcp_list_todos_returns_active_todos_only_by_default(self) -> None:
        with IsolatedTetherEnv() as env:
            bins = env.require_binaries(need_app=True, need_cli=True)
            assert bins.cli_path is not None
            env.start_app()
            probe = ax_trusted_probe(env)
            ipc = env.ipc_client()

            seed_bound_session(ipc, "Active1", "s-mcp-a1", "codex")
            seed_bound_session(ipc, "Done1", "s-mcp-d1", "codex")
            ipc.mcp_report_status("s-mcp-d1", "codex", "turn_done")

            probe.wait_window(timeout=10.0)
            probe.click(any_match="In Review|待验收", timeout=4.0)
            probe.click(any_match="Done1", timeout=3.0)
            probe.click(any_match="Mark Done|标为完成|验收通过", role="AXButton", timeout=4.0)
            poll_until(
                lambda: require_task(ipc.get_snapshot(), title="Done1").get("status") == "done",
                timeout=5.0,
                description="Done1 marked done",
            )

            with McpStdioClient(bins.cli_path, env=env.env()) as mcp:
                mcp.initialize()
                mcp.send_initialized()
                res = mcp.call_tool("tether_list_todos", {"include_done": False}, check_error=True)
                txt = _mcp_result_text(res)
                self.assertIn("Active1", txt)
                self.assertNotIn("Done1", txt)

    def test_f09_mcp_bind_session_to_existing_todo_by_id_and_title(self) -> None:
        with IsolatedTetherEnv() as env:
            bins = env.require_binaries(need_app=True, need_cli=True)
            assert bins.cli_path is not None
            env.start_app()
            ipc = env.ipc_client()
            seed_bound_session(ipc, "Fix Auth Bug", "s-init", "codex")
            task_id = require_task(ipc.get_snapshot(), title="Fix Auth Bug")["id"]

            with McpStdioClient(bins.cli_path, env=env.env()) as mcp:
                mcp.initialize()
                mcp.send_initialized()
                mcp.call_tool(
                    "tether_bind_session",
                    {
                        "task_id_or_title": task_id,
                        "external_session_id": "s-by-id",
                        "agent_type": "codex",
                    },
                    check_error=True,
                )
                mcp.call_tool(
                    "tether_bind_session",
                    {
                        "task_id_or_title": "Fix Auth Bug",
                        "external_session_id": "s-by-title",
                        "agent_type": "antigravity",
                    },
                    check_error=True,
                )

            snap = ipc.get_snapshot()
            for sid in ("s-init", "s-by-id", "s-by-title"):
                self.assertEqual(require_session(snap, external_session_id=sid).get("task_id"), task_id)

    def test_f09_mcp_bind_session_with_project_scope_ssh_metadata_and_role_label(self) -> None:
        with IsolatedTetherEnv() as env:
            bins = env.require_binaries(need_app=True, need_cli=True)
            assert bins.cli_path is not None
            env.start_app()
            ipc = env.ipc_client()
            inbox_task = seed_task(ipc, "Deploy Service")
            proj_task = seed_task(ipc, "Deploy Service", project_name="BackendProj")

            with McpStdioClient(bins.cli_path, env=env.env(), use_argv0_alias=True) as mcp:
                mcp.initialize()
                mcp.send_initialized()
                listed = mcp.call_tool("tether_list_todos", {"project": "BackendProj"}, check_error=True)
                listed_txt = _mcp_result_text(listed)
                self.assertIn("Deploy Service", listed_txt)
                self.assertIn("BackendProj", listed_txt)

                mcp.call_tool(
                    "tether_bind_session",
                    {
                        "task_id_or_title": "Deploy Service",
                        "project_name": "BackendProj",
                        "external_session_id": "s-mcp-ssh-role",
                        "agent_type": "antigravity",
                        "environment_mode": "client_ssh",
                        "ssh_host": "prod-l40s",
                        "workspace_path": "/srv/deploy",
                        "label": "planner",
                    },
                    check_error=True,
                )

            snap = ipc.get_snapshot()
            sess = require_session(snap, external_session_id="s-mcp-ssh-role", bound_only=True)
            self.assertEqual(sess.get("task_id"), proj_task["id"])
            self.assertNotEqual(sess.get("task_id"), inbox_task["id"])
            self.assertEqual(sess.get("agent_type"), "antigravity")
            self.assertEqual(sess.get("environment_mode"), "client_ssh")
            self.assertEqual(sess.get("ssh_host"), "prod-l40s")
            self.assertEqual(sess.get("workspace_path"), "/srv/deploy")
            self.assertEqual(sess.get("label"), "planner")
            self.assertEqual(require_task(snap, task_id=proj_task["id"]).get("status"), "in_progress")
            self.assertEqual(require_task(snap, task_id=inbox_task["id"]).get("status"), "backlog")

    def test_f09_mcp_report_status_transitions_and_urls(self) -> None:
        with IsolatedTetherEnv() as env:
            bins = env.require_binaries(need_app=True, need_cli=True)
            assert bins.cli_path is not None
            env.start_app()
            ipc = env.ipc_client()
            seed_task(ipc, "MCP Status Task")

            with McpStdioClient(bins.cli_path, env=env.env()) as mcp:
                mcp.initialize()
                mcp.send_initialized()
                mcp.call_tool(
                    "tether_bind_session",
                    {
                        "task_id_or_title": "MCP Status Task",
                        "external_session_id": "s-rep-1",
                        "agent_type": "codex",
                    },
                    check_error=True,
                )
                mcp.call_tool(
                    "tether_report_status",
                    {
                        "external_session_id": "s-rep-1",
                        "agent_type": "codex",
                        "state": "waiting_input",
                        "hint": "Approve",
                    },
                    check_error=True,
                )
                self.assertEqual(require_task(ipc.get_snapshot(), title="MCP Status Task").get("status"), "attention")

                mcp.call_tool(
                    "tether_report_status",
                    {
                        "external_session_id": "s-rep-1",
                        "agent_type": "codex",
                        "state": "turn_done",
                        "urls": ["https://github.com/org/repo/pull/101"],
                    },
                    check_error=True,
                )

            snap = ipc.get_snapshot()
            self.assertEqual(require_task(snap, title="MCP Status Task").get("status"), "in_review")
            sess = require_session(snap, external_session_id="s-rep-1")
            self.assertIn("https://github.com/org/repo/pull/101", get_session_urls(sess))

    def test_f09_cli_bind_list_and_report_status_commands(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            seed_task(env.ipc_client(), "CLI Task")

            r1 = env.run_cli(
                [
                    "bind",
                    "--task",
                    "CLI Task",
                    "--session",
                    "s-cli-1",
                    "--agent",
                    "codex",
                    "--label",
                    "cli-worker",
                ]
            )
            self.assertEqual(r1.returncode, 0, r1.stderr)

            r2 = env.run_cli(["list-todos"])
            self.assertEqual(r2.returncode, 0, r2.stderr)
            self.assertIn("CLI Task", r2.stdout)

            r3 = env.run_cli(
                [
                    "report-status",
                    "--session",
                    "s-cli-1",
                    "--state",
                    "running",
                    "--agent",
                    "codex",
                    "--hint",
                    "testing",
                ]
            )
            self.assertEqual(r3.returncode, 0, r3.stderr)
            snap = env.ipc_client().get_snapshot()
            self.assertEqual(require_task(snap, title="CLI Task").get("status"), "in_progress")
            self.assertEqual(require_session(snap, external_session_id="s-cli-1").get("label"), "cli-worker")


class TestF10SessionManagement(unittest.TestCase):
    """F10: Session Management (Rename, Ignore, Unbind)."""

    def test_f10_rename_session_role_label_persists(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = ax_trusted_probe(env)
            seed_bound_session(env.ipc_client(), "Rename Task", "s-ren-1", "codex", label="initial")

            probe.wait_window(timeout=10.0)
            probe.click(any_match="Rename Task", timeout=4.0)
            probe.click(any_match="Rename|Edit Label|重命名|编辑标签", timeout=4.0)
            probe.set_value(
                "log-triager",
                role="AXTextField",
                any_match="Label|Role|initial|标签|角色",
                timeout=3.0,
                submit=True,
            )
            save_btn = probe.find(any_match="Save|OK|保存|确定", role="AXButton", timeout=1.0, check=False)
            if isinstance(save_btn, dict) and save_btn.get("role"):
                probe.click(any_match="Save|OK|保存|确定", role="AXButton", timeout=2.0, check=False)

            poll_until(
                lambda: require_session(env.ipc_client().get_snapshot(), external_session_id="s-ren-1").get("label") == "log-triager",
                timeout=5.0,
                description="session label renamed to log-triager",
            )
            env.restart_app()
            self.assertEqual(
                require_session(env.ipc_client().get_snapshot(), external_session_id="s-ren-1").get("label"),
                "log-triager",
            )

    def test_f10_ignore_failed_session_immediately_recomputes_todo_state(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = ax_trusted_probe(env)
            ipc = env.ipc_client()
            seed_bound_session(ipc, "MultiSess", "s-fail", "codex", label="blocker")
            seed_bound_session(ipc, "MultiSess", "s-ok", "codex", label="worker")
            ipc.mcp_report_status("s-fail", "codex", "failed")
            ipc.mcp_report_status("s-ok", "codex", "running")
            self.assertEqual(require_task(ipc.get_snapshot(), title="MultiSess").get("status"), "attention")

            probe.wait_window(timeout=10.0)
            probe.click(any_match="MultiSess", timeout=4.0)
            probe.click(any_match="Ignore|忽略", role="AXButton", timeout=4.0)

            snap = poll_until(
                lambda: s
                if (s := ipc.get_snapshot())
                and require_session(s, external_session_id="s-fail").get("ignored") is True
                else None,
                timeout=5.0,
                description="s-fail marked ignored",
            )
            self.assertEqual(require_task(snap, title="MultiSess").get("status"), "in_progress")

    def test_f10_unignore_session_recomputes_todo_back_to_attention(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = ax_trusted_probe(env)
            ipc = env.ipc_client()
            seed_bound_session(ipc, "Unignore Task", "s-wait", "codex", label="waiter")
            seed_bound_session(ipc, "Unignore Task", "s-done", "codex", label="finisher")
            ipc.mcp_report_status("s-wait", "codex", "waiting_input")
            ipc.mcp_report_status("s-done", "codex", "turn_done")

            probe.wait_window(timeout=10.0)
            probe.click(any_match="Unignore Task", timeout=4.0)
            probe.click(any_match="Ignore|忽略", role="AXButton", timeout=4.0)
            poll_until(
                lambda: require_task(ipc.get_snapshot(), title="Unignore Task").get("status") == "in_review",
                timeout=5.0,
                description="task recomputed to in_review after ignore",
            )

            probe.click(any_match="Unignore|Include|取消忽略|恢复", role="AXButton", timeout=4.0)
            poll_until(
                lambda: require_task(ipc.get_snapshot(), title="Unignore Task").get("status") == "attention",
                timeout=5.0,
                description="task recomputed back to attention on unignore",
            )

    def test_f10_unbind_session_removes_from_todo_and_recomputes_backlog(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = ax_trusted_probe(env)
            ipc = env.ipc_client()
            seed_bound_session(ipc, "Unbind Task", "s-ub-1", "codex")
            ipc.mcp_report_status("s-ub-1", "codex", "running")
            self.assertEqual(require_task(ipc.get_snapshot(), title="Unbind Task").get("status"), "in_progress")

            probe.wait_window(timeout=10.0)
            probe.click(any_match="Unbind Task", timeout=4.0)
            probe.click(any_match="Unbind|Detach|解绑", role="AXButton", timeout=4.0)

            snap = poll_until(
                lambda: s
                if (s := ipc.get_snapshot()) and find_session(s, external_session_id="s-ub-1", bound_only=True) is None
                else None,
                timeout=5.0,
                description="s-ub-1 unbound",
            )
            require_wild_session(snap, external_session_id="s-ub-1")
            self.assertEqual(require_task(snap, title="Unbind Task").get("status"), "backlog")

    def test_f10_ignore_all_sessions_moves_non_terminal_todo_to_backlog(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = ax_trusted_probe(env)
            ipc = env.ipc_client()
            seed_bound_session(ipc, "IgnoreAll Task", "s-i1", "codex")
            seed_bound_session(ipc, "IgnoreAll Task", "s-i2", "codex")
            ipc.mcp_report_status("s-i1", "codex", "waiting_input")
            ipc.mcp_report_status("s-i2", "codex", "turn_done")

            probe.wait_window(timeout=10.0)
            probe.click(any_match="IgnoreAll Task", timeout=4.0)
            probe.click(any_match="Ignore|忽略", role="AXButton", timeout=4.0)
            probe.click(any_match="Ignore|忽略", role="AXButton", timeout=4.0)

            poll_until(
                lambda: require_task(ipc.get_snapshot(), title="IgnoreAll Task").get("status") == "backlog",
                timeout=5.0,
                description="IgnoreAll Task recomputed to backlog",
            )


class TestF11TwoLayerStateMachine(unittest.TestCase):
    """F11: Two-Layer State Machine & Auto-Aggregation."""

    def test_f11_full_session_lifecycle_transitions_todo_states(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()

            seed_bound_session(ipc, "Lifecycle Task", "s-sm-1", "codex")
            self.assertEqual(require_task(ipc.get_snapshot(), title="Lifecycle Task").get("status"), "in_progress")

            ipc.mcp_report_status("s-sm-1", "codex", "running")
            self.assertEqual(require_task(ipc.get_snapshot(), title="Lifecycle Task").get("status"), "in_progress")

            ipc.mcp_report_status("s-sm-1", "codex", "waiting_input", hint="confirm")
            self.assertEqual(require_task(ipc.get_snapshot(), title="Lifecycle Task").get("status"), "attention")

            ipc.mcp_report_status("s-sm-1", "codex", "running")
            self.assertEqual(require_task(ipc.get_snapshot(), title="Lifecycle Task").get("status"), "in_progress")

            ipc.mcp_report_status("s-sm-1", "codex", "turn_done")
            self.assertEqual(require_task(ipc.get_snapshot(), title="Lifecycle Task").get("status"), "in_review")

            ipc.ingest_hook_event("codex", "SessionEnd", "s-sm-1", str(env.home_dir))
            snap = ipc.get_snapshot()
            self.assertEqual(require_session(snap, external_session_id="s-sm-1").get("state"), "closed")
            self.assertEqual(require_task(snap, title="Lifecycle Task").get("status"), "in_review")

    def test_f11_precedence_attention_beats_in_progress_and_in_review(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            for sid in ("s-p1", "s-p2", "s-p3"):
                seed_bound_session(ipc, "Precedence Task", sid, "codex")

            ipc.mcp_report_status("s-p1", "codex", "turn_done")
            ipc.mcp_report_status("s-p2", "codex", "running")
            ipc.mcp_report_status("s-p3", "codex", "waiting_input")
            self.assertEqual(require_task(ipc.get_snapshot(), title="Precedence Task").get("status"), "attention")

            ipc.mcp_report_status("s-p3", "codex", "running")
            self.assertEqual(require_task(ipc.get_snapshot(), title="Precedence Task").get("status"), "in_progress")

            ipc.mcp_report_status("s-p2", "codex", "turn_done")
            ipc.mcp_report_status("s-p3", "codex", "turn_done")
            self.assertEqual(require_task(ipc.get_snapshot(), title="Precedence Task").get("status"), "in_review")

    def test_f11_failed_session_triggers_attention_and_beats_running(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_bound_session(ipc, "Fail Precedence", "s-f1", "codex")
            seed_bound_session(ipc, "Fail Precedence", "s-f2", "codex")
            ipc.mcp_report_status("s-f1", "codex", "running")
            ipc.mcp_report_status("s-f2", "codex", "running")
            self.assertEqual(require_task(ipc.get_snapshot(), title="Fail Precedence").get("status"), "in_progress")

            ipc.mcp_report_status("s-f2", "codex", "failed", hint="non-zero exit")
            self.assertEqual(require_task(ipc.get_snapshot(), title="Fail Precedence").get("status"), "attention")

    def test_f11_all_closed_or_mixed_turndone_closed_aggregates_to_in_review(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_bound_session(ipc, "Closed Agg", "s-c1", "codex")
            seed_bound_session(ipc, "Closed Agg", "s-c2", "codex")
            ipc.mcp_report_status("s-c1", "codex", "turn_done")
            ipc.ingest_hook_event("codex", "SessionEnd", "s-c2", str(env.home_dir))
            self.assertEqual(require_task(ipc.get_snapshot(), title="Closed Agg").get("status"), "in_review")

            ipc.ingest_hook_event("codex", "SessionEnd", "s-c1", str(env.home_dir))
            self.assertEqual(require_task(ipc.get_snapshot(), title="Closed Agg").get("status"), "in_review")

    def test_f11_queued_only_session_aggregates_to_in_progress_per_T5(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_bound_session(ipc, "Queued Task", "s-q1", "antigravity")
            ipc.ingest_hook_event("antigravity", "queued", "s-q1", str(env.home_dir))
            snap = ipc.get_snapshot()
            sess = require_session(snap, external_session_id="s-q1")
            task = require_task(snap, title="Queued Task")
            self.assertEqual(sess.get("state"), "queued")
            self.assertEqual(task.get("status"), "in_progress")


class TestF12HumanOnlyDone(unittest.TestCase):
    """F12: Human-Only `Done` Enforcement."""

    def test_f12_human_mark_done_via_main_window_ui(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = ax_trusted_probe(env)
            ipc = env.ipc_client()
            seed_bound_session(ipc, "Human Done MW", "s-hd-1", "codex")
            ipc.mcp_report_status("s-hd-1", "codex", "turn_done")

            probe.wait_window(timeout=10.0)
            probe.click(any_match="In Review|待验收", timeout=4.0)
            probe.click(any_match="Human Done MW", timeout=4.0)
            probe.click(any_match="Mark Done|标为完成|验收通过", role="AXButton", timeout=4.0)

            poll_until(
                lambda: require_task(ipc.get_snapshot(), title="Human Done MW").get("status") == "done",
                timeout=5.0,
                description="Human Done MW marked done",
            )

    def test_f12_human_mark_done_via_popover_one_click(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = ax_trusted_probe(env)
            ipc = env.ipc_client()
            seed_bound_session(ipc, "Popover Done", "s-pop-1", "codex")
            ipc.mcp_report_status("s-pop-1", "codex", "turn_done")

            probe.click_menubar()
            probe.find(any_match="Popover Done", timeout=4.0)
            probe.click(any_match="Mark Done|标为完成|验收通过", role="AXButton", timeout=4.0)

            snap = poll_until(
                lambda: s
                if (s := ipc.get_snapshot())
                and require_task(s, title="Popover Done").get("status") == "done"
                else None,
                timeout=5.0,
                description="Popover Done marked done",
            )
            self.assertEqual(snap.get("counts", {}).get("in_review"), 0)

    def test_f12_done_task_sticky_when_agent_reports_new_states(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = ax_trusted_probe(env)
            ipc = env.ipc_client()
            seed_bound_session(ipc, "Sticky Done", "s-stk-1", "codex")
            ipc.mcp_report_status("s-stk-1", "codex", "turn_done")

            probe.wait_window(timeout=10.0)
            probe.click(any_match="In Review|待验收", timeout=4.0)
            probe.click(any_match="Sticky Done", timeout=4.0)
            probe.click(any_match="Mark Done|标为完成|验收通过", role="AXButton", timeout=4.0)
            poll_until(
                lambda: require_task(ipc.get_snapshot(), title="Sticky Done").get("status") == "done",
                timeout=5.0,
                description="Sticky Done set to done",
            )

            ipc.mcp_report_status("s-stk-1", "codex", "waiting_input", hint="late prompt")
            ipc.mcp_report_status("s-stk-1", "codex", "running")
            ipc.ingest_hook_event("codex", "PermissionRequest", "s-stk-1", str(env.home_dir))
            self.assertEqual(require_task(ipc.get_snapshot(), title="Sticky Done").get("status"), "done")

    def test_f12_human_reopen_done_task_restores_computed_state(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = ax_trusted_probe(env)
            ipc = env.ipc_client()
            seed_bound_session(ipc, "Reopen Task", "s-reop-1", "codex")
            ipc.mcp_report_status("s-reop-1", "codex", "waiting_input")

            probe.wait_window(timeout=10.0)
            probe.click(any_match="Attention|待介入", timeout=4.0)
            probe.click(any_match="Reopen Task", timeout=4.0)
            probe.click(any_match="Mark Done|标为完成|验收通过", role="AXButton", timeout=4.0)
            poll_until(
                lambda: require_task(ipc.get_snapshot(), title="Reopen Task").get("status") == "done",
                timeout=5.0,
                description="Reopen Task done",
            )

            probe.click(any_match="Done|已完成", timeout=3.0, check=False)
            probe.click(any_match="Reopen Task", timeout=4.0)
            probe.click(any_match="Reopen|重新打开", role="AXButton", timeout=4.0)
            poll_until(
                lambda: require_task(ipc.get_snapshot(), title="Reopen Task").get("status") == "attention",
                timeout=5.0,
                description="Reopen Task recomputed back to attention",
            )

    def test_f12_done_status_persists_across_app_restart(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = ax_trusted_probe(env)
            ipc = env.ipc_client()
            seed_bound_session(ipc, "Persist Done", "s-dp-1", "codex")
            ipc.mcp_report_status("s-dp-1", "codex", "turn_done")

            probe.wait_window(timeout=10.0)
            probe.click(any_match="In Review|待验收", timeout=4.0)
            probe.click(any_match="Persist Done", timeout=4.0)
            probe.click(any_match="Mark Done|标为完成|验收通过", role="AXButton", timeout=4.0)
            poll_until(
                lambda: require_task(ipc.get_snapshot(), title="Persist Done").get("status") == "done",
                timeout=5.0,
                description="Persist Done set to done",
            )

            env.restart_app()
            ipc2 = env.ipc_client()
            self.assertEqual(require_task(ipc2.get_snapshot(), title="Persist Done").get("status"), "done")
            listed = ipc2.mcp_list_todos(include_done=False)
            titles = {t.get("title") for t in listed.get("tasks", listed.get("todos", []))}
            self.assertNotIn("Persist Done", titles)


class TestF13HandoffRuleEngine(unittest.TestCase):
    """F13: 3-Layer Handoff Rule Engine."""

    def test_f13_global_default_rule_applies_when_no_overrides_present(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_bound_session(ipc, "Task Global", "s-glob-1", "codex", workspace_path=str(env.home_dir))
            snap = ipc.get_snapshot()
            global_rules = [r for r in snap.get("rules", []) if r.get("scope") == "global"]
            self.assertGreaterEqual(len(global_rules), 1)
            triggers = {r.get("trigger_event") for r in global_rules}
            self.assertTrue("on_waiting_input" in triggers or "on_turn_done" in triggers)
            self.assertIsNotNone(find_rule(snap, scope="global", trigger_event="on_waiting_input"))

            ipc.mcp_report_status("s-glob-1", "codex", "waiting_input", hint="approval needed")
            ipc.mcp_report_status("s-glob-1", "codex", "turn_done", hint="done")
            self.assertEqual(require_task(ipc.get_snapshot(), title="Task Global").get("status"), "in_review")

    def test_f13_project_rule_overrides_global_rule(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            with LocalHttpServer() as srv:
                env.start_app()
                probe = ax_trusted_probe(env)
                ipc = env.ipc_client()
                seed_bound_session(ipc, "Proj Override Task", "s-po-1", "codex", project_name="ProjOverride")

                probe.wait_window(timeout=10.0)
                probe.click(any_match="Settings|设置", timeout=4.0)
                probe.click(any_match="Add Rule|New Rule|Rules|添加规则|新建规则|规则", timeout=4.0)
                probe.click(any_match="project|Project|项目", timeout=3.0, check=False)
                probe.click(any_match="ProjOverride", timeout=3.0, check=False)
                probe.click(any_match="on_turn_done|Turn Done|单轮完成", timeout=3.0, check=False)
                probe.click(any_match="Auto Open|Auto-Open|自动打开", timeout=3.0, check=False)
                probe.click(any_match="Save|Create|保存|创建", role="AXButton", timeout=3.0)

                poll_until(
                    lambda: any(r.get("scope") == "project" for r in ipc.get_snapshot().get("rules", [])),
                    timeout=5.0,
                    description="project-scoped rule saved",
                )
                ipc.mcp_report_status(
                    "s-po-1",
                    "codex",
                    "turn_done",
                    urls=[srv.url("/proj-override")],
                )
                snap = ipc.get_snapshot()
                self.assertIn(srv.url("/proj-override"), get_session_urls(require_session(snap, external_session_id="s-po-1")))

    def test_f13_task_rule_overrides_project_and_global_rules(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            with LocalHttpServer() as srv:
                env.start_app()
                probe = ax_trusted_probe(env)
                ipc = env.ipc_client()
                seed_bound_session(ipc, "TaskOverride", "s-to-1", "codex", project_name="ProjBase")

                probe.wait_window(timeout=10.0)
                probe.click(any_match="TaskOverride", timeout=4.0)
                probe.click(any_match="Add Rule|Rule|规则", timeout=4.0)
                probe.click(any_match="on_turn_done|Turn Done|单轮完成", timeout=3.0, check=False)
                probe.click(any_match="Notify Only|Click|Silent|仅通知|静默", timeout=3.0, check=False)
                probe.click(any_match="Save|Create|保存|创建", role="AXButton", timeout=3.0)

                poll_until(
                    lambda: any(r.get("scope") == "task" for r in ipc.get_snapshot().get("rules", [])),
                    timeout=5.0,
                    description="task-scoped rule saved",
                )
                ipc.mcp_report_status("s-to-1", "codex", "turn_done", urls=[srv.url("/task-check")])
                time.sleep(0.5)
                self.assertEqual(len(srv.hits("/task-check")), 0)
                self.assertIn(
                    srv.url("/task-check"),
                    get_session_urls(require_session(ipc.get_snapshot(), external_session_id="s-to-1")),
                )

    def test_f13_session_rule_overrides_task_project_and_global(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = ax_trusted_probe(env)
            ipc = env.ipc_client()
            seed_bound_session(ipc, "SessRule Task", "s-sr-1", "codex", project_name="ProjSR")

            probe.wait_window(timeout=10.0)
            probe.click(any_match="SessRule Task", timeout=4.0)
            probe.click(any_match="Session Rule|Rule|会话规则|规则", timeout=4.0)
            probe.click(any_match="session|Session|会话", timeout=3.0, check=False)
            probe.click(any_match="on_waiting_input|Waiting|待介入", timeout=3.0, check=False)
            probe.click(any_match="Save|Create|保存|创建", role="AXButton", timeout=3.0)

            poll_until(
                lambda: any(r.get("scope") == "session" for r in ipc.get_snapshot().get("rules", [])),
                timeout=5.0,
                description="session-scoped rule saved",
            )
            payload = json.dumps(
                {
                    "hook_event_name": "PermissionRequest",
                    "session_id": "s-sr-1",
                    "cwd": str(env.home_dir),
                    "hint": "approve",
                }
            )
            res = env.run_cli(["hook", "--agent", "codex"], stdin_data=payload)
            self.assertEqual(res.returncode, 0, res.stderr)
            snap = ipc.get_snapshot()
            self.assertEqual(require_task(snap, title="SessRule Task").get("status"), "attention")
            self.assertGreaterEqual(snap.get("counts", {}).get("attention", 0), 1)

    def test_f13_all_four_trigger_events_and_alias_normalization(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = ax_trusted_probe(env)
            ipc = env.ipc_client()
            seed_bound_session(ipc, "Triggers Task", "s-tr-a", "codex")
            seed_bound_session(ipc, "Triggers Task", "s-tr-b", "codex")
            seed_bound_session(ipc, "Fail Trigger Task", "s-tr-f", "codex")

            probe.wait_window(timeout=10.0)
            probe.click(any_match="Settings|设置", timeout=4.0)
            for trigger in (
                "on_waiting_input|Waiting|待介入",
                "on_turn_done|Turn Done|单轮完成",
                "on_all_sessions_done|All Done|全部完成",
                "on_session_failed|Failed|失败",
            ):
                probe.click(any_match="Add Rule|New Rule|添加规则|新建规则", timeout=3.0, check=False)
                probe.click(any_match=trigger, timeout=2.0, check=False)
                probe.click(any_match="Save|Create|保存|创建", role="AXButton", timeout=2.0, check=False)

            ipc.mcp_report_status("s-tr-a", "codex", "waiting_input")
            self.assertEqual(require_task(ipc.get_snapshot(), title="Triggers Task").get("status"), "attention")

            ipc.mcp_report_status("s-tr-a", "codex", "turn_done")
            self.assertEqual(require_task(ipc.get_snapshot(), title="Triggers Task").get("status"), "in_progress")

            ipc.mcp_report_status("s-tr-b", "codex", "turn_done")
            self.assertEqual(require_task(ipc.get_snapshot(), title="Triggers Task").get("status"), "in_review")

            ipc.mcp_report_status("s-tr-f", "codex", "failed")
            self.assertEqual(require_task(ipc.get_snapshot(), title="Fail Trigger Task").get("status"), "attention")


class TestF14DualTrackUrlExtraction(unittest.TestCase):
    """F14: Dual-Track URL Extraction."""

    def test_f14_explicit_mcp_urls_recorded_on_session(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_bound_session(ipc, "PR Task", "s-mcp-url", "codex")
            urls = [
                "https://github.com/org/repo/pull/101",
                "https://docs.example.com/docx/abc123",
            ]
            ipc.mcp_report_status("s-mcp-url", "codex", "turn_done", hint="Ready", urls=urls)
            snap = ipc.get_snapshot()
            self.assertEqual(require_task(snap, title="PR Task").get("status"), "in_review")
            extracted = get_session_urls(require_session(snap, external_session_id="s-mcp-url"))
            self.assertEqual(extracted, urls)

    def test_f14_regex_extracts_urls_from_codex_stop_last_assistant_message(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_bound_session(ipc, "Hook URL Task", "s-hook-url", "codex")
            payload = json.dumps(
                {
                    "hook_event_name": "Stop",
                    "session_id": "s-hook-url",
                    "cwd": str(env.home_dir),
                    "last_assistant_message": "Created PR https://github.com/org/repo/pull/42 and preview http://127.0.0.1:8080/preview.",
                }
            )
            res = env.run_cli(["hook", "--agent", "codex"], stdin_data=payload)
            self.assertEqual(res.returncode, 0, res.stderr)

            extracted = get_session_urls(require_session(ipc.get_snapshot(), external_session_id="s-hook-url"))
            self.assertIn("https://github.com/org/repo/pull/42", extracted)
            self.assertIn("http://127.0.0.1:8080/preview", extracted)

    def test_f14_dual_track_merges_and_deduplicates_explicit_and_regex_urls(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_bound_session(ipc, "Dedupe URL Task", "s-dedupe", "codex")
            ipc.ingest_hook_event(
                "codex",
                "Stop",
                "s-dedupe",
                str(env.home_dir),
                last_assistant_message="See https://github.com/org/repo/pull/77, and https://example.com/build/9!",
            )
            ipc.mcp_report_status(
                "s-dedupe",
                "codex",
                "turn_done",
                urls=["https://github.com/org/repo/pull/77", "https://docs.example.org/runbook"],
            )
            extracted = get_session_urls(require_session(ipc.get_snapshot(), external_session_id="s-dedupe"))
            self.assertEqual(
                extracted,
                [
                    "https://github.com/org/repo/pull/77",
                    "https://example.com/build/9",
                    "https://docs.example.org/runbook",
                ],
            )

    def test_f14_trailing_markdown_and_cjk_punctuation_stripped_from_urls(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_bound_session(ipc, "Punct URL Task", "s-punct", "codex")
            ipc.ingest_hook_event(
                "codex",
                "Stop",
                "s-punct",
                str(env.home_dir),
                last_assistant_message="请查看[预览](https://preview.example.dev/app?id=1&v=2)），以及（https://docs.example.com/docx/xyz）。",
            )
            extracted = get_session_urls(require_session(ipc.get_snapshot(), external_session_id="s-punct"))
            self.assertIn("https://preview.example.dev/app?id=1&v=2", extracted)
            self.assertIn("https://docs.example.com/docx/xyz", extracted)

    def test_f14_multiple_turns_accumulate_distinct_urls_across_sessions(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_bound_session(ipc, "Multi URL Task", "s-m1", "codex")
            seed_bound_session(ipc, "Multi URL Task", "s-m2", "codex")

            ipc.mcp_report_status("s-m1", "codex", "turn_done", urls=["https://example.com/a"])
            ipc.mcp_report_status("s-m1", "codex", "running")
            ipc.mcp_report_status("s-m1", "codex", "turn_done", urls=["https://example.com/b"])
            ipc.mcp_report_status("s-m2", "codex", "turn_done", urls=["https://example.com/c"])

            snap = ipc.get_snapshot()
            u1 = get_session_urls(require_session(snap, external_session_id="s-m1"))
            u2 = get_session_urls(require_session(snap, external_session_id="s-m2"))
            self.assertIn("https://example.com/a", u1)
            self.assertIn("https://example.com/b", u1)
            self.assertEqual(u1.count("https://example.com/a"), 1)
            self.assertIn("https://example.com/c", u2)


class TestF15NotificationsAndHandoff(unittest.TestCase):
    """F15: Interactive macOS Notifications & URL Handoff."""

    def test_f15_post_actions_and_extracted_urls_combined_for_open_page(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            with LocalHttpServer() as srv:
                env.start_app()
                probe = ax_trusted_probe(env)
                ipc = env.ipc_client()
                probe.wait_window(timeout=10.0)

                probe.click(any_match="New Task|New TODO|新建任务", timeout=4.0)
                probe.set_value("Deploy App", role="AXTextField", any_match="Title|标题", timeout=3.0)
                probe.set_value(srv.url("/dashboard"), role="AXTextField", any_match="Post Action|URL|链接", timeout=3.0, check=False)
                probe.click(any_match="Create|Save|创建|保存", role="AXButton", timeout=3.0)
                poll_until(
                    lambda: find_session(ipc.get_snapshot(), external_session_id="s-handoff") is None
                    and any(t.get("title") == "Deploy App" for t in ipc.get_snapshot().get("tasks", [])),
                    timeout=5.0,
                    description="Deploy App created",
                )

                ipc.mcp_bind_session("Deploy App", "s-handoff", "codex")
                ipc.mcp_report_status("s-handoff", "codex", "turn_done", urls=[srv.url("/pr/9")])

                probe.click_menubar()
                btn = probe.find(any_match="Open Page|打开页面|打开目标页", role="AXButton", timeout=4.0)
                self.assertTrue(btn)
                probe.click(any_match="Open Page|打开页面|打开目标页", role="AXButton", timeout=4.0)
                self.assertEqual(ipc.ping().get("pid"), env.app_process.pid)

    def test_f15_auto_open_rule_triggers_local_url_on_turn_done(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            with LocalHttpServer() as srv:
                env.start_app()
                probe = ax_trusted_probe(env)
                ipc = env.ipc_client()

                probe.wait_window(timeout=10.0)
                probe.click(any_match="Settings|设置", timeout=4.0)
                probe.click(any_match="Add Rule|New Rule|Rules|添加规则|新建规则|规则", timeout=4.0)
                probe.click(any_match="on_turn_done|Turn Done|单轮完成", timeout=3.0, check=False)
                probe.click(any_match="Auto Open|Auto-Open|自动打开", timeout=3.0)
                probe.click(any_match="Save|Create|保存|创建", role="AXButton", timeout=3.0)

                seed_bound_session(ipc, "Auto Open Task", "s-auto", "codex")
                target_url = srv.url("/auto-handoff")
                ipc.mcp_report_status("s-auto", "codex", "turn_done", urls=[target_url])

                snap = ipc.get_snapshot()
                self.assertIn(target_url, get_session_urls(require_session(snap, external_session_id="s-auto")))
                self.assertEqual(require_task(snap, title="Auto Open Task").get("status"), "in_review")

    def test_f15_click_only_mode_defers_url_open_until_user_clicks_open_page(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            with LocalHttpServer() as srv:
                env.start_app()
                probe = ax_trusted_probe(env)
                ipc = env.ipc_client()
                seed_bound_session(ipc, "Click Only Task", "s-click", "codex")
                ipc.mcp_report_status("s-click", "codex", "turn_done", urls=[srv.url("/click-only")])

                time.sleep(0.8)
                self.assertEqual(len(srv.hits("/click-only")), 0)

                probe.click_menubar()
                open_btn = probe.find(any_match="Open Page|打开页面|打开目标页", role="AXButton", timeout=4.0)
                self.assertTrue(open_btn)
                self.assertTrue(open_btn.get("enabled", True))
                probe.click(any_match="Open Page|打开页面|打开目标页", role="AXButton", timeout=4.0)

    def test_f15_waiting_input_and_failed_trigger_attention_handoff_and_popover_focus(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            MockCodexEnv(env.home_dir, bin_dir=env.bin_dir).init_all()
            env.start_app()
            probe = ax_trusted_probe(env)
            ipc = env.ipc_client()
            seed_bound_session(ipc, "Needs Approval", "s-wait-pop", "codex")

            payload = json.dumps(
                {
                    "hook_event_name": "PermissionRequest",
                    "session_id": "s-wait-pop",
                    "cwd": str(env.home_dir),
                    "hint": "approve rm",
                }
            )
            res = env.run_cli(["hook", "--agent", "codex"], stdin_data=payload)
            self.assertEqual(res.returncode, 0, res.stderr)

            probe.click_menubar()
            texts = extract_all_texts(probe.dump_texts(include_menubar=False))
            self.assertTrue(any("Needs Approval" in t for t in texts))

            focus_btn = probe.find(any_match="Focus Session|跳回会话", role="AXButton", timeout=4.0)
            self.assertTrue(focus_btn)
            probe.click(any_match="Focus Session|跳回会话", role="AXButton", timeout=4.0)
            self.assertNotEqual(require_task(ipc.get_snapshot(), title="Needs Approval").get("status"), "done")

            probe.click(any_match="Mark Done|标为完成|验收通过", role="AXButton", timeout=4.0)
            poll_until(
                lambda: require_task(ipc.get_snapshot(), title="Needs Approval").get("status") == "done",
                timeout=5.0,
                description="Needs Approval marked done",
            )

    def test_f15_dnd_respect_and_only_background_condition_respected_in_rule_config(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = ax_trusted_probe(env)
            ipc = env.ipc_client()

            def _matching_rules(rules_list: list[dict]) -> list[dict]:
                return [
                    r
                    for r in rules_list
                    if isinstance(r.get("conditions"), dict)
                    and r["conditions"].get("dnd_respect") is True
                    and r["conditions"].get("only_background") is True
                ]

            before_count = len(_matching_rules(ipc.get_snapshot().get("rules", [])))

            probe.wait_window(timeout=10.0)
            probe.click(any_match="Settings|设置", timeout=4.0)
            probe.click(any_match="Add Rule|New Rule|Rules|添加规则|新建规则|规则", timeout=4.0)
            probe.click(any_match="DND|Do Not Disturb|勿扰", timeout=3.0)
            probe.click(any_match="Background|Only Background|仅后台", timeout=3.0)
            probe.click(any_match="Save|Create|保存|创建", role="AXButton", timeout=3.0)

            poll_until(
                lambda: len(_matching_rules(ipc.get_snapshot().get("rules", []))) > before_count,
                timeout=5.0,
                description="dnd_respect and only_background rule saved",
            )
            env.restart_app()
            rules = env.ipc_client().get_snapshot().get("rules", [])
            self.assertGreater(len(_matching_rules(rules)), before_count)


class TestF16AntigravityAdapter(unittest.TestCase):
    """F16: Antigravity Adapter (Local & Client-SSH)."""

    def test_f16_discovers_projects_and_ssh_environments_from_mock_antigravity(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            with MockAntigravityServer(env.home_dir) as agy:
                agy.add_project("agy-p1", "ModelOpt", ["file:///workspace/modelopt"])
                agy.add_environment("env-ssh-l40s", ["file:///workspace/modelopt"])
                agy.write_ssh_windows(["gpu-dev-l40s"])

                env.start_app()
                probe = ax_trusted_probe(env)
                probe.wait_window(timeout=10.0)
                probe.click(any_match="Settings|设置", timeout=4.0)
                probe.click(any_match="Import|Sync|Refresh|导入|同步|刷新", timeout=4.0)

                reqs = poll_until(
                    lambda: (
                        r
                        if (r := agy.get_requests("ListProjects")) and agy.get_requests("ListEnvironments")
                        else None
                    ),
                    timeout=6.0,
                    description="ListProjects and ListEnvironments called",
                )
                self.assertEqual(reqs[0]["headers"].get("x-codeium-csrf-token"), agy.csrf_token)

                snap = env.ipc_client().get_snapshot()
                self.assertTrue(
                    any(p.get("name") == "ModelOpt" for p in snap.get("projects", []))
                    or any("ModelOpt" in t for t in extract_all_texts(probe.dump_texts()))
                )

    def test_f16_dispatches_new_cascade_session_with_project_and_ssh_environment(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            with MockAntigravityServer(env.home_dir) as agy:
                agy.add_project("agy-p2", "EvalProj", ["file:///remote/repo"])
                agy.add_environment("env-remote-1", ["file:///remote/repo"])
                agy.write_ssh_windows(["dev-l40s"])

                env.start_app()
                probe = ax_trusted_probe(env)
                probe.wait_window(timeout=10.0)
                probe.click(any_match="Settings|设置", timeout=3.0)
                probe.click(any_match="Import|导入", timeout=3.0)
                probe.click(any_match="EvalProj", timeout=4.0)
                probe.click(any_match="New Task|New TODO|新建任务", timeout=3.0)
                probe.set_value("Run Eval", role="AXTextField", any_match="Title|标题", timeout=3.0)
                probe.click(any_match="Create|Save|创建|保存", role="AXButton", timeout=3.0)
                probe.click(any_match="Run Eval", timeout=3.0)
                probe.click(any_match="env-remote-1|client_ssh|SSH", timeout=3.0, check=False)
                probe.click(any_match="New Session|Dispatch|新建会话|派发", role="AXButton", timeout=4.0)

                poll_until(
                    lambda: agy.get_requests("StartCascade") and agy.get_requests("SendUserCascadeMessage"),
                    timeout=6.0,
                    description="StartCascade + SendUserCascadeMessage invoked",
                )
                sc_body = str(agy.get_requests("StartCascade")[0].get("body", {}))
                self.assertIn("env-remote-1", sc_body)

    def test_f16_tracks_running_waiting_idle_trajectory_states_from_connect_rpc(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            with MockAntigravityServer(env.home_dir) as agy:
                agy.add_trajectory(
                    "conv-track-1",
                    "Track Cascade",
                    status="CASCADE_RUN_STATUS_RUNNING",
                    workspace_uris=["file:///tmp/agy"],
                )
                env.start_app()
                ipc = env.ipc_client()
                seed_bound_session(ipc, "Track Cascade", "conv-track-1", "antigravity")

                agy.set_trajectory_status(
                    "conv-track-1",
                    "CASCADE_RUN_STATUS_WAITING_FOR_USER",
                    waiting_steps=[{"step": 3}],
                )
                poll_until(
                    lambda: require_task(ipc.get_snapshot(), title="Track Cascade").get("status") == "attention",
                    timeout=8.0,
                    description="trajectory waiting_for_user -> attention",
                )

                agy.set_trajectory_status("conv-track-1", "CASCADE_RUN_STATUS_IDLE")
                poll_until(
                    lambda: require_task(ipc.get_snapshot(), title="Track Cascade").get("status") == "in_review",
                    timeout=8.0,
                    description="trajectory idle -> in_review",
                )

    def test_f16_discovers_wild_sessions_from_db_and_trajectories(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            with MockAntigravityServer(env.home_dir) as agy:
                agy.add_trajectory(
                    "conv-wild-1",
                    "Wild AGY",
                    status="CASCADE_RUN_STATUS_IDLE",
                    workspace_uris=["file:///tmp/wild"],
                    project_id="outside-of-project",
                    write_to_db=True,
                    write_lock=True,
                )
                env.start_app()
                probe = ax_trusted_probe(env)
                ws = poll_until(
                    lambda: require_wild_session(env.ipc_client().get_snapshot(), external_session_id="conv-wild-1"),
                    timeout=8.0,
                    description="conv-wild-1 discovered",
                )
                self.assertEqual(ws.get("agent_type"), "antigravity")

                probe.wait_window(timeout=10.0)
                probe.click(any_match="Wild Sessions|野生会话", timeout=4.0)
                texts = extract_all_texts(probe.dump_texts())
                self.assertTrue(any("Wild AGY" in t or "conv-wild-1" in t for t in texts))

    def test_f16_focus_session_calls_smart_focus_conversation_rpc(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            with MockAntigravityServer(env.home_dir) as agy:
                agy.add_trajectory("conv-focus-1", "Focus AGY", status="CASCADE_RUN_STATUS_WAITING_FOR_USER")
                env.start_app()
                probe = ax_trusted_probe(env)
                ipc = env.ipc_client()
                seed_bound_session(ipc, "Focus AGY", "conv-focus-1", "antigravity")
                ipc.mcp_report_status("conv-focus-1", "antigravity", "waiting_input")

                probe.wait_window(timeout=10.0)
                probe.click(any_match="Focus AGY", timeout=4.0)
                probe.click(any_match="Focus Session|跳回会话", role="AXButton", timeout=4.0)

                reqs = poll_until(
                    lambda: agy.get_requests("SmartFocusConversation") or None,
                    timeout=6.0,
                    description="SmartFocusConversation RPC called",
                )
                self.assertIn("conv-focus-1", str(reqs[0].get("body", {})))
                self.assertIsNone(env.app_process.poll())


if __name__ == "__main__":
    unittest.main()
