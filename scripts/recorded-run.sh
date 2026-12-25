#!/usr/bin/env bash
# THE RECORDED RUN OF THE CORRELATOR: an alert storm fired into a real
# Alertmanager, read back through its API, and folded by `aoex crlt
# correlate` with the dependencies of a real asset-register export of
# discovery. What ran, against what, and what came out is written as a
# record; a run against a stand-in is written as such and is no recorded run.
#
#   scripts/recorded-run.sh --assets EXPORT.json --out DIR
#       [--alertmanager URL]     an Alertmanager that runs already (its API v2); without it one is
#                                started in a container on the loopback (podman) and removed at the end
#       [--image IMAGE]          the container image (default docker.io/prom/alertmanager:v0.27.0)
#       [--root IDENTITY]        the asset that "fails" (default: the asset of the export with the most dependants)
#       [--rules FILE]           the rules (default: one rule per asset with root folding, written into the record)
#       [--aoex-crlt PATH]       the correlator (default: aoex-crlt on the PATH, else `aoex crlt`)
#       [--alerts-file FILE]     a saved answer of GET /api/v2/alerts in place of an Alertmanager:
#                                the record says `alertmanager: stand-in`, exit 3 — the script's own test
#
# --assets is the export moni and obsv read (`[{identity, kind, labels, depends_on}]`); the storm is
# built from it: the root asset and every asset that depends on it, directly or through others, each
# with two alerts. The alerts are labelled `ao_recorded_run=<run id>`, end by themselves after ten
# minutes, and only they are read back — an Alertmanager that runs already keeps its own alerts.
#
# The record in DIR: assets.sha256, alerts.json (the Alertmanager's answer), events.jsonl,
# rules.yaml, result.json (`aoex crlt correlate --output json`), record.json and record.md.
# Exit 0 = recorded: the storm folded into one correlated event under the root. Exit 1 = the fold is
# not what the rules promise. Exit 2 = usage, or something needed is missing. Exit 3 = ran against a
# stand-in (no recorded run).
set -uo pipefail

assets="" out="" am="" image="docker.io/prom/alertmanager:v0.27.0" root="" rules="" crlt="" alerts_file=""
while [ $# -gt 0 ]; do
  case "$1" in
    --assets) assets="${2:-}"; shift 2 ;;
    --out) out="${2:-}"; shift 2 ;;
    --alertmanager) am="${2:-}"; shift 2 ;;
    --image) image="${2:-}"; shift 2 ;;
    --root) root="${2:-}"; shift 2 ;;
    --rules) rules="${2:-}"; shift 2 ;;
    --aoex-crlt) crlt="${2:-}"; shift 2 ;;
    --alerts-file) alerts_file="${2:-}"; shift 2 ;;
    -h|--help) sed -n '2,29p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "recorded-run: unknown argument $1" >&2; exit 2 ;;
  esac
done
die() { echo "recorded-run: $*" >&2; exit 2; }
[ -n "$assets" ] && [ -r "$assets" ] || die "--assets names no readable asset-register export"
[ -n "$out" ] || die "--out names no directory for the record"
# the correlator: the program named, the family's program on the PATH, or the driver's form
if [ -n "$crlt" ]; then command -v "$crlt" >/dev/null 2>&1 || die "$crlt is not found (--aoex-crlt PATH)"; CRLT=("$crlt")
elif command -v aoex-crlt >/dev/null 2>&1; then CRLT=(aoex-crlt)
elif command -v aoex >/dev/null 2>&1; then CRLT=(aoex crlt)
else die "neither aoex-crlt nor aoex is found (--aoex-crlt PATH)"; fi
command -v python3 >/dev/null 2>&1 || die "python3 is not found"
[ -z "$rules" ] || [ -r "$rules" ] || die "--rules $rules does not read"
[ -z "$alerts_file" ] || [ -r "$alerts_file" ] || die "--alerts-file $alerts_file does not read"
mkdir -p "$out" || die "$out cannot be made"
out="$(cd "$out" && pwd)"
run="rr$(date -u +%Y%m%dT%H%M%SZ)$$"
started="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
container=""
cleanup() { [ -z "$container" ] || podman rm -f -v "$container" >/dev/null 2>&1; }
trap cleanup EXIT

# the storm from the export: the root and all that depends on it
python3 - "$assets" "$root" "$run" "$out" <<'PY' || exit 2
import hashlib, json, sys
path, root, run, out = sys.argv[1:5]
raw = open(path, "rb").read()
try:
    rows = json.loads(raw)
    assert isinstance(rows, list) and all(isinstance(r, dict) and isinstance(r.get("identity"), str) for r in rows)
except Exception as e:
    sys.exit(f"recorded-run: {path} is no asset-register export ([{{identity, depends_on, …}}]): {e}")
down = {}
for r in rows:
    for u in r.get("depends_on") or []:
        down.setdefault(u, set()).add(r["identity"])
def below(a):
    seen, todo = set(), [a]
    while todo:
        for d in down.get(todo.pop(), ()):
            if d not in seen:
                seen.add(d); todo.append(d)
    return seen
ids = {r["identity"] for r in rows}
if root:
    if root not in ids:
        sys.exit(f"recorded-run: --root {root} is no asset of the export")
else:
    root = max(sorted(ids), key=lambda a: len(below(a)), default="")
deps = sorted(below(root)) if root else []
if not deps:
    sys.exit("recorded-run: the export has no asset another one depends on (no depends_on edge): nothing to fold — is it the export of discovery?")
alerts = []
for a in [root] + deps:
    for name in (("AssetDown", "critical"), ("AssetUnreachable", "warning")):
        alerts.append({"labels": {"alertname": name[0], "severity": name[1], "asset": a, "ao_recorded_run": run},
                       "annotations": {"summary": f"{name[0]} on {a} (recorded run of the correlator)"}})
json.dump({"root": root, "dependants": deps, "assets": len(rows), "sha256": hashlib.sha256(raw).hexdigest()}, open(f"{out}/storm.json", "w"))
json.dump(alerts, open(f"{out}/storm-alerts.json", "w"))
open(f"{out}/assets.sha256", "w").write(hashlib.sha256(raw).hexdigest() + "  " + path + "\n")
PY

# the Alertmanager: the one named, one in a container, or (the script's test) a saved answer
source="alertmanager"; am_version=""
if [ -n "$alerts_file" ]; then
  source="stand-in"
  cp "$alerts_file" "$out/alerts.json"
else
  command -v curl >/dev/null 2>&1 || die "curl is not found"
  if [ -z "$am" ]; then
    command -v podman >/dev/null 2>&1 || die "no --alertmanager URL and no podman to start one"
    container="ao-crlt-recorded-$run"
    podman run -d --name "$container" -p 127.0.0.1::9093 "$image" \
      --config.file=/etc/alertmanager/alertmanager.yml --storage.path=/alertmanager --cluster.listen-address= >/dev/null \
      || die "the Alertmanager container did not start ($image)"
    port="$(podman port "$container" 9093/tcp | head -1 | sed 's/.*://')"
    [ -n "$port" ] || die "the Alertmanager container has no port"
    am="http://127.0.0.1:$port"
  fi
  am="${am%/}"
  for _ in $(seq 1 120); do curl -fsS -o /dev/null "$am/-/ready" 2>/dev/null && break; sleep 0.5; done
  am_version="$(curl -fsS "$am/api/v2/status" | python3 -c 'import json,sys; print(json.load(sys.stdin)["versionInfo"]["version"])' 2>/dev/null)"
  [ -n "$am_version" ] || die "$am answers no /api/v2/status: no Alertmanager there"
  # the storm, in batches as a Prometheus sends them; each alert ends by itself after ten minutes
  python3 - "$out/storm-alerts.json" <<'PY' > "$out/storm-post.json"
import datetime, json, sys
now = datetime.datetime.now(datetime.timezone.utc)
alerts = json.load(open(sys.argv[1]))
for i, a in enumerate(alerts):
    a["startsAt"] = (now - datetime.timedelta(seconds=len(alerts) - i)).isoformat()
    a["endsAt"] = (now + datetime.timedelta(minutes=10)).isoformat()
json.dump(alerts, sys.stdout)
PY
  code="$(curl -sS -o "$out/post.out" -w '%{http_code}' -H 'Content-Type: application/json' --data-binary "@$out/storm-post.json" "$am/api/v2/alerts")"
  [ "$code" = 200 ] || die "the Alertmanager did not take the storm (HTTP $code: $(head -c 300 "$out/post.out"))"
  want="$(python3 -c 'import json,sys; print(len(json.load(open(sys.argv[1]))))' "$out/storm-alerts.json")"
  for _ in $(seq 1 60); do
    curl -fsS -G --data-urlencode "filter=ao_recorded_run=\"$run\"" "$am/api/v2/alerts" > "$out/alerts.json" 2>/dev/null
    have="$(python3 -c 'import json,sys; print(len(json.load(open(sys.argv[1]))))' "$out/alerts.json" 2>/dev/null || echo 0)"
    [ "$have" -ge "$want" ] && break
    sleep 0.5
  done
  [ "${have:-0}" -ge "$want" ] || die "the Alertmanager holds $have of the $want alerts of the storm"
  rm -f "$out/post.out" "$out/storm-post.json"
fi

# its alerts as the correlator's events: the fingerprint and start as the id, the labels as attributes
python3 - "$out/alerts.json" "$out/events.jsonl" <<'PY' || die "the alerts do not read as the Alertmanager's API v2 answer"
import json, sys
alerts = json.load(open(sys.argv[1]))
assert isinstance(alerts, list) and alerts, "no alerts"
with open(sys.argv[2], "w") as f:
    for a in sorted(alerts, key=lambda a: (a["startsAt"], a["fingerprint"])):
        attrs = dict(a["labels"]); attrs["state"] = a.get("status", {}).get("state", "")
        f.write(json.dumps({"id": a["fingerprint"] + "@" + a["startsAt"], "at": a["startsAt"], "attrs": attrs}) + "\n")
PY

if [ -n "$rules" ]; then cp "$rules" "$out/rules.yaml"; else
  cat > "$out/rules.yaml" <<'YAML'
# the recorded run's rules: every alert of an asset is one correlated event,
# and the assets that depend on a failing one fold under it
rules:
  - name: asset
    key: [asset]
    asset: asset
    window: 10m
YAML
fi

"${CRLT[@]}" correlate --rules "$out/rules.yaml" --input "$out/events.jsonl" --assets "$assets" --output json > "$out/result.json" 2> "$out/correlate.err"
rc=$?
[ $rc -eq 0 ] || { cat "$out/correlate.err" >&2; die "aoex crlt correlate ended with $rc"; }
rm -f "$out/correlate.err"
crlt_version="$("${CRLT[@]}" --version 2>/dev/null | head -1)"

python3 - "$out" "$source" "$am_version" "${image}" "${container:+container}" "$crlt_version" "$started" "$run" "${rules:+given}" <<'PY'
import json, sys
out, source, am_version, image, how, crlt_version, started, run, rules_given = sys.argv[1:10]
storm = json.load(open(f"{out}/storm.json")); res = json.load(open(f"{out}/result.json"))
events = [json.loads(l) for l in open(f"{out}/events.jsonl")]
live = [c for c in res["correlated"] if "merged_into" not in c]
# a correlator before the statistics: counted here, the same way
stats = res.get("stats") or {"correlated": len(live), "merged": len(res["correlated"]) - len(live),
                              "ratio": round(sum(c["count"] for c in live) / len(live), 2) if live else 0}
roots = [c for c in live if c.get("root") == storm["root"]]
folded = len(roots) == 1 and sorted(roots[0].get("symptoms", [])) == storm["dependants"] and roots[0]["count"] == len(events)
ok = len(events) == 2 * (1 + len(storm["dependants"])) and (folded or bool(rules_given))
rec = {
    "run": run, "started": started,
    "recorded": source == "alertmanager" and ok,
    "alertmanager": {"source": source, "version": am_version, "started_by": ("this script, in a container of " + image) if how else ("" if source != "alertmanager" else "ran already")},
    "correlator": crlt_version,
    "assets": {"sha256": storm["sha256"], "rows": storm["assets"], "root": storm["root"], "dependants": len(storm["dependants"])},
    "rules": "given (--rules)" if rules_given else "the script's (one rule per asset, root folding)",
    "events": len(events), "correlated": stats["correlated"], "ratio": stats["ratio"], "merged": stats.get("merged", 0),
    "folded_under_the_root": folded,
}
json.dump(rec, open(f"{out}/record.json", "w"), indent=2); open(f"{out}/record.json", "a").write("\n")
lines = [
    "# Recorded run of the correlator", "",
    f"- Run: `{run}`, started {started} (UTC).",
    f"- Alertmanager: {('version ' + am_version + ', ' + rec['alertmanager']['started_by']) if source == 'alertmanager' else 'a STAND-IN (a saved answer): this is no recorded run'}.",
    f"- Correlator: `{crlt_version}`.",
    f"- Asset-register export: {storm['assets']} assets, sha256 `{storm['sha256']}`.",
    f"- The storm: the root asset `{storm['root']}` and its {len(storm['dependants'])} dependants, two alerts each: {len(events)} alerts read back from the Alertmanager.",
    f"- Rules: {rec['rules']}.",
    f"- Result: {len(events)} events → {stats['correlated']} correlated event(s), ratio {stats['ratio']}, {stats.get('merged', 0)} merged into a root.",
    f"- Folded under the root: {'yes — one correlated event, every dependant a symptom' if folded else 'NO'}.",
    f"- Verdict: {'recorded' if rec['recorded'] else ('ran against a stand-in' if source != 'alertmanager' else 'NOT what the rules promise')}.", "",
    "Files: `alerts.json` (the Alertmanager's answer), `events.jsonl`, `rules.yaml`, `result.json`, `record.json`, `assets.sha256`.", "",
]
open(f"{out}/record.md", "w").write("\n".join(lines))
print("\n".join(lines[2:11]))
sys.exit(0 if ok else 1)
PY
rc=$?
rm -f "$out/storm.json" "$out/storm-alerts.json"
[ $rc -eq 0 ] || exit 1
[ "$source" = alertmanager ] || exit 3
exit 0
