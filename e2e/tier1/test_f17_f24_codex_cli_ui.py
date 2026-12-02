from __future__ import annotations

import json
import plistlib
import re
import unittest
from concurrent.futures import ThreadPoolExecutor

from tier1 import (
    IsolatedTetherEnv,
    LocalHttpServer,
    McpStdioClient,
    MockAntigravityServer,
    MockCodexEnv,
    ax_trusted_probe,
    extract_all_texts,
    find_task,
    find_wild_session,
    get_session_urls,
    poll_until,
    require_project,
    require_session,
    require_task,
    seed_bound_session,
    seed_project,
    seed_task,
)

RAW_KEY_PATTERN = re.compile(r"^[a-z0-9_]+\.[a-z0-9_.]+$")


class TestF17CodexAdapter(unittest.TestCase):
    """F17: Codex Adapter (Local & Client-SSH)."""

    def test_f17_install_codex_hooks_creates_backup_and_preserves_third_party_hooks(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=False, need_cli=True)
            codex = MockCodexEnv(env.home_dir, bin_dir=env.bin_dir).init_all(include_third_party_hooks=True)
            orig_hooks = codex.read_hooks_json()

            res = env.run_cli(["install-codex-hooks", "--hooks-path", str(codex.hooks_path)])
            self.assertEqual(res.returncode, 0, res.stderr)

            backups = codex.list_hook_backups()
            self.assertGreaterEqual(len(backups), 1)
            self.assertEqual(json.loads(backups[0].read_text(encoding="utf-8")), orig_hooks)

            merged = codex.read_hooks_json()
            hooks_map = merged.get("hooks", {})
            for event_name in (
                "SessionStart",
                "UserPromptSubmit",
                "PreToolUse",
                "PermissionRequest",
                "PostToolUse",
                "Stop",
                "SubagentStop",
            ):
                self.assertIn(event_name, hooks_map)
                serialized = json.dumps(hooks_map[event_name])
                self.assertIn("thirdparty", serialized.lower(), f"Lost Third-Party Overlay hook in {event_name}")

            all_serialized = json.dumps(hooks_map)
            self.assertIn("hook --agent codex", all_serialized)

    def test_f17_install_codex_hooks_is_idempotent_on_repeat_runs(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=False, need_cli=True)
            codex = MockCodexEnv(env.home_dir, bin_dir=env.bin_dir).init_all(include_third_party_hooks=True)

            r1 = env.run_cli(["install-codex-hooks", "--hooks-path", str(codex.hooks_path)])
            self.assertEqual(r1.returncode, 0, r1.stderr)
            after_first = codex.read_hooks_json()

            r2 = env.run_cli(["install-codex-hooks", "--hooks-path", str(codex.hooks_path)])
            self.assertEqual(r2.returncode, 0, r2.stderr)
            after_second = codex.read_hooks_json()

            self.assertEqual(after_first, after_second)
            serialized = json.dumps(after_second)
            self.assertIn("thirdparty", serialized.lower())

    def test_f17_discovers_local_and_remote_ssh_projects_and_wild_threads(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            codex = MockCodexEnv(env.home_dir, bin_dir=env.bin_dir).init_all(include_third_party_hooks=False)
            codex.add_local_project("local-p1", "LocalRepo", ["/Users/dev/local-repo"])
            codex.add_remote_project(
                "remote-p1",
                "remote-ssh-discovered:dev-box",
                "/workspace/remote-repo",
                "remote-repo",
                alias="dev-box",
            )
            codex.add_thread(
                "019eafac-0001-7000-8000-000000000001",
                "/Users/dev/local-repo",
                "Local Thread",
                project_id="local-p1",
                project_kind="local",
            )
            codex.add_thread(
                "019eafac-0002-7000-8000-000000000002",
                "/workspace/remote-repo",
                "Remote Thread",
                project_id="remote-p1",
                project_kind="remote",
            )

            env.start_app()
            snap = poll_until(
                lambda: s
                if (s := env.ipc_client().get_snapshot())
                and find_wild_session(s, external_session_id="019eafac-0001-7000-8000-000000000001")
                and find_wild_session(s, external_session_id="019eafac-0002-7000-8000-000000000002")
                else None,
                timeout=8.0,
                description="both local and remote Codex wild threads discovered",
            )
            loc = find_wild_session(snap, external_session_id="019eafac-0001-7000-8000-000000000001")
            rem = find_wild_session(snap, external_session_id="019eafac-0002-7000-8000-000000000002")
            assert loc is not None and rem is not None
            self.assertEqual(loc.get("agent_type"), "codex")
            self.assertEqual(loc.get("environment_mode"), "local")
            self.assertEqual(rem.get("agent_type"), "codex")
            self.assertEqual(rem.get("environment_mode"), "client_ssh")

    def test_f17_dispatches_new_codex_session_invoking_codex_cli_and_binding_thread(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            codex = MockCodexEnv(env.home_dir, bin_dir=env.bin_dir).init_all()
            codex.add_local_project("cdx-p1", "CdxDispatchProj", [str(env.home_dir)])
            codex.install_mock_codex_cli(
                exit_code=0,
                emit_thread_id="019eafac-9999-7000-8000-000000009999",
            )

            env.start_app()
            probe = ax_trusted_probe(env)
            probe.wait_window(timeout=10.0)
            probe.click(any_match="Settings|设置", timeout=3.0)
            probe.click(any_match="Import|导入", timeout=3.0)
            probe.click(any_match="CdxDispatchProj", timeout=4.0)
            probe.click(any_match="New Task|New TODO|新建任务", timeout=3.0)
            probe.set_value("Fix Flaky Test", role="AXTextField", any_match="Title|标题", timeout=3.0)
            probe.click(any_match="Create|Save|创建|保存", role="AXButton", timeout=3.0)
            probe.click(any_match="Fix Flaky Test", timeout=3.0)
            probe.click(any_match="New Session|Dispatch|新建会话|派发", role="AXButton", timeout=4.0)

            invocations = poll_until(
                lambda: codex.get_cli_invocations() or None,
                timeout=6.0,
                description="mock codex CLI invoked",
            )
            self.assertGreaterEqual(len(invocations), 1)
            snap = env.ipc_client().get_snapshot()
            task = require_task(snap, title="Fix Flaky Test")
            self.assertTrue(any(s.get("task_id") == task["id"] and s.get("agent_type") == "codex" for s in snap.get("sessions", [])))

    def test_f17_codex_lifecycle_hooks_drive_session_state_transitions(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_bound_session(ipc, "Codex Lifecycle", "codex-lc-1", "codex")

            steps = [
                ("SessionStart", "in_progress"),
                ("UserPromptSubmit", "in_progress"),
                ("PermissionRequest", "attention"),
                ("UserPromptSubmit", "in_progress"),
                ("Stop", "in_review"),
            ]
            for ev, expected_status in steps:
                payload = json.dumps(
                    {
                        "hook_event_name": ev,
                        "session_id": "codex-lc-1",
                        "cwd": str(env.home_dir),
                    }
                )
                res = env.run_cli(["hook", "--agent", "codex"], stdin_data=payload)
                self.assertEqual(res.returncode, 0, res.stderr)
                self.assertLess(res.elapsed_ms, 500.0)
                self.assertEqual(
                    require_task(ipc.get_snapshot(), title="Codex Lifecycle").get("status"),
                    expected_status,
                )


class TestF18CliAndMcpServer(unittest.TestCase):
    """F18: Companion Hook CLI & MCP Server."""

    def test_f18_hook_cli_via_tether_and_tether_ctl_argv0_alias(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            seed_bound_session(env.ipc_client(), "Alias Hook Task", "s-alias-1", "codex")

            payload = json.dumps(
                {
                    "hook_event_name": "PermissionRequest",
                    "session_id": "s-alias-1",
                    "cwd": str(env.home_dir),
                }
            )
            hook_res = env.run_cli(
                ["hook", "--agent", "codex"],
                stdin_data=payload,
                argv0_alias="tether-ctl",
            )
            self.assertEqual(hook_res.returncode, 0, hook_res.stderr)
            self.assertLess(hook_res.elapsed_ms, 500.0)

            status_res = env.run_cli(["status"], argv0_alias="tether-ctl")
            self.assertEqual(status_res.returncode, 0, status_res.stderr)

            todos_res = env.run_cli(["list-todos"], argv0_alias="tether-ctl")
            self.assertEqual(todos_res.returncode, 0, todos_res.stderr)
            self.assertIn("Alias Hook Task", todos_res.stdout)

    def test_f18_mcp_initialize_and_list_tools_canonical_names(self) -> None:
        with IsolatedTetherEnv() as env:
            bins = env.require_binaries(need_app=True, need_cli=True)
            assert bins.cli_path is not None
            env.start_app()

            with McpStdioClient(bins.cli_path, env=env.env()) as mcp:
                init = mcp.initialize()
                self.assertIn("protocolVersion", init)
                self.assertIn("tools", init.get("capabilities", {}))
                mcp.send_initialized()
                tools = mcp.list_tools()
                self.assertEqual(
                    {t["name"] for t in tools},
                    {"tether_bind_session", "tether_report_status", "tether_list_todos"},
                )

    def test_f18_mcp_argv0_tether_mcp_alias_roundtrip(self) -> None:
        with IsolatedTetherEnv() as env:
            bins = env.require_binaries(need_app=True, need_cli=True)
            assert bins.cli_path is not None
            env.start_app()
            seed_task(env.ipc_client(), "MCP Alias Task")

            with McpStdioClient(bins.cli_path, env=env.env(), use_argv0_alias=True) as mcp:
                mcp.initialize()
                mcp.send_initialized()
                mcp.call_tool(
                    "tether_bind_session",
                    {
                        "task_id_or_title": "MCP Alias Task",
                        "external_session_id": "s-mcp-alias",
                        "agent_type": "codex",
                    },
                    check_error=True,
                )
                listed = mcp.call_tool("tether_list_todos", {}, check_error=True)
                self.assertIn("MCP Alias Task", json.dumps(listed))
                mcp.call_tool(
                    "tether_report_status",
                    {
                        "external_session_id": "s-mcp-alias",
                        "agent_type": "codex",
                        "state": "waiting_input",
                    },
                    check_error=True,
                )

            self.assertEqual(
                require_task(env.ipc_client().get_snapshot(), title="MCP Alias Task").get("status"),
                "attention",
            )

    def test_f18_cli_bind_and_report_status_subcommands(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            seed_task(env.ipc_client(), "CLI Subcmd Task")

            r_bind = env.run_cli(
                [
                    "bind",
                    "--task",
                    "CLI Subcmd Task",
                    "--session",
                    "s-cli-sub",
                    "--agent",
                    "codex",
                    "--workspace",
                    "/tmp/ws",
                ]
            )
            self.assertEqual(r_bind.returncode, 0, r_bind.stderr)

            r_rep = env.run_cli(
                [
                    "report-status",
                    "--session",
                    "s-cli-sub",
                    "--state",
                    "turn_done",
                    "--agent",
                    "codex",
                    "--url",
                    "https://example.com/cli-pr",
                ]
            )
            self.assertEqual(r_rep.returncode, 0, r_rep.stderr)
            snap = env.ipc_client().get_snapshot()
            self.assertEqual(require_task(snap, title="CLI Subcmd Task").get("status"), "in_review")
            self.assertIn(
                "https://example.com/cli-pr",
                get_session_urls(require_session(snap, external_session_id="s-cli-sub")),
            )

    def test_f18_mcp_concurrent_tool_calls_with_out_of_order_request_ids(self) -> None:
        with IsolatedTetherEnv() as env:
            bins = env.require_binaries(need_app=True, need_cli=True)
            assert bins.cli_path is not None
            env.start_app()
            seed_task(env.ipc_client(), "ID Order Task")

            with McpStdioClient(bins.cli_path, env=env.env()) as mcp:
                mcp.initialize()
                mcp.send_initialized()

                r1 = mcp.request(
                    "tools/call",
                    {
                        "name": "tether_bind_session",
                        "arguments": {
                            "task_id_or_title": "ID Order Task",
                            "external_session_id": "s-id-1",
                            "agent_type": "codex",
                        },
                    },
                    req_id=101,
                )
                r2 = mcp.request(
                    "tools/call",
                    {"name": "tether_list_todos", "arguments": {}},
                    req_id=102,
                )
                r3 = mcp.request(
                    "tools/call",
                    {
                        "name": "tether_report_status",
                        "arguments": {
                            "external_session_id": "s-id-1",
                            "agent_type": "codex",
                            "state": "turn_done",
                        },
                    },
                    req_id=103,
                )
                self.assertEqual(r1.get("id"), 101)
                self.assertEqual(r2.get("id"), 102)
                self.assertEqual(r3.get("id"), 103)
                for resp in (r1, r2, r3):
                    self.assertNotIn("error", resp)
                    self.assertFalse(resp.get("result", {}).get("isError", False))

            self.assertEqual(
                require_task(env.ipc_client().get_snapshot(), title="ID Order Task").get("status"),
                "in_review",
            )


class TestF19HubDaemonAndConcurrency(unittest.TestCase):
    """F19: Local Hub Daemon & Concurrency Safety."""

    def test_f19_uds_ping_and_snapshot_schema_contract(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            proc = env.start_app()
            ipc = env.ipc_client()

            ping = ipc.ping()
            self.assertEqual(ping.get("pid"), proc.pid)
            self.assertIn("version", ping)

            snap = ipc.get_snapshot()
            for key in ("counts", "projects", "tasks", "sessions", "wild_sessions", "rules"):
                self.assertIn(key, snap)
            for count_key in ("attention", "running", "in_review"):
                self.assertIn(count_key, snap["counts"])

    def test_f19_concurrent_hook_and_ipc_burst_preserves_state_integrity(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            for idx in range(5):
                seed_bound_session(ipc, f"Burst-{idx}", f"burst-{idx}", "codex")

            def _worker(i: int) -> None:
                client = env.ipc_client(timeout=5.0)
                sid = f"burst-{i % 5}"
                if i % 3 == 0:
                    client.ingest_hook_event("codex", "UserPromptSubmit", sid, str(env.home_dir))
                elif i % 3 == 1:
                    client.mcp_report_status(sid, "codex", "running", hint=f"step-{i}")
                else:
                    client.get_snapshot()

            with ThreadPoolExecutor(max_workers=10) as pool:
                list(pool.map(_worker, range(50)))

            for idx in range(5):
                final_state = "waiting_input" if idx % 2 == 0 else "turn_done"
                ipc.mcp_report_status(f"burst-{idx}", "codex", final_state)

            self.assertIsNone(env.app_process.poll())
            snap = ipc.get_snapshot()
            for idx in range(5):
                expected = "attention" if idx % 2 == 0 else "in_review"
                self.assertEqual(require_task(snap, title=f"Burst-{idx}").get("status"), expected)

    def test_f19_duplicate_hook_events_are_idempotent(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_bound_session(ipc, "Dup Task", "s-dup", "codex")

            for _ in range(5):
                ipc.ingest_hook_event(
                    "codex",
                    "Stop",
                    "s-dup",
                    str(env.home_dir),
                    event_ts="2026-11-27T09:00:00Z",
                    last_assistant_message="Opened https://example.com/pr/1",
                )

            snap = ipc.get_snapshot()
            matching = [s for s in snap.get("sessions", []) if s.get("external_session_id") == "s-dup"]
            self.assertEqual(len(matching), 1)
            urls = get_session_urls(matching[0])
            self.assertEqual(urls.count("https://example.com/pr/1"), 1)
            self.assertEqual(require_task(snap, title="Dup Task").get("status"), "in_review")

    def test_f19_out_of_order_stale_event_ts_does_not_regress_newer_state(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_bound_session(ipc, "OOO Task", "s-ooo", "codex")

            ipc.ingest_hook_event(
                "codex",
                "PermissionRequest",
                "s-ooo",
                str(env.home_dir),
                event_ts="2026-11-27T10:00:10Z",
            )
            self.assertEqual(require_task(ipc.get_snapshot(), title="OOO Task").get("status"), "attention")

            ipc.ingest_hook_event(
                "codex",
                "UserPromptSubmit",
                "s-ooo",
                str(env.home_dir),
                event_ts="2026-11-27T10:00:02Z",
            )
            snap = ipc.get_snapshot()
            self.assertEqual(require_session(snap, external_session_id="s-ooo").get("state"), "waiting_input")
            self.assertEqual(require_task(snap, title="OOO Task").get("status"), "attention")

    def test_f19_clean_shutdown_unlinks_or_replaces_socket_on_restart(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            p1 = env.start_app()
            pid1 = p1.pid
            rc = env.stop_app()
            self.assertEqual(rc, 0)

            p2 = env.start_app()
            pid2 = p2.pid
            self.assertNotEqual(pid1, pid2)
            self.assertEqual(env.ipc_client().ping().get("pid"), pid2)


class TestF20MenuBarAndPopover(unittest.TestCase):
    """F20: Menu Bar Tray Capsule & Quick Inbox Popover."""

    def test_f20_menubar_capsule_visible_and_displays_live_counts(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = ax_trusted_probe(env)
            ipc = env.ipc_client()
            seed_bound_session(ipc, "MB Att", "s-mb-1", "codex")
            seed_bound_session(ipc, "MB Run", "s-mb-2", "codex")
            seed_bound_session(ipc, "MB Rev", "s-mb-3", "codex")
            ipc.mcp_report_status("s-mb-1", "codex", "waiting_input")
            ipc.mcp_report_status("s-mb-2", "codex", "running")
            ipc.mcp_report_status("s-mb-3", "codex", "turn_done")

            mb = poll_until(
                lambda: (
                    res
                    if (res := probe.menubar_status(timeout=4.0))
                    and res.get("found")
                    and any("1" in str(it.get("text", "")) for it in res.get("items", []))
                    else None
                ),
                timeout=6.0,
                description="menu bar capsule displays live counts",
            )
            self.assertGreaterEqual(len(mb.get("items", [])), 1)

    def test_f20_clicking_menubar_opens_quick_inbox_popover_with_attention_and_in_review(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = ax_trusted_probe(env)
            ipc = env.ipc_client()
            seed_bound_session(ipc, "Urgent Approval", "s-pop-a", "codex")
            seed_bound_session(ipc, "Ready Review", "s-pop-r", "codex")
            ipc.mcp_report_status("s-pop-a", "codex", "waiting_input")
            ipc.mcp_report_status("s-pop-r", "codex", "turn_done")

            click_res = probe.click_menubar()
            self.assertTrue(click_res.get("clicked"))
            items = probe.dump_texts(include_menubar=False)
            texts = extract_all_texts(items)
            self.assertTrue(any("Urgent Approval" in t for t in texts))
            self.assertTrue(any("Ready Review" in t for t in texts))
            for item in items:
                if any(k in str(item.get("title", "") or item.get("value", "")) for k in ("Urgent Approval", "Ready Review")):
                    self.assertFalse(item.get("clipped", False))

    def test_f20_popover_mark_done_action_marks_task_done_and_updates_capsule(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = ax_trusted_probe(env)
            ipc = env.ipc_client()
            seed_bound_session(ipc, "Popover Finish", "s-pop-fin", "codex")
            ipc.mcp_report_status("s-pop-fin", "codex", "turn_done")

            probe.click_menubar()
            probe.find(any_match="Popover Finish", timeout=4.0)
            probe.click(any_match="Mark Done|标为完成|验收通过", role="AXButton", timeout=4.0)

            snap = poll_until(
                lambda: s
                if (s := ipc.get_snapshot()) and require_task(s, title="Popover Finish").get("status") == "done"
                else None,
                timeout=5.0,
                description="Popover Finish marked done",
            )
            self.assertEqual(snap.get("counts", {}).get("in_review"), 0)

    def test_f20_popover_focus_session_button_invokes_client_focus(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            with MockAntigravityServer(env.home_dir) as agy:
                agy.add_trajectory("conv-pop-focus", "Popover Focus", status="CASCADE_RUN_STATUS_WAITING_FOR_USER")
                env.start_app()
                probe = ax_trusted_probe(env)
                ipc = env.ipc_client()
                seed_bound_session(ipc, "Popover Focus", "conv-pop-focus", "antigravity")
                ipc.mcp_report_status("conv-pop-focus", "antigravity", "waiting_input")

                probe.click_menubar()
                probe.find(any_match="Popover Focus", timeout=4.0)
                probe.click(any_match="Focus Session|跳回会话", role="AXButton", timeout=4.0)

                reqs = poll_until(
                    lambda: agy.get_requests("SmartFocusConversation") or None,
                    timeout=6.0,
                    description="SmartFocusConversation triggered from Popover",
                )
                self.assertIn("conv-pop-focus", str(reqs[0].get("body", {})))

    def test_f20_popover_open_page_button_handles_handoff_url(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            with LocalHttpServer() as srv:
                env.start_app()
                probe = ax_trusted_probe(env)
                ipc = env.ipc_client()
                seed_bound_session(ipc, "Popover URL", "s-pop-url", "codex")
                ipc.mcp_report_status("s-pop-url", "codex", "turn_done", urls=[srv.url("/pop-page")])

                probe.click_menubar()
                btn = probe.find(any_match="Open Page|打开页面|打开目标页", role="AXButton", timeout=4.0)
                self.assertTrue(btn)
                probe.click(any_match="Open Page|打开页面|打开目标页", role="AXButton", timeout=4.0)
                self.assertIsNone(env.app_process.poll())


class TestF21ThreeColumnMainWindow(unittest.TestCase):
    """F21: Three-Column Main Window."""

    def test_f21_main_window_opens_with_three_column_navigation_sections(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = ax_trusted_probe(env)
            win = probe.wait_window(timeout=10.0)
            self.assertTrue(win.get("found"))
            frame = win.get("window", {}).get("frame") or {}
            self.assertGreater(frame.get("width", 0), 0)
            self.assertGreater(frame.get("height", 0), 0)

            texts = extract_all_texts(probe.dump_texts())
            joined = "\n".join(texts)
            for pattern in (
                r"Attention|待介入",
                r"In Review|待验收",
                r"Inbox|收件箱",
                r"Projects|项目",
                r"Wild Sessions|野生会话",
                r"Settings|设置",
            ):
                self.assertRegex(joined, pattern)

    def test_f21_sidebar_filters_update_middle_column_task_list(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = ax_trusted_probe(env)
            ipc = env.ipc_client()
            seed_bound_session(ipc, "Task Att", "s-mw-a", "codex")
            seed_bound_session(ipc, "Task Rev", "s-mw-r", "codex")
            ipc.mcp_report_status("s-mw-a", "codex", "waiting_input")
            ipc.mcp_report_status("s-mw-r", "codex", "turn_done")

            probe.wait_window(timeout=10.0)
            probe.click(any_match="Attention|待介入", timeout=4.0)
            att_texts = extract_all_texts(probe.dump_texts())
            self.assertTrue(any("Task Att" in t for t in att_texts))
            self.assertFalse(any("Task Rev" in t for t in att_texts))

            probe.click(any_match="In Review|待验收", timeout=4.0)
            rev_texts = extract_all_texts(probe.dump_texts())
            self.assertTrue(any("Task Rev" in t for t in rev_texts))
            self.assertFalse(any("Task Att" in t for t in rev_texts))

    def test_f21_list_and_board_view_toggle_renders_without_clipping(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = ax_trusted_probe(env)
            ipc = env.ipc_client()
            seed_bound_session(ipc, "Board Run", "s-b-1", "codex")
            seed_bound_session(ipc, "Board Att", "s-b-2", "codex")
            seed_bound_session(ipc, "Board Rev", "s-b-3", "codex")
            ipc.mcp_report_status("s-b-1", "codex", "running")
            ipc.mcp_report_status("s-b-2", "codex", "waiting_input")
            ipc.mcp_report_status("s-b-3", "codex", "turn_done")

            probe.wait_window(timeout=10.0)
            probe.click(any_match="Board|看板", timeout=4.0)
            b1 = probe.check_bounds()
            self.assertTrue(b1.get("ok"), f"Clipped in Board view: {b1}")
            self.assertEqual(b1.get("clipped_count"), 0)

            probe.click(any_match="List|列表", timeout=4.0)
            b2 = probe.check_bounds()
            self.assertTrue(b2.get("ok"), f"Clipped in List view: {b2}")
            self.assertEqual(b2.get("clipped_count"), 0)

    def test_f21_detail_panel_displays_1_to_n_session_cards_with_source_badges(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = ax_trusted_probe(env)
            ipc = env.ipc_client()
            seed_bound_session(
                ipc,
                "Dual Session Task",
                "s-dual-agy",
                "antigravity",
                environment_mode="client_ssh",
                ssh_host="dev-l40s",
                label="designer",
            )
            seed_bound_session(
                ipc,
                "Dual Session Task",
                "s-dual-cdx",
                "codex",
                environment_mode="local",
                label="coder",
            )
            ipc.mcp_report_status("s-dual-agy", "antigravity", "turn_done")
            ipc.mcp_report_status("s-dual-cdx", "codex", "waiting_input")

            probe.wait_window(timeout=10.0)
            probe.click(any_match="Dual Session Task", timeout=4.0)
            joined = "\n".join(extract_all_texts(probe.dump_texts()))
            self.assertRegex(joined, r"AGY|Antigravity")
            self.assertRegex(joined, r"Codex|CDX")
            self.assertRegex(joined, r"SSH|client_ssh|dev-l40s")
            self.assertRegex(joined, r"Focus|跳回")
            self.assertRegex(joined, r"Ignore|忽略")
            self.assertRegex(joined, r"Mark Done|标为完成|验收通过")

    def test_f21_settings_view_exposes_rules_targets_and_codex_hook_installer(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = ax_trusted_probe(env)
            probe.wait_window(timeout=10.0)
            probe.click(any_match="Settings|设置", timeout=4.0)

            joined = "\n".join(extract_all_texts(probe.dump_texts()))
            self.assertRegex(joined, r"Rules|Handoff|规则")
            self.assertRegex(joined, r"Targets|Workspace|目标|工作区")
            self.assertRegex(joined, r"Language|语言|English|中文")
            self.assertRegex(joined, r"Install Codex Hooks|Codex Hook|安装 Codex")


class TestF22QuickAdd(unittest.TestCase):
    """F22: Global Quick Add Shortcut."""

    def test_f22_quick_add_panel_opens_via_ui_or_global_hotkey(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = ax_trusted_probe(env)
            probe.wait_window(timeout=10.0)

            probe.click(any_match="Quick Add|快速录入", timeout=4.0)
            self.assertTrue(probe.find(any_match="Title|标题", role="AXTextField", timeout=4.0))
            self.assertTrue(probe.find(any_match="Create|创建|添加", role="AXButton", timeout=4.0))

    def test_f22_quick_add_creates_task_in_inbox_and_syncs_main_window(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = ax_trusted_probe(env)
            probe.wait_window(timeout=10.0)

            probe.click(any_match="Quick Add|快速录入", timeout=4.0)
            probe.set_value("QA Inbox Item", role="AXTextField", any_match="Title|标题", timeout=4.0)
            probe.click(any_match="Create|创建|添加", role="AXButton", timeout=4.0)

            task = poll_until(
                lambda: find_task(env.ipc_client().get_snapshot(), title="QA Inbox Item"),
                timeout=5.0,
                description="QA Inbox Item created in Inbox",
            )
            self.assertIsNone(task.get("project_id"))
            self.assertEqual(task.get("status"), "backlog")

    def test_f22_quick_add_creates_task_in_selected_project_with_post_action_url(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = ax_trusted_probe(env)
            ipc = env.ipc_client()
            proj_id = seed_project(ipc, "AlphaProj")["id"]

            probe.wait_window(timeout=10.0)
            probe.click(any_match="Quick Add|快速录入", timeout=4.0)
            probe.set_value("QA Alpha Task", role="AXTextField", any_match="Title|标题", timeout=4.0)
            probe.click(any_match="AlphaProj", timeout=3.0)
            probe.set_value(
                "https://example.com/deploy",
                role="AXTextField",
                any_match="Post Action|URL|链接",
                timeout=3.0,
                check=False,
            )
            probe.click(any_match="Create|创建|添加", role="AXButton", timeout=4.0)

            task = poll_until(
                lambda: find_task(ipc.get_snapshot(), title="QA Alpha Task"),
                timeout=5.0,
                description="QA Alpha Task created in AlphaProj",
            )
            self.assertEqual(task.get("project_id"), proj_id)
            self.assertIn("https://example.com/deploy", str(task.get("post_actions", "")))

    def test_f22_quick_add_create_and_dispatch_launches_session_and_syncs_capsule(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            codex = MockCodexEnv(env.home_dir, bin_dir=env.bin_dir).init_all()
            codex.add_local_project("qa-cdx", "QADispatchProj", [str(env.home_dir)])
            codex.install_mock_codex_cli(
                exit_code=0,
                emit_thread_id="019eafac-qa01-7000-8000-000000000001",
            )

            env.start_app()
            probe = ax_trusted_probe(env)
            probe.wait_window(timeout=10.0)
            probe.click(any_match="Settings|设置", timeout=3.0)
            probe.click(any_match="Import|导入", timeout=3.0)
            probe.click(any_match="Quick Add|快速录入", timeout=4.0)
            probe.set_value("QA Dispatch Task", role="AXTextField", any_match="Title|标题", timeout=4.0)
            probe.click(any_match="QADispatchProj", timeout=3.0, check=False)
            probe.click(any_match="Create & Dispatch|创建并派发", role="AXButton", timeout=4.0)

            poll_until(
                lambda: len(codex.get_cli_invocations()) >= 1,
                timeout=6.0,
                description="Quick Add Create & Dispatch invoked Codex CLI",
            )
            snap = env.ipc_client().get_snapshot()
            task = require_task(snap, title="QA Dispatch Task")
            self.assertEqual(task.get("status"), "in_progress")
            self.assertGreaterEqual(snap.get("counts", {}).get("running", 0), 1)

    def test_f22_quick_add_dismissal_via_escape_leaves_no_partial_task(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = ax_trusted_probe(env)
            ipc = env.ipc_client()
            before_count = len(ipc.get_snapshot().get("tasks", []))

            probe.wait_window(timeout=10.0)
            probe.click(any_match="Quick Add|快速录入", timeout=4.0)
            probe.set_value("Draft Cancelled", role="AXTextField", any_match="Title|标题", timeout=4.0)
            probe.click(ax_id="tether.quick_add.cancel", any_match="Cancel|取消", timeout=3.0)

            snap = ipc.get_snapshot()
            self.assertEqual(len(snap.get("tasks", [])), before_count)
            self.assertIsNone(find_task(snap, title="Draft Cancelled"))


class TestF23ThemeAndI18n(unittest.TestCase):
    """F23: Light/Dark Mode & `zh-CN` / `en-US` Bilingual i18n."""

    def test_f23_runtime_switch_en_us_to_zh_cn_updates_all_visible_labels(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = ax_trusted_probe(env)
            probe.wait_window(timeout=10.0)

            probe.click(any_match="Settings|设置", timeout=4.0)
            probe.click(any_match="zh-CN|中文|简体中文", timeout=4.0)

            texts = extract_all_texts(probe.dump_texts(include_menubar=True))
            joined = "\n".join(texts)
            for zh_label in ("待介入", "待验收", "收件箱", "野生会话", "设置"):
                self.assertIn(zh_label, joined)
            for t in texts:
                self.assertIsNone(RAW_KEY_PATTERN.match(t), f"Raw localization key leaked: {t!r}")

    def test_f23_runtime_switch_zh_cn_to_en_us_updates_all_visible_labels(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = ax_trusted_probe(env)
            probe.wait_window(timeout=10.0)

            probe.click(any_match="Settings|设置", timeout=4.0)
            probe.click(any_match="zh-CN|中文|简体中文", timeout=4.0)
            probe.click(any_match="en-US|English", timeout=4.0)

            texts = extract_all_texts(probe.dump_texts(include_menubar=True))
            joined = "\n".join(texts)
            for en_label in ("Attention", "In Review", "Inbox", "Wild Sessions", "Settings"):
                self.assertIn(en_label, joined)
            for t in texts:
                self.assertIsNone(RAW_KEY_PATTERN.match(t), f"Raw localization key leaked: {t!r}")

    def test_f23_zh_cn_and_en_us_bounds_check_zero_clipped_elements(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = ax_trusted_probe(env)
            ipc = env.ipc_client()
            seed_bound_session(ipc, "Bilingual Check", "s-bi-1", "codex")
            ipc.mcp_report_status("s-bi-1", "codex", "waiting_input")

            probe.wait_window(timeout=10.0)
            en_bounds = probe.check_bounds()
            self.assertTrue(en_bounds.get("ok"), f"en-US bounds failed: {en_bounds}")
            self.assertEqual(en_bounds.get("clipped_count"), 0)

            probe.click(any_match="Settings|设置", timeout=4.0)
            probe.click(any_match="zh-CN|中文|简体中文", timeout=4.0)
            zh_bounds = probe.check_bounds()
            self.assertTrue(zh_bounds.get("ok"), f"zh-CN bounds failed: {zh_bounds}")
            self.assertEqual(zh_bounds.get("clipped_count"), 0)

    def test_f23_light_and_dark_appearance_switching_renders_without_clipping_or_crash(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = ax_trusted_probe(env)
            probe.wait_window(timeout=10.0)

            probe.click(any_match="Settings|设置", timeout=4.0)
            for theme_match in ("Light|浅色", "Dark|深色", "System|跟随系统"):
                probe.click(any_match=theme_match, timeout=4.0)
                bounds = probe.check_bounds()
                self.assertTrue(bounds.get("ok"), f"Theme {theme_match} clipped: {bounds}")
                self.assertEqual(env.ipc_client().ping().get("pid"), env.app_process.pid)

    def test_f23_language_preference_persists_across_app_restart(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = ax_trusted_probe(env)
            probe.wait_window(timeout=10.0)
            probe.click(any_match="Settings|设置", timeout=4.0)
            probe.click(any_match="zh-CN|中文|简体中文", timeout=4.0)

            env.restart_app()
            probe2 = ax_trusted_probe(env)
            probe2.wait_window(timeout=10.0)
            joined = "\n".join(extract_all_texts(probe2.dump_texts()))
            self.assertIn("待介入", joined)
            self.assertIn("设置", joined)


class TestF24ScopeGuardrails(unittest.TestCase):
    """F24: Scope Guardrails (Non-Goals & V0.2 Deferrals)."""

    def test_f24_ui_contains_no_embedded_terminal_chat_diff_or_dag_canvas(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = ax_trusted_probe(env)
            probe.wait_window(timeout=10.0)

            collected: list[str] = []
            for tab in ("Attention|待介入", "In Review|待验收", "Inbox|收件箱", "Settings|设置"):
                probe.click(any_match=tab, timeout=3.0, check=False)
                collected.extend(extract_all_texts(probe.dump_texts()))

            joined = "\n".join(collected).lower()
            for forbidden in ("workflow dag", "add node", "connect edge", "type a prompt", "embedded terminal"):
                self.assertNotIn(forbidden, joined)

    def test_f24_mcp_tool_surface_excludes_chat_terminal_and_v02_tools(self) -> None:
        with IsolatedTetherEnv() as env:
            bins = env.require_binaries(need_app=True, need_cli=True)
            assert bins.cli_path is not None
            env.start_app()
            with McpStdioClient(bins.cli_path, env=env.env()) as mcp:
                mcp.initialize()
                mcp.send_initialized()
                tools = mcp.list_tools()
            self.assertEqual(len(tools), 3)
            self.assertEqual(
                {t["name"] for t in tools},
                {"tether_bind_session", "tether_report_status", "tether_list_todos"},
            )

    def test_f24_ui_and_snapshot_do_not_expose_v02_adapters_or_ssh_port_forwarding(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = ax_trusted_probe(env)
            probe.wait_window(timeout=10.0)
            probe.click(any_match="Settings|设置", timeout=4.0)

            joined = "\n".join(extract_all_texts(probe.dump_texts())).lower()
            for deferred in ("claude code", "opencode", "port forwarding", "ssh -l"):
                self.assertNotIn(deferred, joined)

    def test_f24_session_records_store_only_metadata_and_short_hint_not_full_transcripts(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_bound_session(ipc, "Meta Only Task", "s-meta", "codex")
            transcript = ("Line of agent output.\n" * 200) + "See https://example.com/pr/55"
            ipc.ingest_hook_event(
                "codex",
                "Stop",
                "s-meta",
                str(env.home_dir),
                last_assistant_message=transcript,
            )

            sess = require_session(ipc.get_snapshot(), external_session_id="s-meta")
            self.assertIn("https://example.com/pr/55", get_session_urls(sess))
            serialized = json.dumps(sess)
            self.assertLess(len(serialized), 2048)

    def test_f24_app_bundle_and_cli_help_are_macos_only_and_exclude_v02_subcommands(self) -> None:
        with IsolatedTetherEnv() as env:
            bins = env.require_binaries(need_app=True, need_cli=True)
            assert bins.app_bundle is not None
            with (bins.app_bundle / "Contents" / "Info.plist").open("rb") as fh:
                plist_data = plistlib.load(fh)
            self.assertEqual(plist_data.get("CFBundleExecutable"), "Tether")
            self.assertTrue(plist_data.get("LSMinimumSystemVersion"))

            help_res = env.run_cli(["--help"])
            self.assertEqual(help_res.returncode, 0, help_res.stderr)
            lower_help = help_res.stdout.lower()
            for v02_cmd in ("ssh-forward", "claude-code", "opencode", "dag"):
                self.assertNotIn(v02_cmd, lower_help)


if __name__ == "__main__":
    unittest.main()
