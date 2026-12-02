from __future__ import annotations

import sys
from pathlib import Path

E2E_DIR = Path(__file__).resolve().parents[1]
if str(E2E_DIR) not in sys.path:
    sys.path.insert(0, str(E2E_DIR))

import json
import re
import sqlite3
import subprocess
import time
import unittest
from typing import Any, Callable, Optional

from helpers import (
    THIRD_PARTY_HOOKS_FIXTURE,
    AxProbe,
    IpcClient,
    IsolatedTetherEnv,
    McpStdioClient,
    MockAntigravityServer,
    MockCodexEnv,
)


_RAW_I18N_KEY_RE = re.compile(r"^[a-z][a-z0-9_]*(\.[a-z0-9_]+){1,}$")
_CJK_RE = re.compile(r"[\u4e00-\u9fff]")


def _wait_until(
    predicate: Callable[[], Any],
    timeout: float = 8.0,
    interval: float = 0.1,
    description: str = "condition",
) -> Any:
    deadline = time.monotonic() + timeout
    last_val: Any = None
    last_err: Optional[Exception] = None
    while time.monotonic() < deadline:
        try:
            val = predicate()
            last_val = val
            if val:
                return val
        except Exception as exc:  # noqa: BLE001
            last_err = exc
        time.sleep(interval)
    raise AssertionError(
        f"Timed out after {timeout}s waiting for {description} "
        f"(last_val={last_val!r}, last_err={last_err!r})"
    )


def _snapshot_wait(
    ipc: IpcClient,
    predicate: Callable[[dict[str, Any]], bool],
    timeout: float = 8.0,
    description: str = "snapshot state",
) -> dict[str, Any]:
    def _check() -> Any:
        snap = ipc.get_snapshot(check=True)
        return snap if predicate(snap) else None

    return _wait_until(_check, timeout=timeout, interval=0.1, description=description)


def _require_ax_trusted(probe: AxProbe) -> None:
    res = probe.check_trusted(strict=False)
    if not res.get("trusted"):
        raise AssertionError(
            "Accessibility permission (AXIsProcessTrusted() == true) is required "
            "for Tier 4 GUI automation; grant Accessibility access and retry."
        )


def _ax_find(
    probe: AxProbe,
    *,
    ax_id: Optional[str] = None,
    any_match: Optional[str] = None,
    role: Optional[str] = None,
    window_title: Optional[str] = None,
    timeout: float = 0.0,
    check: bool = True,
) -> Any:
    has_text = bool(any_match)
    if ax_id:
        res = probe.find(
            ax_id=ax_id,
            role=role,
            window_title=window_title,
            timeout=0.0 if has_text else timeout,
            check=False if has_text else check,
        )
        if isinstance(res, dict) and res.get("role"):
            return res
    if any_match or not ax_id:
        return probe.find(
            any_match=any_match,
            role=role,
            window_title=window_title,
            timeout=timeout,
            check=check,
        )
    return {"found": False}


def _ax_click(
    probe: AxProbe,
    *,
    ax_id: Optional[str] = None,
    any_match: Optional[str] = None,
    role: Optional[str] = None,
    window_title: Optional[str] = None,
    timeout: float = 0.0,
    check: bool = True,
) -> dict[str, Any]:
    has_text = bool(any_match)
    if ax_id:
        res = probe.click(
            ax_id=ax_id,
            role=role,
            window_title=window_title,
            timeout=0.0 if has_text else timeout,
            check=False if has_text else check,
        )
        if res.get("clicked"):
            return res
    if any_match or not ax_id:
        return probe.click(
            any_match=any_match,
            role=role,
            window_title=window_title,
            timeout=timeout,
            check=check,
        )
    return {"clicked": False}


def _ax_set_value(
    probe: AxProbe,
    value: str,
    *,
    ax_id: Optional[str] = None,
    any_match: Optional[str] = None,
    role: Optional[str] = None,
    window_title: Optional[str] = None,
    timeout: float = 0.0,
    submit: bool = False,
    check: bool = True,
) -> dict[str, Any]:
    has_text = bool(any_match)
    if ax_id:
        res = probe.set_value(
            value,
            ax_id=ax_id,
            role=role,
            window_title=window_title,
            timeout=0.0 if has_text else timeout,
            submit=submit,
            check=False if has_text else check,
        )
        if res.get("set"):
            return res
    if any_match or not ax_id:
        return probe.set_value(
            value,
            any_match=any_match,
            role=role,
            window_title=window_title,
            timeout=timeout,
            submit=submit,
            check=check,
        )
    return {"set": False}


def _open_main_window(probe: AxProbe) -> dict[str, Any]:
    windows = probe.list_windows(check=False)
    for win in windows:
        frame = win.get("frame") or {}
        if frame.get("width", 0) >= 500 and frame.get("height", 0) >= 350:
            return win

    _open_popover(probe)
    clicked = _ax_click(
        probe,
        ax_id="tether.popover.open_main_window",
        any_match="Open Main Window|Main Window|Show Main Window|Open Tether|打开主窗口|主窗口|显示主窗口",
        role="AXButton",
        timeout=4.0,
        check=False,
    )
    if not clicked.get("clicked"):
        probe.click(
            any_match="Dashboard|Inbox|收件箱",
            timeout=2.0,
            check=False,
        )
    res = probe.wait_window(timeout=8.0, check=True)
    return dict(res.get("window") or {})


def _open_popover(probe: AxProbe) -> dict[str, Any]:
    existing = probe.find(ax_id="tether.popover.root", timeout=0.2, check=False)
    if isinstance(existing, dict) and existing.get("role"):
        return {"clicked": True, "already_open": True}
    res = probe.click_menubar(any_match="🔔|⚡|✅|Tether", index=0, check=True)
    probe.find(ax_id="tether.popover.root", timeout=3.0, check=True)
    time.sleep(0.15)
    return res


def _close_popover_if_open(probe: AxProbe) -> None:
    existing = probe.find(ax_id="tether.popover.root", timeout=0.2, check=False)
    if isinstance(existing, dict) and existing.get("role"):
        probe.click_menubar(any_match="🔔|⚡|✅|Tether", index=0, check=True)
        deadline = time.monotonic() + 3.0
        while time.monotonic() < deadline:
            cur = probe.find(ax_id="tether.popover.root", timeout=0.1, check=False)
            if not (isinstance(cur, dict) and cur.get("role")):
                return
            time.sleep(0.05)


def _find_raw_i18n_keys(rows: list[dict[str, Any]]) -> list[str]:
    bad: list[str] = []
    for row in rows:
        for field in ("title", "value", "description"):
            val = row.get(field)
            if not isinstance(val, str):
                continue
            text = val.strip()
            if not text:
                continue
            if text.startswith(("http://", "https://", "codex://", "antigravity://", "/")):
                continue
            if _RAW_I18N_KEY_RE.match(text):
                bad.append(f"{field}={text!r}")
    return bad


def _assert_bounds_clean(probe: AxProbe, window_title: Optional[str] = None, label: str = "UI") -> None:
    bounds = probe.check_bounds(window_title=window_title, check=False)
    assert bounds.get("ok") is True, f"{label} check_bounds failed: {bounds}"
    assert bounds.get("clipped_count", -1) == 0, (
        f"{label} had clipped elements: {bounds.get('clipped_elements')}"
    )
    assert len(bounds.get("windows", [])) >= 1, f"{label} had no visible windows: {bounds}"


def _extract_task_list(snap: dict[str, Any]) -> list[dict[str, Any]]:
    tasks = snap.get("tasks")
    return list(tasks) if isinstance(tasks, list) else []


def _extract_session_list(snap: dict[str, Any]) -> list[dict[str, Any]]:
    sessions = snap.get("sessions")
    return list(sessions) if isinstance(sessions, list) else []


def _extract_wild_list(snap: dict[str, Any]) -> list[dict[str, Any]]:
    wild = snap.get("wild_sessions")
    return list(wild) if isinstance(wild, list) else []


def _aggregate_task_extracted_urls(snap: dict[str, Any], task_id: str) -> list[str]:
    urls: list[str] = []
    for sess in _extract_session_list(snap):
        if sess.get("task_id") == task_id:
            for url in sess.get("extracted_urls") or []:
                if isinstance(url, str):
                    urls.append(url)
    return urls


def _ui_create_todo(probe: AxProbe, ipc: IpcClient, title: str) -> dict[str, Any]:
    _ax_click(
        probe,
        ax_id="tether.tasks.new_todo",
        any_match="New TODO|New Task|Add TODO|Add Task|新建待办|新建任务|添加待办",
        role="AXButton",
        timeout=4.0,
        check=True,
    )
    _ax_set_value(
        probe,
        title,
        ax_id="tether.task_form.title",
        any_match="Title|Task Title|TODO Title|What needs to be done|标题|任务标题|需要完成什么任务",
        role="AXTextField",
        timeout=4.0,
        submit=False,
        check=True,
    )
    _ax_click(
        probe,
        ax_id="tether.task_form.save",
        any_match="Create TODO|Save|创建待办|保存",
        role="AXButton",
        timeout=4.0,
        check=True,
    )
    snap = _snapshot_wait(
        ipc,
        lambda s: _find_task_by_title(s, title) is not None,
        description=f"created TODO {title!r} in snapshot",
    )
    task = _find_task_by_title(snap, title)
    assert task is not None
    return task


def _wait_for_quick_add_window(probe: AxProbe) -> Optional[str]:
    qa_win = probe.wait_window(title_contains="Quick Add", timeout=2.5, check=False)
    if not qa_win.get("found"):
        qa_win = probe.wait_window(title_contains="快速", timeout=2.0, check=False)
    if qa_win.get("found"):
        win_title = str((qa_win.get("window") or {}).get("title") or "").strip()
        probe.find(
            any_match="Create & Dispatch|Dispatch|创建并派发|派发|Create|创建|Title|What needs|标题|待办内容",
            window_title=win_title or None,
            timeout=3.0,
            check=True,
        )
        return win_title or None

    # Fallback if NSPanel uses a localized/empty window title: verify Quick Add controls directly
    probe.find(
        any_match="Create & Dispatch|创建并派发|What needs|待办内容|Quick Add|快速创建|快速添加",
        timeout=4.0,
        check=True,
    )
    return None


def _apply_theme_mode(env: IsolatedTetherEnv, probe: AxProbe, mode: str) -> AxProbe:
    """Apply Light or Dark theme via Settings control or -AppleInterfaceStyle launch arg."""
    assert mode in ("light", "dark")
    theme_match = "Light|浅色" if mode == "light" else "Dark|深色"
    style_arg = "Light" if mode == "light" else "Dark"

    _open_main_window(probe)
    _ax_click(
        probe,
        ax_id="tether.sidebar.settings",
        any_match="Settings|Preferences|设置|偏好设置",
        timeout=4.0,
        check=True,
    )
    clicked = probe.click(any_match=theme_match, timeout=2.5, check=False)
    if not clicked.get("clicked"):
        picker = probe.click(
            any_match="Appearance|Theme|外观|主题",
            timeout=2.0,
            check=False,
        )
        if picker.get("clicked"):
            clicked = probe.click(any_match=theme_match, timeout=2.0, check=False)

    if clicked.get("clicked"):
        return probe

    env.restart_app(args=["-AppleInterfaceStyle", style_arg], wait_for_ipc=True)
    new_probe = env.ax_probe()
    _open_main_window(new_probe)
    return new_probe


def _find_task_by_title(snap: dict[str, Any], title: str) -> Optional[dict[str, Any]]:
    for t in _extract_task_list(snap):
        if t.get("title") == title:
            return t
    return None


def _all_hook_commands(hooks_doc: dict[str, Any], event_name: str) -> list[str]:
    cmds: list[str] = []
    entries = hooks_doc.get("hooks", {}).get(event_name, [])
    for entry in entries:
        for hook in entry.get("hooks", []):
            cmd = hook.get("command")
            if isinstance(cmd, str):
                cmds.append(cmd)
    return cmds


def _read_sqlite_readonly(db_path: Path, query: str, params: tuple[Any, ...] = ()) -> list[tuple[Any, ...]]:
    uri = f"file:{db_path}?mode=ro"
    with sqlite3.connect(uri, uri=True, timeout=5.0) as conn:
        return conn.execute(query, params).fetchall()


class TestTier4RealWorldScenarios(unittest.TestCase):
    """Self-contained Tier 4 real-world scenarios (Scenarios 1-11 from TEST_INFRA.md)."""

    def test_s01_cold_launch_codesign_menubar_and_ipc(self) -> None:
        """Scenario 1: Cold-launch Tether.app, verify codesign, symlinks, Menu Bar capsule & UDS ping."""
        with IsolatedTetherEnv() as env:
            bins = env.require_binaries(need_app=True, need_cli=True)
            assert bins.app_bundle is not None
            assert bins.cli_path is not None

            sign_proc = subprocess.run(
                ["codesign", "--verify", "--deep", "--strict", str(bins.app_bundle)],
                capture_output=True,
                text=True,
                timeout=20,
                check=False,
            )
            self.assertEqual(
                sign_proc.returncode,
                0,
                f"codesign --verify failed on {bins.app_bundle}:\n{sign_proc.stderr}\n{sign_proc.stdout}",
            )

            # Verify companion CLI aliases/symlinks exist cleanly
            cli_dir = bins.cli_path.parent
            self.assertTrue((cli_dir / "tether-ctl").exists() or bins.ctl_path is not None)
            self.assertTrue((cli_dir / "tether-mcp").exists() or bins.mcp_path is not None)
            self.assertFalse(env.db_path.exists())

            proc = env.start_app(wait_for_ipc=True)
            self.assertIsNotNone(proc.pid)
            self.assertTrue(env.db_path.exists(), "Tether DB should be initialized on cold launch")

            ipc = env.ipc_client()
            ping_res = ipc.ping(check=True)
            self.assertEqual(ping_res.get("pid"), proc.pid)
            self.assertTrue(str(ping_res.get("version", "")).strip())

            snap = ipc.get_snapshot(check=True)
            counts = snap.get("counts", {})
            self.assertEqual(counts.get("attention"), 0)
            self.assertEqual(counts.get("running"), 0)
            self.assertEqual(counts.get("in_review"), 0)
            for key in ("projects", "tasks", "sessions", "wild_sessions", "rules"):
                self.assertIn(key, snap)

            probe = env.ax_probe()
            _require_ax_trusted(probe)
            mb = probe.menubar_status(timeout=8.0, check=True)
            self.assertTrue(mb.get("found"), f"Menu bar item not found: {mb}")
            items = mb.get("items", [])
            self.assertGreaterEqual(len(items), 1)
            combined_mb = " ".join(
                f"{it.get('title', '')} {it.get('text', '')} {it.get('description', '')}"
                for it in items
            )
            self.assertRegex(combined_mb, r"0|Tether|🔔|⚡|✅")

            rc = env.stop_app()
            self.assertIn(rc, (0, -15, 143))
            self.assertFalse(env.socket_path.exists(), "Socket should be unlinked on clean exit")
            stderr_txt = env.read_app_stderr()
            self.assertNotIn("fatal error:", stderr_txt.lower())

    def test_s02_codex_local_full_lifecycle_to_popover_done(self) -> None:
        """Scenario 2: Full Codex local lifecycle (SessionStart->UserPromptSubmit->PermissionRequest->Stop w/ PR URL) + Popover Mark Done."""
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            repo_dir = env.root_dir / "workspace" / "auth-service"
            repo_dir.mkdir(parents=True, exist_ok=True)

            codex = MockCodexEnv(env.home_dir, bin_dir=env.bin_dir).init_all(
                include_third_party_hooks=False,
                install_mock_cli=True,
            )
            codex.add_local_project("proj-auth", "AuthService", [str(repo_dir)])

            env.start_app(wait_for_ipc=True)
            ipc = env.ipc_client()
            probe = env.ax_probe()
            _require_ax_trusted(probe)

            # Create TODO via UI and bind session via CLI/MCP so hooks map cleanly
            task_title = "Fix auth token race"
            _open_main_window(probe)
            task_obj = _ui_create_todo(probe, ipc, task_title)
            task_id = task_obj["id"]

            ext_sess_id = "codex-s02-local-1"
            ipc.mcp_bind_session(
                task_id_or_title=task_id,
                external_session_id=ext_sess_id,
                agent_type="codex",
                workspace_path=str(repo_dir),
                environment_mode="local",
                label="auth-worker",
                check=True,
            )

            # 1. SessionStart -> Running / In Progress
            r1 = env.run_cli(
                ["hook", "--agent", "codex"],
                stdin_data=json.dumps({
                    "hook_event_name": "SessionStart",
                    "session_id": ext_sess_id,
                    "cwd": str(repo_dir),
                }),
            )
            self.assertEqual(r1.returncode, 0)
            self.assertLess(r1.elapsed_ms, 1000.0)

            # 2. UserPromptSubmit -> Running / In Progress
            r2 = env.run_cli(
                ["hook", "--agent", "codex"],
                stdin_data=json.dumps({
                    "hook_event_name": "UserPromptSubmit",
                    "session_id": ext_sess_id,
                    "cwd": str(repo_dir),
                    "prompt": "Fix the race in token refresh",
                }),
            )
            self.assertEqual(r2.returncode, 0)
            _snapshot_wait(
                ipc,
                lambda s: (_find_task_by_title(s, task_title) or {}).get("status") == "in_progress",
                description="TODO in_progress after UserPromptSubmit",
            )

            # 3. PermissionRequest -> WaitingInput / Attention
            r3 = env.run_cli(
                ["hook", "--agent", "codex"],
                stdin_data=json.dumps({
                    "hook_event_name": "PermissionRequest",
                    "session_id": ext_sess_id,
                    "cwd": str(repo_dir),
                    "message": "Allow running integration DB migration?",
                }),
            )
            self.assertEqual(r3.returncode, 0)
            snap_attn = _snapshot_wait(
                ipc,
                lambda s: (_find_task_by_title(s, task_title) or {}).get("status") == "attention",
                description="TODO attention after PermissionRequest",
            )
            self.assertGreaterEqual(snap_attn["counts"]["attention"], 1)

            # 4. Stop with PR URL -> TurnDone / In Review + extracted URL
            pr_url = "https://github.com/acme/tether/pull/42"
            r4 = env.run_cli(
                ["hook", "--agent", "codex"],
                stdin_data=json.dumps({
                    "hook_event_name": "Stop",
                    "session_id": ext_sess_id,
                    "cwd": str(repo_dir),
                    "last_assistant_message": f"Implemented fix and opened PR {pr_url}.",
                }),
            )
            self.assertEqual(r4.returncode, 0)
            snap_rev = _snapshot_wait(
                ipc,
                lambda s: (_find_task_by_title(s, task_title) or {}).get("status") == "in_review",
                description="TODO in_review after Stop",
            )
            self.assertGreaterEqual(snap_rev["counts"]["in_review"], 1)
            extracted = _aggregate_task_extracted_urls(snap_rev, task_id)
            self.assertIn(pr_url, extracted)

            # 5. Open Menu Bar Popover, verify Open Page & click Mark Done -> Done
            _open_popover(probe)
            probe.find(any_match=task_title, timeout=4.0, check=True)
            probe.find(any_match="Open Page|打开页面", timeout=3.0, check=True)
            _ax_click(
                probe,
                ax_id="tether.popover.mark_done",
                any_match="Mark Done|标记完成",
                role="AXButton",
                timeout=4.0,
                check=True,
            )

            snap_done = _snapshot_wait(
                ipc,
                lambda s: (_find_task_by_title(s, task_title) or {}).get("status") == "done",
                description="TODO done after Popover Mark Done",
            )
            self.assertEqual(snap_done["counts"]["attention"], 0)
            self.assertEqual(snap_done["counts"]["running"], 0)
            self.assertEqual(snap_done["counts"]["in_review"], 0)

    def test_s03_codex_hooks_backup_merge_and_idempotency(self) -> None:
        """Scenario 3: Safe hooks.json backup-before-merge preserving THIRD_PARTY_HOOKS_FIXTURE + custom hook + idempotent re-run."""
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            codex = MockCodexEnv(env.home_dir, bin_dir=env.bin_dir).init_all(
                include_third_party_hooks=False,
                install_mock_cli=False,
            )

            original_hooks = json.loads(json.dumps(THIRD_PARTY_HOOKS_FIXTURE))
            custom_hook_cmd = "/usr/local/bin/custom-codex-audit --event stop"
            original_hooks["hooks"]["Stop"].append(
                {
                    "hooks": [
                        {
                            "type": "command",
                            "command": custom_hook_cmd,
                            "timeout": 10,
                        }
                    ]
                }
            )
            codex.write_hooks_json(original_hooks)

            res1 = env.run_cli(["install-codex-hooks", "--hooks-path", str(codex.hooks_path)])
            self.assertEqual(res1.returncode, 0, f"install-codex-hooks failed: {res1.stderr}")

            backups = codex.list_hook_backups()
            self.assertGreaterEqual(len(backups), 1, "Expected backup file before modifying hooks.json")
            backup_doc = json.loads(backups[0].read_text(encoding="utf-8"))
            self.assertEqual(backup_doc, original_hooks, "Backup must match original pre-merge hooks.json")

            merged_1 = codex.read_hooks_json()
            for event_name, orig_entries in THIRD_PARTY_HOOKS_FIXTURE["hooks"].items():
                orig_cmd = orig_entries[0]["hooks"][0]["command"]
                cmds = _all_hook_commands(merged_1, event_name)
                self.assertIn(orig_cmd, cmds, f"Third-Party Overlay hook lost for {event_name}")
            self.assertIn(custom_hook_cmd, _all_hook_commands(merged_1, "Stop"))

            # Verify Tether hooks were added (and PermissionRequest/PreToolUse matchers kept)
            tether_cmd_counts_1 = {
                ev: sum(1 for c in _all_hook_commands(merged_1, ev) if "tether" in c and "hook" in c)
                for ev in merged_1.get("hooks", {})
            }
            self.assertGreater(sum(tether_cmd_counts_1.values()), 0, f"No Tether hooks added: {merged_1}")
            perm_entries = merged_1["hooks"]["PermissionRequest"]
            self.assertTrue(any(e.get("matcher") == "*" for e in perm_entries))
            self.assertTrue(
                any(
                    h.get("timeout") == 86400
                    for e in perm_entries
                    for h in e.get("hooks", [])
                    if "thirdparty-hooks-relay" in h.get("command", "")
                )
            )

            # Second run must be idempotent (no duplicate Tether hook entries)
            res2 = env.run_cli(["install-codex-hooks", "--hooks-path", str(codex.hooks_path)])
            self.assertEqual(res2.returncode, 0, f"2nd install-codex-hooks failed: {res2.stderr}")
            merged_2 = codex.read_hooks_json()
            tether_cmd_counts_2 = {
                ev: sum(1 for c in _all_hook_commands(merged_2, ev) if "tether" in c and "hook" in c)
                for ev in merged_2.get("hooks", {})
            }
            self.assertEqual(tether_cmd_counts_1, tether_cmd_counts_2, "Re-running install-codex-hooks duplicated entries")
            self.assertIn(custom_hook_cmd, _all_hook_commands(merged_2, "Stop"))

    def test_s04_parallel_1n_codex_antigravity_ignore_recompute(self) -> None:
        """Scenario 4: Parallel 1:N Codex + Antigravity sessions on 1 TODO + ignored recompute (Attention->In Progress->In Review)."""
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            ws_dir = env.root_dir / "workspace" / "mono"
            ws_dir.mkdir(parents=True, exist_ok=True)
            ws_uri = f"file://{ws_dir}"

            codex = MockCodexEnv(env.home_dir, bin_dir=env.bin_dir).init_all(
                include_third_party_hooks=False,
                install_mock_cli=True,
            )
            codex.install_mock_codex_cli(emit_thread_id="codex-par-1")
            codex.add_local_project("codex-mono", "MonoRepo", [str(ws_dir)])

            with MockAntigravityServer(env.home_dir) as agy:
                agy.add_project("agy-mono", "MonoRepo", [ws_uri])
                agy.add_environment("env-local-mono", [ws_uri])

                env.start_app(wait_for_ipc=True)
                ipc = env.ipc_client()
                probe = env.ax_probe()
                _require_ax_trusted(probe)

                task_title = "Parallel API + UI refactor"
                _open_main_window(probe)
                task_obj = _ui_create_todo(probe, ipc, task_title)
                task_id = task_obj["id"]

                # Bind parallel Codex and Antigravity sessions onto the single TODO
                codex_sid = "codex-par-1"
                agy_cid = "agy-par-1"
                agy.add_trajectory(
                    conversation_id=agy_cid,
                    title="UI refactor cascade",
                    status="CASCADE_RUN_STATUS_RUNNING",
                    workspace_uris=[ws_uri],
                    project_id="agy-mono",
                    write_lock=True,
                )
                ipc.mcp_bind_session(
                    task_id_or_title=task_id,
                    external_session_id=codex_sid,
                    agent_type="codex",
                    workspace_path=str(ws_dir),
                    label="backend-codex",
                    check=True,
                )
                ipc.mcp_bind_session(
                    task_id_or_title=task_id,
                    external_session_id=agy_cid,
                    agent_type="antigravity",
                    workspace_path=str(ws_dir),
                    label="frontend-agy",
                    check=True,
                )

                # Drive Codex to WaitingInput while Antigravity is Running -> Attention
                ipc.mcp_report_status(codex_sid, "codex", "waiting_input", hint="Confirm API schema?", check=True)
                ipc.mcp_report_status(agy_cid, "antigravity", "running", check=True)
                _snapshot_wait(
                    ipc,
                    lambda s: (_find_task_by_title(s, task_title) or {}).get("status") == "attention",
                    description="Attention when Codex waiting_input + AGY running",
                )

                # Select TODO and toggle `ignored` on Codex session via UI -> immediate recompute to In Progress
                probe.click(any_match=task_title, timeout=4.0, check=True)
                probe.click(any_match="Ignore|忽略", timeout=4.0, check=True)

                _snapshot_wait(
                    ipc,
                    lambda s: (_find_task_by_title(s, task_title) or {}).get("status") == "in_progress"
                    and any(
                        sess.get("external_session_id") == codex_sid and sess.get("ignored") is True
                        for sess in _extract_session_list(s)
                    ),
                    description="In Progress immediately after ignoring WaitingInput Codex session",
                )

                # Complete Antigravity trajectory -> In Review
                agy.set_trajectory_status(agy_cid, "CASCADE_RUN_STATUS_IDLE")
                _snapshot_wait(
                    ipc,
                    lambda s: (_find_task_by_title(s, task_title) or {}).get("status") == "in_review",
                    description="In Review once remaining non-ignored Antigravity session finishes",
                )

    def test_s05_reverse_bind_mcp_with_doc_and_pr_urls(self) -> None:
        """Scenario 5: Reverse bind from Agent MCP (tether_list_todos->tether_bind_session->tether_report_status w/ Doc & PR URLs + dedupe)."""
        with IsolatedTetherEnv() as env:
            bins = env.require_binaries(need_app=True, need_cli=True)
            assert bins.cli_path is not None
            ws_dir = env.root_dir / "workspace" / "webhooks"
            ws_dir.mkdir(parents=True, exist_ok=True)

            env.start_app(wait_for_ipc=True)
            ipc = env.ipc_client()
            probe = env.ax_probe()
            _require_ax_trusted(probe)

            task_title = "Verify webhook HMAC signatures"
            _open_main_window(probe)
            _ui_create_todo(probe, ipc, task_title)

            with McpStdioClient(bins.cli_path, env=env.env(), timeout=6.0) as mcp:
                init_res = mcp.initialize()
                self.assertIn("protocolVersion", init_res)
                mcp.send_initialized()

                tools = mcp.list_tools()
                tool_names = {t.get("name") for t in tools}
                self.assertTrue(
                    {"tether_list_todos", "tether_bind_session", "tether_report_status"}.issubset(tool_names),
                    f"Missing required MCP tools in {tool_names}",
                )

                list_res = mcp.call_tool("tether_list_todos", {"include_done": False}, check_error=True)
                list_text = "\n".join(c.get("text", "") for c in list_res.get("content", []))
                self.assertIn(task_title, list_text)

                ext_id = "mcp-reverse-s05"
                mcp.call_tool(
                    "tether_bind_session",
                    {
                        "task_id_or_title": task_title,
                        "external_session_id": ext_id,
                        "agent_type": "codex",
                        "workspace_path": str(ws_dir),
                        "environment_mode": "local",
                        "label": "hmac-agent",
                    },
                    check_error=True,
                )

                # Agent must NEVER be allowed to mark Done
                done_err = mcp.call_tool(
                    "tether_report_status",
                    {
                        "external_session_id": ext_id,
                        "agent_type": "codex",
                        "state": "done",
                    },
                    check_error=False,
                )
                self.assertTrue(done_err.get("isError"), f"MCP must reject state='done': {done_err}")

                doc_url = "https://docs.example.com/docx/ABC123def456"
                pr_url = "https://github.com/acme/tether/pull/99"
                mcp.call_tool(
                    "tether_report_status",
                    {
                        "external_session_id": ext_id,
                        "agent_type": "codex",
                        "state": "turn_done",
                        "hint": f"Design doc {doc_url}) and PR {pr_url}.",
                        "urls": [doc_url, pr_url, pr_url],
                        "workspace_path": str(ws_dir),
                    },
                    check_error=True,
                )

            snap = _snapshot_wait(
                ipc,
                lambda s: (_find_task_by_title(s, task_title) or {}).get("status") == "in_review",
                description="TODO in_review after MCP turn_done",
            )
            task_obj = _find_task_by_title(snap, task_title) or {}
            task_id = str(task_obj.get("id") or "")
            self.assertTrue(task_id, f"Missing task id for {task_title!r}: {task_obj}")
            urls = _aggregate_task_extracted_urls(snap, task_id)
            self.assertIn(doc_url, urls)
            self.assertIn(pr_url, urls)
            self.assertEqual(urls.count(pr_url), 1, f"Duplicate PR URL not deduplicated: {urls}")
            self.assertEqual(urls.count(doc_url), 1, f"Duplicate Doc URL not deduplicated: {urls}")

    def test_s06_ssh_targets_discovery_and_ui_convert_attach(self) -> None:
        """Scenario 6: Antigravity SSH + Codex client_ssh WorkspaceTarget import, wild session discovery & UI convert/attach."""
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)

            codex = MockCodexEnv(env.home_dir, bin_dir=env.bin_dir).init_all(
                include_third_party_hooks=False,
                install_mock_cli=True,
            )
            codex.add_remote_project(
                project_id="codex-ssh-ml",
                host_id="gpu-box-01",
                remote_path="/home/dev/ml-pipeline",
                label="ml-pipeline",
                display_name="GPU Dev Box",
                alias="gpu-box-01",
                hostname="10.20.30.40",
            )
            codex.add_thread(
                thread_id="codex-wild-ssh-06",
                cwd="/home/dev/ml-pipeline",
                title="Optimize CUDA dataloader",
                source="cli",
                project_id="codex-ssh-ml",
                project_kind="remote",
            )

            with MockAntigravityServer(env.home_dir) as agy:
                ssh_uri = "vscode-remote://ssh-remote+prod-ssh-01/srv/payments"
                agy.add_project("agy-ssh-pay", "PaymentsRemote", [ssh_uri])
                agy.add_environment("env-ssh-pay", [ssh_uri])
                agy.write_ssh_windows(["prod-ssh-01"])
                agy.add_trajectory(
                    conversation_id="agy-wild-ssh-06",
                    title="Trace remote payment timeout",
                    status="CASCADE_RUN_STATUS_WAITING_FOR_USER",
                    workspace_uris=[ssh_uri],
                    project_id="agy-ssh-pay",
                    write_lock=True,
                )

                env.start_app(wait_for_ipc=True)
                ipc = env.ipc_client()
                probe = env.ax_probe()
                _require_ax_trusted(probe)

                # Wait for wild sessions and SSH targets to be discovered
                snap_disc = _snapshot_wait(
                    ipc,
                    lambda s: {w.get("external_session_id") for w in _extract_wild_list(s)}.issuperset(
                        {"codex-wild-ssh-06", "agy-wild-ssh-06"}
                    )
                    and any(
                        tgt.get("environment_mode") == "client_ssh"
                        for tgt in s.get("targets", [])
                    ),
                    timeout=10.0,
                    description="wild SSH Antigravity & Codex sessions and client_ssh targets discovered",
                )
                project_ids = {p.get("id") for p in snap_disc.get("projects", []) if p.get("id")}
                ssh_targets = [
                    tgt
                    for tgt in snap_disc.get("targets", [])
                    if tgt.get("environment_mode") == "client_ssh"
                    and (not project_ids or tgt.get("project_id") in project_ids)
                ]
                self.assertGreaterEqual(len(ssh_targets), 1, f"Expected imported client_ssh targets: {snap_disc}")

                # Navigate Main Window -> Wild Sessions and convert/attach via UI
                _open_main_window(probe)
                _ax_click(
                    probe,
                    ax_id="tether.sidebar.wild_sessions",
                    any_match="Wild Sessions|Unbound Sessions|未绑定会话|野生会话|发现会话",
                    timeout=4.0,
                    check=True,
                )
                texts = probe.dump_texts()
                joined = " ".join(
                    str(r.get(k) or "") for r in texts for k in ("title", "value", "description")
                )
                self.assertIn("Trace remote payment timeout", joined)
                self.assertIn("Optimize CUDA dataloader", joined)

                # Convert Antigravity SSH wild session to a new TODO
                probe.click(any_match="Trace remote payment timeout", timeout=4.0, check=True)
                _ax_click(
                    probe,
                    ax_id="tether.wild.convert_to_todo",
                    any_match="Convert|To TODO|转为 TODO|转为待办|转为任务",
                    role="AXButton",
                    timeout=4.0,
                    check=True,
                )
                _ax_click(
                    probe,
                    ax_id="wild.convert_sheet.confirm",
                    any_match="Create TODO & Bind|Create TODO|创建待办并绑定",
                    role="AXButton",
                    timeout=4.0,
                    check=True,
                )

                snap_conv = _snapshot_wait(
                    ipc,
                    lambda s: any(
                        sess.get("external_session_id") == "agy-wild-ssh-06"
                        for sess in _extract_session_list(s)
                    ),
                    description="Antigravity SSH wild session converted to bound session",
                )
                bound_agy = next(
                    sess for sess in _extract_session_list(snap_conv)
                    if sess.get("external_session_id") == "agy-wild-ssh-06"
                )
                self.assertEqual(bound_agy.get("environment_mode"), "client_ssh")
                bound_task_id = bound_agy.get("task_id") or bound_agy.get("todo_id")
                self.assertTrue(bound_task_id, f"Converted session missing task_id/todo_id: {bound_agy}")
                parent_task = next(
                    t for t in _extract_task_list(snap_conv) if t.get("id") == bound_task_id
                )
                self.assertEqual(parent_task.get("status"), "attention")

                # Attach Codex SSH wild session onto the converted TODO
                probe.click(any_match="Optimize CUDA dataloader", timeout=4.0, check=True)
                _ax_click(
                    probe,
                    ax_id="tether.wild.bind_to_todo",
                    any_match="Bind|Attach|关联|绑定",
                    role="AXButton",
                    timeout=4.0,
                    check=True,
                )
                probe.click(any_match=parent_task.get("title", "Trace remote payment timeout"), timeout=4.0, check=True)
                _ax_click(
                    probe,
                    ax_id="tether.bind.confirm",
                    any_match="Bind Session|Confirm|Bind|确认绑定|绑定",
                    role="AXButton",
                    timeout=4.0,
                    check=True,
                )

                snap_bound = _snapshot_wait(
                    ipc,
                    lambda s: any(
                        sess.get("external_session_id") == "codex-wild-ssh-06"
                        and (sess.get("task_id") or sess.get("todo_id")) == bound_task_id
                        for sess in _extract_session_list(s)
                    ),
                    description="Codex SSH wild session attached to TODO",
                )
                bound_codex = next(
                    sess for sess in _extract_session_list(snap_bound)
                    if sess.get("external_session_id") == "codex-wild-ssh-06"
                )
                self.assertEqual(bound_codex.get("task_id") or bound_codex.get("todo_id"), bound_task_id)

    def test_s07_three_layer_handoff_rule_override_all_done(self) -> None:
        """Scenario 7: 3-layer HandoffRule override (global vs project vs task/session) + on_all_sessions_done URL handoff + event_logs."""
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            ws_dir = env.root_dir / "workspace" / "release"
            ws_dir.mkdir(parents=True, exist_ok=True)

            env.start_app(wait_for_ipc=True)
            ipc = env.ipc_client()
            probe = env.ax_probe()
            _require_ax_trusted(probe)

            # 1. Configure/verify Global rule via Settings UI (no unverified check=False)
            _open_main_window(probe)
            _ax_click(
                probe,
                ax_id="tether.sidebar.settings",
                any_match="Settings|Preferences|设置|偏好设置",
                timeout=4.0,
                check=True,
            )
            _ax_click(
                probe,
                ax_id="tether.rules.add_rule",
                any_match="Add Rule|New Rule|添加规则|新建规则",
                role="AXButton",
                timeout=3.0,
                check=True,
            )
            probe.click(any_match="on_all_sessions_done|All Sessions Done|全部会话完成", timeout=3.0, check=True)
            _ax_click(
                probe,
                ax_id="tether.rules.save",
                any_match="Save Rule|Save|Create|Confirm|保存规则|保存|创建|确认",
                role="AXButton",
                timeout=3.0,
                check=True,
            )
            _snapshot_wait(
                ipc,
                lambda s: any(
                    r.get("scope") == "global" and r.get("trigger_event") == "on_all_sessions_done"
                    for r in s.get("rules", [])
                ),
                description="global on_all_sessions_done rule persisted in snapshot",
            )

            # 2. Create Project and configure Project-level rule override via Settings UI
            _ax_click(
                probe,
                ax_id="tether.sidebar.new_project",
                any_match="New Project|Add Project|新建项目|添加项目",
                role="AXButton",
                timeout=4.0,
                check=True,
            )
            _ax_set_value(
                probe,
                "ReleaseHub",
                ax_id="tether.project_form.name",
                any_match="Project Name|Name|项目名称|名称",
                role="AXTextField",
                timeout=3.0,
                submit=False,
                check=True,
            )
            _ax_click(
                probe,
                ax_id="tether.project_form.save",
                any_match="Save Project|Save|保存项目|保存",
                role="AXButton",
                timeout=3.0,
                check=True,
            )
            snap_proj = _snapshot_wait(
                ipc,
                lambda s: any(p.get("name") == "ReleaseHub" for p in s.get("projects", [])),
                description="ReleaseHub project created in snapshot",
            )
            proj_id = next(p["id"] for p in snap_proj["projects"] if p.get("name") == "ReleaseHub")

            _ax_click(
                probe,
                ax_id="tether.sidebar.settings",
                any_match="Settings|Preferences|设置|偏好设置",
                timeout=4.0,
                check=True,
            )
            _ax_click(
                probe,
                ax_id="tether.rules.add_rule",
                any_match="Add Rule|New Rule|添加规则|新建规则",
                role="AXButton",
                timeout=3.0,
                check=True,
            )
            probe.click(any_match="Project|项目", role="AXRadioButton", timeout=3.0, check=True)
            probe.click(any_match="ReleaseHub", role="AXButton", timeout=3.0, check=True)
            probe.click(any_match="on_all_sessions_done|All Sessions Done|全部会话完成", timeout=3.0, check=True)
            _ax_click(
                probe,
                ax_id="tether.rules.save",
                any_match="Save Rule|Save|Create|Confirm|保存规则|保存|创建|确认",
                role="AXButton",
                timeout=3.0,
                check=True,
            )
            _snapshot_wait(
                ipc,
                lambda s: any(
                    r.get("scope") == "project"
                    and r.get("scope_id") == proj_id
                    and r.get("trigger_event") == "on_all_sessions_done"
                    for r in s.get("rules", [])
                ),
                description="project on_all_sessions_done rule persisted in snapshot",
            )

            # 3. Navigate to ReleaseHub and create Task under ReleaseHub with 2 parallel sessions
            probe.click(any_match="ReleaseHub", role="AXButton", timeout=4.0, check=True)
            task_title = "Release v0.1 checklist"
            task_obj = _ui_create_todo(probe, ipc, task_title)
            self.assertEqual(task_obj.get("project_id"), proj_id, f"Expected task under ReleaseHub ({proj_id}): {task_obj}")
            task_id = task_obj["id"]

            # Bind 2 parallel sessions (both running)
            ipc.mcp_bind_session(task_id, "s07-sess-1", "codex", workspace_path=str(ws_dir), label="ci", check=True)
            ipc.mcp_bind_session(task_id, "s07-sess-2", "codex", workspace_path=str(ws_dir), label="docs", check=True)
            ipc.mcp_report_status("s07-sess-1", "codex", "running", check=True)
            ipc.mcp_report_status("s07-sess-2", "codex", "running", check=True)

            # 4. Configure task-level on_all_sessions_done rule override in Detail panel
            probe.click(any_match=task_title, timeout=4.0, check=True)
            _ax_click(
                probe,
                ax_id="tether.detail.add_rule",
                any_match="Task Rule|Add Rule|New Rule|任务规则|添加规则|新建规则",
                role="AXButton",
                timeout=3.0,
                check=True,
            )
            probe.click(any_match="on_all_sessions_done|All Sessions Done|全部会话完成", timeout=3.0, check=True)
            _ax_click(
                probe,
                ax_id="tether.rules.save",
                any_match="Save Rule|Save|Create|Confirm|保存规则|保存|创建|确认",
                role="AXButton",
                timeout=3.0,
                check=True,
            )
            snap_rules = _snapshot_wait(
                ipc,
                lambda s: any(
                    r.get("scope") == "task"
                    and r.get("scope_id") == task_id
                    and r.get("trigger_event") == "on_all_sessions_done"
                    for r in s.get("rules", [])
                ),
                description="task on_all_sessions_done rule persisted in snapshot",
            )
            scopes_present = {r.get("scope") for r in snap_rules.get("rules", [])}
            self.assertTrue(
                {"global", "project", "task"}.issubset(scopes_present),
                f"Expected global, project, and task rules persisted; got {snap_rules.get('rules')}",
            )

            # 5. Finish session 1 -> TODO stays in_progress, on_all_sessions_done must NOT fire yet
            url1 = "https://github.com/acme/tether/pull/101"
            res1 = ipc.mcp_report_status("s07-sess-1", "codex", "turn_done", hint=f"CI PR {url1}", urls=[url1], check=True)
            self.assertNotIn(
                "on_all_sessions_done",
                res1.get("fired_triggers", []),
                f"on_all_sessions_done fired prematurely on session 1: {res1}",
            )
            _snapshot_wait(
                ipc,
                lambda s: (_find_task_by_title(s, task_title) or {}).get("status") == "in_progress",
                description="TODO stays in_progress when only 1 of 2 sessions done",
            )

            pre_logs = _read_sqlite_readonly(
                env.db_path,
                "SELECT event_type, payload_json FROM event_logs WHERE event_type LIKE '%all_sessions_done%' OR payload_json LIKE '%all_sessions_done%'",
            )
            self.assertEqual(len(pre_logs), 0, f"on_all_sessions_done fired prematurely: {pre_logs}")

            # 6. Finish session 2 -> TODO transitions to in_review & on_all_sessions_done triggers
            url2 = "https://docs.example.com/docx/ReleaseNotes01"
            res2 = ipc.mcp_report_status("s07-sess-2", "codex", "turn_done", hint=f"Notes {url2}", urls=[url2], check=True)
            self.assertIn(
                "on_all_sessions_done",
                res2.get("fired_triggers", []),
                f"Expected on_all_sessions_done trigger when final session completed: {res2}",
            )
            snap_done = _snapshot_wait(
                ipc,
                lambda s: (_find_task_by_title(s, task_title) or {}).get("status") == "in_review",
                description="TODO in_review after all sessions done",
            )
            urls = _aggregate_task_extracted_urls(snap_done, task_id)
            self.assertIn(url1, urls)
            self.assertIn(url2, urls)

            all_done_logs = _read_sqlite_readonly(
                env.db_path,
                "SELECT event_type, external_session_id, payload_json FROM event_logs "
                "WHERE event_type LIKE '%all_sessions_done%' OR payload_json LIKE '%all_sessions_done%' "
                "OR (external_session_id = ? AND event_type = 'turn_done')",
                ("s07-sess-2",),
            )
            self.assertGreaterEqual(
                len(all_done_logs),
                1,
                "Expected filtered all-done / final turn_done evidence in event_logs",
            )
            self.assertTrue(
                any(
                    "all_sessions_done" in f"{row[0]} {row[2]}"
                    or ("s07-sess-2" == row[1] and url2 in str(row[2]))
                    for row in all_done_logs
                ),
                f"Filtered event_logs lacked final all-done payload evidence: {all_done_logs}",
            )

    def test_s08_quick_add_create_dispatch_and_capsule_sync(self) -> None:
        """Scenario 8: Quick Add floating panel create + dispatch + live Menu Bar capsule sync."""
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            ws_dir = env.root_dir / "workspace" / "telemetry"
            ws_dir.mkdir(parents=True, exist_ok=True)

            codex = MockCodexEnv(env.home_dir, bin_dir=env.bin_dir).init_all(
                include_third_party_hooks=False,
                install_mock_cli=True,
            )
            codex.install_mock_codex_cli(emit_thread_id="codex-qa-08")
            codex.add_local_project("proj-tel", "Telemetry", [str(ws_dir)])

            env.start_app(wait_for_ipc=True)
            ipc = env.ipc_client()
            probe = env.ax_probe()
            _require_ax_trusted(probe)

            # Ensure Tether Project and Codex WorkspaceTarget exist/are mapped before Quick Add dispatch
            proj = ipc.call("create_project", {"name": "Telemetry"}, raise_on_error=True)["result"]
            target = ipc.call(
                "upsert_target",
                {
                    "project_id": proj["id"],
                    "label": "Telemetry Codex",
                    "agent_type": "codex",
                    "environment_mode": "local",
                    "workspace_path": str(ws_dir),
                },
                raise_on_error=True,
            )["result"]
            ipc.call(
                "update_project",
                {"id": proj["id"], "default_target_id": target["id"]},
                raise_on_error=True,
            )
            _snapshot_wait(
                ipc,
                lambda s: any(p.get("id") == proj["id"] for p in s.get("projects", []))
                and any(t.get("id") == target["id"] for t in s.get("targets", [])),
                description="Telemetry project and Codex WorkspaceTarget mapped",
            )

            # Open Quick Add panel from Menu Bar Popover (or menu item)
            _open_popover(probe)
            _ax_click(
                probe,
                ax_id="tether.popover.quick_add",
                any_match="Quick Add|快速录入|快速创建|快速添加|新建待办",
                role="AXButton",
                timeout=4.0,
                check=True,
            )
            qa_win_title = _wait_for_quick_add_window(probe)

            # Select mapped project/target if Quick Add shows an unselected picker
            picker = probe.find(
                any_match="Select Project|Select Target|No Project|Inbox|选择项目|选择目标|收件箱",
                window_title=qa_win_title,
                timeout=1.0,
                check=False,
            )
            if isinstance(picker, dict) and picker.get("found") is not False and picker.get("role"):
                probe.click(
                    any_match="Select Project|Select Target|No Project|Inbox|选择项目|选择目标|收件箱",
                    window_title=qa_win_title,
                    timeout=2.0,
                    check=True,
                )
                probe.click(
                    any_match="Telemetry Codex|Telemetry",
                    timeout=2.5,
                    check=True,
                )

            qa_title = "Quick Add telemetry pipeline"
            _ax_set_value(
                probe,
                qa_title,
                ax_id="tether.quick_add.title",
                any_match="Title|What needs|Quick Add|标题|待办内容",
                window_title=qa_win_title,
                timeout=4.0,
                check=True,
            )
            _ax_click(
                probe,
                ax_id="tether.quick_add.create_and_dispatch",
                any_match="Create & Dispatch|Dispatch|创建并派发|派发",
                window_title=qa_win_title,
                timeout=4.0,
                check=True,
            )

            snap = _snapshot_wait(
                ipc,
                lambda s: (_find_task_by_title(s, qa_title) or {}).get("status") == "in_progress"
                and s.get("counts", {}).get("running", 0) >= 1,
                timeout=8.0,
                description="Quick Add task created + dispatched + running count updated",
            )
            self.assertGreaterEqual(snap["counts"]["running"], 1)
            self.assertGreaterEqual(len(codex.get_cli_invocations()), 1)

            mb = probe.menubar_status(timeout=5.0, check=True)
            mb_text = " ".join(
                f"{it.get('title', '')} {it.get('text', '')} {it.get('description', '')}"
                for it in mb.get("items", [])
            )
            self.assertIn("1", mb_text, f"Menu Bar capsule did not sync running count=1: {mb_text}")

    def test_s09_three_column_main_window_full_navigation(self) -> None:
        """Scenario 9: Three-column Main Window full navigation (Attention, In Review, Inbox, Projects, Wild Sessions, Settings, List/Board toggle, zero scope-violating views)."""
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app(wait_for_ipc=True)
            ipc = env.ipc_client()
            probe = env.ax_probe()
            _require_ax_trusted(probe)

            # Create TODOs and a real project via UI before mcp_bind_session
            _open_main_window(probe)
            _ui_create_todo(probe, ipc, "Nav Attention Item")
            _ui_create_todo(probe, ipc, "Nav Review Item")

            probe.find(any_match="Projects|项目", timeout=3.0, check=True)
            _ax_click(
                probe,
                ax_id="tether.sidebar.new_project",
                any_match="New Project|Add Project|新建项目|添加项目",
                role="AXButton",
                timeout=3.0,
                check=True,
            )
            _ax_set_value(
                probe,
                "NavProject",
                ax_id="tether.project_form.name",
                any_match="Project Name|Name|项目名称|名称",
                role="AXTextField",
                timeout=3.0,
                submit=False,
                check=True,
            )
            _ax_click(
                probe,
                ax_id="tether.project_form.save",
                any_match="Save Project|Save|保存项目|保存",
                role="AXButton",
                timeout=3.0,
                check=True,
            )
            _snapshot_wait(
                ipc,
                lambda s: any(p.get("name") == "NavProject" for p in s.get("projects", [])),
                description="NavProject created in snapshot",
            )

            # Bind sessions and drive tasks into Attention and In Review
            ipc.mcp_bind_session("Nav Attention Item", "nav-s1", "codex", check=True)
            ipc.mcp_report_status("nav-s1", "codex", "waiting_input", hint="Needs approval", check=True)
            ipc.mcp_bind_session("Nav Review Item", "nav-s2", "codex", check=True)
            ipc.mcp_report_status("nav-s2", "codex", "turn_done", hint="Done PR", check=True)

            nav_targets = [
                ("Attention|待介入|待处理", "Nav Attention Item"),
                ("In Review|待验收", "Nav Review Item"),
                ("Inbox|收件箱", None),
                ("NavProject", None),
                ("Wild Sessions|Unbound Sessions|未绑定会话|野生会话|发现会话", None),
                ("Settings|Preferences|设置|偏好设置", None),
            ]
            for match_expr, expected_text in nav_targets:
                probe.click(any_match=match_expr, timeout=4.0, check=True)
                time.sleep(0.2)
                rows = probe.dump_texts()
                self.assertGreater(len(rows), 0, f"Empty view after clicking {match_expr}")
                if expected_text:
                    joined = " ".join(
                        str(r.get(k) or "") for r in rows for k in ("title", "value", "description")
                    )
                    self.assertIn(expected_text, joined)

            # Toggle List <-> Board view
            probe.click(any_match="Attention|待介入|待处理", timeout=4.0, check=True)
            probe.click(any_match="Board|看板", timeout=4.0, check=True)
            board_rows = probe.dump_texts()
            self.assertGreater(len(board_rows), 0)
            probe.click(any_match="List|列表", timeout=4.0, check=True)

            # Verify scope guardrails (F24): no embedded terminal/chat/DAG/V0.2 adapters
            all_rows = probe.dump_texts()
            full_ui_text = " ".join(
                str(r.get(k) or "") for r in all_rows for k in ("id", "title", "value", "description")
            ).lower()
            for forbidden in ("embedded terminal", "dag editor", "claude code", "opencode", "ssh -l"):
                self.assertNotIn(forbidden, full_ui_text, f"Scope guardrail violated: found {forbidden!r}")

    def test_s10_bilingual_en_zh_runtime_switch_zero_clipping(self) -> None:
        """Scenario 10: Bilingual runtime switching en-US <-> zh-CN across Menu Bar, Popover, 3-Column Window, Quick Add, Settings with dump_texts + check_bounds."""
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app(wait_for_ipc=True)
            probe = env.ax_probe()
            _require_ax_trusted(probe)

            _open_main_window(probe)
            _ax_click(
                probe,
                ax_id="tether.sidebar.settings",
                any_match="Settings|Preferences|设置|偏好设置",
                timeout=4.0,
                check=True,
            )

            # 1. Verify English mode (en-US)
            probe.click(any_match="English|en-US", timeout=3.0, check=True)
            time.sleep(0.3)
            en_rows = probe.dump_texts(include_menubar=True)
            en_text = " ".join(str(r.get(k) or "") for r in en_rows for k in ("title", "value", "description"))
            self.assertRegex(en_text, r"Attention|In Review|Inbox|Settings")
            self.assertEqual(_find_raw_i18n_keys(en_rows), [], "Found raw i18n keys in en-US")
            _assert_bounds_clean(probe, label="MainWindow(en-US)")

            _open_popover(probe)
            en_pop_rows = probe.dump_texts()
            self.assertEqual(_find_raw_i18n_keys(en_pop_rows), [], "Raw i18n keys in Popover(en-US)")
            _assert_bounds_clean(probe, label="Popover(en-US)")

            # 2. Runtime switch to Chinese (zh-CN)
            _open_main_window(probe)
            _ax_click(
                probe,
                ax_id="tether.sidebar.settings",
                any_match="Settings|Preferences|设置|偏好设置",
                timeout=4.0,
                check=True,
            )
            probe.click(any_match="简体中文|中文|zh-CN", timeout=4.0, check=True)
            time.sleep(0.4)

            zh_rows = probe.dump_texts(include_menubar=True)
            zh_text = " ".join(str(r.get(k) or "") for r in zh_rows for k in ("title", "value", "description"))
            self.assertIsNotNone(_CJK_RE.search(zh_text), f"Expected Chinese localized strings, got: {zh_text[:400]}")
            self.assertRegex(zh_text, r"待介入|待处理|待验收|收件箱|设置")
            self.assertEqual(_find_raw_i18n_keys(zh_rows), [], "Found raw i18n keys in zh-CN")
            _assert_bounds_clean(probe, label="MainWindow(zh-CN)")

            _close_popover_if_open(probe)
            _open_popover(probe)
            zh_pop_rows = probe.dump_texts()
            self.assertEqual(_find_raw_i18n_keys(zh_pop_rows), [], "Raw i18n keys in Popover(zh-CN)")
            _assert_bounds_clean(probe, label="Popover(zh-CN)")

            # Open Quick Add in zh-CN and verify window/element presence BEFORE dump_texts + check_bounds
            _ax_click(
                probe,
                ax_id="tether.popover.quick_add",
                any_match="Quick Add|快速录入|快速创建|快速添加|新建待办",
                role="AXButton",
                timeout=4.0,
                check=True,
            )
            qa_win_title = _wait_for_quick_add_window(probe)
            zh_qa_rows = probe.dump_texts(window_title=qa_win_title)
            self.assertGreater(len(zh_qa_rows), 0, "Expected Quick Add AX rows in zh-CN")
            self.assertEqual(_find_raw_i18n_keys(zh_qa_rows), [], "Raw i18n keys in QuickAdd(zh-CN)")
            _assert_bounds_clean(probe, window_title=qa_win_title, label="QuickAdd(zh-CN)")

            # 3. Switch back to en-US to verify bidirectional runtime switch
            _open_main_window(probe)
            _ax_click(
                probe,
                ax_id="tether.sidebar.settings",
                any_match="Settings|设置",
                timeout=4.0,
                check=True,
            )
            probe.click(any_match="English|en-US", timeout=4.0, check=True)
            time.sleep(0.3)
            back_en = " ".join(
                str(r.get(k) or "") for r in probe.dump_texts() for k in ("title", "value", "description")
            )
            self.assertRegex(back_en, r"Attention|In Review|Inbox|Settings")

    def test_s11_light_and_dark_appearance_ax_bounds_qa(self) -> None:
        """Scenario 11: Light & Dark appearance rendering & AxProbe.check_bounds() verification across main views."""
        with IsolatedTetherEnv() as env:
            env.require_binaries(need_app=True, need_cli=True)
            env.start_app(wait_for_ipc=True)
            probe = env.ax_probe()
            _require_ax_trusted(probe)

            # Light mode verification (via in-app appearance control or -AppleInterfaceStyle Light)
            probe = _apply_theme_mode(env, probe, "light")
            time.sleep(0.3)
            probe.click(any_match="Attention|待介入|待处理", timeout=3.0, check=True)
            _assert_bounds_clean(probe, label="MainWindow(Light)")
            _close_popover_if_open(probe)
            _open_popover(probe)
            _assert_bounds_clean(probe, label="Popover(Light)")

            # Dark mode verification (via in-app appearance selector or -AppleInterfaceStyle Dark)
            probe = _apply_theme_mode(env, probe, "dark")
            time.sleep(0.3)
            probe.click(any_match="Attention|待介入|待处理", timeout=3.0, check=True)
            _assert_bounds_clean(probe, label="MainWindow(Dark)")
            _close_popover_if_open(probe)
            _open_popover(probe)
            _assert_bounds_clean(probe, label="Popover(Dark)")
