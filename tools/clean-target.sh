#!/bin/bash
# Daily trim of target/ (run by Bryan's crontab, 5:00). Many agents build here, each with its own target dir and
# feature set, and nothing old ever gets removed — it reached 100+ GB and filled the disk (2026-11-30).
# Safe while builds run: it only deletes files no build has READ in 3 days (macOS updates access times), plus
# incremental-compile sessions untouched for 3 days. Anything still needed is rebuilt by the next cargo run.
set -u
T="$(cd "$(dirname "$0")/.." && pwd)/target"
[ -d "$T" ] || exit 0
find "$T" -mindepth 4 -maxdepth 5 -path '*/incremental/*' -type d -name 's-*' -mtime +3 -prune -exec rm -rf {} +
find "$T" -type f -atime +3 ! -name CACHEDIR.TAG -delete
find "$T" -mindepth 1 -type d -empty -delete
