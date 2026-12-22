#!/usr/bin/env bash
# Runs release_gate.sh on job lists of successful and unsuccessful release runs.
set -euo pipefail
gate="$(dirname "$0")/release_gate.sh"

rows='{"jobs":[
  {"name":"test / server (ubuntu-latest)","conclusion":"success"},
  {"name":"test / server (windows-latest)","conclusion":"success"},
  {"name":"test / vscode (ubuntu-latest)","conclusion":"success"},
  {"name":"test / vscode (windows-latest)","conclusion":"success"},
  {"name":"version","conclusion":"success"},
  {"name":"build (ubuntu-latest)","conclusion":"success"},
  {"name":"build (ubuntu-24.04-arm)","conclusion":"success"},
  {"name":"build (windows-latest)","conclusion":"success"},
  {"name":"publish","conclusion":null}]}'
failures=0

# check <pass|stop> <event> <jq edit of the job list> <description>
check() {
  local input actual=stop
  input=$(jq "$3" <<< "$rows")
  if GITHUB_EVENT_NAME=$2 bash "$gate" <<< "$input" > /dev/null 2>&1; then actual=pass; fi
  echo "$actual: $4"
  if [ "$actual" != "$1" ]; then
    echo "::error::Expected $1: $4"
    failures=$((failures + 1))
  fi
}

skip_version='(.jobs[] | select(.name == "version")).conclusion = "skipped"'
check pass push . "a tag with every job successful"
check pass push '{jobs: .jobs[:5]}, {jobs: .jobs[5:]}' "a job list in two pages"
check pass workflow_dispatch "$skip_version" "a manual run without the version job"
check stop push "$skip_version" "a tag with a skipped version job"
check stop workflow_dispatch "$skip_version | del(.jobs[3])" "a manual run without a test row"
for index in 0 1 2 3 4 5 6 7; do
  check stop push "del(.jobs[$index])" "a tag without job $index"
  check stop push ".jobs[$index] = .jobs[($index + 1) % 8]" "a tag with another job twice instead of job $index"
  for conclusion in '"failure"' '"cancelled"' '"skipped"' '"timed_out"' null; do
    check stop push ".jobs[$index].conclusion = $conclusion" "a tag with job $index $conclusion"
  done
done
check stop push '.jobs = []' "an empty job list"
check stop push 'empty' "no response"
check stop push '{message: "Not Found"}' "an error response"

[ "$failures" -eq 0 ]
