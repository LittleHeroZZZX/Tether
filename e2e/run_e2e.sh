#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"

TIER="all"
ONLY_SELF_CONTAINED=0
INCLUDE_REAL_CLIENTS=0
SELF_TEST=0
LIST_ONLY=0
REQUIRE_FULL_SUITE=0
VERBOSE=0
APP_PATH_ARG=""
CLI_PATH_ARG=""

cleanup_runner_sockets() {
    local sock
    for sock in /tmp/te2e_run_"$$"_*.sock; do
        if [[ -e "${sock}" || -L "${sock}" ]]; then
            rm -f "${sock}" || true
        fi
    done
}
trap cleanup_runner_sockets EXIT

usage() {
    cat <<'EOF'
Usage: e2e/run_e2e.sh [OPTIONS]

Opaque-box E2E test runner for Tether (macOS).

Options:
  --tier 1|2|3|4|all        Select test tier(s) to run or list (default: all)
  --only-self-contained     Run only Tiers 1-3 in isolated temp HOME/DB/socket
  --include-real-clients    Enable Tier 4 real macOS Antigravity/Codex & UI QA
  --self-test               Run harness self-test (e2e/self_test.py) without Tether.app
  --list                    List discovered test cases and counts without running
  --require-full-suite      Enforce full-suite tier presence & minimum counts (>= 120/120/24/12, total >= 276)
  --app-path <path>         Override Tether.app bundle path (or Tether executable)
  --cli-path <path>         Override tether CLI binary path
  -v, --verbose             Verbose output
  -h, --help                Show this help message and exit
EOF
}

abs_path() {
    python3 -c 'import os, sys; print(os.path.abspath(sys.argv[1]))' "$1"
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --tier)
            if [[ $# -lt 2 ]]; then
                echo "[ERROR] --tier requires an argument (1|2|3|4|all)" >&2
                exit 2
            fi
            case "$2" in
                1|2|3|4|all)
                    TIER="$2"
                    ;;
                *)
                    echo "[ERROR] Invalid --tier value: '$2' (expected 1|2|3|4|all)" >&2
                    exit 2
                    ;;
            esac
            shift 2
            ;;
        --only-self-contained)
            ONLY_SELF_CONTAINED=1
            shift
            ;;
        --include-real-clients)
            INCLUDE_REAL_CLIENTS=1
            shift
            ;;
        --self-test)
            SELF_TEST=1
            shift
            ;;
        --list)
            LIST_ONLY=1
            shift
            ;;
        --require-full-suite)
            REQUIRE_FULL_SUITE=1
            shift
            ;;
        --app-path)
            if [[ $# -lt 2 ]]; then
                echo "[ERROR] --app-path requires a path argument" >&2
                exit 2
            fi
            APP_PATH_ARG="$(abs_path "$2")"
            shift 2
            ;;
        --cli-path)
            if [[ $# -lt 2 ]]; then
                echo "[ERROR] --cli-path requires a path argument" >&2
                exit 2
            fi
            CLI_PATH_ARG="$(abs_path "$2")"
            shift 2
            ;;
        -v|--verbose)
            VERBOSE=1
            shift
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            echo "[ERROR] Unknown option: $1" >&2
            usage >&2
            exit 2
            ;;
    esac
done

if [[ "${ONLY_SELF_CONTAINED}" -eq 1 && "${INCLUDE_REAL_CLIENTS}" -eq 1 ]]; then
    echo "[ERROR] --only-self-contained cannot be combined with --include-real-clients" >&2
    exit 2
fi

if [[ "${ONLY_SELF_CONTAINED}" -eq 1 && "${TIER}" == "4" ]]; then
    echo "[ERROR] --only-self-contained cannot be combined with --tier 4" >&2
    exit 2
fi

export PYTHONDONTWRITEBYTECODE=1
export PYTHONPATH="${SCRIPT_DIR}${PYTHONPATH:+:${PYTHONPATH}}"

if [[ -n "${APP_PATH_ARG}" ]]; then
    export TETHER_APP_PATH="${APP_PATH_ARG}"
    export TETHER_E2E_APP_PATH="${APP_PATH_ARG}"
fi
if [[ -n "${CLI_PATH_ARG}" ]]; then
    export TETHER_CLI_PATH="${CLI_PATH_ARG}"
    export TETHER_E2E_CLI_PATH="${CLI_PATH_ARG}"
fi
if [[ "${INCLUDE_REAL_CLIENTS}" -eq 1 ]]; then
    export TETHER_E2E_INCLUDE_REAL_CLIENTS=1
else
    export TETHER_E2E_INCLUDE_REAL_CLIENTS=0
fi

SELECTED_TIERS=()
case "${TIER}" in
    1) SELECTED_TIERS=(1) ;;
    2) SELECTED_TIERS=(2) ;;
    3) SELECTED_TIERS=(3) ;;
    4) SELECTED_TIERS=(4) ;;
    all)
        if [[ "${ONLY_SELF_CONTAINED}" -eq 1 ]]; then
            SELECTED_TIERS=(1 2 3)
        else
            SELECTED_TIERS=(1 2 3 4)
        fi
        ;;
esac

if [[ "${SELF_TEST}" -eq 1 ]]; then
    SELF_TEST_ARGS=()
    if [[ "${REQUIRE_FULL_SUITE}" -eq 1 ]]; then
        SELF_TEST_ARGS+=("--check-tiers")
    fi
    if [[ "${VERBOSE}" -eq 1 ]]; then
        SELF_TEST_ARGS+=("-v")
    fi
    python3 "${SCRIPT_DIR}/self_test.py" ${SELF_TEST_ARGS[@]+"${SELF_TEST_ARGS[@]}"}
    exit $?
fi

list_tests() {
    local quiet_mode="${1:-0}"
    python3 - "${SCRIPT_DIR}" "${VERBOSE}" "${REQUIRE_FULL_SUITE}" "${TIER}" "${ONLY_SELF_CONTAINED}" "${quiet_mode}" ${SELECTED_TIERS[@]+"${SELECTED_TIERS[@]}"} <<'PY'
from __future__ import annotations
import os
import sys
import unittest
from pathlib import Path

script_dir = Path(sys.argv[1])
verbose = sys.argv[2] == "1"
require_full_suite = sys.argv[3] == "1"
tier_arg = sys.argv[4]
only_self_contained = sys.argv[5] == "1"
quiet_mode = sys.argv[6] == "1"
tiers = sys.argv[7:]

min_thresholds = {"1": 120, "2": 120, "3": 24, "4": 12}

def iter_cases(suite: unittest.TestSuite):
    for item in suite:
        if isinstance(item, unittest.TestSuite):
            yield from iter_cases(item)
        else:
            yield item

grand_total = 0
failures: list[str] = []
for t in tiers:
    tier_dir = script_dir / f"tier{t}"
    min_expected = min_thresholds[t]
    if not tier_dir.is_dir():
        if not quiet_mode:
            print(f"tier{t}: 0 tests (not yet created)")
        if require_full_suite:
            failures.append(f"[FAIL] Missing tier directory: {tier_dir} (expected >= {min_expected} tests)")
        continue
    test_files = sorted(tier_dir.glob("test_*.py"))
    if not test_files:
        if not quiet_mode:
            print(f"tier{t}: 0 tests (no test_*.py files)")
        if require_full_suite:
            failures.append(f"[FAIL] tier{t} has 0 tests, expected >= {min_expected}")
        continue
    loader = unittest.TestLoader()
    suite = loader.discover(
        start_dir=str(tier_dir),
        pattern="test_*.py",
        top_level_dir=str(script_dir),
    )
    if loader.errors:
        for err in loader.errors:
            print(err, file=sys.stderr)
        sys.exit(1)
    cases = list(iter_cases(suite))
    by_file: dict[str, list[str]] = {}
    for c in cases:
        mod_parts = c.id().split(".")
        fname = mod_parts[1] if len(mod_parts) > 1 else c.id()
        by_file.setdefault(fname, []).append(c.id())
    if not quiet_mode:
        print(f"tier{t}: {len(cases)} tests across {len(test_files)} file(s)")
        for fname, ids in sorted(by_file.items()):
            print(f"  - {fname}.py: {len(ids)}")
            if verbose:
                for tid in ids:
                    print(f"      * {tid}")
    if require_full_suite and len(cases) < min_expected:
        failures.append(f"[FAIL] tier{t} has {len(cases)} tests, expected >= {min_expected}")
    grand_total += len(cases)

if not quiet_mode:
    print(f"Total discovered tests: {grand_total}")

if require_full_suite:
    if tier_arg == "all" and not only_self_contained and grand_total < 276:
        failures.append(f"[FAIL] Total discovered tests {grand_total} < 276")
    if failures:
        for msg in failures:
            print(msg, file=sys.stderr)
        sys.exit(1)
PY
}

if [[ "${LIST_ONLY}" -eq 1 ]]; then
    list_tests 0
    exit $?
fi

if [[ "${REQUIRE_FULL_SUITE}" -eq 1 ]]; then
    list_tests 1
fi

resolve_and_verify_binaries() {
    local app_bundle="${TETHER_E2E_APP_PATH:-${TETHER_APP_PATH:-${REPO_ROOT}/build/Tether.app}}"
    local app_exec=""
    if [[ -f "${app_bundle}" && -x "${app_bundle}" ]]; then
        app_exec="${app_bundle}"
    elif [[ -d "${app_bundle}" && -x "${app_bundle}/Contents/MacOS/Tether" ]]; then
        app_exec="${app_bundle}/Contents/MacOS/Tether"
    else
        echo "[ERROR] Missing Tether.app binary at '${app_bundle}' (never falling back to mocks for live tiers)" >&2
        exit 1
    fi

    local cli_bin="${TETHER_E2E_CLI_PATH:-${TETHER_CLI_PATH:-}}"
    if [[ -n "${cli_bin}" ]]; then
        if [[ ! -f "${cli_bin}" || ! -x "${cli_bin}" ]]; then
            echo "[ERROR] Missing tether CLI binary at '${cli_bin}' (never falling back to mocks for live tiers)" >&2
            exit 1
        fi
    else
        local found_cli=""
        local cand
        local exec_dir
        exec_dir="$(dirname "${app_exec}")"
        local candidates=()
        candidates+=("${exec_dir}/tether")
        if [[ -d "${app_bundle}" ]]; then
            candidates+=("${app_bundle}/Contents/MacOS/tether")
            candidates+=("${app_bundle}/Contents/Helpers/tether")
        fi
        candidates+=(
            "${REPO_ROOT}/build/bin/tether"
            "${REPO_ROOT}/.build/release/tether"
            "${REPO_ROOT}/.build/debug/tether"
        )
        for cand in "${candidates[@]}"; do
            if [[ -f "${cand}" && -x "${cand}" ]] \
                && [[ -z "${app_exec}" || ! "${cand}" -ef "${app_exec}" ]] \
                && ls -1 "$(dirname "${cand}")" 2>/dev/null | grep -qxF "tether"; then
                found_cli="${cand}"
                break
            fi
        done
        if [[ -z "${found_cli}" ]]; then
            echo "[ERROR] Missing tether CLI binary in build/Tether.app/Contents/MacOS/tether, build/Tether.app/Contents/Helpers/tether, build/bin/tether, or .build/{release,debug}/tether (never falling back to mocks for live tiers)" >&2
            exit 1
        fi
        cli_bin="${found_cli}"
    fi

    export TETHER_APP_PATH="${app_bundle}"
    export TETHER_E2E_APP_PATH="${app_bundle}"
    export TETHER_CLI_PATH="${cli_bin}"
    export TETHER_E2E_CLI_PATH="${cli_bin}"

    if [[ "${VERBOSE}" -eq 1 ]]; then
        echo "[INFO] Tether executable: ${app_exec}"
        echo "[INFO] Tether CLI: ${cli_bin}"
    fi
}

resolve_and_verify_binaries

UNITTEST_FLAGS=()
if [[ "${VERBOSE}" -eq 1 ]]; then
    UNITTEST_FLAGS+=("-v")
fi

for t in ${SELECTED_TIERS[@]+"${SELECTED_TIERS[@]}"}; do
    if [[ "${t}" == "4" && "${INCLUDE_REAL_CLIENTS}" -ne 1 ]]; then
        echo "[SKIP] Tier 4 skipped (pass --include-real-clients to enable)"
        continue
    fi

    TIER_DIR="${SCRIPT_DIR}/tier${t}"
    if [[ ! -d "${TIER_DIR}" ]]; then
        echo "[ERROR] Tier directory missing: ${TIER_DIR}" >&2
        exit 1
    fi

    CASE_COUNT="$(python3 - "${SCRIPT_DIR}" "${TIER_DIR}" <<'PY'
from __future__ import annotations
import sys
import unittest

script_dir, tier_dir = sys.argv[1], sys.argv[2]
loader = unittest.TestLoader()
suite = loader.discover(start_dir=tier_dir, pattern="test_*.py", top_level_dir=script_dir)
if loader.errors:
    for err in loader.errors:
        print(err, file=sys.stderr)
    sys.exit(1)
print(suite.countTestCases())
PY
)"
    if [[ "${CASE_COUNT}" -lt 1 ]]; then
        echo "[ERROR] Tier ${t} discovered 0 test cases in ${TIER_DIR}" >&2
        exit 1
    fi

    echo "=== Running Tier ${t} (${CASE_COUNT} tests) ==="
    python3 -m unittest discover \
        -s "${TIER_DIR}" \
        -p "test_*.py" \
        -t "${SCRIPT_DIR}" \
        ${UNITTEST_FLAGS[@]+"${UNITTEST_FLAGS[@]}"}
done
