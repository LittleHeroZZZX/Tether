from __future__ import annotations

import os
import sqlite3
import subprocess
import threading
import time
from concurrent.futures import ThreadPoolExecutor

from tier2 import (
    IpcClient,
    IpcError,
    IsolatedTetherEnv,
    MockAntigravityServer,
    MockCodexEnv,
    StandaloneDaemon,
    Tier2TestCase,
    discover_binaries,
    find_project,
    find_session,
    find_sessions_for_task,
    find_task,
    find_wild_session,
    poll_until,
    read_sqlite_ro,
    seed_project,
    seed_task,
)


class TestF01Boundaries(Tier2TestCase):
    """F1: Clean-room macOS App & Companion Binaries — boundary & error tests."""

    def test_f01_missing_app_and_cli_fail_loudly_never_mock(self) -> None:
        with IsolatedTetherEnv(
            app_path="/nonexistent/Tether.app",
            cli_path="/nonexistent/tether",
        ) as missing_env:
            with self.assertRaises(AssertionError):
                missing_env.require_binaries(need_app=True, need_cli=False)
            with self.assertRaises(AssertionError):
                missing_env.require_binaries(need_app=False, need_cli=True)
            with self.assertRaises(AssertionError):
                missing_env.start_app()
            with self.assertRaises(AssertionError):
                missing_env.run_cli(["status"])

    def test_f01_apfs_case_collision_tether_vs_Tether_rejected(self) -> None:
        with IsolatedTetherEnv() as env:
            fake_root = env.root_dir / "apfs_case_repo"
            app_exec = fake_root / "build" / "Tether.app" / "Contents" / "MacOS" / "Tether"
            app_exec.parent.mkdir(parents=True, exist_ok=True)
            app_exec.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
            os.chmod(app_exec, 0o755)

            discovered = discover_binaries(repo_root=fake_root, use_env=False)
            self.assertIsNotNone(discovered.app_executable)
            self.assertIsNone(discovered.cli_path)

            with IsolatedTetherEnv(repo_root=fake_root, use_env=False) as case_env:
                with self.assertRaises(AssertionError):
                    case_env.require_binaries(need_app=True, need_cli=True)

    def test_f01_cli_unknown_subcommand_and_invalid_flags_exit_nonzero(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=False, need_cli=True)
            res_cmd = env.run_cli(["unknown-subcommand-xyz"])
            res_flag = env.run_cli(["bind", "--bogus-flag-xyz", "123"])
            self.assertNotEqual(res_cmd.returncode, 0)
            self.assertNotEqual(res_flag.returncode, 0)
            self.assertTrue(
                bool(res_cmd.stderr.strip() or res_cmd.stdout.strip()),
                "Unknown subcommand should output diagnostic text",
            )
            self.assertTrue(
                bool(res_flag.stderr.strip() or res_flag.stdout.strip()),
                "Unknown flag should output diagnostic text",
            )

    def test_f01_daemon_socket_path_exceeding_sun_path_fails_cleanly(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=False, need_cli=True)
            oversized_sock = str(env.root_dir / ("a" * 120 + ".sock"))
            self.assertGreater(len(oversized_sock.encode("utf-8")), 104)
            res = env.run_cli(
                ["daemon", "--socket", oversized_sock, "--db", str(env.db_path)],
                timeout=3.0,
            )
            self.assertNotEqual(res.returncode, 0)
            self.assertNotEqual(res.returncode, 124, "Daemon must fail fast on >104B sun_path rather than hang")

    def test_f01_app_sigterm_clean_exit_and_socket_cleanup(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=False)
            env.start_app()
            self.assertTrue(env.socket_path.exists())
            rc = env.stop_app(timeout=5.0)
            self.assertEqual(rc, 0)
            self.assertFalse(env.socket_path.exists())


class TestF02Boundaries(Tier2TestCase):
    """F2: Durable Local Storage Across Restarts — boundary & error tests."""

    def test_f02_unwritable_db_parent_fails_gracefully(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=False, need_cli=True)
            ro_dir = env.root_dir / "readonly_db_dir"
            ro_dir.mkdir(parents=True, exist_ok=True)
            os.chmod(ro_dir, 0o555)
            try:
                res = env.run_cli(
                    ["daemon", "--socket", str(env.socket_path), "--db", str(ro_dir / "tether.sqlite")],
                    timeout=3.0,
                )
            finally:
                os.chmod(ro_dir, 0o755)
            self.assertNotEqual(res.returncode, 0)
            self.assertNotEqual(res.returncode, 124)

    def test_f02_corrupt_sqlite_file_handled_without_hang(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=False, need_cli=True)
            env.db_path.parent.mkdir(parents=True, exist_ok=True)
            env.db_path.write_bytes(b"NOT A SQLITE DATABASE\x00\xff" * 64)
            res = env.run_cli(
                ["daemon", "--socket", str(env.socket_path), "--db", str(env.db_path)],
                timeout=3.0,
            )
            # Either exits non-zero quickly or recovers cleanly; must never crash with SIGSEGV/SIGABRT
            self.assertNotIn(res.returncode, (-11, -6, 139, 134))
            if res.returncode != 0:
                self.assertNotEqual(res.returncode, 124)

    def test_f02_missing_db_parent_directories_auto_created(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            deep_db = env.root_dir / "nested" / "level2" / "level3" / "tether.sqlite"
            self.assertFalse(deep_db.parent.exists())
            env.start_app(extra_env={"TETHER_DB_PATH": str(deep_db)})
            ping = env.ipc_client().ping()
            self.assertIn("version", ping)
            self.assertTrue(deep_db.is_file())

    def test_f02_concurrent_read_during_ipc_writes_under_wal(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_task(ipc, "WAL Concurrent Task")
            ipc.mcp_bind_session("WAL Concurrent Task", "s-wal-1", "codex", workspace_path=str(env.home_dir))

            read_errors: list[str] = []
            write_errors: list[str] = []
            stop_reads = threading.Event()

            def reader_loop() -> None:
                while not stop_reads.is_set():
                    try:
                        rows = read_sqlite_ro(env.db_path, "SELECT count(*) FROM event_logs")
                        if not rows:
                            read_errors.append("Empty count(*) result")
                    except sqlite3.Error as exc:
                        read_errors.append(str(exc))
                    time.sleep(0.01)

            reader = threading.Thread(target=reader_loop, daemon=True)
            reader.start()
            try:
                for idx in range(30):
                    try:
                        ipc.ingest_hook_event(
                            agent_type="codex",
                            event_name="PostToolUse",
                            external_session_id="s-wal-1",
                            cwd=str(env.home_dir),
                            hint=f"step-{idx}",
                        )
                    except IpcError as exc:
                        write_errors.append(str(exc))
            finally:
                stop_reads.set()
                reader.join(timeout=2.0)

            self.assertEqual(read_errors, [], f"Concurrent WAL read errors: {read_errors}")
            self.assertEqual(write_errors, [], f"Concurrent WAL write errors: {write_errors}")

    def test_f02_wal_checkpoint_survives_abrupt_sigkill_restart(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            proc = env.start_app()
            ipc = env.ipc_client()
            seed_task(ipc, "Crash Survive Task")
            ipc.mcp_bind_session("Crash Survive Task", "s-sigkill-1", "codex", workspace_path="/tmp/w")
            proc.kill()
            proc.wait(timeout=3.0)
            env.app_process = None

            env.start_app()
            snap = env.ipc_client().get_snapshot()
            task = find_task(snap, title="Crash Survive Task")
            self.assertIsNotNone(task, f"Task lost after SIGKILL restart: {snap}")
            sess = find_session(snap, external_session_id="s-sigkill-1")
            self.assertIsNotNone(sess)


class TestF03Boundaries(Tier2TestCase):
    """F3: Project CRUD, Inbox & Pinning — boundary & error tests."""

    def test_f03_empty_and_whitespace_project_name_rejected(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            resp_empty = ipc.call("create_project", {"name": ""}, raise_on_error=False)
            resp_ws = ipc.call("create_project", {"name": "   "}, raise_on_error=False)
            self.assertFalse(resp_empty.get("ok"), f"Empty project name must be rejected: {resp_empty}")
            self.assertFalse(resp_ws.get("ok"), f"Whitespace-only project name must be rejected: {resp_ws}")
            snap = ipc.get_snapshot()
            blank_projects = [p for p in snap.get("projects", []) if not str(p.get("name", "")).strip()]
            self.assertEqual(blank_projects, [], f"Whitespace-only project must never be persisted: {resp_ws}")

            probe = env.ax_probe()
            self.wait_main_window(probe)
            add_btn = probe.find(any_match="New Project|Add Project|新建项目|添加项目", timeout=2.0, check=False)
            if isinstance(add_btn, dict) and add_btn.get("role"):
                probe.click(any_match="New Project|Add Project|新建项目|添加项目", check=False)
                probe.set_value("   ", role="AXTextField", any_match="Project Name|项目名称|Name", timeout=2.0, submit=True, check=False)
                snap_after = ipc.get_snapshot()
                blank_after = [p for p in snap_after.get("projects", []) if not str(p.get("name", "")).strip()]
                self.assertEqual(blank_after, [])

    def test_f03_duplicate_project_name_handling(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_project(ipc, "DupProject")
            seed_task(ipc, "DupProj T1", project_name="DupProject")
            seed_task(ipc, "DupProj T2", project_name="DupProject")
            ipc.mcp_bind_session("DupProj T1", "s-dp-1", "codex", project_name="DupProject")
            ipc.mcp_bind_session("DupProj T2", "s-dp-2", "codex", project_name="DupProject")
            seed_project(ipc, "OtherProject")
            wrong_proj = ipc.mcp_bind_session(
                "DupProj T1",
                "s-dp-wrong",
                "codex",
                project_name="OtherProject",
                check=False,
            )
            self.assertFalse(wrong_proj.get("ok"), f"Mismatched project_name must fail disambiguation: {wrong_proj}")
            snap = ipc.get_snapshot()
            matching = [p for p in snap.get("projects", []) if p.get("name") == "DupProject"]
            self.assertEqual(len(matching), 1, f"Duplicate project_name should resolve to 1 project: {matching}")
            t1 = find_task(snap, title="DupProj T1")
            t2 = find_task(snap, title="DupProj T2")
            self.assertIsNotNone(t1)
            self.assertIsNotNone(t2)
            assert t1 is not None and t2 is not None
            self.assertEqual(t1.get("project_id"), matching[0]["id"])
            self.assertEqual(t2.get("project_id"), matching[0]["id"])

    def test_f03_unicode_cjk_emoji_and_long_project_name(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            long_name = "🚀 项目中台_" + ("a" * 120)
            ipc = env.ipc_client()
            seed_task(ipc, "LongProjTask", project_name=long_name)
            ipc.mcp_bind_session("LongProjTask", "s-lp-1", "codex", project_name=long_name)
            snap = ipc.get_snapshot()
            proj = find_project(snap, name=long_name)
            self.assertIsNotNone(proj, f"Long CJK/emoji project missing from snapshot: {snap.get('projects')}")
            probe = env.ax_probe()
            self.wait_main_window(probe)
            bounds = probe.check_bounds()
            self.assertTrue(bounds.get("ok"), f"Long project name caused UI clipping: {bounds}")

    def test_f03_inbox_cannot_be_deleted_or_unpinned(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_task(ipc, "Inbox Protected Task")
            ipc.mcp_bind_session("Inbox Protected Task", "s-ibx-1", "codex")
            probe = env.ax_probe()
            self.wait_main_window(probe)
            probe.click(any_match="Inbox|收件箱", timeout=3.0)
            del_btn = probe.find(any_match="Delete Project|删除项目", timeout=1.0, check=False)
            if isinstance(del_btn, dict) and del_btn.get("role"):
                self.assertFalse(del_btn.get("enabled", True), "Delete Project must be disabled on Inbox")
            snap = ipc.get_snapshot()
            task = find_task(snap, title="Inbox Protected Task")
            self.assertIsNotNone(task)
            assert task is not None
            self.assertIsNone(task.get("project_id"))

    def test_f03_project_name_with_sql_injection_and_quotes_safe(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            evil_name = "Proj'; DROP TABLE projects; --"
            ipc = env.ipc_client()
            seed_task(ipc, "SQLi Task", project_name=evil_name)
            ipc.mcp_bind_session("SQLi Task", "s-sqli-1", "codex", project_name=evil_name)
            env.restart_app()
            snap = env.ipc_client().get_snapshot()
            proj = find_project(snap, name=evil_name)
            self.assertIsNotNone(proj, "Project with SQL-injection quotes must persist verbatim")
            tables = read_sqlite_ro(env.db_path, "SELECT name FROM sqlite_master WHERE type='table'")
            table_names = {row[0] for row in tables}
            self.assertIn("projects", table_names)


class TestF04Boundaries(Tier2TestCase):
    """F4: WorkspaceTarget Mapping (`local` & `client_ssh`) — boundary & error tests."""

    def test_f04_client_ssh_target_missing_ssh_host_rejected(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            proj = seed_project(ipc, "SSH Target Proj")
            resp = ipc.call(
                "upsert_target",
                {
                    "project_id": proj["id"],
                    "label": "Bad SSH Target",
                    "agent_type": "codex",
                    "environment_mode": "client_ssh",
                    "workspace_path": "/srv/app",
                },
                raise_on_error=False,
            )
            self.assertFalse(resp.get("ok"), f"client_ssh without ssh_host must be rejected: {resp}")
            self.assertIn("ssh", str(resp.get("error", "")).lower())
            self.assertEqual(ipc.get_snapshot().get("targets", []), [])

    def test_f04_invalid_environment_mode_rejected_by_ipc(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            proj = seed_project(ipc, "Bad Mode Proj")
            seed_task(ipc, "Bad Mode Task", project_name="Bad Mode Proj")
            resp_target = ipc.call(
                "upsert_target",
                {
                    "project_id": proj["id"],
                    "label": "Bad Mode Target",
                    "agent_type": "codex",
                    "environment_mode": "custom_ssh_tunnel",
                    "workspace_path": "/srv/app",
                },
                raise_on_error=False,
            )
            resp_bind = ipc.mcp_bind_session(
                "Bad Mode Task",
                "s-bad-mode",
                "codex",
                environment_mode="custom_ssh_tunnel",
                check=False,
            )
            self.assertFalse(resp_target.get("ok"), f"Unsupported environment_mode must be rejected: {resp_target}")
            self.assertIn("environment_mode", str(resp_target.get("error", "")).lower())
            self.assertFalse(resp_bind.get("ok"), f"Unsupported environment_mode must be rejected: {resp_bind}")
            self.assertIn("environment_mode", str(resp_bind.get("error", "")).lower())
            snap = ipc.get_snapshot()
            self.assertEqual(snap.get("targets", []), [])
            self.assertEqual(snap.get("sessions", []), [])

    def test_f04_invalid_agent_type_rejected_by_ipc(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            proj = seed_project(ipc, "Bad Agent Proj")
            seed_task(ipc, "Bad Agent Task", project_name="Bad Agent Proj")
            resp_target = ipc.call(
                "upsert_target",
                {
                    "project_id": proj["id"],
                    "label": "Bad Agent Target",
                    "agent_type": "claude_code",
                    "environment_mode": "local",
                    "workspace_path": "/tmp/bad-agent",
                },
                raise_on_error=False,
            )
            resp_bind = ipc.mcp_bind_session(
                "Bad Agent Task",
                "s-bad-agent",
                "claude_code",
                check=False,
            )
            self.assertFalse(resp_target.get("ok"), f"Unsupported agent_type must be rejected: {resp_target}")
            self.assertIn("agent_type", str(resp_target.get("error", "")).lower())
            self.assertFalse(resp_bind.get("ok"), f"Unsupported agent_type must be rejected: {resp_bind}")
            self.assertIn("agent_type", str(resp_bind.get("error", "")).lower())
            snap = ipc.get_snapshot()
            self.assertEqual(snap.get("targets", []), [])
            self.assertEqual(snap.get("sessions", []), [])

    def test_f04_stale_antigravity_hub_ignored_during_target_import(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            with MockAntigravityServer(env.home_dir) as agy:
                agy.add_project("live-p1", "LiveImportProj", ["file:///tmp/live-proj"])
                agy.write_stale_hub(dead_pid=999997, dead_port=1)
                env.start_app()
                probe = env.ax_probe()
                self.wait_main_window(probe)
                probe.click(any_match="Settings|设置", timeout=3.0)
                probe.click(any_match="Import|Sync|Refresh|导入|同步|刷新", timeout=3.0, check=False)

                def imported() -> bool:
                    reqs = agy.get_requests("ListProjects") + agy.get_requests("ReadProjects")
                    snap = env.ipc_client().get_snapshot()
                    has_proj = find_project(snap, name="LiveImportProj") is not None
                    return bool(reqs) or has_proj

                poll_until(imported, timeout=6.0, description="Antigravity live hub import despite stale hub")
                ping = env.ipc_client().ping()
                self.assertIn("version", ping)

    def test_f04_target_workspace_path_with_spaces_and_unicode(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            wpath = "/Users/dev/My Repo/项目 α"
            ipc = env.ipc_client()
            proj = seed_project(ipc, "Space Path Proj")
            seed_task(ipc, "Space Path Task", project_name="Space Path Proj")
            ipc.call(
                "upsert_target",
                {
                    "project_id": proj["id"],
                    "label": "Space Target",
                    "agent_type": "codex",
                    "environment_mode": "local",
                    "workspace_path": wpath,
                },
                raise_on_error=True,
            )
            ipc.mcp_bind_session(
                "Space Path Task",
                "s-space-path",
                "codex",
                workspace_path=wpath,
                project_name="Space Path Proj",
            )
            snap = ipc.get_snapshot()
            sess = find_session(snap, external_session_id="s-space-path")
            self.assertIsNotNone(sess)
            assert sess is not None
            self.assertEqual(sess.get("workspace_path"), wpath)
            targets = [t for t in snap.get("targets", []) if t.get("workspace_path") == wpath]
            self.assertEqual(len(targets), 1)


class TestF05Boundaries(Tier2TestCase):
    """F5: TodoTask CRUD, Rich Fields & Archive — boundary & error tests."""

    def test_f05_empty_title_rejected_on_ui_and_ipc(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            t_empty = ipc.call("create_todo", {"title": ""}, raise_on_error=False)
            t_ws = ipc.call("create_todo", {"title": "   "}, raise_on_error=False)
            self.assertFalse(t_empty.get("ok"), f"Empty create_todo title should fail: {t_empty}")
            self.assertFalse(t_ws.get("ok"), f"Whitespace create_todo title should fail: {t_ws}")
            r_empty = ipc.mcp_bind_session("", "s-empty-1", "codex", check=False)
            r_ws = ipc.mcp_bind_session("   ", "s-empty-2", "codex", check=False)
            self.assertFalse(r_empty.get("ok"), f"Empty task title should fail: {r_empty}")
            self.assertFalse(r_ws.get("ok"), f"Whitespace task title should fail: {r_ws}")
            self.assertEqual(ipc.get_snapshot().get("tasks", []), [])

            probe = env.ax_probe()
            self.wait_main_window(probe)
            before = len(ipc.get_snapshot().get("tasks", []))
            probe.click(any_match="New Task|New TODO|Add Task|新建任务", timeout=2.0, check=False)
            probe.set_value("   ", role="AXTextField", any_match="Title|标题", timeout=2.0, submit=True, check=False)
            probe.click(any_match="Create|Save|创建|保存", timeout=1.0, check=False)
            after = len(ipc.get_snapshot().get("tasks", []))
            self.assertEqual(after, before, "Blank title in UI must not create a task")

    def test_f05_all_priorities_p0_through_p3_roundtrip(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = env.ax_probe()
            self.wait_main_window(probe)
            ipc = env.ipc_client()

            for prio in ("P0", "P1", "P2", "P3"):
                title = f"Task Priority {prio}"
                probe.click(any_match="New Task|New TODO|Add Task|新建任务", timeout=3.0)
                probe.set_value(title, role="AXTextField", any_match="Title|标题", timeout=3.0)
                probe.click(any_match=f"{prio}", timeout=2.0, check=False)
                probe.click(any_match="Create|Add|Save|创建|添加|保存", timeout=3.0)

            env.restart_app()
            snap = env.ipc_client().get_snapshot()
            for prio in ("P0", "P1", "P2", "P3"):
                task = find_task(snap, title=f"Task Priority {prio}")
                self.assertIsNotNone(task, f"Missing task for priority {prio}")
                assert task is not None
                self.assertEqual(str(task.get("priority", "")).lower(), prio.lower())

    def test_f05_very_long_markdown_description_and_many_tags(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = env.ax_probe()
            self.wait_main_window(probe)
            long_md = "## Boundary Markdown\n" + ("- item **bold** `code`\n" * 300)
            tags_str = ", ".join(f"tag{i}" for i in range(20))

            probe.click(any_match="New Task|New TODO|Add Task|新建任务", timeout=3.0)
            probe.set_value("Long MD Task", role="AXTextField", any_match="Title|标题", timeout=3.0)
            probe.set_value(long_md, role="AXTextArea", any_match="Description|描述", timeout=2.0, check=False)
            probe.set_value(tags_str, role="AXTextField", any_match="Tags|标签", timeout=2.0, check=False)
            probe.click(any_match="Create|Add|Save|创建|添加|保存", timeout=3.0)

            snap = env.ipc_client().get_snapshot()
            task = find_task(snap, title="Long MD Task")
            self.assertIsNotNone(task)
            bounds = probe.check_bounds()
            self.assertTrue(bounds.get("ok"), f"Long markdown/tags clipped UI: {bounds}")

    def test_f05_archived_task_ignores_passive_session_events(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_task(ipc, "Archive Sticky Task")
            ipc.mcp_bind_session("Archive Sticky Task", "s-arch-1", "codex", workspace_path="/tmp/a")

            probe = env.ax_probe()
            self.wait_main_window(probe)
            probe.click(any_match="Archive Sticky Task", timeout=3.0)
            probe.click(any_match="Archive|归档", timeout=3.0)
            poll_until(
                lambda: (find_task(ipc.get_snapshot(), title="Archive Sticky Task") or {}).get("status") == "archived",
                timeout=4.0,
                description="task archived",
            )

            ipc.mcp_report_status("s-arch-1", "codex", "failed", hint="boom")
            ipc.ingest_hook_event("codex", "PermissionRequest", "s-arch-1", "/tmp/a", hint="approve")
            task = find_task(ipc.get_snapshot(), title="Archive Sticky Task")
            self.assertIsNotNone(task)
            assert task is not None
            self.assertEqual(task.get("status"), "archived")

    def test_f05_post_actions_non_http_scheme_blocked_or_rejected(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            resp_bad_url = ipc.call(
                "create_todo",
                {
                    "title": "Unsafe IPC URL",
                    "post_actions": {"urls": ["javascript:alert(1)"], "auto_open": False},
                },
                raise_on_error=False,
            )
            self.assertFalse(resp_bad_url.get("ok"), f"Non-HTTP post_actions URL must be rejected: {resp_bad_url}")

            probe = env.ax_probe()
            self.wait_main_window(probe)
            probe.click(any_match="New Task|New TODO|Add Task|新建任务", timeout=3.0)
            probe.set_value("Unsafe URL Task", role="AXTextField", any_match="Title|标题", timeout=3.0)
            probe.set_value(
                "javascript:alert(1), file:///etc/passwd",
                role="AXTextField",
                any_match="URL|Post Action|后续页面|打开链接",
                timeout=2.0,
                check=False,
            )
            probe.click(any_match="Create|Add|Save|创建|添加|保存", timeout=3.0, check=False)

            snap = env.ipc_client().get_snapshot()
            task = find_task(snap, title="Unsafe URL Task")
            if task is not None:
                post_urls = str(task.get("post_actions") or "")
                self.assertNotIn("javascript:", post_urls.lower())
                self.assertNotIn("file://", post_urls.lower())


class TestF06Boundaries(Tier2TestCase):
    """F6: 1:N Dispatch New Session from TODO — boundary & error tests."""

    def test_f06_dispatch_when_antigravity_rpc_returns_500_surfaces_error(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            with MockAntigravityServer(env.home_dir) as agy:
                agy.add_project("agy-500", "Err500Proj", ["file:///tmp/e500"])
                agy.set_method_error("StartCascade", 500, "LS Internal Error")
                env.start_app()
                probe = env.ax_probe()
                self.wait_main_window(probe)

                probe.click(any_match="Settings|设置", timeout=3.0)
                probe.click(any_match="Import|Sync|导入|同步", timeout=3.0, check=False)
                probe.click(any_match="Err500Proj", timeout=3.0, check=False)
                probe.click(any_match="New Task|New TODO|Add Task|新建任务", timeout=3.0)
                probe.set_value("Dispatch 500 Task", role="AXTextField", any_match="Title|标题", timeout=3.0)
                probe.click(any_match="Create|Add|Save|创建|添加|保存", timeout=3.0)
                probe.click(any_match="Dispatch 500 Task", timeout=3.0)
                probe.click(any_match="New Session|Dispatch|新建会话|派发", timeout=3.0)

                ipc = env.ipc_client()
                self.assertIn("version", ipc.ping())
                task = find_task(ipc.get_snapshot(), title="Dispatch 500 Task")
                self.assertIsNotNone(task)
                assert task is not None
                running = [
                    s for s in find_sessions_for_task(ipc.get_snapshot(), task["id"])
                    if s.get("state") == "running"
                ]
                self.assertEqual(running, [], "Failed StartCascade 500 must not attach a running session")

    def test_f06_dispatch_when_codex_cli_exits_nonzero(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            codex = MockCodexEnv(env.home_dir, bin_dir=env.bin_dir).init_all(include_third_party_hooks=False)
            codex.add_local_project("cdx-err", "CodexErrProj", ["/tmp/cdx-err"])
            codex.install_mock_codex_cli(exit_code=1, stdout_text="fatal codex error")
            env.start_app()
            probe = env.ax_probe()
            self.wait_main_window(probe)

            probe.click(any_match="Settings|设置", timeout=3.0)
            probe.click(any_match="Import|Sync|导入|同步", timeout=3.0, check=False)
            probe.click(any_match="CodexErrProj", timeout=3.0, check=False)
            probe.click(any_match="New Task|New TODO|Add Task|新建任务", timeout=3.0)
            probe.set_value("Codex Dispatch Fail", role="AXTextField", any_match="Title|标题", timeout=3.0)
            probe.click(any_match="Create|Add|Save|创建|添加|保存", timeout=3.0)
            probe.click(any_match="Codex Dispatch Fail", timeout=3.0)
            probe.click(any_match="New Session|Dispatch|新建会话|派发", timeout=3.0)

            ipc = env.ipc_client()
            self.assertIn("version", ipc.ping())
            task = find_task(ipc.get_snapshot(), title="Codex Dispatch Fail")
            self.assertIsNotNone(task)
            assert task is not None
            self.assertNotEqual(task.get("status"), "in_progress")

    def test_f06_dispatch_when_send_message_returns_404_handled_cleanly(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            with MockAntigravityServer(env.home_dir, unknown_cascade_404=True) as agy:
                agy.add_project("agy-404", "Err404Proj", ["file:///tmp/e404"])
                agy.set_method_error("SendUserCascadeMessage", 404, "cascade not found")
                env.start_app()
                probe = env.ax_probe()
                self.wait_main_window(probe)

                probe.click(any_match="Settings|设置", timeout=3.0)
                probe.click(any_match="Import|Sync|导入|同步", timeout=3.0, check=False)
                probe.click(any_match="Err404Proj", timeout=3.0, check=False)
                probe.click(any_match="New Task|New TODO|Add Task|新建任务", timeout=3.0)
                probe.set_value("Dispatch 404 Task", role="AXTextField", any_match="Title|标题", timeout=3.0)
                probe.click(any_match="Create|Add|Save|创建|添加|保存", timeout=3.0)
                probe.click(any_match="Dispatch 404 Task", timeout=3.0)
                probe.click(any_match="New Session|Dispatch|新建会话|派发", timeout=3.0)

                self.assertIn("version", env.ipc_client().ping())
                self.assertIsNone(env.app_process.poll() if env.app_process else None)

    def test_f06_dispatch_todo_without_mapped_target_blocked_or_prompted(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = env.ax_probe()
            self.wait_main_window(probe)
            probe.click(any_match="Inbox|收件箱", timeout=3.0)
            probe.click(any_match="New Task|New TODO|Add Task|新建任务", timeout=3.0)
            probe.set_value("No Target Task", role="AXTextField", any_match="Title|标题", timeout=3.0)
            probe.click(any_match="Create|Add|Save|创建|添加|保存", timeout=3.0)
            probe.click(any_match="No Target Task", timeout=3.0)

            disp_btn = probe.find(any_match="New Session|Dispatch|新建会话|派发", timeout=2.0, check=False)
            if isinstance(disp_btn, dict) and disp_btn.get("role") and disp_btn.get("enabled", True):
                probe.click(any_match="New Session|Dispatch|新建会话|派发", check=False)

            snap = env.ipc_client().get_snapshot()
            task = find_task(snap, title="No Target Task")
            self.assertIsNotNone(task)
            assert task is not None
            self.assertEqual(find_sessions_for_task(snap, task["id"]), [])

    def test_f06_dispatch_todo_with_empty_description_uses_title_fallback(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            with MockAntigravityServer(env.home_dir) as agy:
                agy.add_project("agy-title-fb", "FallbackProj", ["file:///tmp/fb"])
                env.start_app()
                probe = env.ax_probe()
                self.wait_main_window(probe)

                probe.click(any_match="Settings|设置", timeout=3.0)
                probe.click(any_match="Import|Sync|导入|同步", timeout=3.0, check=False)
                probe.click(any_match="FallbackProj", timeout=3.0, check=False)
                probe.click(any_match="New Task|New TODO|Add Task|新建任务", timeout=3.0)
                probe.set_value("Title Only Dispatch", role="AXTextField", any_match="Title|标题", timeout=3.0)
                probe.click(any_match="Create|Add|Save|创建|添加|保存", timeout=3.0)
                probe.click(any_match="Title Only Dispatch", timeout=3.0)
                probe.click(any_match="New Session|Dispatch|新建会话|派发", timeout=3.0)

                msgs = poll_until(
                    lambda: agy.get_sent_messages() or None,
                    timeout=5.0,
                    description="SendUserCascadeMessage prompt sent",
                )
                combined = " ".join(" ".join(m.get("texts", [])) for m in msgs)
                self.assertIn("Title Only Dispatch", combined)


class TestF07Boundaries(Tier2TestCase):
    """F7: Wild Session Discovery — boundary & error tests."""

    def test_f07_archived_codex_threads_excluded_from_wild_sessions(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            codex = MockCodexEnv(env.home_dir, bin_dir=env.bin_dir).init_all(include_third_party_hooks=False)
            codex.add_thread("arch-cdx-1", "/tmp/repo-arch", "Archived Codex Thread", archived=1)
            codex.add_thread("live-cdx-1", "/tmp/repo-live", "Live Codex Thread", archived=0)
            env.start_app()

            snap = poll_until(
                lambda: env.ipc_client().get_snapshot()
                if find_wild_session(env.ipc_client().get_snapshot(), external_session_id="live-cdx-1")
                else None,
                timeout=6.0,
                description="live Codex thread discovered",
            )
            self.assertIsNone(
                find_wild_session(snap, external_session_id="arch-cdx-1"),
                "Archived Codex thread must be excluded from wild_sessions",
            )

    def test_f07_killed_antigravity_trajectory_excluded(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            with MockAntigravityServer(env.home_dir) as agy:
                agy.add_trajectory("killed-agy-1", "Killed Trajectory", killed=True, write_to_db=True)
                agy.add_trajectory("live-agy-1", "Live Trajectory", killed=False, write_to_db=True, write_lock=True)
                env.start_app()

                snap = poll_until(
                    lambda: env.ipc_client().get_snapshot()
                    if find_wild_session(env.ipc_client().get_snapshot(), external_session_id="live-agy-1")
                    else None,
                    timeout=6.0,
                    description="live Antigravity trajectory discovered",
                )
                self.assertIsNone(
                    find_wild_session(snap, external_session_id="killed-agy-1"),
                    "Killed Antigravity trajectory must be excluded from active wild_sessions",
                )

    def test_f07_corrupt_session_index_jsonl_line_skipped_gracefully(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            codex = MockCodexEnv(env.home_dir, bin_dir=env.bin_dir).init_all(include_third_party_hooks=False)
            codex.add_thread("good-cdx-idx-1", "/tmp/repo-good", "Good Indexed Thread", write_index=True)
            with codex.session_index_path.open("a", encoding="utf-8") as fh:
                fh.write("{corrupt_json_line_missing_brace\n")
                fh.write("not json at all\n")
            env.start_app()

            snap = poll_until(
                lambda: env.ipc_client().get_snapshot()
                if find_wild_session(env.ipc_client().get_snapshot(), external_session_id="good-cdx-idx-1")
                else None,
                timeout=6.0,
                description="good thread discovered despite corrupt JSONL lines",
            )
            self.assertIsNotNone(find_wild_session(snap, external_session_id="good-cdx-idx-1"))
            self.assertIn("version", env.ipc_client().ping())

    def test_f07_antigravity_rpc_down_falls_back_to_sqlite_or_degrades_gracefully(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            srv = MockAntigravityServer(env.home_dir).start()
            srv.add_trajectory("offline-agy-1", "Offline DB Trajectory", write_to_db=True, write_lock=True)
            srv.stop(remove_hub=False)  # Leave hub_<pid>.json pointing to closed port

            t0 = time.monotonic()
            env.start_app(timeout=10.0)
            boot_sec = time.monotonic() - t0
            self.assertLess(boot_sec, 9.5)
            ping = env.ipc_client().ping()
            self.assertIn("version", ping)

    def test_f07_subagent_child_spawn_edge_handled_cleanly(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            codex = MockCodexEnv(env.home_dir, bin_dir=env.bin_dir).init_all(include_third_party_hooks=False)
            codex.add_thread("parent-cdx-1", "/tmp/r", "Parent Thread")
            codex.add_thread("child-cdx-1", "/tmp/r", "Child Subagent Thread")
            codex.add_spawn_edge("parent-cdx-1", "child-cdx-1", status="open")
            env.start_app()

            snap = poll_until(
                lambda: env.ipc_client().get_snapshot()
                if find_wild_session(env.ipc_client().get_snapshot(), external_session_id="parent-cdx-1")
                else None,
                timeout=6.0,
                description="Codex spawn edge discovery",
            )
            ids = [w.get("external_session_id") for w in snap.get("wild_sessions", [])]
            self.assertEqual(ids.count("parent-cdx-1"), 1)
            self.assertLessEqual(ids.count("child-cdx-1"), 1)


class TestF08Boundaries(Tier2TestCase):
    """F8: UI Attach Wild Session (Bind or Convert) — boundary & error tests."""

    def test_f08_attach_wild_session_twice_is_idempotent(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            codex = MockCodexEnv(env.home_dir, bin_dir=env.bin_dir).init_all(include_third_party_hooks=False)
            codex.add_thread("wild-dup-1", "/tmp/r", "Wild Dup Thread")
            env.start_app()
            ipc = env.ipc_client()
            seed_task(ipc, "Target Dup Task")
            ipc.mcp_bind_session("Target Dup Task", "wild-dup-1", "codex")
            ipc.mcp_bind_session("Target Dup Task", "wild-dup-1", "codex")
            snap = ipc.get_snapshot()
            matches = [s for s in snap.get("sessions", []) if s.get("external_session_id") == "wild-dup-1"]
            self.assertEqual(len(matches), 1)
            self.assertIsNone(find_wild_session(snap, external_session_id="wild-dup-1"))

    def test_f08_bind_wild_session_to_done_todo_handled_safely(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            codex = MockCodexEnv(env.home_dir, bin_dir=env.bin_dir).init_all(include_third_party_hooks=False)
            codex.add_thread("wild-to-done-1", "/tmp/r", "Wild To Done")
            env.start_app()
            ipc = env.ipc_client()
            seed_task(ipc, "Done Target Task")
            ipc.mcp_bind_session("Done Target Task", "s-pre-done", "codex")
            ipc.mcp_report_status("s-pre-done", "codex", "turn_done")

            probe = env.ax_probe()
            self.wait_main_window(probe)
            probe.click(any_match="In Review|待验收", timeout=3.0)
            probe.click(any_match="Done Target Task", timeout=3.0)
            probe.click(any_match="Mark Done|标为完成|验收通过", timeout=3.0)
            poll_until(
                lambda: (find_task(ipc.get_snapshot(), title="Done Target Task") or {}).get("status") == "done",
                timeout=4.0,
                description="task marked done",
            )

            resp = ipc.mcp_bind_session("Done Target Task", "wild-to-done-1", "codex", check=False)
            snap = ipc.get_snapshot()
            task = find_task(snap, title="Done Target Task")
            self.assertIsNotNone(task)
            assert task is not None
            # Per T6: passive bind/status cannot silently revert Done without explicit human reopen/dispatch
            if resp.get("ok"):
                self.assertEqual(task.get("status"), "done")

    def test_f08_convert_wild_session_with_empty_title_uses_fallback(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            with MockAntigravityServer(env.home_dir) as agy:
                agy.add_trajectory("wild-empty-title-1", title="", write_to_db=True, write_lock=True)
                env.start_app()
                probe = env.ax_probe()
                self.wait_main_window(probe)
                poll_until(
                    lambda: find_wild_session(env.ipc_client().get_snapshot(), external_session_id="wild-empty-title-1"),
                    timeout=6.0,
                    description="empty-title wild session discovered",
                )
                probe.click(any_match="Wild Sessions|野生会话", timeout=3.0)
                probe.click(any_match="wild-empty-title-1|Untitled|未命名", timeout=3.0)
                probe.click(any_match="Convert|转为任务|New TODO", timeout=3.0)
                probe.click(
                    any_match="Create TODO & Bind|创建待办并绑定|创建 TODO 并绑定|Confirm|确定",
                    role="AXButton",
                    timeout=3.0,
                )

                def _converted_session() -> dict[str, object] | None:
                    s = find_session(env.ipc_client().get_snapshot(), external_session_id="wild-empty-title-1")
                    if s and s.get("task_id"):
                        return s
                    return None

                sess = poll_until(
                    _converted_session,
                    timeout=5.0,
                    description="empty-title wild session converted to task",
                )
                snap = env.ipc_client().get_snapshot()
                task = find_task(snap, task_id=str(sess["task_id"]))
                self.assertIsNotNone(task, f"Converted task missing from snapshot: {snap}")
                assert task is not None
                self.assertTrue(str(task.get("title", "")).strip(), f"Never persist blank TODO title: {task}")

    def test_f08_wild_session_removed_before_attach_handled_gracefully(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            codex = MockCodexEnv(env.home_dir, bin_dir=env.bin_dir).init_all(include_third_party_hooks=False)
            codex.add_thread("wild-vanish-1", "/tmp/r", "Vanishing Thread")
            env.start_app()
            poll_until(
                lambda: find_wild_session(env.ipc_client().get_snapshot(), external_session_id="wild-vanish-1"),
                timeout=6.0,
                description="wild-vanish-1 discovered",
            )
            with sqlite3.connect(str(codex.db_path), timeout=5.0) as conn:
                conn.execute("UPDATE threads SET archived = 1 WHERE id = ?", ("wild-vanish-1",))
                conn.commit()
            probe = env.ax_probe()
            self.wait_main_window(probe)
            probe.click(any_match="Wild Sessions|野生会话", timeout=3.0)
            probe.click(any_match="Refresh|刷新", timeout=2.0, check=False)
            self.assertIn("version", env.ipc_client().ping())

    def test_f08_large_wild_session_list_renders_within_bounds(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            codex = MockCodexEnv(env.home_dir, bin_dir=env.bin_dir).init_all(include_third_party_hooks=False)
            for idx in range(25):
                codex.add_thread(f"wild-bulk-{idx:02d}", f"/tmp/bulk-{idx}", f"Bulk Wild Thread {idx:02d}")
            env.start_app()

            poll_until(
                lambda: len(env.ipc_client().get_snapshot().get("wild_sessions", [])) >= 25,
                timeout=8.0,
                description="25 wild sessions discovered",
            )
            probe = env.ax_probe()
            self.wait_main_window(probe)
            probe.click(any_match="Wild Sessions|野生会话", timeout=3.0)

            t0 = time.monotonic()
            ping = env.ipc_client().ping()
            latency_ms = (time.monotonic() - t0) * 1000.0
            self.assertIn("version", ping)
            self.assertLess(latency_ms, 500.0)
            bounds = probe.check_bounds()
            self.assertTrue(bounds.get("ok"), f"Wild session list bounds failed: {bounds}")
            self.assertEqual(bounds.get("clipped_count", 0), 0, f"Wild session list clipped: {bounds}")
