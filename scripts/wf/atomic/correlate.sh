#!/usr/bin/env bash
# correlate.sh — standalone shell form of ../../../specs/run/wf/atomic/correlate.yaml.
# Fold an event file into correlated events, offline
# 1 step(s).
# Required (export as environment variables): RULES, INPUT
# Optional (--flag, or environment variable): --workflow, --workload,
# --assets, --now, --output, --time-limit, --memory-limit
# Generated from the wfen workflow by ao/gen-wf-scripts.py — edit the yaml.

set -euo pipefail

: "${RULES:?required — set the RULES environment variable}"
: "${INPUT:?required — set the INPUT environment variable}"

WORKFLOW="${WORKFLOW:-wfen}"
WORKLOAD="${WORKLOAD:-wlen}"
ASSETS="${ASSETS:-}"
NOW="${NOW:-}"
OUTPUT="${OUTPUT:-text}"
TIME_LIMIT="${TIME_LIMIT:-}"
MEMORY_LIMIT="${MEMORY_LIMIT:-}"

while [ $# -gt 0 ]; do
  case "$1" in
    --workflow) WORKFLOW="$2"; shift 2 ;;
    --workload) WORKLOAD="$2"; shift 2 ;;
    --assets) ASSETS="$2"; shift 2 ;;
    --now) NOW="$2"; shift 2 ;;
    --output) OUTPUT="$2"; shift 2 ;;
    --time-limit) TIME_LIMIT="$2"; shift 2 ;;
    --memory-limit) MEMORY_LIMIT="$2"; shift 2 ;;
    -h | --help) grep "^# " "$0" | sed "s/^# //"; exit 0 ;;
    *) echo "unknown flag: $1" >&2; exit 2 ;;
  esac
done

log() { printf '[%s] %s\n' "$(date -u +%FT%TZ)" "$*" >&2; }

log "Step 1/1: correlate"
${TIME_LIMIT:+timeout ${TIME_LIMIT}} aoex crlt correlate --rules "${RULES}" --input "${INPUT}" --assets "${ASSETS}" --now "${NOW}" --output "${OUTPUT}"

log "correlate complete."
