#!/usr/bin/env bash
# set rule.sh — standalone shell form of ../../../specs/run/wf/atomic/set.rule.yaml.
# Add or replace one rule of a family's correlation rules file
# 1 step(s).
# Required (export as environment variables): NAME, RULE_FILE
# Optional (--flag, or environment variable): --workflow, --workload,
# --family, --file, --before, --input, --assets, --now, --dry-run,
# --output, --time-limit, --memory-limit
# Generated from the wfen workflow by ao/gen-wf-scripts.py — edit the yaml.

set -euo pipefail

: "${NAME:?required — set the NAME environment variable}"
: "${RULE_FILE:?required — set the RULE_FILE environment variable}"

WORKFLOW="${WORKFLOW:-wfen}"
WORKLOAD="${WORKLOAD:-wlen}"
FAMILY="${FAMILY:-}"
FILE="${FILE:-}"
BEFORE="${BEFORE:-}"
INPUT="${INPUT:-}"
ASSETS="${ASSETS:-}"
NOW="${NOW:-}"
DRY_RUN="${DRY_RUN:-false}"
OUTPUT="${OUTPUT:-text}"
TIME_LIMIT="${TIME_LIMIT:-}"
MEMORY_LIMIT="${MEMORY_LIMIT:-}"

while [ $# -gt 0 ]; do
  case "$1" in
    --workflow) WORKFLOW="$2"; shift 2 ;;
    --workload) WORKLOAD="$2"; shift 2 ;;
    --family) FAMILY="$2"; shift 2 ;;
    --file) FILE="$2"; shift 2 ;;
    --before) BEFORE="$2"; shift 2 ;;
    --input) INPUT="$2"; shift 2 ;;
    --assets) ASSETS="$2"; shift 2 ;;
    --now) NOW="$2"; shift 2 ;;
    --dry-run) DRY_RUN="$2"; shift 2 ;;
    --output) OUTPUT="$2"; shift 2 ;;
    --time-limit) TIME_LIMIT="$2"; shift 2 ;;
    --memory-limit) MEMORY_LIMIT="$2"; shift 2 ;;
    -h | --help) grep "^# " "$0" | sed "s/^# //"; exit 0 ;;
    *) echo "unknown flag: $1" >&2; exit 2 ;;
  esac
done

log() { printf '[%s] %s\n' "$(date -u +%FT%TZ)" "$*" >&2; }

log "Step 1/1: rule"
${TIME_LIMIT:+timeout ${TIME_LIMIT}} aoex crlt set rule --family "${FAMILY}" --file "${FILE}" --name "${NAME}" --rule "${RULE_FILE}" --before "${BEFORE}" --input "${INPUT}" --assets "${ASSETS}" --now "${NOW}" --dry-run "${DRY_RUN}" --output "${OUTPUT}"

log "set rule complete."
