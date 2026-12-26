#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Unified local host-only smoke test runner for this repository.
# Never invokes adb or touches any connected phone.

set -u

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"

declare -a SUITE_NAMES=()
declare -a SUITE_STATUSES=()
declare -a SUITE_DURATIONS=()

FAIL_COUNT=0
PASS_COUNT=0
SKIP_COUNT=0

run_suite() {
    local name="$1"
    shift
    local start_ts end_ts elapsed rc

    echo "================================================================"
    echo "[SMOKE] Running: ${name}"
    echo "================================================================"

    start_ts=$(date +%s)
    "$@"
    rc=$?
    end_ts=$(date +%s)
    elapsed=$((end_ts - start_ts))

    SUITE_NAMES+=("${name}")
    SUITE_DURATIONS+=("${elapsed}s")

    if [ "${rc}" -eq 0 ]; then
        SUITE_STATUSES+=("PASS")
        PASS_COUNT=$((PASS_COUNT + 1))
    else
        SUITE_STATUSES+=("FAIL (rc=${rc})")
        FAIL_COUNT=$((FAIL_COUNT + 1))
    fi
}

skip_suite() {
    local name="$1"
    local reason="$2"
    echo "[SMOKE] Skipping: ${name} (${reason})"
    SUITE_NAMES+=("${name}")
    SUITE_STATUSES+=("SKIP (${reason})")
    SUITE_DURATIONS+=("0s")
    SKIP_COUNT=$((SKIP_COUNT + 1))
}

# 1. Art determinism checks
if [ -f "${ROOT_DIR}/art/generate_art.py" ]; then
    run_suite "art/generate_art.py --check" python3 "${ROOT_DIR}/art/generate_art.py" --check
else
    skip_suite "art/generate_art.py --check" "not present"
fi

if [ -f "${ROOT_DIR}/art/generate_chimes.py" ]; then
    run_suite "art/generate_chimes.py --check" python3 "${ROOT_DIR}/art/generate_chimes.py" --check
else
    skip_suite "art/generate_chimes.py --check" "not present"
fi

# 2. Launcher tests
if [ -f "${ROOT_DIR}/launcher/tests/run_tests.sh" ]; then
    run_suite "launcher/tests/run_tests.sh" bash "${ROOT_DIR}/launcher/tests/run_tests.sh"
else
    skip_suite "launcher/tests/run_tests.sh" "not present"
fi

# 3. Updater tests
if [ -d "${ROOT_DIR}/updater/tests" ]; then
    run_suite "updater/tests (unittest)" python3 -m unittest discover -s "${ROOT_DIR}/updater/tests" -v
else
    skip_suite "updater/tests (unittest)" "not present"
fi

# 4. Cross-install tests
if [ -d "${ROOT_DIR}/cross-install/tests" ]; then
    run_suite "cross-install/tests (unittest)" python3 -m unittest discover -s "${ROOT_DIR}/cross-install/tests" -v
else
    skip_suite "cross-install/tests (unittest)" "not present"
fi

# 5. Release pipeline tests
if [ -d "${ROOT_DIR}/release/tests" ]; then
    run_suite "release/tests (unittest)" python3 -m unittest discover -s "${ROOT_DIR}/release/tests" -v
else
    skip_suite "release/tests (unittest)" "not present"
fi

# 6. QA tests
if [ -d "${ROOT_DIR}/qa/tests" ]; then
    run_suite "qa/tests (unittest)" python3 -m unittest discover -s "${ROOT_DIR}/qa/tests" -v
else
    skip_suite "qa/tests (unittest)" "not present"
fi

echo ""
echo "================================================================"
echo "Claysong Host Smoke Test Summary"
echo "================================================================"
printf "%-36s | %-22s | %s\n" "Suite" "Status" "Duration"
printf "%-36s-+-%-22s-+-%s\n" "------------------------------------" "----------------------" "--------"
for i in "${!SUITE_NAMES[@]}"; do
    printf "%-36s | %-22s | %s\n" "${SUITE_NAMES[$i]}" "${SUITE_STATUSES[$i]}" "${SUITE_DURATIONS[$i]}"
done
echo "----------------------------------------------------------------"
echo "Totals: PASS=${PASS_COUNT}  FAIL=${FAIL_COUNT}  SKIP=${SKIP_COUNT}"
echo "================================================================"

if [ "${FAIL_COUNT}" -gt 0 ]; then
    exit 1
fi
exit 0
