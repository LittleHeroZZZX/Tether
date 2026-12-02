from __future__ import annotations

import os
import plistlib
import signal
import subprocess
import unittest

from tier1 import (
    IsolatedTetherEnv,
    McpStdioClient,
    MockAntigravityServer,
    MockCodexEnv,
    ax_trusted_probe,
    extract_all_texts,
    find_session,
    find_task,
    find_wild_session,
    get_session_urls,
    legacy_repo_regex,
    poll_until,
    read_sqlite_readonly,
    require_project,
    require_session,
    require_task,
    require_wild_session,
    seed_bound_session,
    seed_project,
    seed_task,
)


class TestF01CleanRoomAndBinaries(unittest.TestCase):
    """F1: Clean-Room macOS App & Companion Binaries."""

    def test_f01_app_bundle_structure_and_codesign(self) -> None:
        with IsolatedTetherEnv() as env:
            bins = env.require_binaries(need_app=True, need_cli=True)
            assert bins.app_bundle is not None and bins.app_executable is not None
            self.assertEqual(bins.app_bundle.suffix, ".app")
            self.assertTrue(bins.app_executable.is_file())

            info_plist = bins.app_bundle / "Contents" / "Info.plist"
            self.assertTrue(info_plist.is_file(), f"Missing Info.plist at {info_plist}")
            with info_plist.open("rb") as fh:
                plist_data = plistlib.load(fh)
            self.assertEqual(plist_data.get("CFBundleExecutable"), "Tether")
            self.assertEqual(plist_data.get("CFBundleIdentifier"), "com.tether.app")

            resources = bins.app_bundle / "Contents" / "Resources"
            self.assertTrue((resources / "en.lproj" / "Localizable.strings").is_file())
            self.assertTrue((resources / "zh-Hans.lproj" / "Localizable.strings").is_file())

            verify = subprocess.run(
                ["codesign", "--verify", "--deep", "--strict", str(bins.app_bundle)],
                capture_output=True,
                text=True,
                timeout=15.0,
                check=False,
            )
            self.assertEqual(
                verify.returncode,
                0,
                f"codesign verify failed: {verify.stderr}\n{verify.stdout}",
            )

    def test_f01_companion_cli_symlinks_and_argv0_resolution(self) -> None:
        with IsolatedTetherEnv() as env:
            bins = env.require_binaries(need_app=True, need_cli=True)
            assert bins.cli_path is not None and bins.app_executable is not None
            self.assertFalse(os.path.samefile(bins.cli_path, bins.app_executable))

            env.start_app()
            help_res = env.run_cli(["--help"])
            self.assertEqual(help_res.returncode, 0, help_res.stderr)
            self.assertIn("hook", help_res.stdout)
            self.assertIn("mcp", help_res.stdout)

            ctl_res = env.run_cli(["status"], argv0_alias="tether-ctl")
            self.assertEqual(ctl_res.returncode, 0, ctl_res.stderr)

            with McpStdioClient(bins.cli_path, env=env.env(), use_argv0_alias=True) as mcp:
                init = mcp.initialize()
                self.assertIn("protocolVersion", init)
                mcp.send_initialized()
                tools = mcp.list_tools()
                self.assertEqual(
                    {t["name"] for t in tools},
                    {"tether_bind_session", "tether_report_status", "tether_list_todos"},
                )

    def test_f01_app_cold_start_and_ipc_ping(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            proc = env.start_app()
            ping = env.ipc_client().ping()
            self.assertEqual(ping.get("pid"), proc.pid)
            self.assertTrue(ping.get("version"))

            status_res = env.run_cli(["status"])
            self.assertEqual(status_res.returncode, 0, status_res.stderr)
            self.assertIn(str(proc.pid), status_res.stdout)

    def test_f01_clean_room_zero_reference_to_legacy_repo(self) -> None:
        with IsolatedTetherEnv() as env:
            bins = env.require_binaries(need_app=True, need_cli=True)
            assert bins.app_bundle is not None
            assert bins.app_executable is not None
            assert bins.cli_path is not None

            self.assertTrue(str(bins.app_bundle.resolve()).startswith(str(env.repo_root.resolve())))
            self.assertTrue(str(bins.cli_path.resolve()).startswith(str(env.repo_root.resolve())))

            forbidden_re = legacy_repo_regex()
            plist_text = (bins.app_bundle / "Contents" / "Info.plist").read_bytes().decode(
                "utf-8", errors="replace"
            )
            self.assertIsNone(
                forbidden_re.search(plist_text),
                "Info.plist contains forbidden legacy repo reference",
            )

            for binary in (bins.app_executable, bins.cli_path):
                strings_proc = subprocess.run(
                    ["strings", "-", str(binary)],
                    capture_output=True,
                    timeout=15.0,
                    check=False,
                )
                stderr_text = strings_proc.stderr.decode("utf-8", errors="replace")
                stdout_text = strings_proc.stdout.decode("utf-8", errors="replace")
                self.assertEqual(strings_proc.returncode, 0, stderr_text)
                self.assertIsNone(
                    forbidden_re.search(stdout_text),
                    f"Binary {binary} contains forbidden legacy repo reference",
                )

    def test_f01_cli_daemon_standalone_lifecycle(self) -> None:
        with IsolatedTetherEnv() as env:
            bins = env.require_binaries(need_app=False, need_cli=True)
            assert bins.cli_path is not None
            proc = subprocess.Popen(
                [
                    str(bins.cli_path),
                    "daemon",
                    "--socket",
                    str(env.socket_path),
                    "--db",
                    str(env.db_path),
                ],
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                env=env.env(),
                cwd=str(env.home_dir),
            )
            try:
                ipc = env.ipc_client(timeout=1.0)
                ping = poll_until(
                    lambda: ipc.ping(check=True) if env.socket_path.exists() else None,
                    timeout=8.0,
                    description="standalone daemon ping",
                )
                self.assertEqual(ping.get("pid"), proc.pid)

                snap = ipc.get_snapshot()
                for key in ("counts", "projects", "tasks", "sessions", "wild_sessions", "rules"):
                    self.assertIn(key, snap)

                proc.send_signal(signal.SIGTERM)
                rc = proc.wait(timeout=5.0)
                self.assertIn(rc, (0, -signal.SIGTERM))
            finally:
                if proc.poll() is None:
                    proc.kill()
                    proc.wait(timeout=2.0)
                for stream in (proc.stdout, proc.stderr):
                    if stream is not None:
                        try:
                            stream.close()
                        except OSError:
                            pass


class TestF02DurableStorage(unittest.TestCase):
    """F2: Durable Local Storage Across Restarts."""

    def test_f02_sqlite_wal_mode_and_schema_tables_created(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            seed_bound_session(env.ipc_client(), "Schema Check", "ext-schema-1", "codex")

            with read_sqlite_readonly(env.db_path) as conn:
                mode_row = conn.execute("PRAGMA journal_mode;").fetchone()
                self.assertIsNotNone(mode_row)
                self.assertEqual(str(mode_row[0]).lower(), "wal")

                tables = {
                    row[0]
                    for row in conn.execute(
                        "SELECT name FROM sqlite_master WHERE type='table';"
                    ).fetchall()
                }
            for required in ("projects", "workspace_targets", "handoff_rules", "event_logs"):
                self.assertIn(required, tables)
            self.assertTrue("todo_tasks" in tables or "tasks" in tables, f"Missing task table in {tables}")
            self.assertTrue("agent_sessions" in tables or "sessions" in tables, f"Missing session table in {tables}")

    def test_f02_task_and_session_survive_app_restart(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_bound_session(
                ipc,
                "Persist Task",
                "ext-p1",
                "codex",
                workspace_path=str(env.home_dir / "ws1"),
                project_name="ProjP",
                label="worker",
            )
            ipc.mcp_report_status("ext-p1", "codex", "running", hint="step 1")

            env.restart_app()
            snap = env.ipc_client().get_snapshot()
            proj = require_project(snap, name="ProjP")
            task = require_task(snap, title="Persist Task")
            sess = require_session(snap, external_session_id="ext-p1")
            self.assertEqual(task.get("project_id"), proj.get("id"))
            self.assertEqual(task.get("status"), "in_progress")
            self.assertEqual(sess.get("state"), "running")
            self.assertEqual(sess.get("label"), "worker")

    def test_f02_event_logs_persisted_for_hooks_and_mcp(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_bound_session(ipc, "Log Task", "ext-log-1", "codex")
            ipc.ingest_hook_event(
                "codex",
                "PermissionRequest",
                "ext-log-1",
                str(env.home_dir),
                hint="approve command",
            )

            env.restart_app()
            with read_sqlite_readonly(env.db_path) as conn:
                rows = conn.execute("SELECT * FROM event_logs;").fetchall()
            self.assertGreaterEqual(len(rows), 1)
            joined = "\n".join(str(r) for r in rows)
            self.assertIn("ext-log-1", joined)

    def test_f02_multiple_restarts_preserve_extracted_urls(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_bound_session(ipc, "URL Persist", "ext-u1", "codex")
            ipc.mcp_report_status(
                "ext-u1",
                "codex",
                "turn_done",
                urls=["https://github.com/org/repo/pull/9"],
            )

            env.restart_app()
            env.restart_app()
            snap = env.ipc_client().get_snapshot()
            task = require_task(snap, title="URL Persist")
            sess = require_session(snap, external_session_id="ext-u1")
            self.assertEqual(task.get("status"), "in_review")
            self.assertIn("https://github.com/org/repo/pull/9", get_session_urls(sess))

    def test_f02_db_path_env_isolation_leaves_default_untouched(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            seed_bound_session(env.ipc_client(), "IsoDB", "ext-iso", "codex")
            self.assertTrue(env.db_path.is_file())
            default_db = env.home_dir / "Library" / "Application Support" / "Tether" / "tether.sqlite"
            self.assertFalse(default_db.exists(), f"Default DB should not be used when TETHER_DB_PATH is set: {default_db}")


class TestF03ProjectsAndInbox(unittest.TestCase):
    """F3: Project CRUD, Inbox & Pinning."""

    def test_f03_inbox_default_exists_and_holds_unassigned_tasks(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = ax_trusted_probe(env)
            seed_bound_session(env.ipc_client(), "Inbox Task", "s-inbox-1", "codex")

            snap = env.ipc_client().get_snapshot()
            task = require_task(snap, title="Inbox Task")
            self.assertIsNone(task.get("project_id"))

            probe.wait_window(timeout=10.0)
            probe.click(any_match="Inbox|收件箱", timeout=4.0)
            found = probe.find(any_match="Inbox Task", timeout=4.0)
            self.assertTrue(found)

    def test_f03_create_project_via_ui_and_verify_snapshot(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = ax_trusted_probe(env)
            probe.wait_window(timeout=10.0)

            probe.click(any_match="New Project|Add Project|新建项目|添加项目", timeout=4.0)
            probe.set_value(
                "AlphaProj",
                role="AXTextField",
                any_match="Project Name|项目名称|Name|名称",
                timeout=4.0,
                submit=True,
            )
            save_btn = probe.find(any_match="Create|Save|Confirm|创建|保存|确定", role="AXButton", timeout=1.0, check=False)
            if isinstance(save_btn, dict) and save_btn.get("role"):
                probe.click(any_match="Create|Save|Confirm|创建|保存|确定", role="AXButton", timeout=2.0, check=False)

            poll_until(
                lambda: any(p.get("name") == "AlphaProj" for p in env.ipc_client().get_snapshot().get("projects", [])),
                timeout=5.0,
                description="AlphaProj created in snapshot",
            )
            env.restart_app()
            require_project(env.ipc_client().get_snapshot(), name="AlphaProj")

    def test_f03_pin_and_unpin_project_persists_and_orders(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = ax_trusted_probe(env)
            ipc = env.ipc_client()
            seed_bound_session(ipc, "Task A", "s-pin-a", "codex", project_name="ProjA")
            seed_bound_session(ipc, "Task B", "s-pin-b", "codex", project_name="ProjB")

            probe.wait_window(timeout=10.0)
            probe.click(any_match="ProjB", timeout=4.0)
            probe.click(any_match="Pin|置顶", timeout=4.0)

            poll_until(
                lambda: require_project(env.ipc_client().get_snapshot(), name="ProjB").get("pinned") is True,
                timeout=5.0,
                description="ProjB pinned=True",
            )
            env.restart_app()
            self.assertTrue(require_project(env.ipc_client().get_snapshot(), name="ProjB").get("pinned"))

            probe = ax_trusted_probe(env)
            probe.wait_window(timeout=10.0)
            probe.click(any_match="ProjB", timeout=4.0)
            probe.click(any_match="Unpin|Pin|取消置顶|置顶", timeout=4.0)
            poll_until(
                lambda: require_project(env.ipc_client().get_snapshot(), name="ProjB").get("pinned") is False,
                timeout=5.0,
                description="ProjB unpinned",
            )

    def test_f03_project_post_actions_urls_configured_and_saved(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = ax_trusted_probe(env)
            seed_bound_session(env.ipc_client(), "Proj URL Task", "s-pu-1", "codex", project_name="ProjUrls")

            probe.wait_window(timeout=10.0)
            probe.click(any_match="ProjUrls", timeout=4.0)
            probe.click(any_match="Edit Project|Project Settings|Post Actions|编辑项目|项目设置|后续动作", timeout=4.0)
            probe.set_value(
                "https://dashboard.example.com/proj",
                role="AXTextField",
                any_match="Post Action|URL|链接|打开页面",
                timeout=4.0,
                submit=True,
            )
            probe.click(any_match="Save|Done|保存|确定", role="AXButton", timeout=2.0, check=False)

            poll_until(
                lambda: "https://dashboard.example.com/proj" in str(
                    require_project(env.ipc_client().get_snapshot(), name="ProjUrls").get("post_actions", "")
                ),
                timeout=5.0,
                description="ProjUrls post_actions saved",
            )
            env.restart_app()
            proj = require_project(env.ipc_client().get_snapshot(), name="ProjUrls")
            self.assertIn("https://dashboard.example.com/proj", str(proj.get("post_actions", "")))

    def test_f03_delete_project_maintains_referential_integrity(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = ax_trusted_probe(env)
            ipc = env.ipc_client()
            seed_bound_session(ipc, "Proj Task", "s-del-p", "codex", project_name="TempProj")
            proj_id = require_project(ipc.get_snapshot(), name="TempProj")["id"]

            probe.wait_window(timeout=10.0)
            probe.click(any_match="TempProj", timeout=4.0)
            probe.click(any_match="Delete Project|删除项目", timeout=4.0)
            confirm = probe.find(any_match="Delete|Confirm|删除|确定", role="AXButton", timeout=1.5, check=False)
            if isinstance(confirm, dict) and confirm.get("role"):
                probe.click(any_match="Delete|Confirm|删除|确定", role="AXButton", timeout=2.0, check=False)

            snap = poll_until(
                lambda: (
                    s if not any(p.get("id") == proj_id for p in s.get("projects", [])) else None
                )
                if (s := ipc.get_snapshot())
                else None,
                timeout=5.0,
                description="TempProj deleted",
            )
            for task in snap.get("tasks", []):
                self.assertNotEqual(task.get("project_id"), proj_id)


class TestF04WorkspaceTargets(unittest.TestCase):
    """F4: WorkspaceTarget Mapping (`local` & `client_ssh`)."""

    def test_f04_add_local_codex_and_antigravity_targets_to_project(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            with MockAntigravityServer(env.home_dir) as agy:
                agy.add_project("agy-1", "CoreProj", ["file:///tmp/core"])
                codex = MockCodexEnv(env.home_dir, bin_dir=env.bin_dir).init_all()
                codex.add_local_project("cdx-1", "CoreProj", ["/tmp/core"])

                env.start_app()
                probe = ax_trusted_probe(env)
                seed_bound_session(env.ipc_client(), "Target Task", "s-tgt-1", "codex", project_name="CoreProj")

                probe.wait_window(timeout=10.0)
                probe.click(any_match="Settings|设置", timeout=4.0)
                probe.click(any_match="Targets|Workspace|工作区|目标|Import|导入", timeout=4.0)

                def _has_both_targets() -> bool:
                    with read_sqlite_readonly(env.db_path) as conn:
                        rows = conn.execute(
                            "SELECT agent_type, environment_mode FROM workspace_targets;"
                        ).fetchall()
                    agents = {(r[0], r[1]) for r in rows}
                    return ("codex", "local") in agents and ("antigravity", "local") in agents

                poll_until(_has_both_targets, timeout=6.0, description="both local workspace_targets saved")

    def test_f04_add_client_ssh_target_with_ssh_host_and_env_id(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            with MockAntigravityServer(env.home_dir) as agy:
                agy.add_environment("env-ssh-1", ["file:///remote/repo"])
                env.start_app()
                probe = ax_trusted_probe(env)
                seed_bound_session(env.ipc_client(), "SSH Proj Task", "s-ssh-p", "antigravity", project_name="SshProj")

                probe.wait_window(timeout=10.0)
                probe.click(any_match="Settings|设置", timeout=4.0)
                probe.click(any_match="Add Target|New Target|添加目标|新建工作区", timeout=4.0)
                probe.click(any_match="client_ssh|SSH|远程", timeout=3.0, check=False)
                probe.set_value("dev-l40s", role="AXTextField", any_match="SSH Host|主机", timeout=3.0)
                probe.set_value("/remote/repo", role="AXTextField", any_match="Workspace|Path|路径", timeout=3.0)
                probe.set_value("env-ssh-1", role="AXTextField", any_match="Environment|环境", timeout=3.0, check=False)
                probe.click(any_match="Save|Add|Create|保存|添加|创建", role="AXButton", timeout=3.0)

                def _has_ssh_target() -> bool:
                    with read_sqlite_readonly(env.db_path) as conn:
                        rows = conn.execute(
                            "SELECT environment_mode, ssh_host, workspace_path FROM workspace_targets;"
                        ).fetchall()
                    return any(r[0] == "client_ssh" and r[1] == "dev-l40s" for r in rows)

                poll_until(_has_ssh_target, timeout=6.0, description="client_ssh target persisted")

    def test_f04_import_targets_from_mock_antigravity_and_codex(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            with MockAntigravityServer(env.home_dir) as agy:
                agy.add_project("agy-imp", "ImportedAgy", ["file:///tmp/agy-imp"])
                agy.add_environment("env-imp", ["file:///srv/agy-ssh"])
                codex = MockCodexEnv(env.home_dir, bin_dir=env.bin_dir).init_all()
                codex.add_local_project("cdx-loc", "ImportedCdx", ["/tmp/cdx-imp"])
                codex.add_remote_project("cdx-rem", "ssh:gpu-box", "/srv/cdx-ssh", "gpu-box", alias="gpu-box")

                env.start_app()
                probe = ax_trusted_probe(env)
                probe.wait_window(timeout=10.0)
                probe.click(any_match="Settings|设置", timeout=4.0)
                probe.click(any_match="Import|Sync|导入|同步", timeout=4.0)

                def _imported_texts() -> list[str]:
                    found_texts = extract_all_texts(probe.dump_texts())
                    if any("ImportedAgy" in x or "ImportedCdx" in x for x in found_texts):
                        return found_texts
                    return []

                texts = poll_until(
                    _imported_texts,
                    timeout=6.0,
                    description="imported targets rendered in UI",
                )
                self.assertTrue(any("ImportedAgy" in x or "ImportedCdx" in x for x in texts))

    def test_f04_default_target_id_inherited_by_project(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            with MockAntigravityServer(env.home_dir) as agy:
                agy.add_project("agy-m1", "MultiT", ["file:///tmp/m1"])
                agy.add_project("agy-m2", "MultiT-2", ["file:///tmp/m2"])
                env.start_app()
                probe = ax_trusted_probe(env)
                seed_bound_session(env.ipc_client(), "Default Target Task", "s-def-t", "antigravity", project_name="MultiT")

                probe.wait_window(timeout=10.0)
                probe.click(any_match="Settings|设置", timeout=4.0)
                probe.click(any_match="Import|导入", timeout=3.0, check=False)
                probe.click(any_match="Set Default|Default Target|设为默认|默认目标", timeout=4.0)

                poll_until(
                    lambda: require_project(env.ipc_client().get_snapshot(), name="MultiT").get("default_target_id"),
                    timeout=5.0,
                    description="default_target_id set on MultiT",
                )
                env.restart_app()
                proj = require_project(env.ipc_client().get_snapshot(), name="MultiT")
                self.assertTrue(proj.get("default_target_id"))

    def test_f04_reverse_bind_records_client_ssh_workspace_metadata(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            seed_task(ipc, "SSH Task")
            ipc.mcp_bind_session(
                "SSH Task",
                "ssh-s1",
                "codex",
                workspace_path="/srv/app",
                ssh_host="dev-box",
                environment_mode="client_ssh",
            )
            sess = require_session(ipc.get_snapshot(), external_session_id="ssh-s1")
            self.assertEqual(sess.get("environment_mode"), "client_ssh")
            self.assertEqual(sess.get("ssh_host"), "dev-box")
            self.assertEqual(sess.get("workspace_path"), "/srv/app")


class TestF05TodoTaskCrud(unittest.TestCase):
    """F5: TodoTask CRUD, Rich Fields & Archive."""

    def test_f05_create_todo_with_rich_fields_via_ui(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = ax_trusted_probe(env)
            probe.wait_window(timeout=10.0)

            probe.click(any_match="New Task|New TODO|Add Task|新建任务|添加任务", timeout=4.0)
            probe.set_value("Deploy v0.1", role="AXTextField", any_match="Title|标题", timeout=4.0)
            probe.set_value("## Steps\n- verify", any_match="Description|Markdown|描述", timeout=3.0, check=False)
            probe.click(any_match="P0", timeout=2.0, check=False)
            probe.set_value("release, macos", role="AXTextField", any_match="Tags|标签", timeout=2.0, check=False)
            probe.set_value("https://ci.example.com/1", role="AXTextField", any_match="Post Action|URL|链接", timeout=2.0, check=False)
            probe.click(any_match="Create|Save|创建|保存", role="AXButton", timeout=3.0)

            task = poll_until(
                lambda: find_task(env.ipc_client().get_snapshot(), title="Deploy v0.1"),
                timeout=5.0,
                description="Deploy v0.1 created",
            )
            self.assertEqual(task.get("priority"), "p0")

    def test_f05_list_todos_filtering_and_include_done(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = ax_trusted_probe(env)
            ipc = env.ipc_client()
            seed_bound_session(ipc, "Task A", "s-lt-a", "codex", project_name="Proj1")
            seed_bound_session(ipc, "Task B", "s-lt-b", "codex", project_name="Proj2")
            seed_bound_session(ipc, "Task Done", "s-lt-d", "codex", project_name="Proj1")
            ipc.mcp_report_status("s-lt-d", "codex", "turn_done")

            probe.wait_window(timeout=10.0)
            probe.click(any_match="In Review|待验收", timeout=4.0)
            probe.click(any_match="Task Done", timeout=4.0)
            probe.click(any_match="Mark Done|标为完成|验收通过", role="AXButton", timeout=4.0)

            poll_until(
                lambda: require_task(ipc.get_snapshot(), title="Task Done").get("status") == "done",
                timeout=5.0,
                description="Task Done marked done",
            )

            active_proj1 = ipc.mcp_list_todos(project="Proj1", include_done=False)
            active_titles = {t.get("title") for t in active_proj1.get("tasks", active_proj1.get("todos", []))}
            self.assertIn("Task A", active_titles)
            self.assertNotIn("Task B", active_titles)
            self.assertNotIn("Task Done", active_titles)

            all_proj1 = ipc.mcp_list_todos(project="Proj1", include_done=True)
            all_titles = {t.get("title") for t in all_proj1.get("tasks", all_proj1.get("todos", []))}
            self.assertIn("Task A", all_titles)
            self.assertIn("Task Done", all_titles)

            cli_res = env.run_cli(["list-todos", "--project", "Proj1"])
            self.assertEqual(cli_res.returncode, 0, cli_res.stderr)
            self.assertIn("Task A", cli_res.stdout)
            self.assertNotIn("Task Done", cli_res.stdout)

    def test_f05_edit_task_priority_checklist_and_description(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = ax_trusted_probe(env)
            seed_bound_session(env.ipc_client(), "Editable Task", "s-edit-1", "codex")

            probe.wait_window(timeout=10.0)
            probe.click(any_match="Editable Task", timeout=4.0)
            probe.click(any_match="P0", timeout=3.0)
            probe.set_value("Updated markdown body", any_match="Description|描述", timeout=3.0)

            env.restart_app()
            task = require_task(env.ipc_client().get_snapshot(), title="Editable Task")
            self.assertEqual(task.get("priority"), "p0")
            self.assertIn("Updated markdown body", str(task.get("description", "")))

    def test_f05_archive_and_unarchive_todo_task(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = ax_trusted_probe(env)
            ipc = env.ipc_client()
            seed_bound_session(ipc, "Arch Task", "s-arch-t", "codex")

            probe.wait_window(timeout=10.0)
            probe.click(any_match="Arch Task", timeout=4.0)
            probe.click(any_match="Archive|归档", role="AXButton", timeout=4.0)

            poll_until(
                lambda: require_task(ipc.get_snapshot(), title="Arch Task").get("status") == "archived",
                timeout=5.0,
                description="Arch Task archived",
            )
            listed = ipc.mcp_list_todos(include_done=False)
            titles = {t.get("title") for t in listed.get("tasks", listed.get("todos", []))}
            self.assertNotIn("Arch Task", titles)

            probe.click(any_match="Archived|已归档", timeout=3.0, check=False)
            probe.click(any_match="Arch Task", timeout=3.0)
            probe.click(any_match="Unarchive|Reopen|取消归档|重新打开", role="AXButton", timeout=4.0)
            poll_until(
                lambda: require_task(ipc.get_snapshot(), title="Arch Task").get("status") != "archived",
                timeout=5.0,
                description="Arch Task unarchived",
            )

    def test_f05_delete_todo_cleans_associated_sessions(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            probe = ax_trusted_probe(env)
            ipc = env.ipc_client()
            task = seed_task(ipc, "ToDelete")
            seed_bound_session(ipc, "ToDelete", "s-del-t", "codex")

            probe.wait_window(timeout=10.0)
            probe.click(any_match="ToDelete", timeout=4.0)
            probe.click(any_match="Delete Task|Delete|删除任务|删除", role="AXButton", timeout=4.0)
            confirm = probe.find(any_match="Confirm|Delete|确定|删除", role="AXButton", timeout=1.5, check=False)
            if isinstance(confirm, dict) and confirm.get("role"):
                probe.click(any_match="Confirm|Delete|确定|删除", role="AXButton", timeout=2.0, check=False)

            snap = poll_until(
                lambda: (
                    s if find_task(s, title="ToDelete") is None else None
                )
                if (s := ipc.get_snapshot())
                else None,
                timeout=5.0,
                description="ToDelete deleted from snapshot",
            )
            self.assertIsNone(find_session(snap, external_session_id="s-del-t", bound_only=True))
            self.assertFalse(any(s.get("task_id") == task["id"] for s in snap.get("sessions", [])))


class TestF06DispatchSession(unittest.TestCase):
    """F6: 1:N Dispatch New Session from TODO."""

    def test_f06_dispatch_codex_local_session_from_todo(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            codex = MockCodexEnv(env.home_dir, bin_dir=env.bin_dir).init_all()
            codex.add_local_project("cdx-disp", "CdxProj", [str(env.home_dir)])
            codex.install_mock_codex_cli(exit_code=0, emit_thread_id="cdx-disp-1")

            env.start_app()
            probe = ax_trusted_probe(env)
            probe.wait_window(timeout=10.0)
            probe.click(any_match="Settings|设置", timeout=3.0)
            probe.click(any_match="Import|导入", timeout=3.0, check=False)
            probe.click(any_match="CdxProj", timeout=4.0)
            probe.click(any_match="New Task|New TODO|新建任务", timeout=3.0)
            probe.set_value("Run E2E", role="AXTextField", any_match="Title|标题", timeout=3.0)
            probe.click(any_match="Create|Save|创建|保存", role="AXButton", timeout=3.0)
            probe.click(any_match="Run E2E", timeout=3.0)
            probe.click(any_match="New Session|Dispatch|新建会话|派发", role="AXButton", timeout=4.0)

            poll_until(
                lambda: len(codex.get_cli_invocations()) >= 1,
                timeout=6.0,
                description="mock codex CLI invoked for dispatch",
            )
            snap = env.ipc_client().get_snapshot()
            task = require_task(snap, title="Run E2E")
            self.assertEqual(task.get("status"), "in_progress")
            self.assertTrue(any(s.get("task_id") == task["id"] for s in snap.get("sessions", [])))

    def test_f06_dispatch_antigravity_local_session_from_todo(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            with MockAntigravityServer(env.home_dir) as agy:
                agy.add_project("agy-p1", "AgyProj", ["file:///tmp/agy"])
                env.start_app()
                probe = ax_trusted_probe(env)
                probe.wait_window(timeout=10.0)
                probe.click(any_match="Settings|设置", timeout=3.0)
                probe.click(any_match="Import|导入", timeout=3.0)
                probe.click(any_match="AgyProj", timeout=4.0)
                probe.click(any_match="New Task|New TODO|新建任务", timeout=3.0)
                probe.set_value("Design API", role="AXTextField", any_match="Title|标题", timeout=3.0)
                probe.click(any_match="Create|Save|创建|保存", role="AXButton", timeout=3.0)
                probe.click(any_match="Design API", timeout=3.0)
                probe.click(any_match="New Session|Dispatch|新建会话|派发", role="AXButton", timeout=4.0)

                poll_until(
                    lambda: len(agy.get_requests("StartCascade")) >= 1
                    and len(agy.get_requests("SendUserCascadeMessage")) >= 1,
                    timeout=6.0,
                    description="StartCascade and SendUserCascadeMessage invoked",
                )
                snap = env.ipc_client().get_snapshot()
                task = require_task(snap, title="Design API")
                bound = [s for s in snap.get("sessions", []) if s.get("task_id") == task["id"]]
                self.assertGreaterEqual(len(bound), 1)
                self.assertEqual(bound[0].get("agent_type"), "antigravity")

    def test_f06_dispatch_parallel_1_to_N_sessions_on_single_todo(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            with MockAntigravityServer(env.home_dir) as agy:
                agy.add_project("agy-1n", "DualProj", ["file:///tmp/dual"])
                codex = MockCodexEnv(env.home_dir, bin_dir=env.bin_dir).init_all()
                codex.add_local_project("cdx-1n", "DualProj", ["/tmp/dual"])
                codex.install_mock_codex_cli(exit_code=0, emit_thread_id="cdx-1n-s1")

                env.start_app()
                probe = ax_trusted_probe(env)
                probe.wait_window(timeout=10.0)
                probe.click(any_match="Settings|设置", timeout=3.0)
                probe.click(any_match="Import|导入", timeout=3.0)
                probe.click(any_match="DualProj", timeout=4.0)
                probe.click(any_match="New Task|New TODO|新建任务", timeout=3.0)
                probe.set_value("Parallel Task", role="AXTextField", any_match="Title|标题", timeout=3.0)
                probe.click(any_match="Create|Save|创建|保存", role="AXButton", timeout=3.0)
                probe.click(any_match="Parallel Task", timeout=3.0)

                probe.click(any_match="New Session|Dispatch|新建会话|派发", role="AXButton", timeout=4.0)
                probe.click(any_match="New Session|Dispatch|新建会话|派发", role="AXButton", timeout=4.0)

                snap = poll_until(
                    lambda: (
                        s
                        if len([x for x in s.get("sessions", []) if x.get("task_id") == require_task(s, title="Parallel Task")["id"]]) >= 2
                        else None
                    )
                    if (s := env.ipc_client().get_snapshot())
                    else None,
                    timeout=8.0,
                    description="2 sessions attached to Parallel Task",
                )
                task = require_task(snap, title="Parallel Task")
                attached = [x for x in snap.get("sessions", []) if x.get("task_id") == task["id"]]
                self.assertGreaterEqual(len(attached), 2)

    def test_f06_dispatch_to_client_ssh_target_passes_environment_id(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            with MockAntigravityServer(env.home_dir) as agy:
                agy.add_environment("ssh-env-42", ["vscode-remote://ssh-remote+dev-l40s/remote/ws"])
                agy.write_ssh_windows(["dev-l40s"])
                env.start_app()
                probe = ax_trusted_probe(env)
                probe.wait_window(timeout=10.0)

                probe.click(any_match="Settings|设置", timeout=3.0)
                probe.click(any_match="Import|导入", timeout=3.0)
                probe.click(any_match="Inbox|收件箱", timeout=3.0)
                probe.click(any_match="New Task|New TODO|新建任务", timeout=3.0)
                probe.set_value("SSH Dispatch", role="AXTextField", any_match="Title|标题", timeout=3.0)
                probe.click(any_match="Create|Save|创建|保存", role="AXButton", timeout=3.0)
                probe.click(any_match="SSH Dispatch", timeout=3.0)
                probe.click(any_match="ssh-env-42|client_ssh|SSH", timeout=3.0, check=False)
                probe.click(any_match="New Session|Dispatch|新建会话|派发", role="AXButton", timeout=4.0)

                reqs = poll_until(
                    lambda: agy.get_requests("StartCascade") or None,
                    timeout=6.0,
                    description="StartCascade called for SSH dispatch",
                )
                body_str = str(reqs[0].get("body", {}))
                self.assertIn("ssh-env-42", body_str)

    def test_f06_dispatch_on_done_task_reopens_to_in_progress(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            with MockAntigravityServer(env.home_dir) as agy:
                agy.add_project("agy-reop", "ReopenProj", ["file:///tmp/reop"])
                env.start_app()
                probe = ax_trusted_probe(env)
                ipc = env.ipc_client()
                seed_bound_session(ipc, "Reopen Dispatch", "s-rd-1", "antigravity", project_name="ReopenProj")
                ipc.mcp_report_status("s-rd-1", "antigravity", "turn_done")

                probe.wait_window(timeout=10.0)
                probe.click(any_match="In Review|待验收", timeout=4.0)
                probe.click(any_match="Reopen Dispatch", timeout=3.0)
                probe.click(any_match="Mark Done|标为完成|验收通过", role="AXButton", timeout=4.0)
                poll_until(
                    lambda: require_task(ipc.get_snapshot(), title="Reopen Dispatch").get("status") == "done",
                    timeout=5.0,
                    description="task marked done",
                )

                probe.click(any_match="New Session|Dispatch|新建会话|派发", role="AXButton", timeout=4.0)
                poll_until(
                    lambda: require_task(ipc.get_snapshot(), title="Reopen Dispatch").get("status") == "in_progress",
                    timeout=6.0,
                    description="human dispatch reopens done task to in_progress",
                )


class TestF07WildSessionDiscovery(unittest.TestCase):
    """F7: Wild Session Discovery."""

    def test_f07_discover_wild_codex_local_thread_from_sqlite_and_index(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            codex = MockCodexEnv(env.home_dir, bin_dir=env.bin_dir).init_all()
            codex.add_thread("wild-cdx-1", "/tmp/repo1", "Fix memory leak")

            env.start_app()
            ws = poll_until(
                lambda: find_wild_session(env.ipc_client().get_snapshot(), external_session_id="wild-cdx-1"),
                timeout=8.0,
                description="wild-cdx-1 discovered",
            )
            self.assertEqual(ws.get("agent_type"), "codex")
            self.assertEqual(ws.get("environment_mode"), "local")

    def test_f07_discover_wild_codex_remote_ssh_thread(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            codex = MockCodexEnv(env.home_dir, bin_dir=env.bin_dir).init_all()
            codex.add_remote_project("rp-ssh", "ssh:dev-l40s", "/workspace/m", "m", alias="dev-l40s")
            codex.add_thread(
                "wild-cdx-ssh",
                "/workspace/m",
                "Remote train",
                project_id="rp-ssh",
                project_kind="remote",
            )

            env.start_app()
            ws = poll_until(
                lambda: find_wild_session(env.ipc_client().get_snapshot(), external_session_id="wild-cdx-ssh"),
                timeout=8.0,
                description="wild-cdx-ssh discovered",
            )
            self.assertEqual(ws.get("agent_type"), "codex")
            self.assertEqual(ws.get("environment_mode"), "client_ssh")

    def test_f07_discover_wild_antigravity_trajectory_via_rpc_and_db(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            with MockAntigravityServer(env.home_dir) as agy:
                agy.add_trajectory(
                    "wild-agy-1",
                    "Refactor IPC",
                    status="CASCADE_RUN_STATUS_RUNNING",
                    workspace_uris=["file:///tmp/agy"],
                    write_lock=True,
                )
                env.start_app()
                ws = poll_until(
                    lambda: find_wild_session(env.ipc_client().get_snapshot(), external_session_id="wild-agy-1"),
                    timeout=8.0,
                    description="wild-agy-1 discovered",
                )
                self.assertEqual(ws.get("agent_type"), "antigravity")

    def test_f07_hook_event_for_unbound_codex_session_creates_wild_session(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app()
            ipc = env.ipc_client()
            ipc.ingest_hook_event("codex", "SessionStart", "wild-hook-1", "/tmp/proj")
            ws = require_wild_session(ipc.get_snapshot(), external_session_id="wild-hook-1")
            self.assertEqual(ws.get("agent_type"), "codex")

    def test_f07_bound_session_excluded_from_wild_sessions(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            codex = MockCodexEnv(env.home_dir, bin_dir=env.bin_dir).init_all()
            codex.add_thread("bound-cdx-1", "/tmp/repo", "Already bound")
            env.start_app()
            ipc = env.ipc_client()
            seed_bound_session(ipc, "Target Task", "bound-cdx-1", "codex")
            snap = ipc.get_snapshot()
            require_session(snap, external_session_id="bound-cdx-1", bound_only=True)
            self.assertIsNone(find_wild_session(snap, external_session_id="bound-cdx-1"))


class TestF08UiAttachWildSession(unittest.TestCase):
    """F8: UI Attach Wild Session (Bind or Convert)."""

    def test_f08_bind_wild_codex_session_to_existing_todo_via_ui(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            codex = MockCodexEnv(env.home_dir, bin_dir=env.bin_dir).init_all()
            codex.add_thread("wild-bind-1", "/tmp/repo", "Wild Codex")
            env.start_app()
            probe = ax_trusted_probe(env)
            ipc = env.ipc_client()

            probe.wait_window(timeout=10.0)
            probe.click(any_match="New Task|New TODO|新建任务", timeout=4.0)
            probe.set_value("Existing Target", role="AXTextField", any_match="Title|标题", timeout=3.0)
            probe.click(any_match="Create|Save|创建|保存", role="AXButton", timeout=3.0)
            task = poll_until(
                lambda: find_task(ipc.get_snapshot(), title="Existing Target"),
                timeout=5.0,
                description="Existing Target created",
            )

            probe.click(any_match="Wild Sessions|野生会话", timeout=4.0)
            probe.click(any_match="Wild Codex|wild-bind-1", timeout=4.0)
            probe.click(any_match="Bind|Attach|绑定", role="AXButton", timeout=4.0)
            probe.click(any_match="Existing Target", timeout=4.0)
            confirm = probe.find(any_match="Confirm|Bind|确定|绑定", role="AXButton", timeout=1.5, check=False)
            if isinstance(confirm, dict) and confirm.get("role"):
                probe.click(any_match="Confirm|Bind|确定|绑定", role="AXButton", timeout=2.0, check=False)

            snap = poll_until(
                lambda: s
                if (s := ipc.get_snapshot()) and find_session(s, external_session_id="wild-bind-1", bound_only=True)
                else None,
                timeout=6.0,
                description="wild-bind-1 bound in snapshot",
            )
            self.assertEqual(require_session(snap, external_session_id="wild-bind-1", bound_only=True).get("task_id"), task["id"])
            self.assertIsNone(find_wild_session(snap, external_session_id="wild-bind-1"))

    def test_f08_convert_wild_antigravity_session_to_new_todo_via_ui(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            with MockAntigravityServer(env.home_dir) as agy:
                agy.add_trajectory(
                    "wild-conv-1",
                    "Fix Bug 99",
                    status="CASCADE_RUN_STATUS_WAITING_FOR_USER",
                )
                env.start_app()
                probe = ax_trusted_probe(env)
                probe.wait_window(timeout=10.0)
                probe.click(any_match="Wild Sessions|野生会话", timeout=4.0)
                probe.click(any_match="Fix Bug 99|wild-conv-1", timeout=5.0)
                probe.click(any_match="Convert|New TODO|转为任务", role="AXButton", timeout=4.0)
                confirm = probe.find(any_match="Confirm|Convert|Create|确定|创建|转为任务", role="AXButton", timeout=1.5, check=False)
                if isinstance(confirm, dict) and confirm.get("role"):
                    probe.click(any_match="Confirm|Convert|Create|确定|创建|转为任务", role="AXButton", timeout=2.0, check=False)

                snap = poll_until(
                    lambda: s
                    if (s := env.ipc_client().get_snapshot()) and find_session(s, external_session_id="wild-conv-1", bound_only=True)
                    else None,
                    timeout=6.0,
                    description="wild-conv-1 converted to TODO",
                )
                sess = require_session(snap, external_session_id="wild-conv-1", bound_only=True)
                task = require_task(snap, task_id=sess["task_id"])
                self.assertEqual(task.get("status"), "attention")

    def test_f08_attach_multiple_wild_sessions_to_same_todo(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            with MockAntigravityServer(env.home_dir) as agy:
                agy.add_trajectory("wild-m-agy", "Wild AGY Multi")
                codex = MockCodexEnv(env.home_dir, bin_dir=env.bin_dir).init_all()
                codex.add_thread("wild-m-cdx", "/tmp/r", "Wild CDX Multi")
                env.start_app()
                probe = ax_trusted_probe(env)
                ipc = env.ipc_client()

                probe.wait_window(timeout=10.0)
                probe.click(any_match="New Task|New TODO|新建任务", timeout=4.0)
                probe.set_value("Multi Attach Target", role="AXTextField", any_match="Title|标题", timeout=3.0)
                probe.click(any_match="Create|Save|创建|保存", role="AXButton", timeout=3.0)
                task = poll_until(
                    lambda: find_task(ipc.get_snapshot(), title="Multi Attach Target"),
                    timeout=5.0,
                    description="Multi Attach Target created",
                )

                for item_match in ("Wild CDX Multi|wild-m-cdx", "Wild AGY Multi|wild-m-agy"):
                    probe.click(any_match="Wild Sessions|野生会话", timeout=4.0)
                    probe.click(any_match=item_match, timeout=4.0)
                    probe.click(any_match="Bind|Attach|绑定", role="AXButton", timeout=4.0)
                    probe.click(any_match="Multi Attach Target", timeout=4.0)
                    confirm = probe.find(any_match="Confirm|Bind|确定|绑定", role="AXButton", timeout=1.5, check=False)
                    if isinstance(confirm, dict) and confirm.get("role"):
                        probe.click(any_match="Confirm|Bind|确定|绑定", role="AXButton", timeout=2.0, check=False)

                snap = poll_until(
                    lambda: s
                    if (s := ipc.get_snapshot())
                    and find_session(s, external_session_id="wild-m-cdx", bound_only=True)
                    and find_session(s, external_session_id="wild-m-agy", bound_only=True)
                    else None,
                    timeout=8.0,
                    description="both wild sessions attached",
                )
                attached = [s for s in snap.get("sessions", []) if s.get("task_id") == task["id"]]
                self.assertEqual(len(attached), 2)

    def test_f08_attach_wild_ssh_session_preserves_ssh_metadata(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            codex = MockCodexEnv(env.home_dir, bin_dir=env.bin_dir).init_all()
            codex.add_remote_project("rp-attach", "ssh:gpu-node", "/srv/ml", "ml", alias="gpu-node")
            codex.add_thread(
                "wild-ssh-att",
                "/srv/ml",
                "Remote Job",
                project_id="rp-attach",
                project_kind="remote",
            )
            env.start_app()
            probe = ax_trusted_probe(env)
            probe.wait_window(timeout=10.0)
            probe.click(any_match="Wild Sessions|野生会话", timeout=4.0)
            probe.click(any_match="Remote Job|wild-ssh-att", timeout=5.0)
            probe.click(any_match="Convert|New TODO|转为任务", role="AXButton", timeout=4.0)
            confirm = probe.find(any_match="Confirm|Convert|Create|确定|创建|转为任务", role="AXButton", timeout=1.5, check=False)
            if isinstance(confirm, dict) and confirm.get("role"):
                probe.click(any_match="Confirm|Convert|Create|确定|创建|转为任务", role="AXButton", timeout=2.0, check=False)

            snap = poll_until(
                lambda: s
                if (s := env.ipc_client().get_snapshot()) and find_session(s, external_session_id="wild-ssh-att", bound_only=True)
                else None,
                timeout=6.0,
                description="wild-ssh-att attached",
            )
            sess = require_session(snap, external_session_id="wild-ssh-att", bound_only=True)
            self.assertEqual(sess.get("environment_mode"), "client_ssh")
            self.assertTrue(sess.get("ssh_host"))

    def test_f08_convert_wild_session_into_specific_project(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            codex = MockCodexEnv(env.home_dir, bin_dir=env.bin_dir).init_all()
            codex.add_thread("wild-proj-conv", "/tmp/r", "Convert To Project")
            env.start_app()
            probe = ax_trusted_probe(env)
            ipc = env.ipc_client()
            proj_id = seed_project(ipc, "ProjTarget")["id"]

            probe.wait_window(timeout=10.0)
            probe.click(any_match="Wild Sessions|野生会话", timeout=4.0)
            probe.click(any_match="Convert To Project|wild-proj-conv", timeout=5.0)
            probe.click(any_match="Convert|New TODO|转为任务", role="AXButton", timeout=4.0)
            probe.click(any_match="ProjTarget", timeout=3.0, check=False)
            confirm = probe.find(any_match="Confirm|Convert|Create|确定|创建|转为任务", role="AXButton", timeout=1.5, check=False)
            if isinstance(confirm, dict) and confirm.get("role"):
                probe.click(any_match="Confirm|Convert|Create|确定|创建|转为任务", role="AXButton", timeout=2.0, check=False)

            snap = poll_until(
                lambda: s
                if (s := ipc.get_snapshot()) and find_session(s, external_session_id="wild-proj-conv", bound_only=True)
                else None,
                timeout=6.0,
                description="wild-proj-conv converted",
            )
            sess = require_session(snap, external_session_id="wild-proj-conv", bound_only=True)
            task = require_task(snap, task_id=sess["task_id"])
            self.assertEqual(task.get("project_id"), proj_id)


if __name__ == "__main__":
    unittest.main()
