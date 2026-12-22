#!/usr/bin/env bash
# Reads the pages of the GitHub jobs API of one release.yml run on stdin and fails unless every job before publish
# succeeded. GITHUB_EVENT_NAME is the event of the run. Only a manual run, which publishes nothing, may skip the
# version job.
set -euo pipefail

# The matrix rows of ci.yml and of the build job in release.yml. A row that is added or removed changes these numbers.
test_jobs=4
build_jobs=3

expected=$((test_jobs + build_jobs))
if [ "$GITHUB_EVENT_NAME" = "push" ]; then
  expected=$((expected + 1))
fi

jobs=$(jq -r --arg event "$GITHUB_EVENT_NAME" '.jobs[]
  | select(.name != "publish")
  | select((.name == "version" and .conclusion == "skipped" and $event != "push") | not)
  | "\(.conclusion) \(.name)"' | sort -u)
echo "$jobs"

if grep -qv '^success ' <<< "$jobs"; then
  echo "::error::An earlier job did not succeed."
  exit 1
fi
count=$(wc -l <<< "$jobs")
if [ "$count" -ne "$expected" ]; then
  echo "::error::Expected $expected successful jobs before publish, found $count."
  exit 1
fi
