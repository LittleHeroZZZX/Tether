from __future__ import annotations

from concurrent.futures import ThreadPoolExecutor
import contextlib
import json
import re
import sqlite3
import subprocess
import sys
import time
import unittest
from pathlib import Path
from typing import Any, Callable, Optional, TypeVar

E2E_DIR = Path(__file__).resolve().parents[1]
if str(E2E_DIR) not in sys.path:
    sys.path.insert(0, str(E2E_DIR))

from helpers import (  # noqa: E402
    AxProbe,
    THIRD_PARTY_HOOKS_FIXTURE,
    IpcClient,
    IsolatedTetherEnv,
    McpStdioClient,
    MockAntigravityServer,
    MockCodexEnv,
)

T = TypeVar("T")

_RAW_KEY_PATTERN = re.compile(
    r"\b(?:sidebar|menubar|popover|detail|quick_add|settings|handoff|task|session|project|status)\.[a-z0-9_]+(?:\.[a-z0-9_]+)*\b"
)


class _Tier3Base(unittest.TestCase):
    """Shared opaque-box helpers for Tier 3 pairwise tests (zero stubs, strict isolation)."""

    def _require_ax_trusted(self, probe: AxProbe) -> None:
        trust = probe.check_trusted(strict=False)
        self.assertTrue(
            trust.get("trusted"),
            "macOS Accessibility permission (AXIsProcessTrusted) must be granted for Tether E2E UI verification",
        )

    def _poll_until(
        self,
        predicate: Callable[[], Optional[T]],
        timeout: float = 6.0,
        interval: float = 0.1,
        desc: str = "condition",
    ) -> T:
        deadline = time.monotonic() + timeout
        last_err: Optional[Exception] = None
        while time.monotonic() < deadline:
            try:
                value = predicate()
                if value:
                    return value
            except Exception as exc:
                last_err = exc
            time.sleep(interval)
        detail = f" (last error: {last_err})" if last_err else ""
        self.fail(f"Timed out after {timeout}s waiting for {desc}{detail}")

    @staticmethod
    def _find_project(snap: dict[str, Any], name_or_id: str) -> Optional[dict[str, Any]]:
        for proj in snap.get("projects", []):
            if proj.get("id") == name_or_id or proj.get("name") == name_or_id:
                return proj
        return None

    @staticmethod
    def _find_task(snap: dict[str, Any], title_or_id: str) -> Optional[dict[str, Any]]:
        for task in snap.get("tasks", []):
            if task.get("id") == title_or_id or task.get("title") == title_or_id:
                return task
        return None

    @staticmethod
    def _find_session(snap: dict[str, Any], ext_or_id: str) -> Optional[dict[str, Any]]:
        for sess in snap.get("sessions", []):
            if sess.get("external_session_id") == ext_or_id or sess.get("id") == ext_or_id:
                return sess
        return None

    @staticmethod
    def _find_wild(snap: dict[str, Any], ext_or_id: str) -> Optional[dict[str, Any]]:
        for sess in snap.get("wild_sessions", []):
            if sess.get("external_session_id") == ext_or_id or sess.get("id") == ext_or_id:
                return sess
        return None

    @staticmethod
    def _task_sessions(snap: dict[str, Any], task_id: str) -> list[dict[str, Any]]:
        return [
            s
            for s in snap.get("sessions", [])
            if s.get("task_id") == task_id or s.get("todo_id") == task_id
        ]

    @staticmethod
    def _get_snapshot(ipc: IpcClient, include_archived: bool = False) -> dict[str, Any]:
        resp = ipc.call("get_snapshot", {"include_archived": bool(include_archived)}, raise_on_error=True)
        result = resp.get("result")
        return dict(result) if isinstance(result, dict) else {}

    @staticmethod
    def _read_sqlite_ro(db_path: Path) -> contextlib.closing[sqlite3.Connection]:
        return contextlib.closing(sqlite3.connect(f"file:{db_path}?mode=ro", uri=True, timeout=5.0))

    @staticmethod
    def _ax_find(
        probe: AxProbe,
        *,
        ax_id: Optional[str] = None,
        id_contains: Optional[str] = None,
        match: Optional[str] = None,
        any_match: Optional[str] = None,
        role: Optional[str] = None,
        window_title: Optional[str] = None,
        window_id: Optional[str] = None,
        timeout: float = 0.0,
        find_all: bool = False,
        check: bool = True,
    ) -> Any:
        has_text_fallback = bool(match or any_match)
        if ax_id:
            res = probe.find(
                ax_id=ax_id,
                role=role,
                window_title=window_title,
                window_id=window_id,
                timeout=0.0 if (has_text_fallback or id_contains) else timeout,
                find_all=find_all,
                check=False if (has_text_fallback or id_contains) else check,
            )
            if (isinstance(res, list) and len(res) > 0) or (isinstance(res, dict) and res.get("role")):
                return res
        if id_contains:
            res = probe.find(
                id_contains=id_contains,
                role=role,
                window_title=window_title,
                window_id=window_id,
                timeout=0.0 if has_text_fallback else timeout,
                find_all=find_all,
                check=False if has_text_fallback else check,
            )
            if (isinstance(res, list) and len(res) > 0) or (isinstance(res, dict) and res.get("role")):
                return res
        if has_text_fallback or (not ax_id and not id_contains):
            return probe.find(
                match=match,
                any_match=any_match,
                role=role,
                window_title=window_title,
                window_id=window_id,
                timeout=timeout,
                find_all=find_all,
                check=check,
            )
        return [] if find_all else {"found": False}

    @staticmethod
    def _ax_click(
        probe: AxProbe,
        *,
        ax_id: Optional[str] = None,
        id_contains: Optional[str] = None,
        match: Optional[str] = None,
        any_match: Optional[str] = None,
        role: Optional[str] = None,
        window_title: Optional[str] = None,
        window_id: Optional[str] = None,
        timeout: float = 0.0,
        allow_cgevent: bool = False,
        check: bool = True,
    ) -> dict[str, Any]:
        has_text_fallback = bool(match or any_match)
        if ax_id:
            res = probe.click(
                ax_id=ax_id,
                role=role,
                window_title=window_title,
                window_id=window_id,
                timeout=0.0 if (has_text_fallback or id_contains) else timeout,
                allow_cgevent=allow_cgevent,
                check=False if (has_text_fallback or id_contains) else check,
            )
            if res.get("clicked"):
                return res
        if id_contains:
            res = probe.click(
                id_contains=id_contains,
                role=role,
                window_title=window_title,
                window_id=window_id,
                timeout=0.0 if has_text_fallback else timeout,
                allow_cgevent=allow_cgevent,
                check=False if has_text_fallback else check,
            )
            if res.get("clicked"):
                return res
        if has_text_fallback or (not ax_id and not id_contains):
            return probe.click(
                match=match,
                any_match=any_match,
                role=role,
                window_title=window_title,
                window_id=window_id,
                timeout=timeout,
                allow_cgevent=allow_cgevent,
                check=check,
            )
        return {"clicked": False}

    @staticmethod
    def _ax_set_value(
        probe: AxProbe,
        value: str,
        *,
        ax_id: Optional[str] = None,
        id_contains: Optional[str] = None,
        match: Optional[str] = None,
        any_match: Optional[str] = None,
        role: Optional[str] = None,
        window_title: Optional[str] = None,
        window_id: Optional[str] = None,
        timeout: float = 0.0,
        submit: bool = False,
        check: bool = True,
    ) -> dict[str, Any]:
        has_text_fallback = bool(match or any_match)
        if ax_id:
            res = probe.set_value(
                value,
                ax_id=ax_id,
                role=role,
                window_title=window_title,
                window_id=window_id,
                timeout=0.0 if (has_text_fallback or id_contains) else timeout,
                submit=submit,
                check=False if (has_text_fallback or id_contains) else check,
            )
            if res.get("set"):
                return res
        if id_contains:
            res = probe.set_value(
                value,
                id_contains=id_contains,
                role=role,
                window_title=window_title,
                window_id=window_id,
                timeout=0.0 if has_text_fallback else timeout,
                submit=submit,
                check=False if has_text_fallback else check,
            )
            if res.get("set"):
                return res
        if has_text_fallback or (not ax_id and not id_contains):
            return probe.set_value(
                value,
                match=match,
                any_match=any_match,
                role=role,
                window_title=window_title,
                window_id=window_id,
                timeout=timeout,
                submit=submit,
                check=check,
            )
        return {"set": False}

    def _open_main_window(self, probe: AxProbe) -> dict[str, Any]:
        win = probe.wait_window(timeout=3.0, check=False)
        if not win.get("found"):
            probe.click_menubar(ax_id="tether.menubar.capsule", any_match="Tether|🔔|⚡|✅", check=True)
            self._ax_click(
                probe,
                ax_id="tether.popover.open_main_window",
                any_match="Open Main Window|Open Tether|Show Window|Main Window|打开主窗口|主窗口|显示主窗口",
                timeout=3.0,
                check=True,
            )
            win = probe.wait_window(timeout=8.0, check=True)
        self.assertTrue(win.get("found"), f"Expected Tether main window to open: {win}")
        return win

    def _ui_create_project(
        self,
        probe: AxProbe,
        ipc: IpcClient,
        name: str,
        pinned: bool = False,
        post_actions_url: Optional[str] = None,
    ) -> dict[str, Any]:
        self._open_main_window(probe)
        self._ax_click(
            probe,
            ax_id="tether.sidebar.new_project",
            any_match="New Project|Add Project|Create Project|新建项目|添加项目",
            timeout=3.0,
            check=True,
        )
        self._ax_set_value(
            probe,
            name,
            ax_id="tether.project_form.name",
            any_match="Project Name|Name|项目名称|名称",
            role="AXTextField",
            timeout=3.0,
            check=True,
        )
        if pinned:
            self._ax_click(
                probe,
                ax_id="tether.project_form.pinned",
                any_match="Pin to top of sidebar|置顶到侧边栏|Pin|Pinned|置顶",
                role="AXCheckBox",
                timeout=2.0,
                check=True,
            )
        if post_actions_url:
            self._ax_set_value(
                probe,
                post_actions_url,
                ax_id="tether.project_form.post_actions",
                any_match="Post Action URL|后续操作链接",
                role="AXTextField",
                timeout=2.0,
                check=True,
            )
        self._ax_click(
            probe,
            ax_id="tether.project_form.save",
            any_match="Save Project|保存项目|Save|Create|Done|保存|创建",
            role="AXButton",
            timeout=3.0,
            check=True,
        )
        return self._poll_until(
            lambda: self._find_project(ipc.get_snapshot(), name),
            desc=f"project '{name}' in snapshot",
        )

    def _ui_add_workspace_target(
        self,
        probe: AxProbe,
        ipc: IpcClient,
        project_name: str,
        agent_type: str,
        environment_mode: str,
        workspace_path: str,
        ssh_host: Optional[str] = None,
    ) -> dict[str, Any]:
        self._open_main_window(probe)
        self._ax_click(
            probe,
            ax_id="tether.sidebar.settings",
            any_match="Settings|设置",
            timeout=3.0,
            check=True,
        )
        self._ax_click(
            probe,
            ax_id="tether.settings.add_target",
            any_match="Add Target|New Target|添加目标",
            timeout=3.0,
            check=True,
        )
        probe.click(any_match=project_name, role="AXButton", timeout=3.0, check=True)
        agent_match = "AGY|Antigravity" if agent_type == "antigravity" else "Codex"
        self._ax_click(
            probe,
            any_match=agent_match,
            role="AXRadioButton",
            timeout=2.0,
            check=True,
        )
        mode_match = "SSH|远程" if environment_mode == "client_ssh" else "Local|本地"
        self._ax_click(
            probe,
            any_match=mode_match,
            role="AXRadioButton",
            timeout=2.0,
            check=True,
        )
        if ssh_host:
            self._ax_set_value(
                probe,
                ssh_host,
                ax_id="tether.target_form.ssh_host",
                any_match="SSH Host|SSH 主机",
                role="AXTextField",
                timeout=3.0,
                check=True,
            )
        self._ax_set_value(
            probe,
            workspace_path,
            ax_id="tether.target_form.path",
            any_match="Workspace Path|工作区路径",
            role="AXTextField",
            timeout=3.0,
            check=True,
        )
        self._ax_click(
            probe,
            ax_id="tether.target_form.save",
            any_match="Save Target|保存目标",
            role="AXButton",
            timeout=3.0,
            check=True,
        )

        def _has_target() -> Optional[dict[str, Any]]:
            snap = ipc.get_snapshot()
            proj = self._find_project(snap, project_name)
            if not proj:
                return None
            targets = [
                t
                for t in snap.get("targets", [])
                if t.get("project_id") == proj["id"]
            ]
            for tgt in targets:
                if (
                    tgt.get("workspace_path") == workspace_path
                    and tgt.get("agent_type") == agent_type
                    and tgt.get("environment_mode") == environment_mode
                ):
                    return tgt
            return None

        return self._poll_until(_has_target, desc=f"target {agent_type}:{environment_mode}:{workspace_path}")

    def _ui_create_todo(
        self,
        probe: AxProbe,
        ipc: IpcClient,
        title: str,
        project_name: Optional[str] = None,
        priority: Optional[str] = None,
        description: Optional[str] = None,
        tags: Optional[list[str]] = None,
        due_date: Optional[str] = None,
        checklist: Optional[list[str]] = None,
        post_actions_url: Optional[str] = None,
    ) -> dict[str, Any]:
        self._open_main_window(probe)
        if project_name:
            probe.click(any_match=project_name, timeout=3.0, check=True)
        else:
            self._ax_click(
                probe,
                ax_id="tether.sidebar.inbox",
                any_match="Inbox|收件箱",
                timeout=3.0,
                check=True,
            )

        self._ax_click(
            probe,
            ax_id="tether.tasks.new_todo",
            any_match="New TODO|New Task|Add TODO|新建任务|新建待办",
            timeout=3.0,
            check=True,
        )
        self._ax_set_value(
            probe,
            title,
            ax_id="tether.task_form.title",
            any_match="Title|What needs to be done|标题|需要完成什么任务",
            role="AXTextField",
            timeout=3.0,
            check=True,
        )
        if description is not None:
            self._ax_set_value(
                probe,
                description,
                ax_id="tether.task_form.description",
                any_match="Description|描述",
                role="AXTextArea",
                timeout=2.0,
                check=True,
            )
        if priority is not None:
            self._ax_click(
                probe,
                ax_id=f"tether.task_form.priority.{priority.lower()}",
                any_match=f"{priority.upper()}|{priority.lower()}",
                role="AXRadioButton",
                timeout=2.0,
                check=True,
            )
        if tags:
            self._ax_set_value(
                probe,
                ", ".join(tags),
                ax_id="tether.task_form.tags",
                any_match="Tags|Add tag|标签|添加标签",
                role="AXTextField",
                timeout=2.0,
                check=True,
            )
        if post_actions_url:
            self._ax_set_value(
                probe,
                post_actions_url,
                ax_id="tether.task_form.post_actions",
                any_match="Follow-Up URLs|后续操作链接",
                role="AXTextField",
                timeout=2.0,
                check=True,
            )
        self._ax_click(
            probe,
            ax_id="tether.task_form.save",
            any_match="Create TODO|创建待办",
            role="AXButton",
            timeout=3.0,
            check=True,
        )
        created = self._poll_until(
            lambda: self._find_task(ipc.get_snapshot(), title),
            desc=f"task '{title}' in snapshot",
        )

        if due_date or checklist:
            self._ui_select_task(probe, title)
            if due_date:
                self._ax_click(
                    probe,
                    ax_id="tether.detail.due_date_toggle",
                    any_match="Due Date|设置截止日期",
                    role="AXCheckBox",
                    timeout=3.0,
                    check=True,
                )
                self._poll_until(
                    lambda: (
                        t
                        if (t := self._find_task(ipc.get_snapshot(), created["id"])) and t.get("due_at") is not None
                        else None
                    ),
                    desc=f"due_at enabled on '{title}'",
                )
            if checklist:
                for item_text in checklist:
                    self._ax_set_value(
                        probe,
                        item_text,
                        ax_id="tether.detail.checklist_input",
                        any_match="New checklist item|新增检查项",
                        role="AXTextField",
                        timeout=2.5,
                        check=True,
                    )
                    self._ax_click(
                        probe,
                        ax_id="tether.detail.add_checklist_item",
                        any_match="Add Item|添加条目",
                        role="AXButton",
                        timeout=2.5,
                        check=True,
                    )
                    self._poll_until(
                        lambda expected=item_text: (
                            t
                            if (t := self._find_task(ipc.get_snapshot(), created["id"]))
                            and any(c.get("text") == expected for c in t.get("checklist", []))
                            else None
                        ),
                        desc=f"checklist item '{item_text}' on '{title}'",
                    )
            refreshed = self._find_task(ipc.get_snapshot(), created["id"])
            if refreshed is not None:
                return refreshed
        return created

    def _ui_select_task(self, probe: AxProbe, title: str) -> None:
        self._open_main_window(probe)
        clicked = probe.click(any_match=title, timeout=1.5, check=False)
        if not clicked.get("clicked"):
            self._ax_click(
                probe,
                ax_id="tether.sidebar.all_tasks",
                any_match="All Active|All|All Tasks|Inbox|全部进行中|全部|收件箱",
                timeout=2.5,
                check=True,
            )
            probe.click(any_match=title, timeout=4.0, check=True)

    def _ui_dispatch_session(
        self,
        probe: AxProbe,
        ipc: IpcClient,
        task_title: str,
        target_match: Optional[str] = None,
    ) -> dict[str, Any]:
        self._ui_select_task(probe, task_title)
        before_ids = {
            s.get("id") or s.get("external_session_id")
            for s in ipc.get_snapshot().get("sessions", [])
        }
        if target_match:
            probe.click(any_match=target_match, role="AXButton", timeout=3.0, check=True)
        self._ax_click(
            probe,
            ax_id="tether.detail.dispatch_session",
            any_match="+ New Session|New Session|Dispatch|新建会话|派发",
            role="AXButton",
            timeout=3.0,
            check=True,
        )

        def _new_sess() -> Optional[dict[str, Any]]:
            snap = ipc.get_snapshot()
            task = self._find_task(snap, task_title)
            if not task:
                return None
            for sess in self._task_sessions(snap, task["id"]):
                sid = sess.get("id") or sess.get("external_session_id")
                if sid not in before_ids:
                    return sess
            return None

        return self._poll_until(_new_sess, desc=f"dispatched session on '{task_title}'")


class TestCrossFeaturePairs(_Tier3Base):
    """Tier 3: 26 pairwise combinatorial E2E tests across all 24 Tether features (F1-F24)."""

    # 1. F1 x F19
    def test_p01_bundle_codesign_symlinks_and_uds_daemon(self) -> None:
        with IsolatedTetherEnv() as env:
            bins = env.require_binaries(need_app=True, need_cli=True)
            assert bins.app_bundle is not None and bins.cli_path is not None

            cs = subprocess.run(
                ["codesign", "--verify", "--deep", "--strict", str(bins.app_bundle)],
                capture_output=True,
                text=True,
                timeout=30,
                check=False,
            )
            self.assertEqual(cs.returncode, 0, f"codesign verification failed:\n{cs.stderr}")

            self.assertIsNotNone(bins.ctl_path, "Missing tether-ctl companion alias")
            self.assertIsNotNone(bins.mcp_path, "Missing tether-mcp companion alias")
            self.assertLess(len(str(env.socket_path).encode("utf-8")), 96)

            env.start_app(wait_for_ipc=True)
            ipc = env.ipc_client()
            ping = ipc.ping()
            self.assertIn("version", ping)
            self.assertEqual(ping.get("pid"), env.app_process.pid if env.app_process else None)

            snap = ipc.get_snapshot()
            for key in ("counts", "projects", "targets", "tasks", "sessions", "wild_sessions", "rules"):
                self.assertIn(key, snap)

            status_res = env.run_cli(["status"])
            self.assertEqual(status_res.returncode, 0, status_res.stderr)
            self.assertTrue(status_res.stdout.strip())

            rc = env.stop_app()
            self.assertIsNotNone(rc)
            self.assertFalse(env.socket_path.exists())

    # 2. F2 x F3
    def test_p02_project_inbox_pinning_persists_across_restart(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app(wait_for_ipc=True)
            ipc = env.ipc_client()
            probe = env.ax_probe()
            self._require_ax_trusted(probe)

            pinned_proj = self._ui_create_project(
                probe,
                ipc,
                "Core Platform",
                pinned=True,
                post_actions_url="https://example.com/docs/core",
            )
            unpinned_proj = self._ui_create_project(probe, ipc, "Side Quest", pinned=False)
            inbox_task = self._ui_create_todo(probe, ipc, "Inbox Triage", project_name=None)

            self.assertTrue(pinned_proj.get("pinned"))
            self.assertFalse(unpinned_proj.get("pinned"))
            self.assertIsNone(inbox_task.get("project_id"))

            env.restart_app(wait_for_ipc=True)
            snap_after = ipc.get_snapshot()

            proj_core = self._find_project(snap_after, "Core Platform")
            proj_side = self._find_project(snap_after, "Side Quest")
            task_inbox = self._find_task(snap_after, "Inbox Triage")
            self.assertIsNotNone(proj_core)
            self.assertIsNotNone(proj_side)
            self.assertIsNotNone(task_inbox)
            assert proj_core is not None and proj_side is not None and task_inbox is not None
            self.assertTrue(proj_core.get("pinned"))
            self.assertFalse(proj_side.get("pinned"))
            self.assertIn("https://example.com/docs/core", json.dumps(proj_core.get("post_actions", {})))
            self.assertIsNone(task_inbox.get("project_id"))

    # 3. F3 x F4
    def test_p03_project_multi_workspace_targets_local_and_ssh(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            ws_agy = env.root_dir / "ws_agy"
            ws_codex = env.root_dir / "ws_codex"
            ws_agy.mkdir(parents=True, exist_ok=True)
            ws_codex.mkdir(parents=True, exist_ok=True)

            env.start_app(wait_for_ipc=True)
            ipc = env.ipc_client()
            probe = env.ax_probe()
            self._require_ax_trusted(probe)

            self._ui_create_project(probe, ipc, "Polyglot Repo", pinned=True)
            self._ui_add_workspace_target(probe, ipc, "Polyglot Repo", "antigravity", "local", str(ws_agy))
            self._ui_add_workspace_target(probe, ipc, "Polyglot Repo", "codex", "local", str(ws_codex))
            self._ui_add_workspace_target(
                probe, ipc, "Polyglot Repo", "codex", "client_ssh", "/srv/work/polyglot", ssh_host="devbox-prod"
            )

            env.restart_app(wait_for_ipc=True)
            probe = env.ax_probe()
            snap = ipc.get_snapshot()
            proj = self._find_project(snap, "Polyglot Repo")
            self.assertIsNotNone(proj)
            assert proj is not None
            proj_id = proj["id"]
            targets = [t for t in snap.get("targets", []) if t.get("project_id") == proj_id]
            self.assertEqual(len(targets), 3)
            modes = {(t.get("agent_type"), t.get("environment_mode"), t.get("ssh_host")) for t in targets}
            self.assertIn(("antigravity", "local", None), modes)
            self.assertIn(("codex", "local", None), modes)
            self.assertIn(("codex", "client_ssh", "devbox-prod"), modes)

            self._open_main_window(probe)
            probe.click(any_match="Polyglot Repo", timeout=3.0, check=True)
            self._ax_click(
                probe,
                ax_id="tether.project.delete",
                any_match="Delete Project|Remove Project|Delete|删除项目|移除项目",
                timeout=2.5,
                check=True,
            )
            self._ax_click(
                probe,
                ax_id="tether.confirm.delete",
                any_match="Delete|Confirm|确认|删除",
                timeout=2.0,
                check=False,
            )

            def _deleted_and_cascaded() -> bool:
                cur_snap = ipc.get_snapshot()
                if self._find_project(cur_snap, "Polyglot Repo") is not None:
                    return False
                remaining = [t for t in cur_snap.get("targets", []) if t.get("project_id") == proj_id]
                return len(remaining) == 0

            self._poll_until(
                _deleted_and_cascaded,
                desc="Polyglot Repo deleted and targets cascaded",
            )

    # 4. F4 x F6 x F16 x F17
    def test_p04_dispatch_from_todo_to_local_and_ssh_targets(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            ws_agy = env.root_dir / "ws_agy_dispatch"
            ws_codex = env.root_dir / "ws_codex_dispatch"
            ws_agy.mkdir(parents=True, exist_ok=True)
            ws_codex.mkdir(parents=True, exist_ok=True)

            codex = MockCodexEnv(env.home_dir, bin_dir=env.bin_dir).init_all(
                include_third_party_hooks=False, install_mock_cli=True
            )
            codex.install_mock_codex_cli(emit_thread_id="codex-local-dispatched-1")
            codex.add_remote_project(
                project_id="rp-1",
                host_id="ssh-box",
                remote_path="/srv/app",
                label="Remote App",
                hostname="ssh-box.internal",
            )

            with MockAntigravityServer(env.home_dir) as agy:
                agy.add_project("agy-p1", "Agy Local", [ws_agy.as_uri()])
                agy.add_environment("env-local", [ws_agy.as_uri()])

                env.start_app(wait_for_ipc=True)
                ipc = env.ipc_client()
                probe = env.ax_probe()
                self._require_ax_trusted(probe)

                self._ui_create_project(probe, ipc, "Dual Dispatch Proj", pinned=True)
                self._ui_add_workspace_target(probe, ipc, "Dual Dispatch Proj", "antigravity", "local", str(ws_agy))
                self._ui_add_workspace_target(probe, ipc, "Dual Dispatch Proj", "codex", "local", str(ws_codex))
                self._ui_add_workspace_target(
                    probe, ipc, "Dual Dispatch Proj", "codex", "client_ssh", "/srv/app", ssh_host="ssh-box"
                )
                task = self._ui_create_todo(probe, ipc, "Deploy Pipeline", project_name="Dual Dispatch Proj")

                self._ui_dispatch_session(probe, ipc, "Deploy Pipeline", target_match="ws_agy_dispatch")
                self._ui_dispatch_session(probe, ipc, "Deploy Pipeline", target_match="ws_codex_dispatch")
                self._ui_dispatch_session(probe, ipc, "Deploy Pipeline", target_match="ssh-box")

                start_reqs = agy.get_requests("StartCascade")
                self.assertGreaterEqual(len(start_reqs), 1)
                self.assertGreaterEqual(len(agy.get_sent_messages()), 1)

                codex_invocations = codex.get_cli_invocations()
                self.assertGreaterEqual(len(codex_invocations), 1)

                snap = ipc.get_snapshot()
                bound = self._task_sessions(snap, task["id"])
                self.assertEqual(len(bound), 3)
                agents = {s.get("agent_type") for s in bound}
                self.assertEqual(agents, {"antigravity", "codex"})
                ssh_sessions = [
                    s
                    for s in bound
                    if s.get("agent_type") == "codex" and s.get("environment_mode") == "client_ssh"
                ]
                self.assertEqual(len(ssh_sessions), 1)
                self.assertEqual(ssh_sessions[0].get("ssh_host"), "ssh-box")
                self.assertEqual(ssh_sessions[0].get("state"), "queued")

    # 5. F5 x F6
    def test_p05_rich_todo_fields_preserved_through_dispatch(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            ws = env.root_dir / "ws_rich"
            ws.mkdir(parents=True, exist_ok=True)
            codex = MockCodexEnv(env.home_dir, bin_dir=env.bin_dir).init_all(install_mock_cli=True)
            codex.install_mock_codex_cli(emit_thread_id="codex-rich-1")

            env.start_app(wait_for_ipc=True)
            ipc = env.ipc_client()
            probe = env.ax_probe()
            self._require_ax_trusted(probe)

            self._ui_create_project(probe, ipc, "Security Ops")
            self._ui_add_workspace_target(probe, ipc, "Security Ops", "codex", "local", str(ws))
            task = self._ui_create_todo(
                probe,
                ipc,
                "Refactor Auth Middleware",
                project_name="Security Ops",
                priority="p0",
                description="## Steps\n- Rotate keys\n- Audit tokens",
                tags=["security", "auth"],
                due_date="2026-12-31",
                checklist=["Unit tests", "Rollout"],
                post_actions_url="https://github.com/org/repo/issues/10",
            )
            self._ui_dispatch_session(probe, ipc, "Refactor Auth Middleware", target_match="Codex")

            env.restart_app(wait_for_ipc=True)
            probe = env.ax_probe()
            snap = ipc.get_snapshot()
            persisted = self._find_task(snap, task["id"])
            self.assertIsNotNone(persisted)
            assert persisted is not None
            self.assertEqual(persisted.get("priority"), "p0")
            self.assertIn("Rotate keys", persisted.get("description", ""))
            self.assertEqual(set(persisted.get("tags", [])), {"security", "auth"})
            self.assertIsNotNone(persisted.get("due_at"))
            self.assertTrue(persisted.get("checklist"))
            self.assertIn("https://github.com/org/repo/issues/10", json.dumps(persisted.get("post_actions", {})))
            self.assertEqual(len(self._task_sessions(snap, persisted["id"])), 1)

    # 6. F5 x F11 x F12
    def test_p06_archived_todo_ignores_incoming_session_updates(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            ws = env.root_dir / "ws_arch"
            ws.mkdir(parents=True, exist_ok=True)
            env.start_app(wait_for_ipc=True)
            ipc = env.ipc_client()
            probe = env.ax_probe()
            self._require_ax_trusted(probe)

            task = self._ui_create_todo(probe, ipc, "Legacy Migration")
            ipc.mcp_bind_session(
                task_id_or_title=task["id"],
                external_session_id="sess-arch-1",
                agent_type="codex",
                workspace_path=str(ws),
            )
            ipc.mcp_report_status("sess-arch-1", "codex", "running")
            self.assertEqual(self._find_task(ipc.get_snapshot(), task["id"]).get("status"), "in_progress")

            self._ui_select_task(probe, "Legacy Migration")
            self._ax_click(probe, ax_id="tether.detail.archive", any_match="Archive|归档", timeout=3.0, check=True)
            archived_task = self._poll_until(
                lambda: (
                    t
                    if (t := self._find_task(self._get_snapshot(ipc, include_archived=True), task["id"]))
                    and t.get("status") == "archived"
                    else None
                ),
                desc="task archived",
            )
            self.assertEqual(archived_task["status"], "archived")
            self.assertIsNone(self._find_task(self._get_snapshot(ipc, include_archived=False), task["id"]))

            ipc.ingest_hook_event("codex", "PermissionRequest", "sess-arch-1", str(ws), hint="Approve?")
            arch_after_perm = self._find_task(self._get_snapshot(ipc, include_archived=True), task["id"])
            self.assertIsNotNone(arch_after_perm)
            assert arch_after_perm is not None
            self.assertEqual(arch_after_perm.get("status"), "archived")

            ipc.ingest_hook_event("codex", "Stop", "sess-arch-1", str(ws), last_assistant_message="Finished")
            arch_after_stop = self._find_task(self._get_snapshot(ipc, include_archived=True), task["id"])
            self.assertIsNotNone(arch_after_stop)
            assert arch_after_stop is not None
            self.assertEqual(arch_after_stop.get("status"), "archived")

            unarch = self._ax_click(
                probe,
                ax_id="tether.detail.reopen",
                any_match="Reopen|Unarchive|重新打开|取消归档",
                timeout=2.0,
                check=False,
            )
            if not unarch.get("clicked"):
                self._ax_click(probe, ax_id="tether.sidebar.archived", any_match="Archived|已归档", timeout=3.0, check=True)
                probe.click(any_match="Legacy Migration", timeout=3.0, check=True)
                self._ax_click(
                    probe,
                    ax_id="tether.detail.reopen",
                    any_match="Reopen|Unarchive|重新打开|取消归档",
                    timeout=3.0,
                    check=True,
                )
            reopened = self._poll_until(
                lambda: (
                    t
                    if (t := self._find_task(self._get_snapshot(ipc, include_archived=False), task["id"]))
                    and t.get("status") == "in_review"
                    else None
                ),
                desc="task recomputed to in_review on unarchive",
            )
            self.assertEqual(reopened["status"], "in_review")

    # 7. F6 x F10 x F11
    def test_p07_parallel_dispatch_rename_and_ignore_recompute(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            ws = env.root_dir / "ws_parallel"
            ws.mkdir(parents=True, exist_ok=True)
            env.start_app(wait_for_ipc=True)
            ipc = env.ipc_client()
            probe = env.ax_probe()
            self._require_ax_trusted(probe)

            task = self._ui_create_todo(probe, ipc, "Fullstack Feature")
            ipc.mcp_bind_session(task["id"], "p07-codex", "codex", workspace_path=str(ws), label="initial-1")
            ipc.mcp_bind_session(task["id"], "p07-agy", "antigravity", workspace_path=str(ws), label="initial-2")

            self._ui_select_task(probe, "Fullstack Feature")
            for ext_id, new_label in (
                ("p07-codex", "backend"),
                ("p07-agy", "qa"),
            ):
                self._ax_click(
                    probe,
                    ax_id=f"tether.session.{ext_id}.rename",
                    any_match="Rename|重命名",
                    timeout=2.5,
                    check=True,
                )
                self._ax_set_value(
                    probe,
                    new_label,
                    ax_id=f"tether.session.{ext_id}.label",
                    role="AXTextField",
                    timeout=2.5,
                    check=True,
                )
                self._ax_click(
                    probe,
                    ax_id=f"tether.session.{ext_id}.save",
                    any_match="Save|保存",
                    role="AXButton",
                    timeout=2.5,
                    check=True,
                )

            def _labels_renamed() -> Optional[dict[str, Any]]:
                cur = ipc.get_snapshot()
                s1 = self._find_session(cur, "p07-codex")
                s2 = self._find_session(cur, "p07-agy")
                if s1 and s2 and s1.get("label") == "backend" and s2.get("label") == "qa":
                    return cur
                return None

            self._poll_until(_labels_renamed, desc="both session labels renamed to 'backend' and 'qa'")

            ipc.mcp_report_status("p07-codex", "codex", "waiting_input", hint="Needs approval")
            ipc.mcp_report_status("p07-agy", "antigravity", "running")
            snap = ipc.get_snapshot()
            self.assertEqual(self._find_task(snap, task["id"]).get("status"), "attention")

            self._ax_click(
                probe,
                ax_id="tether.session.p07-codex.ignore",
                any_match="Ignore|忽略",
                timeout=3.0,
                check=True,
            )
            recomputed = self._poll_until(
                lambda: (
                    t
                    if (t := self._find_task(ipc.get_snapshot(), task["id"])) and t.get("status") == "in_progress"
                    else None
                ),
                desc="Attention -> In Progress after ignore toggle",
            )
            self.assertEqual(recomputed["status"], "in_progress")
            codex_after = self._find_session(ipc.get_snapshot(), "p07-codex")
            self.assertIsNotNone(codex_after)
            assert codex_after is not None
            self.assertTrue(codex_after.get("ignored"))

    # 8. F7 x F8 x F17
    def test_p08_wild_codex_discovery_and_ui_bind_to_todo(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            ws = env.root_dir / "ws_wild_codex"
            ws.mkdir(parents=True, exist_ok=True)
            codex = MockCodexEnv(env.home_dir, bin_dir=env.bin_dir).init_all(include_third_party_hooks=False)
            codex.add_local_project("cp-1", "DB Project", [str(ws)])
            codex.add_thread("codex-wild-1", cwd=str(ws), title="Fix SQLite lock", project_id="cp-1")

            env.start_app(wait_for_ipc=True)
            ipc = env.ipc_client()
            probe = env.ax_probe()
            self._require_ax_trusted(probe)

            task = self._ui_create_todo(probe, ipc, "Database Hardening")
            self._poll_until(
                lambda: self._find_wild(ipc.get_snapshot(), "codex-wild-1"),
                desc="wild Codex session discovered",
            )

            self._open_main_window(probe)
            self._ax_click(
                probe,
                ax_id="tether.sidebar.wild_sessions",
                any_match="Wild Sessions|未绑定会话|发现会话",
                timeout=3.0,
                check=True,
            )
            probe.click(any_match="Fix SQLite lock|codex-wild-1", timeout=3.0, check=True)
            self._ax_click(
                probe,
                ax_id="tether.wild.bind_to_todo",
                any_match="Bind to TODO|Attach|Bind|绑定到待办|绑定",
                timeout=3.0,
                check=True,
            )
            probe.click(any_match="Database Hardening", timeout=3.0, check=True)
            self._ax_click(
                probe,
                ax_id="tether.bind.confirm",
                any_match="Bind Session|Confirm|Bind|确认绑定|确定|绑定",
                timeout=2.0,
                check=True,
            )

            self._poll_until(
                lambda: (
                    self._find_session(ipc.get_snapshot(), "codex-wild-1")
                    if self._find_wild(ipc.get_snapshot(), "codex-wild-1") is None
                    else None
                ),
                desc="codex-wild-1 bound and removed from wild_sessions",
            )
            snap = ipc.get_snapshot()
            self.assertEqual(len(self._task_sessions(snap, task["id"])), 1)

    # 9. F7 x F8 x F16
    def test_p09_wild_antigravity_discovery_and_convert_to_todo(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            ws = env.root_dir / "ws_wild_agy"
            ws.mkdir(parents=True, exist_ok=True)
            with MockAntigravityServer(env.home_dir) as agy:
                agy.add_project("ap-1", "API Repo", [ws.as_uri()])
                agy.add_trajectory(
                    conversation_id="agy-wild-wait",
                    title="Review API Schema",
                    status="CASCADE_RUN_STATUS_WAITING_FOR_USER",
                    workspace_uris=[ws.as_uri()],
                    project_id="ap-1",
                )

                env.start_app(wait_for_ipc=True)
                ipc = env.ipc_client()
                probe = env.ax_probe()
                self._require_ax_trusted(probe)

                self._poll_until(
                    lambda: self._find_wild(ipc.get_snapshot(), "agy-wild-wait"),
                    desc="wild Antigravity session discovered",
                )
                self._open_main_window(probe)
                self._ax_click(
                    probe,
                    ax_id="tether.sidebar.wild_sessions",
                    any_match="Wild Sessions|未绑定会话|发现会话",
                    timeout=3.0,
                    check=True,
                )
                probe.click(any_match="Review API Schema|agy-wild-wait", timeout=3.0, check=True)
                self._ax_click(
                    probe,
                    ax_id="tether.wild.convert_to_todo",
                    any_match="Convert to TODO|Convert|转为待办|创建待办|转为任务",
                    timeout=3.0,
                    check=True,
                )
                self._ax_click(
                    probe,
                    ax_id="wild.convert_sheet.confirm",
                    any_match="Create TODO & Bind|创建待办并绑定",
                    role="AXButton",
                    timeout=3.0,
                    check=True,
                )

                bound = self._poll_until(
                    lambda: self._find_session(ipc.get_snapshot(), "agy-wild-wait"),
                    desc="agy-wild-wait converted into bound session",
                )
                snap = ipc.get_snapshot()
                self.assertIsNone(self._find_wild(snap, "agy-wild-wait"))
                parent = self._find_task(snap, bound.get("task_id") or bound.get("todo_id") or "")
                self.assertIsNotNone(parent)
                assert parent is not None
                self.assertEqual(parent.get("status"), "attention")

    # 10. F8 x F10 x F11
    def test_p10_convert_wild_then_unbind_drops_to_backlog(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            ws = env.root_dir / "ws_unbind"
            ws.mkdir(parents=True, exist_ok=True)
            with MockAntigravityServer(env.home_dir) as agy:
                agy.add_trajectory(
                    conversation_id="agy-wild-run",
                    title="Run Migrations",
                    status="CASCADE_RUN_STATUS_RUNNING",
                    workspace_uris=[ws.as_uri()],
                )

                env.start_app(wait_for_ipc=True)
                ipc = env.ipc_client()
                probe = env.ax_probe()
                self._require_ax_trusted(probe)

                self._poll_until(
                    lambda: self._find_wild(ipc.get_snapshot(), "agy-wild-run"),
                    desc="wild running session discovered",
                )
                self._open_main_window(probe)
                self._ax_click(
                    probe,
                    ax_id="tether.sidebar.wild_sessions",
                    any_match="Wild Sessions|未绑定会话|发现会话",
                    timeout=3.0,
                    check=True,
                )
                probe.click(any_match="Run Migrations|agy-wild-run", timeout=3.0, check=True)
                self._ax_click(
                    probe,
                    ax_id="tether.wild.convert_to_todo",
                    any_match="Convert to TODO|Convert|转为待办|创建待办|转为任务",
                    timeout=3.0,
                    check=True,
                )
                self._ax_click(
                    probe,
                    ax_id="wild.convert_sheet.confirm",
                    any_match="Create TODO & Bind|创建待办并绑定",
                    role="AXButton",
                    timeout=3.0,
                    check=True,
                )

                bound = self._poll_until(
                    lambda: self._find_session(ipc.get_snapshot(), "agy-wild-run"),
                    desc="agy-wild-run bound after convert",
                )
                task_id = bound.get("task_id") or bound.get("todo_id") or ""
                self.assertEqual(self._find_task(ipc.get_snapshot(), task_id).get("status"), "in_progress")

                self._ui_select_task(probe, "Run Migrations")
                self._ax_click(
                    probe,
                    ax_id="tether.session.agy-wild-run.unbind",
                    any_match="Unbind|Detach|解绑",
                    timeout=3.0,
                    check=True,
                )
                dropped = self._poll_until(
                    lambda: (
                        t
                        if (t := self._find_task(ipc.get_snapshot(), task_id)) and t.get("status") == "backlog"
                        else None
                    ),
                    desc="task dropped to backlog after unbind",
                )
                self.assertEqual(dropped["status"], "backlog")
                self.assertEqual(self._task_sessions(ipc.get_snapshot(), task_id), [])

    # 11. F9 x F18
    def test_p11_mcp_stdio_reverse_bind_and_list_todos(self) -> None:
        with IsolatedTetherEnv() as env:
            bins = env.require_binaries(need_app=True, need_cli=True)
            assert bins.cli_path is not None
            ws = env.root_dir / "ws_mcp"
            ws.mkdir(parents=True, exist_ok=True)

            env.start_app(wait_for_ipc=True)
            ipc = env.ipc_client()
            probe = env.ax_probe()
            self._require_ax_trusted(probe)

            self._ui_create_project(probe, ipc, "Auth")
            t1 = self._ui_create_todo(probe, ipc, "Implement OAuth", project_name="Auth")
            t2 = self._ui_create_todo(probe, ipc, "Write Runbook", project_name=None)

            with McpStdioClient(bins.cli_path, env=env.env(), use_argv0_alias=False) as mcp:
                init_res = mcp.initialize()
                self.assertIn("protocolVersion", init_res)
                mcp.send_initialized()
                tool_names = {t.get("name") for t in mcp.list_tools()}
                self.assertTrue({"tether_bind_session", "tether_report_status", "tether_list_todos"} <= tool_names)

                listed = mcp.call_tool("tether_list_todos", {}, check_error=True)
                text_blob = "\n".join(c.get("text", "") for c in listed.get("content", []))
                self.assertIn("Implement OAuth", text_blob)
                self.assertIn("Write Runbook", text_blob)

                mcp.call_tool(
                    "tether_bind_session",
                    {
                        "task_id_or_title": "Implement OAuth",
                        "external_session_id": "mcp-sess-1",
                        "agent_type": "codex",
                        "workspace_path": str(ws),
                    },
                    check_error=True,
                )

            with McpStdioClient(bins.cli_path, env=env.env(), use_argv0_alias=True) as mcp_alias:
                mcp_alias.initialize()
                mcp_alias.send_initialized()
                mcp_alias.call_tool(
                    "tether_bind_session",
                    {
                        "task_id_or_title": t2["id"],
                        "external_session_id": "mcp-sess-2",
                        "agent_type": "antigravity",
                        "workspace_path": str(ws),
                    },
                    check_error=True,
                )

            snap = ipc.get_snapshot()
            self.assertEqual(len(self._task_sessions(snap, t1["id"])), 1)
            self.assertEqual(len(self._task_sessions(snap, t2["id"])), 1)

    # 12. F9 x F11
    def test_p12_mcp_report_status_drives_two_layer_precedence(self) -> None:
        with IsolatedTetherEnv() as env:
            bins = env.require_binaries(need_app=True, need_cli=True)
            assert bins.cli_path is not None
            ws = env.root_dir / "ws_prec"
            ws.mkdir(parents=True, exist_ok=True)

            env.start_app(wait_for_ipc=True)
            ipc = env.ipc_client()
            probe = env.ax_probe()
            self._require_ax_trusted(probe)

            task = self._ui_create_todo(probe, ipc, "Precedence Test")
            with McpStdioClient(bins.cli_path, env=env.env()) as mcp:
                mcp.initialize()
                mcp.send_initialized()
                for sid in ("p12-s1", "p12-s2"):
                    mcp.call_tool(
                        "tether_bind_session",
                        {
                            "task_id_or_title": task["id"],
                            "external_session_id": sid,
                            "agent_type": "codex",
                            "workspace_path": str(ws),
                        },
                        check_error=True,
                    )

                steps = [
                    (("running", "running"), "in_progress"),
                    (("waiting_input", "running"), "attention"),
                    (("turn_done", "running"), "in_progress"),
                    (("failed", "turn_done"), "attention"),
                    (("turn_done", "turn_done"), "in_review"),
                ]
                for (st1, st2), expected_todo_status in steps:
                    mcp.call_tool(
                        "tether_report_status",
                        {"external_session_id": "p12-s1", "agent_type": "codex", "state": st1},
                        check_error=True,
                    )
                    mcp.call_tool(
                        "tether_report_status",
                        {"external_session_id": "p12-s2", "agent_type": "codex", "state": st2},
                        check_error=True,
                    )
                    cur = self._find_task(ipc.get_snapshot(), task["id"])
                    self.assertIsNotNone(cur)
                    assert cur is not None
                    self.assertEqual(cur.get("status"), expected_todo_status)

    # 13. F9 x F12 x F20
    def test_p13_done_rejected_via_mcp_ipc_accepted_via_human_ui(self) -> None:
        with IsolatedTetherEnv() as env:
            bins = env.require_binaries(need_app=True, need_cli=True)
            assert bins.cli_path is not None
            ws = env.root_dir / "ws_done"
            ws.mkdir(parents=True, exist_ok=True)

            env.start_app(wait_for_ipc=True)
            ipc = env.ipc_client()
            probe = env.ax_probe()
            self._require_ax_trusted(probe)

            task = self._ui_create_todo(probe, ipc, "Human Gate Task")
            ipc.mcp_bind_session(task["id"], "p13-s1", "codex", workspace_path=str(ws))
            ipc.mcp_report_status("p13-s1", "codex", "turn_done")
            self.assertEqual(self._find_task(ipc.get_snapshot(), task["id"]).get("status"), "in_review")

            ipc_err = ipc.mcp_report_status("p13-s1", "codex", "done", check=False)
            self.assertFalse(ipc_err.get("ok"))

            with McpStdioClient(bins.cli_path, env=env.env()) as mcp:
                mcp.initialize()
                mcp.send_initialized()
                mcp_err = mcp.call_tool(
                    "tether_report_status",
                    {"external_session_id": "p13-s1", "agent_type": "codex", "state": "done"},
                    check_error=False,
                )
                self.assertTrue(mcp_err.get("isError"))
            self.assertEqual(self._find_task(ipc.get_snapshot(), task["id"]).get("status"), "in_review")

            probe.click_menubar(ax_id="tether.menubar.capsule", any_match="Tether|🔔|⚡|✅", check=True)
            self._ax_click(
                probe,
                ax_id="tether.popover.mark_done",
                any_match="Mark Done|Done|完成|标记完成",
                timeout=3.0,
                check=True,
            )
            done_task = self._poll_until(
                lambda: (
                    t
                    if (t := self._find_task(ipc.get_snapshot(), task["id"])) and t.get("status") == "done"
                    else None
                ),
                desc="task marked done via Popover",
            )
            self.assertEqual(done_task["status"], "done")

            ipc.ingest_hook_event("codex", "PermissionRequest", "p13-s1", str(ws))
            ipc.ingest_hook_event("codex", "Stop", "p13-s1", str(ws))
            self.assertEqual(self._find_task(ipc.get_snapshot(), task["id"]).get("status"), "done")

    # 14. F10 x F12
    def test_p14_ignore_and_unbind_on_done_task_keep_done_sticky(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            ws = env.root_dir / "ws_sticky_done"
            ws.mkdir(parents=True, exist_ok=True)

            env.start_app(wait_for_ipc=True)
            ipc = env.ipc_client()
            probe = env.ax_probe()
            self._require_ax_trusted(probe)

            task = self._ui_create_todo(probe, ipc, "Completed Release")
            ipc.mcp_bind_session(task["id"], "p14-s1", "codex", workspace_path=str(ws))
            ipc.mcp_bind_session(task["id"], "p14-s2", "antigravity", workspace_path=str(ws))
            ipc.mcp_report_status("p14-s1", "codex", "turn_done")
            ipc.mcp_report_status("p14-s2", "antigravity", "turn_done")

            self._ui_select_task(probe, "Completed Release")
            self._ax_click(
                probe,
                ax_id="tether.detail.mark_done",
                any_match="Mark Done|Done|完成|标记完成",
                timeout=3.0,
                check=True,
            )
            self._poll_until(
                lambda: (
                    t
                    if (t := self._find_task(ipc.get_snapshot(), task["id"])) and t.get("status") == "done"
                    else None
                ),
                desc="Completed Release done",
            )

            self._ax_click(
                probe,
                ax_id="tether.session.p14-s1.ignore",
                any_match="Ignore|忽略",
                timeout=2.5,
                check=True,
            )
            self.assertEqual(self._find_task(ipc.get_snapshot(), task["id"]).get("status"), "done")

            for ext_id in ("p14-s1", "p14-s2"):
                self._ax_click(
                    probe,
                    ax_id=f"tether.session.{ext_id}.unbind",
                    any_match="Unbind|Detach|解绑",
                    timeout=2.5,
                    check=True,
                )
            self._poll_until(
                lambda: len(self._task_sessions(ipc.get_snapshot(), task["id"])) == 0,
                desc="both sessions unbound from done task",
            )
            self.assertEqual(self._find_task(ipc.get_snapshot(), task["id"]).get("status"), "done")

    # 15. F11 x F17 x F18
    def test_p15_codex_hook_cli_events_map_to_session_and_todo(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            ws = env.root_dir / "ws_hooks_map"
            ws.mkdir(parents=True, exist_ok=True)

            env.start_app(wait_for_ipc=True)
            ipc = env.ipc_client()
            probe = env.ax_probe()
            self._require_ax_trusted(probe)

            task = self._ui_create_todo(probe, ipc, "Codex Hook Flow")
            ipc.mcp_bind_session(task["id"], "codex-hook-1", "codex", workspace_path=str(ws))

            sequence = [
                ("SessionStart", {}, "in_progress", None),
                ("UserPromptSubmit", {"prompt": "Fix tests"}, "in_progress", None),
                ("PermissionRequest", {"tool_name": "Bash"}, "attention", None),
                ("PostToolUse", {"tool_name": "Bash"}, "in_progress", None),
                ("Stop", {"last_assistant_message": "All green"}, "in_review", "tether-ctl"),
            ]
            for ev, extra, expected_status, alias in sequence:
                payload = {"session_id": "codex-hook-1", "cwd": str(ws), "hook_event_name": ev, **extra}
                res = env.run_cli(
                    ["hook", "--agent", "codex"],
                    stdin_data=json.dumps(payload),
                    argv0_alias=alias,
                )
                self.assertEqual(res.returncode, 0, res.stderr)
                self.assertLess(res.elapsed_ms, 1000.0)
                cur = self._poll_until(
                    lambda exp=expected_status: (
                        t
                        if (t := self._find_task(ipc.get_snapshot(), task["id"])) and t.get("status") == exp
                        else None
                    ),
                    desc=f"task status '{expected_status}' after {ev}",
                )
                self.assertEqual(cur["status"], expected_status)

    # 16. F11 x F16
    def test_p16_antigravity_trajectory_polling_syncs_todo_state(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            ws = env.root_dir / "ws_agy_poll"
            ws.mkdir(parents=True, exist_ok=True)

            with MockAntigravityServer(env.home_dir) as agy:
                agy.write_stale_hub(dead_pid=999999, dead_port=1)
                agy.add_trajectory(
                    conversation_id="agy-poll-1",
                    title="Agy Poll Trajectory",
                    status="CASCADE_RUN_STATUS_RUNNING",
                    workspace_uris=[ws.as_uri()],
                )

                env.start_app(wait_for_ipc=True)
                ipc = env.ipc_client()
                probe = env.ax_probe()
                self._require_ax_trusted(probe)

                task = self._ui_create_todo(probe, ipc, "Agy Poll Sync")
                ipc.mcp_bind_session(task["id"], "agy-poll-1", "antigravity", workspace_path=str(ws))

                self._poll_until(
                    lambda: (
                        t
                        if (t := self._find_task(ipc.get_snapshot(), task["id"])) and t.get("status") == "in_progress"
                        else None
                    ),
                    desc="Agy RUNNING -> in_progress",
                )

                agy.set_trajectory_status("agy-poll-1", "CASCADE_RUN_STATUS_WAITING_FOR_USER")
                self._poll_until(
                    lambda: (
                        t
                        if (t := self._find_task(ipc.get_snapshot(), task["id"])) and t.get("status") == "attention"
                        else None
                    ),
                    timeout=10.0,
                    desc="Agy WAITING_FOR_USER -> attention",
                )

                agy.set_trajectory_status("agy-poll-1", "CASCADE_RUN_STATUS_IDLE")
                self._poll_until(
                    lambda: (
                        t
                        if (t := self._find_task(ipc.get_snapshot(), task["id"])) and t.get("status") == "in_review"
                        else None
                    ),
                    timeout=10.0,
                    desc="Agy IDLE -> in_review",
                )
                self.assertGreaterEqual(len(agy.get_requests("GetAllCascadeTrajectories")), 1)

    # 17. F13 x F14
    def test_p17_rule_layer_precedence_and_dual_url_extraction(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            ws = env.root_dir / "ws_rules"
            ws.mkdir(parents=True, exist_ok=True)

            with MockAntigravityServer(env.home_dir) as agy:
                agy.add_project("agy-r-p1", "RulesProj", [ws.as_uri()])
                agy.add_trajectory(
                    conversation_id="p17-agy",
                    title="Rule Precedence Trajectory",
                    status="CASCADE_RUN_STATUS_RUNNING",
                    workspace_uris=[ws.as_uri()],
                    project_id="agy-r-p1",
                )

                env.start_app(wait_for_ipc=True)
                ipc = env.ipc_client()
                probe = env.ax_probe()
                self._require_ax_trusted(probe)

                proj = self._ui_create_project(probe, ipc, "RulesProj")
                task = self._ui_create_todo(probe, ipc, "Rule Precedence Task", project_name="RulesProj")
                ipc.mcp_bind_session(task["id"], "p17-s1", "codex", workspace_path=str(ws))
                bind_agy = ipc.mcp_bind_session(task["id"], "p17-agy", "antigravity", workspace_path=str(ws))
                agy_sess_id = bind_agy.get("session", {}).get("id")
                self.assertTrue(agy_sess_id, f"Expected session id from mcp_bind_session: {bind_agy}")

                # Exercise Settings -> Rules UI without silent check=False skips
                self._open_main_window(probe)
                self._ax_click(
                    probe,
                    ax_id="tether.sidebar.settings",
                    any_match="Settings|Rules|设置|规则",
                    timeout=3.0,
                    check=True,
                )
                self._ax_click(
                    probe,
                    ax_id="tether.rules.add.global",
                    any_match="Add Rule|New Rule|Handoff Rules|Rules|添加规则|新建规则|交接规则",
                    timeout=3.0,
                    check=True,
                )
                self._ax_click(
                    probe,
                    any_match="on_turn_done|Turn Done|回合完成",
                    timeout=2.5,
                    check=True,
                )
                self._ax_click(
                    probe,
                    ax_id="tether.rules.save",
                    any_match="Save|Done|保存|完成",
                    timeout=2.0,
                    check=True,
                )

                # Configure all 4 layers (global < project < task < session) and verify persistence + override precedence
                r_global = ipc.call(
                    "upsert_handoff_rule",
                    {
                        "scope": "global",
                        "trigger_event": "on_turn_done",
                        "conditions": {"dnd_respect": False, "only_background": False},
                        "actions": [{"type": "notify", "mode": "banner", "sound": False}],
                        "enabled": True,
                    },
                    raise_on_error=True,
                )["result"]
                r_project = ipc.call(
                    "upsert_handoff_rule",
                    {
                        "scope": "project",
                        "scope_id": proj["id"],
                        "trigger_event": "on_turn_done",
                        "conditions": {"dnd_respect": False, "only_background": False},
                        "actions": [{"type": "focus_session"}],
                        "enabled": True,
                    },
                    raise_on_error=True,
                )["result"]
                r_task = ipc.call(
                    "upsert_handoff_rule",
                    {
                        "scope": "task",
                        "scope_id": task["id"],
                        "trigger_event": "on_turn_done",
                        "conditions": {"dnd_respect": False, "only_background": False},
                        "actions": [{"type": "focus_session"}],
                        "enabled": False,
                    },
                    raise_on_error=True,
                )["result"]
                r_session = ipc.call(
                    "upsert_handoff_rule",
                    {
                        "scope": "session",
                        "scope_id": agy_sess_id,
                        "trigger_event": "on_turn_done",
                        "conditions": {"dnd_respect": False, "only_background": False},
                        "actions": [{"type": "focus_session"}],
                        "enabled": True,
                    },
                    raise_on_error=True,
                )["result"]

                snap_rules = ipc.get_snapshot().get("rules", [])
                turn_done_scopes = {
                    (r.get("scope"), r.get("scope_id"))
                    for r in snap_rules
                    if isinstance(r, dict) and r.get("trigger_event") == "on_turn_done"
                }
                self.assertIn(("global", None), turn_done_scopes)
                self.assertIn(("project", proj["id"]), turn_done_scopes)
                self.assertIn(("task", task["id"]), turn_done_scopes)
                self.assertIn(("session", agy_sess_id), turn_done_scopes)

                # 1. Session enabled (focus_session) overrides disabled Task rule -> SmartFocusConversation fires
                ipc.mcp_report_status("p17-agy", "antigravity", "running")
                ipc.mcp_report_status("p17-agy", "antigravity", "turn_done")
                self._poll_until(
                    lambda: len(agy.get_requests("SmartFocusConversation")) >= 1,
                    desc="session-layer rule overrides disabled task rule and triggers focus_session",
                )
                count_after_session_win = len(agy.get_requests("SmartFocusConversation"))

                # 2. Disabled Session rule suppresses enabled Project & Global rules -> no new focus
                ipc.call(
                    "upsert_handoff_rule",
                    {
                        "id": r_session["id"],
                        "scope": "session",
                        "scope_id": agy_sess_id,
                        "trigger_event": "on_turn_done",
                        "conditions": {"dnd_respect": False, "only_background": False},
                        "actions": [{"type": "focus_session"}],
                        "enabled": False,
                    },
                    raise_on_error=True,
                )
                ipc.mcp_report_status("p17-agy", "antigravity", "running")
                ipc.mcp_report_status("p17-agy", "antigravity", "turn_done")
                time.sleep(0.35)
                self.assertEqual(len(agy.get_requests("SmartFocusConversation")), count_after_session_win)

                # 3. Delete Session rule -> disabled Task rule still suppresses enabled Project rule
                ipc.call("delete_handoff_rule", {"id": r_session["id"]}, raise_on_error=True)
                ipc.mcp_report_status("p17-agy", "antigravity", "running")
                ipc.mcp_report_status("p17-agy", "antigravity", "turn_done")
                time.sleep(0.35)
                self.assertEqual(len(agy.get_requests("SmartFocusConversation")), count_after_session_win)

                # 4. Delete Task rule -> Project rule (focus_session) overrides Global rule -> focus fires
                ipc.call("delete_handoff_rule", {"id": r_task["id"]}, raise_on_error=True)
                ipc.mcp_report_status("p17-agy", "antigravity", "running")
                ipc.mcp_report_status("p17-agy", "antigravity", "turn_done")
                self._poll_until(
                    lambda: len(agy.get_requests("SmartFocusConversation")) > count_after_session_win,
                    desc="project-layer rule overrides global rule after task rule deleted",
                )
                count_after_project_win = len(agy.get_requests("SmartFocusConversation"))

                # 5. Delete Project rule -> Global rule (notify only, no focus_session) wins
                ipc.call("delete_handoff_rule", {"id": r_project["id"]}, raise_on_error=True)
                ipc.mcp_report_status("p17-agy", "antigravity", "running")
                ipc.mcp_report_status("p17-agy", "antigravity", "turn_done")
                time.sleep(0.35)
                self.assertEqual(len(agy.get_requests("SmartFocusConversation")), count_after_project_win)
                self.assertTrue(r_global.get("id"))

                # Dual-track URL extraction check on p17-s1
                ipc.mcp_report_status(
                    "p17-s1",
                    "codex",
                    "turn_done",
                    urls=["https://github.com/org/repo/pull/77", "https://docs.example.com/docx/abc123"],
                )
                ipc.ingest_hook_event(
                    "codex",
                    "Stop",
                    "p17-s1",
                    str(ws),
                    last_assistant_message=(
                        "See (https://github.com/org/repo/pull/77). "
                        "Also https://ci.example.com/build/99, and dup https://ci.example.com/build/99!"
                    ),
                )

                snap = ipc.get_snapshot()
                sess = self._find_session(snap, "p17-s1")
                self.assertIsNotNone(sess)
                assert sess is not None
                extracted = sess.get("extracted_urls") or []
                self.assertEqual(
                    set(extracted),
                    {
                        "https://github.com/org/repo/pull/77",
                        "https://docs.example.com/docx/abc123",
                        "https://ci.example.com/build/99",
                    },
                )
                self.assertEqual(len(extracted), 3)

    # 18. F13 x F15
    def test_p18_on_all_sessions_done_triggers_handoff_and_log(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            ws = env.root_dir / "ws_all_done"
            ws.mkdir(parents=True, exist_ok=True)

            env.start_app(wait_for_ipc=True)
            ipc = env.ipc_client()
            probe = env.ax_probe()
            self._require_ax_trusted(probe)

            task = self._ui_create_todo(probe, ipc, "Multi-Agent Gate")
            self._ui_select_task(probe, "Multi-Agent Gate")
            self._ax_click(
                probe,
                ax_id="tether.detail.add_rule",
                any_match="Task Rule|Add Rule|Handoff Rule|Rules|任务规则|添加规则|交接规则|规则",
                timeout=2.5,
                check=True,
            )
            self._ax_click(
                probe,
                any_match="on_all_sessions_done|All Sessions Done|全部会话完成",
                timeout=2.5,
                check=True,
            )
            self._ax_click(
                probe,
                ax_id="tether.rules.save",
                any_match="Save|Add|Done|保存|添加|完成",
                timeout=2.5,
                check=True,
            )

            self._poll_until(
                lambda: any(
                    r.get("scope") == "task"
                    and r.get("scope_id") == task["id"]
                    and r.get("trigger_event") == "on_all_sessions_done"
                    for r in ipc.get_snapshot().get("rules", [])
                ),
                desc="task-scoped on_all_sessions_done rule persisted via UI",
            )

            ipc.mcp_bind_session(task["id"], "p18-s1", "codex", workspace_path=str(ws))
            ipc.mcp_bind_session(task["id"], "p18-s2", "antigravity", workspace_path=str(ws))
            ipc.mcp_report_status("p18-s1", "codex", "running")
            ipc.mcp_report_status("p18-s2", "antigravity", "running")

            res1 = ipc.mcp_report_status("p18-s1", "codex", "turn_done", urls=["https://example.com/part1"])
            self.assertEqual(self._find_task(ipc.get_snapshot(), task["id"]).get("status"), "in_progress")
            self.assertNotIn("on_all_sessions_done", res1.get("fired_triggers", []))

            with self._read_sqlite_ro(env.db_path) as conn:
                before_all_done = conn.execute(
                    "SELECT COUNT(*) FROM event_logs WHERE event_type LIKE '%all_sessions_done%' OR payload_json LIKE '%all_sessions_done%'"
                ).fetchone()[0]
            self.assertEqual(before_all_done, 0)

            res2 = ipc.mcp_report_status("p18-s2", "antigravity", "turn_done", urls=["https://example.com/part2"])
            self.assertEqual(self._find_task(ipc.get_snapshot(), task["id"]).get("status"), "in_review")
            self.assertIn("on_all_sessions_done", res2.get("fired_triggers", []))

            def _has_all_done_evidence() -> Optional[list[tuple[Any, ...]]]:
                with self._read_sqlite_ro(env.db_path) as conn:
                    all_done_rows = conn.execute(
                        "SELECT event_type, external_session_id, payload_json FROM event_logs "
                        "WHERE event_type LIKE '%all_sessions_done%' OR payload_json LIKE '%all_sessions_done%'"
                    ).fetchall()
                    if all_done_rows:
                        return all_done_rows
                    trigger_rows = conn.execute(
                        "SELECT event_type, external_session_id, payload_json FROM event_logs "
                        "WHERE external_session_id = 'p18-s2' AND event_type = 'turn_done' "
                        "AND processed_ok = 1 AND payload_json LIKE '%https://example.com/part2%'"
                    ).fetchall()
                    return trigger_rows if trigger_rows else None

            evidence_rows = self._poll_until(_has_all_done_evidence, desc="on_all_sessions_done / triggering turn_done event_log")
            self.assertGreater(len(evidence_rows), 0)

    # 19. F14 x F15
    def test_p19_explicit_urls_merged_with_task_and_project_post_actions(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            ws = env.root_dir / "ws_url_merge"
            ws.mkdir(parents=True, exist_ok=True)

            env.start_app(wait_for_ipc=True)
            ipc = env.ipc_client()
            probe = env.ax_probe()
            self._require_ax_trusted(probe)

            self._ui_create_project(probe, ipc, "URL Merge", post_actions_url="https://project.example.com/board")
            task = self._ui_create_todo(
                probe,
                ipc,
                "Merge Check",
                project_name="URL Merge",
                post_actions_url="https://task.example.com/spec",
            )
            ipc.mcp_bind_session(task["id"], "p19-s1", "codex", workspace_path=str(ws))
            ipc.mcp_report_status("p19-s1", "codex", "turn_done", urls=["https://github.com/org/repo/pull/101"])
            ipc.ingest_hook_event(
                "codex",
                "Stop",
                "p19-s1",
                str(ws),
                last_assistant_message="Preview: https://preview.example.com/app.",
            )

            self._ui_select_task(probe, "Merge Check")
            texts = " ".join(
                f"{e.get('title', '')} {e.get('value', '')} {e.get('description', '')}"
                for e in probe.dump_texts()
            )
            for expected_url in (
                "https://project.example.com/board",
                "https://task.example.com/spec",
                "https://github.com/org/repo/pull/101",
                "https://preview.example.com/app",
            ):
                self.assertIn(expected_url, texts)

    # 20. F15 x F16 x F17 x F20
    def test_p20_focus_session_routes_to_antigravity_and_codex(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            ws = env.root_dir / "ws_focus"
            ws.mkdir(parents=True, exist_ok=True)

            codex = MockCodexEnv(env.home_dir, bin_dir=env.bin_dir).init_all(include_third_party_hooks=False)
            codex.add_thread("codex-focus-1", cwd=str(ws), title="Codex Focus Thread")

            with MockAntigravityServer(env.home_dir) as agy:
                agy.add_trajectory("agy-focus-1", title="Agy Focus Trajectory", workspace_uris=[ws.as_uri()])
                env.start_app(wait_for_ipc=True)
                ipc = env.ipc_client()
                probe = env.ax_probe()
                self._require_ax_trusted(probe)

                task = self._ui_create_todo(probe, ipc, "Focus Routing")
                ipc.mcp_bind_session(task["id"], "agy-focus-1", "antigravity", workspace_path=str(ws))
                ipc.mcp_bind_session(task["id"], "codex-focus-1", "codex", workspace_path=str(ws))
                ipc.mcp_report_status("agy-focus-1", "antigravity", "waiting_input")

                probe.click_menubar(ax_id="tether.menubar.capsule", any_match="Tether|🔔|⚡|✅", check=True)
                self._ax_click(
                    probe,
                    ax_id="tether.popover.focus_session",
                    any_match="Focus Session|Focus|定位|跳转",
                    timeout=3.0,
                    check=True,
                )

                self._poll_until(
                    lambda: agy.get_requests("SmartFocusConversation") or None,
                    desc="SmartFocusConversation RPC recorded",
                )
                self._ui_select_task(probe, "Focus Routing")
                codex_focus_res = self._ax_click(
                    probe,
                    ax_id="tether.session.codex-focus-1.focus",
                    any_match="Focus Session|Focus|定位|跳转",
                    timeout=3.0,
                    check=True,
                )
                self.assertTrue(codex_focus_res.get("clicked"), f"Expected Codex Focus Session click to succeed: {codex_focus_res}")
                self.assertIn("version", ipc.ping())
                if env.app_process is not None:
                    self.assertIsNone(env.app_process.poll(), "Tether.app crashed after Codex Focus Session")

    # 21. F17 x F18
    def test_p21_codex_hook_installer_backup_merge_and_live_hook(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            ws = env.root_dir / "ws_installer"
            ws.mkdir(parents=True, exist_ok=True)
            codex = MockCodexEnv(env.home_dir, bin_dir=env.bin_dir).init_all(include_third_party_hooks=True)

            install1 = env.run_cli(["install-codex-hooks", "--hooks-path", str(codex.hooks_path)])
            self.assertEqual(install1.returncode, 0, install1.stderr)
            backups = codex.list_hook_backups()
            self.assertGreaterEqual(len(backups), 1)
            self.assertEqual(json.loads(backups[0].read_text(encoding="utf-8")), THIRD_PARTY_HOOKS_FIXTURE)

            merged = codex.read_hooks_json()
            managed_events = {"SessionStart", "UserPromptSubmit", "PermissionRequest", "PostToolUse", "Stop"}
            for ev in THIRD_PARTY_HOOKS_FIXTURE["hooks"]:
                self.assertIn(ev, merged["hooks"])
                serialized = json.dumps(merged["hooks"][ev])
                self.assertIn("thirdparty", serialized)
                if ev in managed_events:
                    self.assertIn("tether", serialized.lower())
                    self.assertIn("hook --agent codex", serialized.lower())
                else:
                    self.assertEqual(merged["hooks"][ev], THIRD_PARTY_HOOKS_FIXTURE["hooks"][ev])

            install2 = env.run_cli(["install-codex-hooks", "--hooks-path", str(codex.hooks_path)])
            self.assertEqual(install2.returncode, 0, install2.stderr)
            merged2 = codex.read_hooks_json()
            self.assertEqual(merged2["hooks"], merged["hooks"])

            env.start_app(wait_for_ipc=True)
            ipc = env.ipc_client()
            hook_res = env.run_cli(
                ["hook", "--agent", "codex"],
                stdin_data=json.dumps({"session_id": "inst-sess-1", "cwd": str(ws), "hook_event_name": "Stop"}),
            )
            self.assertEqual(hook_res.returncode, 0, hook_res.stderr)
            self.assertIsNotNone(ipc.ping().get("version"))

    # 22. F18 x F19
    def test_p22_concurrent_hooks_out_of_order_and_down_daemon(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            ws = env.root_dir / "ws_conc"
            ws.mkdir(parents=True, exist_ok=True)

            down_ok = env.run_cli(
                ["hook", "--agent", "codex"],
                stdin_data=json.dumps({"session_id": "down-1", "cwd": str(ws), "hook_event_name": "Stop"}),
            )
            self.assertEqual(down_ok.returncode, 0)
            self.assertLess(down_ok.elapsed_ms, 1000.0)

            down_bad = env.run_cli(["hook", "--agent", "codex"], stdin_data="{malformed-json")
            self.assertEqual(down_bad.returncode, 0)
            self.assertLess(down_bad.elapsed_ms, 1000.0)

            env.start_app(wait_for_ipc=True)
            ipc = env.ipc_client()
            probe = env.ax_probe()
            self._require_ax_trusted(probe)

            task = self._ui_create_todo(probe, ipc, "Concurrency Stress")
            ipc.mcp_bind_session(task["id"], "conc-s1", "codex", workspace_path=str(ws))
            ipc.ingest_hook_event(
                "codex",
                "Stop",
                "conc-s1",
                str(ws),
                event_ts="2026-11-27T12:00:00Z",
                last_assistant_message="Newer stop",
            )

            def _fire(idx: int) -> int:
                if idx % 2 == 0:
                    res = env.run_cli(
                        ["hook", "--agent", "codex"],
                        stdin_data=json.dumps(
                            {
                                "session_id": "conc-s1",
                                "cwd": str(ws),
                                "hook_event_name": "SessionStart",
                                "event_ts": "2026-11-27T11:00:00Z",
                            }
                        ),
                    )
                    return res.returncode
                resp = env.ipc_client().ingest_hook_event(
                    "codex",
                    "Stop",
                    "conc-s1",
                    str(ws),
                    event_ts="2026-11-27T12:00:00Z",
                )
                return 0 if resp is not None else 1

            with ThreadPoolExecutor(max_workers=8) as pool:
                codes = list(pool.map(_fire, range(20)))
            self.assertTrue(all(c == 0 for c in codes))
            self.assertIn("version", ipc.ping())
            self.assertEqual(self._find_task(ipc.get_snapshot(), task["id"]).get("status"), "in_review")

    # 23. F20 x F21
    def test_p23_menubar_capsule_counts_sync_with_main_window(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            ws = env.root_dir / "ws_counts"
            ws.mkdir(parents=True, exist_ok=True)

            env.start_app(wait_for_ipc=True)
            ipc = env.ipc_client()
            probe = env.ax_probe()
            self._require_ax_trusted(probe)

            t_att = self._ui_create_todo(probe, ipc, "Task Attention")
            t_run = self._ui_create_todo(probe, ipc, "Task Running")
            t_rev = self._ui_create_todo(probe, ipc, "Task Review")

            ipc.mcp_bind_session(t_att["id"], "c-att", "codex", workspace_path=str(ws))
            ipc.mcp_bind_session(t_run["id"], "c-run", "codex", workspace_path=str(ws))
            ipc.mcp_bind_session(t_rev["id"], "c-rev", "codex", workspace_path=str(ws))

            ipc.mcp_report_status("c-att", "codex", "waiting_input")
            ipc.mcp_report_status("c-run", "codex", "running")
            ipc.mcp_report_status("c-rev", "codex", "turn_done")

            counts = ipc.get_snapshot()["counts"]
            self.assertEqual(counts["attention"], 1)
            self.assertEqual(counts["running"], 1)
            self.assertEqual(counts["in_review"], 1)

            mb = probe.menubar_status()
            self.assertTrue(mb.get("found"))
            mb_text = " ".join(
                f"{item.get('title', '')} {item.get('text', '')} {item.get('value', '')}"
                for item in mb.get("items", [])
            )
            self.assertIn("1", mb_text)

            probe.click_menubar(ax_id="tether.menubar.capsule", any_match="Tether|🔔|⚡|✅", check=True)
            pop_texts = " ".join(
                (e.get("title") or "") + " " + (e.get("value") or "") + " " + (e.get("description") or "")
                for e in probe.dump_texts(include_menubar=True)
            )
            self.assertIn("Task Attention", pop_texts)
            win_texts = " ".join(
                (e.get("title") or "") + " " + (e.get("value") or "") + " " + (e.get("description") or "")
                for e in probe.dump_texts()
            )
            self.assertIn("Task Attention", win_texts)
            self.assertIn("Task Running", win_texts)
            self.assertIn("Task Review", win_texts)

    # 24. F21 x F22
    def test_p24_quick_add_create_and_dispatch_syncs_main_window(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            ws = env.root_dir / "ws_quick_add"
            ws.mkdir(parents=True, exist_ok=True)
            codex = MockCodexEnv(env.home_dir, bin_dir=env.bin_dir).init_all(install_mock_cli=True)
            codex.install_mock_codex_cli(emit_thread_id="quick-codex-1")

            env.start_app(wait_for_ipc=True)
            ipc = env.ipc_client()
            probe = env.ax_probe()
            self._require_ax_trusted(probe)

            self._ui_create_project(probe, ipc, "QuickProj")
            self._ui_add_workspace_target(probe, ipc, "QuickProj", "codex", "local", str(ws))

            probe.click_menubar(ax_id="tether.menubar.capsule", any_match="Tether|🔔|⚡|✅", check=True)
            self._ax_click(
                probe,
                ax_id="tether.popover.quick_add",
                any_match="Quick Add|快速录入|快速添加|快速新建|新建待办",
                timeout=3.0,
                check=True,
            )
            self._ax_set_value(
                probe,
                "Quick Dispatched Task",
                ax_id="tether.quick_add.title",
                any_match="Title|What needs|标题|任务",
                timeout=3.0,
                check=True,
            )
            probe.click(any_match="QuickProj", role="AXButton", timeout=2.5, check=True)
            self._ax_click(
                probe,
                ax_id="tether.quick_add.create_and_dispatch",
                any_match="Create & Dispatch|创建并派发",
                role="AXButton",
                timeout=3.0,
                check=True,
            )

            created = self._poll_until(
                lambda: self._find_task(ipc.get_snapshot(), "Quick Dispatched Task"),
                desc="Quick Dispatched Task created",
            )
            dispatched_sessions = self._poll_until(
                lambda: self._task_sessions(ipc.get_snapshot(), created["id"]) or None,
                desc="Quick Dispatched Task session dispatched",
            )
            self.assertGreaterEqual(len(dispatched_sessions), 1)
            win_texts = " ".join(
                (e.get("title") or "") + " " + (e.get("value") or "") + " " + (e.get("description") or "")
                for e in probe.dump_texts()
            )
            self.assertIn("Quick Dispatched Task", win_texts)

            env.restart_app(wait_for_ipc=True)
            self.assertIsNotNone(self._find_task(ipc.get_snapshot(), "Quick Dispatched Task"))

    # 25. F20 x F21 x F22 x F23
    def test_p25_bilingual_zh_en_and_light_dark_across_ui(self) -> None:
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app(wait_for_ipc=True)
            probe = env.ax_probe()
            self._require_ax_trusted(probe)

            self._open_main_window(probe)
            en_bounds = probe.check_bounds()
            self.assertTrue(en_bounds.get("ok"), f"en-US bounds clipped: {en_bounds}")
            self.assertEqual(en_bounds.get("clipped_count"), 0)

            self._ax_click(
                probe,
                ax_id="tether.sidebar.settings",
                any_match="Settings|设置",
                timeout=3.0,
                check=True,
            )
            self._ax_click(
                probe,
                ax_id="tether.settings.language.zh_hans",
                any_match="简体中文|中文|zh-CN",
                timeout=3.0,
                check=True,
            )

            zh_dump = self._poll_until(
                lambda: (
                    items
                    if (items := probe.dump_texts(include_menubar=True))
                    and any(re.search(r"[\u4e00-\u9fff]", f"{i.get('title', '')}{i.get('value', '')}") for i in items)
                    else None
                ),
                desc="Chinese UI strings rendered",
            )
            for item in zh_dump:
                for field in (item.get("title", ""), item.get("value", ""), item.get("description", "")):
                    if field:
                        self.assertIsNone(_RAW_KEY_PATTERN.search(field), f"Untranslated localization key: {field}")

            zh_bounds = probe.check_bounds()
            self.assertTrue(zh_bounds.get("ok"), f"zh-CN bounds clipped: {zh_bounds}")
            self.assertEqual(zh_bounds.get("clipped_count"), 0)

            probe.click_menubar(ax_id="tether.menubar.capsule", any_match="Tether|🔔|⚡|✅", check=True)
            pop_dump = probe.dump_texts(include_menubar=True)
            for item in pop_dump:
                for field in (item.get("title", ""), item.get("value", ""), item.get("description", "")):
                    if field:
                        self.assertIsNone(_RAW_KEY_PATTERN.search(field), f"Untranslated popover key: {field}")

            self._ax_click(
                probe,
                ax_id="tether.popover.quick_add",
                any_match="Quick Add|快速录入|快速添加|快速新建|新建待办",
                timeout=3.0,
                check=True,
            )
            qa_field = self._ax_find(
                probe,
                ax_id="tether.quick_add.title",
                any_match="Title|What needs|Quick Add|快速录入|快速添加|快速新建|标题",
                timeout=3.0,
                check=True,
            )
            self.assertIsInstance(qa_field, dict)
            self.assertTrue(qa_field.get("role"), f"Expected Quick Add UI element to be open: {qa_field}")
            qa_dump = probe.dump_texts()
            for item in qa_dump:
                for field in (item.get("title", ""), item.get("value", ""), item.get("description", "")):
                    if field:
                        self.assertIsNone(_RAW_KEY_PATTERN.search(field), f"Untranslated Quick Add key: {field}")
            qa_bounds = probe.check_bounds()
            self.assertTrue(qa_bounds.get("ok"), f"Quick Add zh-CN bounds clipped: {qa_bounds}")
            self.assertEqual(qa_bounds.get("clipped_count"), 0)
            self._ax_click(
                probe,
                ax_id="tether.quick_add.cancel",
                any_match="Cancel|Close|取消|关闭",
                timeout=2.5,
                check=True,
            )

            self._open_main_window(probe)
            for theme_ax_id, theme_match in (
                ("tether.settings.theme.dark", "Dark|深色"),
                ("tether.settings.theme.light", "Light|浅色"),
            ):
                theme_res = self._ax_click(
                    probe,
                    ax_id=theme_ax_id,
                    id_contains="settings.theme",
                    any_match=theme_match,
                    timeout=3.0,
                    check=True,
                )
                self.assertTrue(theme_res.get("clicked"), f"Theme toggle '{theme_match}' failed: {theme_res}")
                theme_bounds = probe.check_bounds()
                self.assertTrue(theme_bounds.get("ok"), f"Theme '{theme_match}' bounds clipped: {theme_bounds}")
                self.assertEqual(theme_bounds.get("clipped_count"), 0)

            self._ax_click(
                probe,
                ax_id="tether.settings.language.en",
                any_match="English|en-US",
                timeout=3.0,
                check=True,
            )
            self._poll_until(
                lambda: (
                    items
                    if (items := probe.dump_texts())
                    and any("Settings" in f"{i.get('title', '')}{i.get('value', '')}" for i in items)
                    else None
                ),
                desc="English UI restored",
            )

            # Verify explicit NSUserDefaults Dark Mode launch args render cleanly with zero clipping
            env.restart_app(args=["-AppleInterfaceStyle", "Dark"], wait_for_ipc=True)
            probe_dark = env.ax_probe()
            self._open_main_window(probe_dark)
            dark_bounds = probe_dark.check_bounds()
            self.assertTrue(dark_bounds.get("ok"), f"-AppleInterfaceStyle Dark bounds clipped: {dark_bounds}")
            self.assertEqual(dark_bounds.get("clipped_count"), 0)

    # 26. F2 x F24
    def test_p26_scope_guardrails_no_terminal_chat_diff_dag_ssh(self) -> None:
        with IsolatedTetherEnv() as env:
            bins = env.require_binaries(need_app=True, need_cli=True)
            assert bins.cli_path is not None
            ws = env.root_dir / "ws_scope"
            ws.mkdir(parents=True, exist_ok=True)

            env.start_app(wait_for_ipc=True)
            ipc = env.ipc_client()
            probe = env.ax_probe()
            self._require_ax_trusted(probe)

            task = self._ui_create_todo(probe, ipc, "Scope Guardrail Check")
            ipc.mcp_bind_session(task["id"], "scope-s1", "codex", workspace_path=str(ws))

            large_diff = "diff --git a/main.swift b/main.swift\n" + ("+let x = 1\n" * 400)
            ipc.ingest_hook_event("codex", "Stop", "scope-s1", str(ws), last_assistant_message=large_diff)

            with self._read_sqlite_ro(env.db_path) as conn:
                tables = {
                    row[0].lower()
                    for row in conn.execute("SELECT name FROM sqlite_master WHERE type='table'").fetchall()
                }
            for forbidden_table in ("chat_messages", "conversation_history", "git_diffs", "dag_edges", "workflow_nodes", "ssh_tunnels"):
                self.assertNotIn(forbidden_table, tables)

            with McpStdioClient(bins.cli_path, env=env.env()) as mcp:
                mcp.initialize()
                mcp.send_initialized()
                tool_names = {t.get("name") for t in mcp.list_tools()}
            self.assertEqual(tool_names, {"tether_bind_session", "tether_report_status", "tether_list_todos"})

            self._open_main_window(probe)
            ui_blob = " ".join(
                f"{e.get('id', '')} {e.get('title', '')} {e.get('description', '')}".lower()
                for e in probe.dump_texts()
            )
            for forbidden_ui in ("claude code", "opencode", "ssh port forward", "workflow dag"):
                self.assertNotIn(forbidden_ui, ui_blob)


if __name__ == "__main__":
    unittest.main()
