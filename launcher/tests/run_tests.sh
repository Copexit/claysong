#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
echo "Running Claysong Launcher host validation and unit tests..."
python3 -m unittest discover -s "$SCRIPT_DIR" -p "test_*.py" -v
echo "All Claysong Launcher tests passed."
