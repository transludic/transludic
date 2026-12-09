#!/bin/bash
# SPDX-License-Identifier: Apache-2.0
# The conversion tooling's checks, for CI and before every commit: the leak check over the whole
# repository (convert/leak_check.py) and the unit tests (recipes, extraction, staging, the leak
# check's own planted leaks). Needs Python 3.11+ and git; no game files, no build.
set -euo pipefail
cd "$(dirname "$0")/.."
python3 -I convert/leak_check.py --report
PYTHONDONTWRITEBYTECODE=1 python3 -m unittest discover -s convert/tests
