#!/usr/bin/env bash
# Checks a running demo stack end to end. Usage: smoke-test.sh http://localhost:8080
set -euo pipefail

base_url=${1:?usage: smoke-test.sh BASE_URL}

expect() {
  local path=$1 pattern=$2 body
  body=$(curl --fail --silent --show-error --max-time 30 "${base_url}${path}")
  if ! grep -Eq "$pattern" <<< "$body"; then
    echo "FAIL ${path}: no match for ${pattern}" >&2
    head -c 500 <<< "$body" >&2
    exit 1
  fi
  echo "ok   ${path}"
}

expect /healthz '^ok$'
expect /readyz '^ready$'
expect / 'Poll-Loggy readings'
expect /charts.js 'drawLines'
expect /api/v1/current '"stale":false'
expect '/api/v1/overview?range=7d' '"rejected_readings":0'
expect '/api/v1/overview?range=30d&units=metric' 'longest gap was 7 hours|No readings arrived for 7 hours'
expect '/api/v1/overview?range=1y' '"rejected_readings":2'
