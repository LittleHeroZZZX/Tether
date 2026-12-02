# Tether E2E Test Suite (`e2e/`)

Requirement-driven, opaque-box end-to-end test suite for **Tether** (`Tether.app`, `tether`, `tether-ctl`, `tether-mcp`) covering all 24 features (`F1`–`F24`).

## Architecture & Directory Layout

```text
e2e/
├── run_e2e.sh                 # Bash 3.2-compatible test runner & binary gate
├── self_test.py               # Harness & mock self-test (no Tether.app required)
├── README.md                  # This document
├── helpers/
│   ├── __init__.py            # Re-exports public helper classes/functions
│   ├── isolation.py           # IsolatedTetherEnv, binary discovery, AxProbe wrapper
│   ├── ipc_client.py          # AF_UNIX newline-delimited JSON client (IpcClient)
│   ├── mcp_client.py          # Stdio JSON-RPC 2.0 MCP client (McpStdioClient)
│   ├── mock_antigravity.py    # Local Connect-RPC server + 9-table WAL DB + JSON fixtures
│   ├── mock_codex.py          # ~/.codex/ SQLite/JSON/hooks fixtures + mock codex CLI
│   └── ax_probe.swift         # Compiled Swift AXUIElement/SystemEvents probe
├── tier1/                     # Category-Partition functional tests (>= 120)
├── tier2/                     # Boundary Value Analysis & error injection (>= 120)
├── tier3/                     # Pairwise combinatorial cross-feature tests (>= 24)
└── tier4/                     # Real-world macOS & live client/UI QA (>= 12)
```

## Runner CLI (`e2e/run_e2e.sh`)

```bash
# Run harness self-test without requiring Tether.app to be built
./e2e/run_e2e.sh --self-test -v

# Enforce full-suite tier directories and minimum counts (>= 120/120/24/12, total >= 276)
./e2e/run_e2e.sh --self-test --require-full-suite -v

# List discovered test files and counts without executing
./e2e/run_e2e.sh --list

# List discovered tests while enforcing full-suite tier thresholds
./e2e/run_e2e.sh --list --require-full-suite

# Run self-contained opaque-box tiers (Tiers 1-3) against built Tether.app + tether
./e2e/run_e2e.sh --only-self-contained -v

# Run a specific tier with explicit binary overrides
./e2e/run_e2e.sh --tier 1 --app-path build/Tether.app --cli-path build/Tether.app/Contents/MacOS/tether -v

# Run all tiers including Tier 4 real macOS clients & live GUI QA
./e2e/run_e2e.sh --tier all --include-real-clients -v
```

### Binary Gate Semantics
Live tiers (`--tier 1|2|3|4|all`) **always** require real `Tether.app` (`Contents/MacOS/Tether`) and `tether` binaries. If either binary is missing or non-executable, `run_e2e.sh` and `IsolatedTetherEnv.require_binaries()` fail loudly with a non-zero exit code and never fall back to mock daemons.

## Isolation Model (`helpers/isolation.py`)

Every test in Tiers 1–3 runs inside `IsolatedTetherEnv`:
- Fresh temporary `HOME` and `TETHER_HOME` (with isolated `.codex/`, `.gemini/antigravity/daemon/`, `Library/Application Support/Tether/`, `Library/Application Support/Antigravity/`).
- Fresh temporary `TETHER_DB_PATH`.
- Unique `TETHER_SOCKET_PATH` under `/tmp/te2e_<pid>_<idx>_<rand>.sock` strictly `< 96` UTF-8 bytes (respecting macOS's 104-byte `AF_UNIX` `sun_path` limit).
- Direct `subprocess.Popen` launch of `Tether.app/Contents/MacOS/Tether` (never `open -a`, which drops isolated environment variables).
- Real user `~/.codex/`, `~/.gemini/antigravity/`, and `~/Library/Application Support/Tether/` are never touched in Tiers 1–3; Tier 4 real-client tests require `--include-real-clients` and operate read-only or with explicit backup-before-merge.

## Mock Client Services

- **`MockAntigravityServer` (`helpers/mock_antigravity.py`)**:
  - In-process `ThreadingHTTPServer` implementing `POST /exa.language_server_pb.LanguageServerService/<Method>` (`ListProjects`, `ReadProjects`, `ReadProject`, `ListEnvironments`, `StartCascade`, `SendUserCascadeMessage`, `GetAllCascadeTrajectories`, `SmartFocusConversation`, `GetWorkspaceInfos`) with `x-codeium-csrf-token` validation, request logging, and error injection (`set_method_error`).
  - Writes `hub_<pid>.json` (or stale hub via `write_stale_hub`), 9-table WAL `conversation_summaries.db` (including `conversations_fts` virtual + 5 shadow tables), `app_storage.json` (preserving JSON-encoded string fields), and `ssh_windows.json`.
- **`MockCodexEnv` (`helpers/mock_codex.py`)**:
  - Generates realistic `~/.codex/hooks.json` (including the 7-event Third-Party Overlay fixture), `state_5.sqlite` (`threads`, `projects`, `project_roots`, `thread_spawn_edges`, `thread_sections`), `session_index.jsonl`, `.codex-global-state.json`, `sessions/.../rollout-*.jsonl`, and an executable mock `codex` CLI wrapper logging invocations to JSONL.

## Accessibility Probe (`helpers/ax_probe.swift`)

Compiled automatically by `ensure_ax_probe()` to `/tmp/te2e_ax_probe_<uid>` (`swiftc -O`, Swift 6 clean with zero warnings) and wrapped by `AxProbe`.

Subcommands:
- `check-trusted [--strict]` -> `{"trusted": true|false}`
- `list-windows` -> array of `{index, id, title, role, subrole, main, focused, minimized, frame}`
- `wait-window [--title-contains <s>] [--id <axid>] [--timeout <10.0>]` -> `{"found": true, "window": {...}}`
- `menubar-status [--timeout <5.0>]` -> `{"found": true, "source": "AXExtrasMenuBar"|"SystemEvents", "items": [...]}`
- `click-menubar [--id <axid>] [--match <s>] [--any-match <a|b>] [--index <0>]` -> `{"clicked": true, "method": "AXPress"|"SystemEvents", "item": {...}}`
- `find [<match flags>] [--all]` -> element summary or array
- `click [<match flags>] [--allow-cgevent]` -> `{"clicked": true, "action": "...", "element": {...}}`
- `set-value [<match flags>] --value <str> [--submit]` -> `{"set": true, "value": "...", "element": {...}}`
- `dump-texts [--window-title <s>] [--window-id <id>] [--include-menubar]` -> `[{"id", "role", "title", "value", "description", "frame", "clipped"}]`
- `check-bounds [--window-title <s>] [--window-id <id>]` -> `{"ok": true|false, "total_elements": N, "clipped_count": M, "clipped_elements": [...], "windows": [...]}`

## Coverage Thresholds

| Tier | Methodology | Minimum Test Count |
|---|---|---:|
| Tier 1 | Category-Partition (`>= 5` per `F1`–`F24`) | `>= 120` |
| Tier 2 | Boundary Value Analysis & Error Injection (`>= 5` per `F1`–`F24`) | `>= 120` |
| Tier 3 | Pairwise Combinatorial Cross-Feature Interactions | `>= 24` |
| Tier 4 | Real-World macOS Scenarios & Live Client/UI QA | `>= 12` |
| **Total** | | **`>= 276`** |
