from __future__ import annotations

import sys
from pathlib import Path

E2E_DIR = Path(__file__).resolve().parents[1]
if str(E2E_DIR) not in sys.path:
    sys.path.insert(0, str(E2E_DIR))

import hashlib
import json
import os
import re
import shutil
import signal
import sqlite3
import subprocess
import tempfile
import time
import unittest
from typing import Any, Optional

from helpers import (
    THIRD_PARTY_HOOKS_FIXTURE,
    AxProbe,
    BinaryPaths,
    IpcClient,
    IpcError,
    discover_binaries,
    make_short_socket_path,
)


_RAW_I18N_KEY_RE = re.compile(r"^[a-z][a-z0-9_]*(\.[a-z0-9_]+){1,}$")
_CJK_RE = re.compile(r"[\u4e00-\u9fff]")


def _require_real_binaries() -> BinaryPaths:
    bins = discover_binaries()
    exe = bins.app_executable
    if exe is None or not exe.is_file() or not os.access(exe, os.X_OK):
        raise AssertionError(
            f"Missing required Tether.app executable at {exe} (real-client Tier 4 requires built app)"
        )
    cli = bins.cli_path
    if cli is None or not cli.is_file() or not os.access(cli, os.X_OK):
        raise AssertionError(
            f"Missing required tether CLI binary at {cli} (real-client Tier 4 requires built CLI)"
        )
    return bins


class _RealHomeIsolatedAppEnv:
    """Launches Tether.app with real HOME for read-only discovery while isolating DB & socket."""

    def __init__(self, bins: BinaryPaths) -> None:
        self.bins = bins
        self.real_home = Path.home()
        self.tmp_root = Path(tempfile.mkdtemp(prefix="te2e_real_"))
        self.db_path = self.tmp_root / "db" / "tether.sqlite"
        self.db_path.parent.mkdir(parents=True, exist_ok=True)
        self.socket_path = make_short_socket_path("te2e_real")
        self.stdout_log = self.tmp_root / "app.stdout.log"
        self.stderr_log = self.tmp_root / "app.stderr.log"
        self.proc: Optional[subprocess.Popen[bytes]] = None
        self._stdout_fh: Any = None
        self._stderr_fh: Any = None

    def __enter__(self) -> _RealHomeIsolatedAppEnv:
        return self

    def __exit__(self, exc_type: Any, exc: Any, tb: Any) -> None:
        self.stop()
        shutil.rmtree(self.tmp_root, ignore_errors=True)

    def env(self, extra: Optional[dict[str, str]] = None) -> dict[str, str]:
        merged = os.environ.copy()
        merged["HOME"] = str(self.real_home)
        merged["TETHER_HOME"] = str(self.tmp_root)
        merged["TETHER_E2E_ISOLATED"] = "1"
        merged["TETHER_DB_PATH"] = str(self.db_path)
        merged["TETHER_SOCKET_PATH"] = str(self.socket_path)
        merged["CODEX_HOME"] = str(self.real_home / ".codex")
        merged.setdefault("TETHER_TEST_NO_ACTIVATE", "1")
        merged.setdefault("TETHER_DEFAULT_LANG", "en")
        if extra:
            merged.update(extra)
        return merged

    def start(self, timeout: float = 12.0, args: Optional[list[str]] = None) -> subprocess.Popen[bytes]:
        assert self.bins.app_executable is not None
        self.socket_path.unlink(missing_ok=True)
        self._stdout_fh = self.stdout_log.open("ab")
        self._stderr_fh = self.stderr_log.open("ab")
        cmd = [str(self.bins.app_executable), *(args or [])]
        self.proc = subprocess.Popen(
            cmd,
            stdout=self._stdout_fh,
            stderr=self._stderr_fh,
            env=self.env(),
            cwd=str(self.tmp_root),
        )
        deadline = time.monotonic() + timeout
        client = IpcClient(self.socket_path, timeout=0.5)
        while time.monotonic() < deadline:
            rc = self.proc.poll()
            if rc is not None:
                raise RuntimeError(
                    f"Tether.app exited prematurely rc={rc}: {self.read_stderr()}"
                )
            if self.socket_path.exists():
                try:
                    client.ping(check=True)
                    return self.proc
                except (IpcError, OSError):
                    pass
            time.sleep(0.05)
        raise TimeoutError(f"Timed out waiting for Tether IPC at {self.socket_path}: {self.read_stderr()}")

    def stop(self) -> Optional[int]:
        rc: Optional[int] = None
        if self.proc is not None:
            if self.proc.poll() is None:
                try:
                    self.proc.send_signal(signal.SIGTERM)
                    rc = self.proc.wait(timeout=5.0)
                except subprocess.TimeoutExpired:
                    self.proc.kill()
                    rc = self.proc.wait(timeout=2.0)
            else:
                rc = self.proc.returncode
            self.proc = None
        for fh in (self._stdout_fh, self._stderr_fh):
            if fh is not None:
                try:
                    fh.close()
                except OSError:
                    pass
        self._stdout_fh = None
        self._stderr_fh = None
        self.socket_path.unlink(missing_ok=True)
        return rc

    def restart(self, args: Optional[list[str]] = None) -> subprocess.Popen[bytes]:
        self.stop()
        return self.start(args=args)

    def ipc(self) -> IpcClient:
        return IpcClient(self.socket_path, timeout=4.0)

    def ax_probe(self) -> AxProbe:
        return AxProbe(pid=self.proc.pid if self.proc is not None else None)

    def read_stderr(self) -> str:
        return self.stderr_log.read_text(encoding="utf-8", errors="replace") if self.stderr_log.exists() else ""


def _sha256_if_exists(path: Path) -> Optional[str]:
    if not path.is_file():
        return None
    return hashlib.sha256(path.read_bytes()).hexdigest()


def _dir_mtime_ns(path: Path) -> Optional[int]:
    if not path.exists():
        return None
    return path.stat().st_mtime_ns


def _is_pid_alive(pid: int) -> bool:
    if pid <= 0:
        return False
    try:
        os.kill(pid, 0)
        return True
    except ProcessLookupError:
        return False
    except PermissionError:
        return True


def _find_raw_i18n_keys(rows: list[dict[str, Any]]) -> list[str]:
    bad: list[str] = []
    for row in rows:
        for field in ("title", "value", "description"):
            val = row.get(field)
            if isinstance(val, str):
                text = val.strip()
                if text and not text.startswith(("http://", "https://", "codex://", "antigravity://", "/")):
                    if _RAW_I18N_KEY_RE.match(text):
                        bad.append(f"{field}={text!r}")
    return bad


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

    probe.find(
        any_match="Create & Dispatch|创建并派发|What needs|待办内容|Quick Add|快速创建|快速添加",
        timeout=4.0,
        check=True,
    )
    return None


def _open_popover_real(probe: AxProbe) -> None:
    existing = probe.find(ax_id="tether.popover.root", timeout=0.2, check=False)
    if isinstance(existing, dict) and existing.get("role"):
        return
    probe.click_menubar(any_match="🔔|⚡|✅|Tether", index=0, check=True)
    probe.find(ax_id="tether.popover.root", timeout=3.0, check=True)
    time.sleep(0.15)


def _open_main_window_real(probe: AxProbe) -> None:
    windows = probe.list_windows(check=False)
    for win in windows:
        frame = win.get("frame") or {}
        if frame.get("width", 0) >= 500 and frame.get("height", 0) >= 350:
            return
    _open_popover_real(probe)
    clicked = probe.click(
        ax_id="tether.popover.open_main_window",
        role="AXButton",
        timeout=4.0,
        check=False,
    )
    if not clicked.get("clicked"):
        probe.click(
            any_match="Open Main Window|Main Window|Show Main Window|打开主窗口|主窗口",
            timeout=4.0,
            check=False,
        )
    probe.wait_window(timeout=8.0, check=True)


def _apply_theme_mode_real(env: _RealHomeIsolatedAppEnv, probe: AxProbe, mode: str) -> AxProbe:
    assert mode in ("light", "dark")
    theme_match = "Light|浅色" if mode == "light" else "Dark|深色"
    style_arg = "Light" if mode == "light" else "Dark"

    _open_main_window_real(probe)
    if not probe.click(ax_id="tether.sidebar.settings", timeout=1.0, check=False).get("clicked"):
        probe.click(any_match="Settings|Preferences|设置|偏好设置", timeout=4.0, check=True)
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

    env.restart(args=["-AppleInterfaceStyle", style_arg])
    new_probe = env.ax_probe()
    _open_main_window_real(new_probe)
    return new_probe


class TestTier4RealClientsAndUiQa(unittest.TestCase):
    """Tier 4 Scenario 12: Live host real-client read-only discovery & full `.app` AX/i18n/theme QA."""

    @unittest.skipUnless(
        os.environ.get("TETHER_E2E_INCLUDE_REAL_CLIENTS") == "1",
        "Requires --include-real-clients",
    )
    def test_s12a_restart_persistence_and_real_antigravity_discovery(self) -> None:
        """Scenario 12A: Restart persistence (F2) + real host Antigravity (hub_*.json JSON pid/httpPort, immutable=1 DB, app_storage) read-only discovery."""
        bins = _require_real_binaries()
        real_home = Path.home()
        real_tether_dir = real_home / "Library" / "Application Support" / "Tether"
        tether_dir_mtime_before = _dir_mtime_ns(real_tether_dir)

        agy_dir = real_home / ".gemini" / "antigravity"
        agy_db = agy_dir / "conversation_summaries.db"
        hub_files = sorted((agy_dir / "daemon").glob("hub_*.json")) if (agy_dir / "daemon").is_dir() else []

        live_hubs: list[dict[str, Any]] = []
        for hf in hub_files:
            data = json.loads(hf.read_text(encoding="utf-8"))
            pid = int(data.get("pid", -1))
            http_port = int(data.get("httpPort", 0))
            if pid > 0 and http_port > 0 and _is_pid_alive(pid):
                live_hubs.append(data)

        agy_summary_count = 0
        if agy_db.is_file():
            with sqlite3.connect(f"file:{agy_db}?immutable=1", uri=True, timeout=5.0) as conn:
                agy_summary_count = int(conn.execute("SELECT COUNT(*) FROM conversation_summaries").fetchone()[0])

        app_storage_path = real_home / "Library" / "Application Support" / "Antigravity" / "app_storage.json"
        if app_storage_path.is_file():
            app_storage = json.loads(app_storage_path.read_text(encoding="utf-8"))
            for json_in_json_key in ("projectsOrder", "ssh.recentHosts", "ssh.recentConnections"):
                if isinstance(app_storage.get(json_in_json_key), str):
                    json.loads(app_storage[json_in_json_key])

        with _RealHomeIsolatedAppEnv(bins) as env:
            env.start()
            ipc = env.ipc()

            # Verify F2 persistence across restart using isolated TETHER_DB_PATH
            persist_title = "Scenario12A Restart Persistence Check"
            ipc.call("create_todo", {"title": persist_title}, raise_on_error=True)
            ipc.mcp_bind_session(
                task_id_or_title=persist_title,
                external_session_id="s12a-persist-sess",
                agent_type="codex",
                workspace_path=str(env.tmp_root),
                label="persist-check",
                check=True,
            )
            snap_before = ipc.get_snapshot(check=True)
            self.assertTrue(any(t.get("title") == persist_title for t in snap_before.get("tasks", [])))

            env.restart()
            ipc = env.ipc()
            # Bounded polling for persisted task and Antigravity wild session discovery
            deadline = time.monotonic() + 5.0
            snap_after = ipc.get_snapshot(check=True)
            while time.monotonic() < deadline:
                snap_after = ipc.get_snapshot(check=True)
                has_persisted = any(t.get("title") == persist_title for t in snap_after.get("tasks", []))
                has_agy_wild = any(
                    w.get("agent_type") == "antigravity"
                    for w in snap_after.get("wild_sessions", [])
                )
                if has_persisted and (not (live_hubs or agy_summary_count > 0) or has_agy_wild):
                    break
                time.sleep(0.1)

            self.assertTrue(
                any(t.get("title") == persist_title for t in snap_after.get("tasks", [])),
                "Task did not persist across Tether.app restart",
            )

            # Assert non-empty Antigravity discovery when host DB/hub has records
            if live_hubs or agy_summary_count > 0:
                agy_wild = [
                    w for w in snap_after.get("wild_sessions", [])
                    if w.get("agent_type") == "antigravity"
                ]
                self.assertGreater(
                    len(agy_wild),
                    0,
                    f"Host Antigravity has live_hubs={len(live_hubs)}, summaries={agy_summary_count}, "
                    f"but Tether discovered 0 antigravity wild_sessions",
                )

        self.assertEqual(
            _dir_mtime_ns(real_tether_dir),
            tether_dir_mtime_before,
            "Real ~/Library/Application Support/Tether/ must NEVER be modified!",
        )

    @unittest.skipUnless(
        os.environ.get("TETHER_E2E_INCLUDE_REAL_CLIENTS") == "1",
        "Requires --include-real-clients",
    )
    def test_s12b_real_codex_readonly_discovery_and_safe_hooks_dryrun(self) -> None:
        """Scenario 12B: Real host Codex (state_5.sqlite immutable=1, session_index.jsonl, .codex-global-state.json) discovery + temp-copy hooks.json verification."""
        bins = _require_real_binaries()
        real_home = Path.home()
        real_tether_dir = real_home / "Library" / "Application Support" / "Tether"
        tether_dir_mtime_before = _dir_mtime_ns(real_tether_dir)

        codex_dir = real_home / ".codex"
        codex_db = codex_dir / "state_5.sqlite"
        codex_hooks = codex_dir / "hooks.json"
        codex_global = codex_dir / ".codex-global-state.json"
        codex_index = codex_dir / "session_index.jsonl"
        hooks_sha_before = _sha256_if_exists(codex_hooks)

        # Codex.app is optional; codex CLI or ~/.codex/ may be present
        _codex_app_exists = Path("/Applications/Codex.app").exists()
        _codex_cli = shutil.which("codex")

        active_thread_count = 0
        if codex_db.is_file():
            with sqlite3.connect(f"file:{codex_db}?immutable=1", uri=True, timeout=5.0) as conn:
                rows = conn.execute(
                    "SELECT id, source, archived FROM threads WHERE archived = 0"
                ).fetchall()
                active_thread_count = len(rows)

        remote_project_count = 0
        if codex_global.is_file():
            gdata = json.loads(codex_global.read_text(encoding="utf-8"))
            remote_project_count = len(gdata.get("remote-projects") or [])

        if codex_index.is_file():
            for line in codex_index.read_text(encoding="utf-8").splitlines():
                if line.strip():
                    json.loads(line)

        with _RealHomeIsolatedAppEnv(bins) as env:
            env.start()
            ipc = env.ipc()
            deadline = time.monotonic() + 5.0
            snap = ipc.get_snapshot(check=True)
            while time.monotonic() < deadline:
                snap = ipc.get_snapshot(check=True)
                has_codex_wild = any(
                    w.get("agent_type") == "codex"
                    for w in snap.get("wild_sessions", [])
                )
                if not (active_thread_count > 0 or remote_project_count > 0) or has_codex_wild:
                    break
                time.sleep(0.1)

            if active_thread_count > 0 or remote_project_count > 0:
                codex_wild = [
                    w for w in snap.get("wild_sessions", [])
                    if w.get("agent_type") == "codex"
                ]
                self.assertGreater(
                    len(codex_wild),
                    0,
                    f"Host Codex has active_threads={active_thread_count}, remote_projects={remote_project_count}, "
                    f"codex_cli={_codex_cli}, codex_app={_codex_app_exists}, but discovered 0 codex wild_sessions",
                )

            # Non-destructive temporary-copy test of install-codex-hooks
            tmp_hooks_dir = env.tmp_root / "hooks_dryrun"
            tmp_hooks_dir.mkdir(parents=True, exist_ok=True)
            tmp_hooks_path = tmp_hooks_dir / "hooks.json"
            if codex_hooks.is_file():
                shutil.copy2(codex_hooks, tmp_hooks_path)
            else:
                tmp_hooks_path.write_text(json.dumps(THIRD_PARTY_HOOKS_FIXTURE, indent=2), encoding="utf-8")
            orig_copy_doc = json.loads(tmp_hooks_path.read_text(encoding="utf-8"))

            assert bins.cli_path is not None
            proc = subprocess.run(
                [str(bins.cli_path), "install-codex-hooks", "--hooks-path", str(tmp_hooks_path)],
                capture_output=True,
                text=True,
                env=env.env(),
                timeout=10,
                check=False,
            )
            self.assertEqual(proc.returncode, 0, f"install-codex-hooks failed on temp copy: {proc.stderr}")
            backups = [p for p in tmp_hooks_dir.iterdir() if p.name != "hooks.json" and "hooks.json" in p.name]
            self.assertGreaterEqual(len(backups), 1, "Expected backup file for temp hooks.json copy")
            merged = json.loads(tmp_hooks_path.read_text(encoding="utf-8"))
            for ev, entries in orig_copy_doc.get("hooks", {}).items():
                for entry in entries:
                    for h in entry.get("hooks", []):
                        cmd = h.get("command")
                        if cmd:
                            merged_cmds = [
                                mh.get("command")
                                for me in merged.get("hooks", {}).get(ev, [])
                                for mh in me.get("hooks", [])
                            ]
                            self.assertIn(cmd, merged_cmds, f"Existing hook lost in merge for {ev}")

        self.assertEqual(
            _sha256_if_exists(codex_hooks),
            hooks_sha_before,
            "Real ~/.codex/hooks.json must NEVER be modified!",
        )
        self.assertEqual(
            _dir_mtime_ns(real_tether_dir),
            tether_dir_mtime_before,
            "Real ~/Library/Application Support/Tether/ must NEVER be modified!",
        )

    @unittest.skipUnless(
        os.environ.get("TETHER_E2E_INCLUDE_REAL_CLIENTS") == "1",
        "Requires --include-real-clients",
    )
    def test_s12c_launched_app_live_ui_ax_i18n_theme_qa(self) -> None:
        """Scenario 12C: Launched build/Tether.app full live interactive AX QA (Menu Bar -> Popover -> 3-Column Window -> Quick Add -> zh-CN/en-US -> Light/Dark -> check_bounds)."""
        bins = _require_real_binaries()
        assert bins.app_bundle is not None

        sign_proc = subprocess.run(
            ["codesign", "--verify", "--deep", "--strict", str(bins.app_bundle)],
            capture_output=True,
            text=True,
            timeout=20,
            check=False,
        )
        self.assertEqual(sign_proc.returncode, 0, f"codesign verify failed: {sign_proc.stderr}")

        # Strict Accessibility permission check when running live QA
        AxProbe().check_trusted(strict=True)

        real_tether_dir = Path.home() / "Library" / "Application Support" / "Tether"
        tether_dir_mtime_before = _dir_mtime_ns(real_tether_dir)

        with _RealHomeIsolatedAppEnv(bins) as env:
            env.start()
            probe = env.ax_probe()

            # 1. Menu Bar capsule & Popover
            mb = probe.menubar_status(timeout=8.0, check=True)
            self.assertTrue(mb.get("found"))
            _open_popover_real(probe)
            pop_bounds = probe.check_bounds(check=False)
            self.assertTrue(pop_bounds.get("ok"), f"Popover bounds failed: {pop_bounds}")
            self.assertEqual(pop_bounds.get("clipped_count"), 0)

            # 2. 3-Column Main Window navigation
            _open_main_window_real(probe)
            for sidebar_item in (
                "Attention|待介入|待处理",
                "In Review|待验收",
                "Inbox|收件箱",
            ):
                probe.click(any_match=sidebar_item, timeout=4.0, check=True)
                time.sleep(0.15)
                win_bounds = probe.check_bounds(check=False)
                self.assertTrue(win_bounds.get("ok"), f"Bounds failed on {sidebar_item}: {win_bounds}")
                self.assertEqual(win_bounds.get("clipped_count"), 0)

            # Verify Projects section header and exercise New Project sheet
            probe.find(any_match="Projects|项目", timeout=4.0, check=True)
            if not probe.click(ax_id="tether.sidebar.new_project", role="AXButton", timeout=1.0, check=False).get("clicked"):
                probe.click(any_match="New Project|新建项目", role="AXButton", timeout=4.0, check=True)
            time.sleep(0.15)
            proj_bounds = probe.check_bounds(check=False)
            self.assertTrue(proj_bounds.get("ok"), f"Bounds failed on New Project sheet: {proj_bounds}")
            self.assertEqual(proj_bounds.get("clipped_count"), 0)
            probe.click(any_match="Cancel|取消", role="AXButton", timeout=4.0, check=True)
            time.sleep(0.15)

            for sidebar_item in (
                "Wild Sessions|未绑定会话|野生会话|发现会话",
                "Settings|Preferences|设置|偏好设置",
            ):
                probe.click(any_match=sidebar_item, timeout=4.0, check=True)
                time.sleep(0.15)
                win_bounds = probe.check_bounds(check=False)
                self.assertTrue(win_bounds.get("ok"), f"Bounds failed on {sidebar_item}: {win_bounds}")
                self.assertEqual(win_bounds.get("clipped_count"), 0)

            # 3. Bilingual en-US <-> zh-CN runtime switch QA
            probe.click(any_match="简体中文|中文|zh-CN", timeout=4.0, check=True)
            time.sleep(0.35)
            zh_rows = probe.dump_texts(include_menubar=True)
            zh_text = " ".join(str(r.get(k) or "") for r in zh_rows for k in ("title", "value", "description"))
            self.assertIsNotNone(_CJK_RE.search(zh_text))
            self.assertEqual(_find_raw_i18n_keys(zh_rows), [])
            zh_bounds = probe.check_bounds(check=False)
            self.assertTrue(zh_bounds.get("ok"), f"zh-CN bounds failed: {zh_bounds}")
            self.assertEqual(zh_bounds.get("clipped_count"), 0)

            probe.click(any_match="English|en-US", timeout=4.0, check=True)
            time.sleep(0.35)
            en_rows = probe.dump_texts(include_menubar=True)
            self.assertEqual(_find_raw_i18n_keys(en_rows), [])
            en_bounds = probe.check_bounds(check=False)
            self.assertTrue(en_bounds.get("ok"), f"en-US bounds failed: {en_bounds}")
            self.assertEqual(en_bounds.get("clipped_count"), 0)

            # 4. Light & Dark appearance bounds check (verified UI click or -AppleInterfaceStyle restart)
            for mode in ("light", "dark"):
                probe = _apply_theme_mode_real(env, probe, mode)
                time.sleep(0.25)
                t_bounds = probe.check_bounds(check=False)
                self.assertTrue(t_bounds.get("ok") is True, f"Theme {mode} bounds failed: {t_bounds}")
                self.assertEqual(t_bounds.get("clipped_count"), 0)

            # 5. Quick Add check (require click=True & Quick Add window/element present BEFORE dump_texts + check_bounds)
            _open_popover_real(probe)
            if not probe.click(ax_id="tether.popover.quick_add", role="AXButton", timeout=1.0, check=False).get("clicked"):
                probe.click(
                    any_match="Quick Add|快速录入|快速创建|快速添加|新建待办",
                    role="AXButton",
                    timeout=4.0,
                    check=True,
                )
            qa_win_title = _wait_for_quick_add_window(probe)
            qa_rows = probe.dump_texts(window_title=qa_win_title)
            self.assertGreater(len(qa_rows), 0, "Expected Quick Add AX rows")
            self.assertEqual(_find_raw_i18n_keys(qa_rows), [], f"Raw i18n keys in Quick Add: {qa_rows}")
            qa_bounds = probe.check_bounds(window_title=qa_win_title, check=False)
            self.assertTrue(qa_bounds.get("ok") is True, f"Quick Add bounds failed: {qa_bounds}")
            self.assertEqual(qa_bounds.get("clipped_count"), 0, f"Quick Add had clipped elements: {qa_bounds}")

            rc = env.stop()
            self.assertIn(rc, (0, -15, 143))

        self.assertEqual(
            _dir_mtime_ns(real_tether_dir),
            tether_dir_mtime_before,
            "Real ~/Library/Application Support/Tether/ must NEVER be modified!",
        )
