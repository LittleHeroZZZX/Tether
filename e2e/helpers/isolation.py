from __future__ import annotations

import json
import os
import shutil
import signal
import subprocess
import tempfile
import threading
import time
import uuid
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Iterator, Optional, Union

from .ipc_client import IpcClient, IpcError


_SOCK_COUNTER_LOCK = threading.Lock()
_SOCK_COUNTER = 0
_AX_BUILD_LOCK = threading.Lock()


@dataclass
class BinaryPaths:
    app_bundle: Optional[Path]
    app_executable: Optional[Path]
    cli_path: Optional[Path]
    ctl_path: Optional[Path]
    mcp_path: Optional[Path]


@dataclass
class CommandResult:
    returncode: int
    stdout: str
    stderr: str
    elapsed_ms: float

    def __iter__(self) -> Iterator[Any]:
        yield self.returncode
        yield self.stdout
        yield self.stderr
        yield self.elapsed_ms


def make_short_socket_path(prefix: str = "te2e") -> Path:
    """Create a unique AF_UNIX socket path under /tmp strictly shorter than 96 UTF-8 bytes."""
    global _SOCK_COUNTER
    with _SOCK_COUNTER_LOCK:
        _SOCK_COUNTER += 1
        idx = _SOCK_COUNTER
    rand4 = uuid.uuid4().hex[:4]
    sock_path = Path(f"/tmp/{prefix}_{os.getpid()}_{idx}_{rand4}.sock")
    assert len(str(sock_path).encode("utf-8")) < 96, f"Socket path too long: {sock_path}"
    return sock_path


def _default_repo_root() -> Path:
    return Path(__file__).resolve().parents[2]


def _has_exact_case_entry(path: Path) -> bool:
    try:
        entries = os.listdir(path.parent)
    except OSError:
        return False
    return path.name in entries


def _is_distinct_executable(candidate: Path, other: Optional[Path]) -> bool:
    if not candidate.is_file() or not os.access(candidate, os.X_OK):
        return False
    if not _has_exact_case_entry(candidate):
        return False
    if other is not None and other.exists():
        try:
            if os.path.samefile(candidate, other):
                return False
        except OSError:
            pass
    return True


def discover_binaries(
    repo_root: Optional[Union[str, Path]] = None,
    app_path: Optional[Union[str, Path]] = None,
    cli_path: Optional[Union[str, Path]] = None,
    use_env: bool = True,
) -> BinaryPaths:
    root = Path(repo_root) if repo_root is not None else _default_repo_root()

    explicit_app = app_path or (
        (os.environ.get("TETHER_E2E_APP_PATH") or os.environ.get("TETHER_APP_PATH"))
        if use_env
        else None
    )
    if explicit_app:
        candidate_app = Path(explicit_app)
        if candidate_app.is_file():
            app_executable: Optional[Path] = candidate_app
            app_bundle: Optional[Path] = (
                candidate_app.parents[2]
                if len(candidate_app.parents) >= 3 and candidate_app.parents[2].suffix == ".app"
                else None
            )
        else:
            app_bundle = candidate_app
            app_executable = candidate_app / "Contents" / "MacOS" / "Tether"
    else:
        app_bundle = root / "build" / "Tether.app"
        app_executable = app_bundle / "Contents" / "MacOS" / "Tether"

    explicit_cli = cli_path or (
        (os.environ.get("TETHER_E2E_CLI_PATH") or os.environ.get("TETHER_CLI_PATH"))
        if use_env
        else None
    )
    if explicit_cli:
        resolved_cli: Optional[Path] = Path(explicit_cli)
    else:
        candidates: list[Path] = []
        if app_bundle is not None:
            candidates.append(app_bundle / "Contents" / "MacOS" / "tether")
            candidates.append(app_bundle / "Contents" / "Helpers" / "tether")
        if app_executable is not None:
            sibling_cli = app_executable.parent / "tether"
            if sibling_cli not in candidates:
                candidates.append(sibling_cli)
        candidates.extend(
            [
                root / "build" / "bin" / "tether",
                root / ".build" / "release" / "tether",
                root / ".build" / "debug" / "tether",
            ]
        )
        resolved_cli = next(
            (c for c in candidates if _is_distinct_executable(c, app_executable)),
            None,
        )

    ctl_path: Optional[Path] = None
    mcp_path: Optional[Path] = None
    if resolved_cli is not None:
        cli_dir = resolved_cli.parent
        cand_ctl = cli_dir / "tether-ctl"
        cand_mcp = cli_dir / "tether-mcp"
        if _is_distinct_executable(cand_ctl, app_executable):
            ctl_path = cand_ctl
        if _is_distinct_executable(cand_mcp, app_executable):
            mcp_path = cand_mcp

    return BinaryPaths(
        app_bundle=app_bundle,
        app_executable=app_executable,
        cli_path=resolved_cli,
        ctl_path=ctl_path,
        mcp_path=mcp_path,
    )


def ensure_ax_probe(force_rebuild: bool = False) -> Path:
    """Compile e2e/helpers/ax_probe.swift to /tmp/te2e_ax_probe_<uid> if needed."""
    src_path = Path(__file__).resolve().parent / "ax_probe.swift"
    out_path = Path(f"/tmp/te2e_ax_probe_{os.getuid()}")
    with _AX_BUILD_LOCK:
        needs_build = force_rebuild or not out_path.is_file() or not os.access(out_path, os.X_OK)
        if not needs_build:
            if src_path.stat().st_mtime > out_path.stat().st_mtime:
                needs_build = True
        if needs_build:
            tmp_out = Path(f"/tmp/te2e_ax_probe_{os.getuid()}.{os.getpid()}.{uuid.uuid4().hex[:6]}")
            try:
                proc = subprocess.run(
                    ["swiftc", "-O", "-swift-version", "6", str(src_path), "-o", str(tmp_out)],
                    capture_output=True,
                    text=True,
                    timeout=120,
                    check=False,
                )
                if proc.returncode != 0:
                    raise RuntimeError(
                        f"swiftc failed compiling ax_probe.swift (rc={proc.returncode}):\n{proc.stderr}\n{proc.stdout}"
                    )
                os.replace(tmp_out, out_path)
                os.chmod(out_path, 0o755)
            finally:
                if tmp_out.exists():
                    tmp_out.unlink()
    return out_path


class AxProbe:
    """Python wrapper around compiled e2e/helpers/ax_probe.swift."""

    def __init__(
        self,
        pid: Optional[int] = None,
        bundle_id: str = "com.tether.app",
        app_name: Optional[str] = None,
        binary_path: Optional[Union[str, Path]] = None,
    ) -> None:
        self.pid = pid
        self.bundle_id = bundle_id
        self.app_name = app_name
        self.binary_path = Path(binary_path) if binary_path is not None else ensure_ax_probe()

    def _target_args(self) -> list[str]:
        if self.pid is not None:
            return ["--pid", str(self.pid)]
        if self.app_name is not None:
            return ["--app-name", self.app_name]
        return ["--bundle-id", self.bundle_id]

    def _run(
        self,
        subcommand: str,
        args: Optional[list[str]] = None,
        *,
        include_target: bool = True,
        check: bool = True,
        timeout: float = 20.0,
    ) -> Any:
        cmd = [str(self.binary_path), subcommand]
        if include_target:
            cmd.extend(self._target_args())
        if args:
            cmd.extend(args)

        probe_env = os.environ.copy()
        probe_env.setdefault("TETHER_TEST_NO_ACTIVATE", "1")
        proc = subprocess.run(
            cmd,
            capture_output=True,
            text=True,
            timeout=timeout,
            env=probe_env,
            check=False,
        )
        stdout = proc.stdout.strip()
        stderr = proc.stderr.strip()
        parsed: Any = None
        if stdout:
            try:
                parsed = json.loads(stdout)
            except json.JSONDecodeError as exc:
                if check:
                    raise RuntimeError(
                        f"ax_probe {subcommand} returned invalid JSON (rc={proc.returncode}): {stdout!r}; stderr={stderr!r}"
                    ) from exc

        if check and proc.returncode != 0:
            raise RuntimeError(
                f"ax_probe {subcommand} failed (rc={proc.returncode}): stdout={stdout!r}; stderr={stderr!r}"
            )
        return parsed

    def check_trusted(self, strict: bool = False) -> dict[str, Any]:
        args = ["--strict"] if strict else []
        res = self._run("check-trusted", args, include_target=False, check=strict)
        return dict(res) if isinstance(res, dict) else {"trusted": False}

    def list_windows(self, check: bool = True) -> list[dict[str, Any]]:
        res = self._run("list-windows", check=check)
        return list(res) if isinstance(res, list) else []

    def wait_window(
        self,
        title_contains: Optional[str] = None,
        ax_id: Optional[str] = None,
        timeout: float = 10.0,
        check: bool = True,
    ) -> dict[str, Any]:
        args = ["--timeout", str(timeout)]
        if title_contains:
            args.extend(["--title-contains", title_contains])
        if ax_id:
            args.extend(["--id", ax_id])
        res = self._run("wait-window", args, check=check, timeout=timeout + 5.0)
        return dict(res) if isinstance(res, dict) else {"found": False}

    def menubar_status(self, timeout: float = 5.0, check: bool = True) -> dict[str, Any]:
        args = ["--timeout", str(timeout)]
        res = self._run("menubar-status", args, check=check, timeout=timeout + 5.0)
        return dict(res) if isinstance(res, dict) else {"found": False, "items": []}

    def click_menubar(
        self,
        ax_id: Optional[str] = None,
        match: Optional[str] = None,
        any_match: Optional[str] = None,
        index: int = 0,
        check: bool = True,
    ) -> dict[str, Any]:
        args = ["--index", str(index)]
        if ax_id:
            args.extend(["--id", ax_id])
        if match:
            args.extend(["--match", match])
        if any_match:
            args.extend(["--any-match", any_match])
        res = self._run("click-menubar", args, check=check)
        return dict(res) if isinstance(res, dict) else {"clicked": False}

    @staticmethod
    def _match_args(
        ax_id: Optional[str] = None,
        id_contains: Optional[str] = None,
        match: Optional[str] = None,
        any_match: Optional[str] = None,
        role: Optional[str] = None,
        window_title: Optional[str] = None,
        window_id: Optional[str] = None,
        timeout: float = 0.0,
    ) -> list[str]:
        args: list[str] = []
        if ax_id:
            args.extend(["--id", ax_id])
        if id_contains:
            args.extend(["--id-contains", id_contains])
        if match:
            args.extend(["--match", match])
        if any_match:
            args.extend(["--any-match", any_match])
        if role:
            args.extend(["--role", role])
        if window_title:
            args.extend(["--window-title", window_title])
        if window_id:
            args.extend(["--window-id", window_id])
        if timeout > 0:
            args.extend(["--timeout", str(timeout)])
        return args

    def find(
        self,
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
        args = self._match_args(
            ax_id=ax_id,
            id_contains=id_contains,
            match=match,
            any_match=any_match,
            role=role,
            window_title=window_title,
            window_id=window_id,
            timeout=timeout,
        )
        if find_all:
            args.append("--all")
        return self._run("find", args, check=check, timeout=max(20.0, timeout + 5.0))

    def click(
        self,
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
        args = self._match_args(
            ax_id=ax_id,
            id_contains=id_contains,
            match=match,
            any_match=any_match,
            role=role,
            window_title=window_title,
            window_id=window_id,
            timeout=timeout,
        )
        if allow_cgevent:
            args.append("--allow-cgevent")
        res = self._run("click", args, check=check, timeout=max(20.0, timeout + 5.0))
        return dict(res) if isinstance(res, dict) else {"clicked": False}

    def set_value(
        self,
        value: str,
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
        args = self._match_args(
            ax_id=ax_id,
            id_contains=id_contains,
            match=match,
            any_match=any_match,
            role=role,
            window_title=window_title,
            window_id=window_id,
            timeout=timeout,
        )
        args.extend(["--value", value])
        if submit:
            args.append("--submit")
        res = self._run("set-value", args, check=check, timeout=max(20.0, timeout + 5.0))
        return dict(res) if isinstance(res, dict) else {"set": False}

    def dump_texts(
        self,
        window_title: Optional[str] = None,
        window_id: Optional[str] = None,
        include_menubar: bool = False,
        max_depth: int = 32,
        check: bool = True,
    ) -> list[dict[str, Any]]:
        args = ["--max-depth", str(max_depth)]
        if window_title:
            args.extend(["--window-title", window_title])
        if window_id:
            args.extend(["--window-id", window_id])
        if include_menubar:
            args.append("--include-menubar")
        res = self._run("dump-texts", args, check=check)
        return list(res) if isinstance(res, list) else []

    def check_bounds(
        self,
        window_title: Optional[str] = None,
        window_id: Optional[str] = None,
        check: bool = False,
    ) -> dict[str, Any]:
        args: list[str] = []
        if window_title:
            args.extend(["--window-title", window_title])
        if window_id:
            args.extend(["--window-id", window_id])
        res = self._run("check-bounds", args, check=check)
        return dict(res) if isinstance(res, dict) else {"ok": False}

    def resize_window(
        self,
        width: int,
        height: int,
        *,
        x: Optional[int] = None,
        y: Optional[int] = None,
        window_title: Optional[str] = None,
        window_id: Optional[str] = None,
        timeout: float = 3.0,
        check: bool = True,
    ) -> dict[str, Any]:
        args = ["--width", str(int(width)), "--height", str(int(height)), "--timeout", str(timeout)]
        if x is not None and y is not None:
            args.extend(["--x", str(int(x)), "--y", str(int(y))])
        if window_title:
            args.extend(["--window-title", window_title])
        if window_id:
            args.extend(["--window-id", window_id])
        res = self._run("resize-window", args, check=check, timeout=max(20.0, timeout + 5.0))
        return dict(res) if isinstance(res, dict) else {"ok": False, "resized": False}

    def close_window(
        self,
        *,
        window_title: Optional[str] = None,
        window_id: Optional[str] = None,
        timeout: float = 3.0,
        check: bool = True,
    ) -> dict[str, Any]:
        args = ["--timeout", str(timeout)]
        if window_title:
            args.extend(["--window-title", window_title])
        if window_id:
            args.extend(["--window-id", window_id])
        res = self._run("close-window", args, check=check, timeout=max(20.0, timeout + 5.0))
        return dict(res) if isinstance(res, dict) else {"ok": False, "closed": False}


class IsolatedTetherEnv:
    """Per-test isolated HOME, TETHER_DB_PATH, <96B TETHER_SOCKET_PATH, and process lifecycle."""

    def __init__(
        self,
        repo_root: Optional[Union[str, Path]] = None,
        app_path: Optional[Union[str, Path]] = None,
        cli_path: Optional[Union[str, Path]] = None,
        keep_on_failure: bool = False,
        use_env: Optional[bool] = None,
    ) -> None:
        self.repo_root = Path(repo_root) if repo_root is not None else _default_repo_root()
        resolved_use_env = (repo_root is None) if use_env is None else bool(use_env)
        self.keep_on_failure = keep_on_failure
        self.root_dir = Path(tempfile.mkdtemp(prefix="te2e_env_"))
        self.home_dir = self.root_dir / "home"
        self.app_support_dir = self.home_dir / "Library" / "Application Support" / "Tether"
        self.db_path = self.root_dir / "db" / "tether.sqlite"
        self.socket_path = make_short_socket_path("te2e")
        self.bin_dir = self.root_dir / "bin"
        self.binaries = discover_binaries(
            repo_root=self.repo_root,
            app_path=app_path,
            cli_path=cli_path,
            use_env=resolved_use_env,
        )
        self.app_process: Optional[subprocess.Popen[bytes]] = None
        self._stdout_fh: Any = None
        self._stderr_fh: Any = None
        self.app_stdout_log = self.root_dir / "app.stdout.log"
        self.app_stderr_log = self.root_dir / "app.stderr.log"
        self._cleaned = False
        self._ensure_dirs()

    def _ensure_dirs(self) -> None:
        self.app_support_dir.mkdir(parents=True, exist_ok=True)
        (self.home_dir / ".codex").mkdir(parents=True, exist_ok=True)
        (self.home_dir / ".gemini" / "antigravity" / "daemon").mkdir(parents=True, exist_ok=True)
        (self.home_dir / "Library" / "Application Support" / "Antigravity").mkdir(parents=True, exist_ok=True)
        self.db_path.parent.mkdir(parents=True, exist_ok=True)
        self.bin_dir.mkdir(parents=True, exist_ok=True)

    def __enter__(self) -> IsolatedTetherEnv:
        self._ensure_dirs()
        return self

    def __exit__(self, exc_type: Any, exc: Any, tb: Any) -> None:
        preserve = exc_type is not None and self.keep_on_failure
        self.cleanup(preserve_root=preserve)

    def _close_log_handles(self) -> None:
        for fh in (self._stdout_fh, self._stderr_fh):
            if fh is not None:
                try:
                    fh.close()
                except OSError:
                    pass
        self._stdout_fh = None
        self._stderr_fh = None

    def cleanup(self, preserve_root: bool = False) -> None:
        if self._cleaned:
            return
        self._cleaned = True
        try:
            self.stop_app()
        finally:
            self._close_log_handles()
            try:
                self.socket_path.unlink(missing_ok=True)
            except OSError:
                pass
            if not preserve_root:
                shutil.rmtree(self.root_dir, ignore_errors=True)

    def require_binaries(self, need_app: bool = True, need_cli: bool = True) -> BinaryPaths:
        if need_app:
            exe = self.binaries.app_executable
            if exe is None or not exe.is_file() or not os.access(exe, os.X_OK) or not _has_exact_case_entry(exe):
                raise AssertionError(
                    f"Missing required Tether.app executable at {exe} (never falling back to mocks)"
                )
        if need_cli:
            cli = self.binaries.cli_path
            if cli is None or not _is_distinct_executable(cli, self.binaries.app_executable):
                raise AssertionError(
                    f"Missing required tether CLI binary at {cli} (never falling back to mocks)"
                )
        return self.binaries

    def env(
        self,
        extra_env: Optional[dict[str, str]] = None,
        prepend_path: Optional[Union[str, Path]] = None,
    ) -> dict[str, str]:
        merged = os.environ.copy()
        merged["HOME"] = str(self.home_dir)
        merged["TETHER_HOME"] = str(self.home_dir)
        merged["TETHER_DB_PATH"] = str(self.db_path)
        merged["TETHER_SOCKET_PATH"] = str(self.socket_path)
        merged["CODEX_HOME"] = str(self.home_dir / ".codex")
        merged["TETHER_E2E_ISOLATED"] = "1"
        merged.setdefault("TETHER_TEST_NO_ACTIVATE", "1")
        merged.setdefault("TETHER_DEFAULT_LANG", "en")

        path_parts = [str(self.bin_dir)]
        if prepend_path is not None:
            path_parts.insert(0, str(prepend_path))
        existing_path = merged.get("PATH", "")
        if existing_path:
            path_parts.append(existing_path)
        merged["PATH"] = os.pathsep.join(path_parts)

        if extra_env:
            merged.update(extra_env)
        return merged

    def ipc_client(self, timeout: float = 3.0) -> IpcClient:
        return IpcClient(self.socket_path, timeout=timeout)

    def ax_probe(self) -> AxProbe:
        pid = self.app_process.pid if self.app_process is not None else None
        return AxProbe(pid=pid)

    def start_app(
        self,
        extra_env: Optional[dict[str, str]] = None,
        args: Optional[list[str]] = None,
        timeout: float = 10.0,
        wait_for_ipc: bool = True,
    ) -> subprocess.Popen[bytes]:
        if self.app_process is not None and self.app_process.poll() is None:
            raise RuntimeError("Tether app process is already running in this IsolatedTetherEnv")

        bins = self.require_binaries(need_app=True, need_cli=False)
        assert bins.app_executable is not None
        self.socket_path.unlink(missing_ok=True)
        self._ensure_dirs()
        self._close_log_handles()

        self._stdout_fh = self.app_stdout_log.open("ab")
        self._stderr_fh = self.app_stderr_log.open("ab")

        cmd = [str(bins.app_executable), *(args or [])]
        try:
            self.app_process = subprocess.Popen(
                cmd,
                stdout=self._stdout_fh,
                stderr=self._stderr_fh,
                env=self.env(extra_env=extra_env),
                cwd=str(self.home_dir),
            )
        finally:
            self._close_log_handles()

        if wait_for_ipc:
            deadline = time.monotonic() + float(timeout)
            client = IpcClient(self.socket_path, timeout=0.5)
            last_err: Optional[Exception] = None
            while time.monotonic() < deadline:
                rc = self.app_process.poll()
                if rc is not None:
                    stderr_txt = self.read_app_stderr()
                    raise RuntimeError(
                        f"Tether app exited prematurely with rc={rc} while waiting for IPC.\nstderr:\n{stderr_txt}"
                    )
                if self.socket_path.exists():
                    try:
                        client.ping(check=True)
                        return self.app_process
                    except (IpcError, OSError) as exc:
                        last_err = exc
                time.sleep(0.05)

            stderr_txt = self.read_app_stderr()
            raise TimeoutError(
                f"Timed out after {timeout}s waiting for Tether IPC at {self.socket_path} (last_err={last_err}).\nstderr:\n{stderr_txt}"
            )

        return self.app_process

    def stop_app(self, timeout: float = 5.0) -> Optional[int]:
        proc = self.app_process
        rc: Optional[int] = None
        if proc is not None:
            if proc.poll() is None:
                try:
                    proc.send_signal(signal.SIGTERM)
                    rc = proc.wait(timeout=timeout)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    rc = proc.wait(timeout=2.0)
            else:
                rc = proc.returncode
            self.app_process = None

        self._close_log_handles()

        try:
            self.socket_path.unlink(missing_ok=True)
        except OSError:
            pass
        return rc

    def restart_app(
        self,
        extra_env: Optional[dict[str, str]] = None,
        args: Optional[list[str]] = None,
        timeout: float = 10.0,
        wait_for_ipc: bool = True,
    ) -> subprocess.Popen[bytes]:
        self.stop_app()
        return self.start_app(
            extra_env=extra_env,
            args=args,
            timeout=timeout,
            wait_for_ipc=wait_for_ipc,
        )

    def read_app_stdout(self) -> str:
        if not self.app_stdout_log.exists():
            return ""
        return self.app_stdout_log.read_text(encoding="utf-8", errors="replace")

    def read_app_stderr(self) -> str:
        if not self.app_stderr_log.exists():
            return ""
        return self.app_stderr_log.read_text(encoding="utf-8", errors="replace")

    def run_cli(
        self,
        args: list[str],
        stdin_data: Optional[Union[str, bytes]] = None,
        timeout: float = 5.0,
        argv0_alias: Optional[str] = None,
        extra_env: Optional[dict[str, str]] = None,
    ) -> CommandResult:
        bins = self.require_binaries(need_app=False, need_cli=True)
        assert bins.cli_path is not None

        if argv0_alias:
            sibling = bins.cli_path.parent / argv0_alias
            if sibling.is_file() and os.access(sibling, os.X_OK):
                cmd = [str(sibling), *args]
            else:
                alias_dir = self.root_dir / "aliases"
                alias_dir.mkdir(parents=True, exist_ok=True)
                alias_link = alias_dir / argv0_alias
                if alias_link.exists() or alias_link.is_symlink():
                    alias_link.unlink()
                alias_link.symlink_to(bins.cli_path.resolve())
                cmd = [str(alias_link), *args]
        else:
            cmd = [str(bins.cli_path), *args]

        if stdin_data is None:
            stdin_bytes: Optional[bytes] = None
        elif isinstance(stdin_data, bytes):
            stdin_bytes = stdin_data
        else:
            stdin_bytes = stdin_data.encode("utf-8")

        t0 = time.monotonic()
        try:
            proc = subprocess.run(
                cmd,
                input=stdin_bytes,
                capture_output=True,
                timeout=timeout,
                env=self.env(extra_env=extra_env),
                cwd=str(self.home_dir),
                check=False,
            )
            elapsed_ms = (time.monotonic() - t0) * 1000.0
            return CommandResult(
                returncode=proc.returncode,
                stdout=proc.stdout.decode("utf-8", errors="replace"),
                stderr=proc.stderr.decode("utf-8", errors="replace"),
                elapsed_ms=elapsed_ms,
            )
        except subprocess.TimeoutExpired as exc:
            elapsed_ms = (time.monotonic() - t0) * 1000.0
            out = (exc.stdout or b"").decode("utf-8", errors="replace") if isinstance(exc.stdout, bytes) else (exc.stdout or "")
            err = (exc.stderr or b"").decode("utf-8", errors="replace") if isinstance(exc.stderr, bytes) else (exc.stderr or "")
            return CommandResult(
                returncode=124,
                stdout=out,
                stderr=f"Command timed out after {timeout}s\n{err}".strip(),
                elapsed_ms=elapsed_ms,
            )
