#!/usr/bin/env bash
# Checks a running demo stack end to end. Usage: smoke-test.sh http://localhost:8080
set -euo pipefail

base_url=${1:?usage: smoke-test.sh BASE_URL}
office='/api/v1/overview?sensor=Office+01'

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
expect /views.js 'showComparison'
expect /api/v1/sensors '"name":"Living room".*"name":"Bedroom".*"name":"Under kitchen","placement":"crawlspace".*"name":"Office 01".*"name":"Sensor 00:03"'
expect /api/v1/comparison 'Office 01 was warmest'
expect /api/v1/comparison 'Under kitchen gained more moisture than the rest of the crawlspace over the last 6 hours'
expect '/api/v1/comparison?range=7d' 'Under kitchen gained more moisture than the rest of the crawlspace over the last 24 hours'
expect '/api/v1/comparison?range=30d' 'These averages cover the 1[12] days that all 5 sensors recorded'
expect "${office}&range=7d" '"rejected_readings":0'
expect "${office}&range=30d&units=metric" 'longest gap was 7 hours|No readings arrived for 7 hours'
expect "${office}&range=1y" '"rejected_readings":2'
