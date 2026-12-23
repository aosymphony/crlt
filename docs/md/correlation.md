---
kind: architecture
---

# crlt — event correlation

Many events that are the same become ONE correlated event.

- It is the one correlator of the fleet: moni groups its problems with it, prbl its occurrences, obsv its alerts and message records (`aoex obsv correlate alerts`), the workflow engine its failure notices, the Results view and the failure e-mail read its output.
- It is a library (`crlt-lib`, module `crlt_lib::correlate`), no daemon: pure functions over an event list plus an incremental form for streams.
- msgh re-exports it as `msgh_lib::correlate` for one release, so its callers build unchanged; new code names `crlt_lib::correlate`.
- `aoex crlt check rules` checks a rules file, `aoex crlt correlate` folds an event file offline ([`commands.md`](commands.md)).

## The event

An `Event` is what the correlator reads (JSON `{id, at, attrs}` — the shape `aoex crlt correlate --input` reads):

| field | meaning |
|---|---|
| `id` | the event's unique id; it becomes a member id |
| `at` | its time (RFC 3339, UTC) |
| `attrs` | flat string attributes the rules match and key on |

`Event::from_record(&record)` makes one of a record that implements `AsEvent` — msgh implements it for its `MsgRecord`:

- id `<msg id>@<ts>`, plus `#<run id>` when the record has one;
- attributes `msg_id`, `family`, `severity` (the letter), `command`, `sub`, `run_id`, `node`, `user` where present;
- then every entry of the record's `fields` (strings as they are, other values as JSON) that does not shadow one of those — so a `chain` field is a `chain` attribute.

A family turns its own objects into events: moni a problem, obsv an alert-manager alert.

## The rule

A rules file is `{rules: [Rule]}`.

The first rule that takes an event correlates it.

| field | required | meaning |
|---|---|---|
| `name` | yes | the rule's name; unique; part of every correlated id; `unmatched` is reserved |
| `match` | no | attribute → value or list of values (`*` = any value, attribute present); empty = every event |
| `key` | yes (or `asset`) | the attributes that make events the same; an event lacking one is not taken by this rule |
| `window` | yes | how long events fold together: `90s`, `10m`, `1h`, `1d`, `2w` or plain seconds |
| `asset` | no | the attribute that names the event's asset; it joins the key and turns on root/symptom folding |

Example:

```yaml
rules:
  # the same failure message of a family on a chain
  - name: same-failure
    match: { severity: [E, W] }
    key: [msg_id, family, chain]
    window: 10m
  # every check on an asset, and the assets that depend on it
  - name: asset
    key: [asset]
    asset: asset
    window: 10m
```

An event no rule takes passes through as a correlated event of one member, rule `unmatched`, closed at once.

## The window — sliding

- An event joins the open correlated event of its key when it arrives at most `window` after that event's `last_seen`.
- A correlated event closes when more than `window` has passed since its `last_seen` with no new member.
- The next event of the key then opens a new correlated event.
- A storm that never pauses for a whole window stays one correlated event.
- The clock is the latest time the correlator saw: event times, or `tick(now)`.

## Root and symptom

A rule with `asset` folds by dependency.

- The dependencies are a `Topology`: asset → the assets it depends on (upstream), walked transitively and cycle-safe.
- The fleet's source of dependencies is the asset-register export of discovery: ao-disc's asset graph exports `AssetRow {identity, kind, labels, depends_on}`; moni and obsv read that export (`--assets`) and hand its edges to the correlator.
- An event on an asset that depends on an asset with an open correlated event of the same rule joins that one; its asset is listed in `symptoms` and the correlated event's `root` names the upstream asset.
- When the upstream asset's event comes later, the open correlated events of the dependent assets are merged into the new one: they close with `merged_into` naming it, their members are its members.
- Without a topology a rule with `asset` simply keys on the asset.

## The correlated event

| field | meaning |
|---|---|
| `id` | `<rule>:<key values joined by />@<time of the opening event, %Y%m%dT%H%M%SZ>` — stable and readable; a notifier's dedup key |
| `rule` | the rule that correlated it (`unmatched` for a pass-through) |
| `key` | the key attributes and their values |
| `count` | how many events it holds |
| `first_seen` | the earliest member's time |
| `last_seen` | the latest member's time |
| `members` | the member event ids, in the order they joined |
| `root` | the root asset, set when dependent assets were folded under it |
| `symptoms` | the dependent assets folded under `root` |
| `state` | `open` (its window runs) or `closed` |
| `window` | its rule's window; it closes at `last_seen + window` |
| `merged_into` | set on one merged into a root's correlated event |

JSON:

```json
{
  "id": "asset:sw1@20261104T100000Z",
  "rule": "asset",
  "key": {"asset": "sw1"},
  "count": 3,
  "first_seen": "2026-11-04T10:00:00Z",
  "last_seen": "2026-11-04T10:02:00Z",
  "members": ["ping@sw1@2026-11-04T10:00:00Z", "http@web1@2026-11-04T10:01:00Z", "sql@db1@2026-11-04T10:02:00Z"],
  "root": "sw1",
  "symptoms": ["web1", "db1"],
  "state": "open",
  "window": "10m"
}
```

## The API

| item | what it does |
|---|---|
| `RuleSet::from_yaml` / `RuleSet::load` | read and validate a rules file |
| `RuleSet::with_window(d)` | the same rules with every window set to `d` (a `--window` flag) |
| `parse_window` / `format_window` | `10m` ↔ a duration |
| `Topology::new(edges)` | asset → depends-on edges |
| `correlate(events, rules) -> Vec<Correlated>` | the pure form, no topology; the clock ends at the latest event |
| `correlate_with(events, rules, topology, now) -> Vec<Correlated>` | the pure form with topology and an optional `now` that closes expired windows |
| `membership(correlated)` | event id → the correlated id it belongs to (merged ones resolved) |
| `Correlator::new(rules).with_topology(t)` | the incremental form |
| `Correlator::push(event) -> Vec<Update>` | fold one event in |
| `Correlator::tick(now) -> Vec<Update>` | advance the clock; expired windows close |
| `Correlator::open()` / `closed()` / `all()` | the correlated events so far |

- The pure form sorts the events by time, then id, before folding: the same events give the same result whatever their order.
- The result is ordered by `first_seen`, then id.
- `Correlator` serialises (serde), so a standing process keeps it across restarts.
- The pure form and the incremental form agree: folding a list through `push` and `tick` gives what `correlate_with` gives.

## Updates — what a consumer acts on

`push` and `tick` return `Update`s, serialised `{"update": "opened|updated|closed", "event": Correlated}`:

| update | when | a notifier |
|---|---|---|
| `opened` | a new correlated event | sends the one notification |
| `updated` | a member joined an open one | updates what it sent (count, last seen, members) |
| `closed` | its window passed, or it was merged into a root (`merged_into`) | marks it closed |

The Results view shows correlated events with count, first and last seen and members; the failure e-mail goes once per correlated event on `opened` and repeats update it.

## Configuration

Rules are per family: a rules file under `$AO_HOME/config/<family>/correlation.yaml`, named by the family's settings catalogue.

| family | setting | default rules |
|---|---|---|
| moni | `moni.watch.correlation` (`AO_MONI_WATCH_CORRELATION`) | `asset`: key `[asset]`, asset `asset`, window 10m |
| obsv | `obsv.alert.correlation` (`AO_OBSV_ALERT_CORRELATION`) | `alert`: key `[alertname]`, window 5m; `message`: key `[msg_id, family]`, window 5m |
| every family's results | `<family>.results.correlation` (`AO_<FAMILY>_RESULTS_CORRELATION`, file `$AO_HOME/config/<family>/results-correlation.yaml`) | `same`: key `[msg_id, family, step]`, window 10m |

An absent rules file means the family's shipped default rules.

The results rules are read by ao-clap (`command_spec::results::correlation`) for three readers:

- the Results window (fgui) and `aoex <family> results list` correlate a run's event messages per declaration; a message's `step` is its record's `step` field, else the step that started its child run, else its command and sub-command;
- the workflow engine keys a failed run's notice by its correlated event (the failure as an event: `msg_id` WFEN0008E, `family`, `step`, `card`, `run_id`), keeping the correlator across runs in `$AO_DATA/wfen/notify/correlation/<family>.json`.
