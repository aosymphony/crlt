---
kind: architecture
---

# crlt — event correlation

Many events that are the same become ONE correlated event.

- It is the one correlator of the fleet: moni groups its problems with it, prbl its occurrences, obsv its alerts and message records (`aoex obsv correlate alerts`), the workflow engine its failure notices, the Results view and the failure e-mail read its output.
- It is a library (`crlt-lib`, modules `crlt_lib::correlate` and `crlt_lib::expr`), no daemon: pure functions over an event list plus an incremental form for streams.
- msgh re-exports it as `msgh_lib::correlate` for one release, so its callers build unchanged; new code names `crlt_lib::correlate`.
- `aoex crlt check rules` checks a rules file, `aoex crlt correlate` folds an event file offline ([`commands.md`](commands.md)).
- `aoex crlt list rules`, `show rule`, `set rule`, `delete rule` manage a family's rules file (`$AO_HOME/config/<family>/correlation.yaml`) rule by rule: a change is checked whole and may be tried on events before it is written ([`commands.md`](commands.md#set-rule)).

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

A rules file is `{rules: [Rule], inhibit, enrich, changes}`; only `rules` is required.

The first rule that takes an event correlates it.

| field | required | meaning |
|---|---|---|
| `name` | yes | the rule's name; unique; part of every correlated id; `unmatched` is reserved |
| `match` | no | attribute → value, list of values (`*` = any value, attribute present) or a test (below); empty = every event |
| `when` | no | a CEL expression the event must make `true` as well (below) |
| `key` | yes (or `asset`) | the attributes that make events the same; an event lacking one is not taken by this rule |
| `window` | yes | how long events fold together: `90s`, `10m`, `1h`, `1d`, `2w` or plain seconds |
| `mode` | no | `sliding` (default): the window runs from the last member; `fixed`: from the first member |
| `max_duration` | no | the longest a correlated event stays open, whatever joins it: a storm that never pauses is cut into successive correlated events |
| `asset` | no | the attribute that names the event's asset; it joins the key and turns on root/symptom folding |
| `resolve` | no | which events clear (attribute → value, list or test, e.g. `{state: [ok, resolved]}`); the rule never takes a clearing event |
| `min_count` | no | the correlated event is held (not reported) until it has this many members |
| `expect` | no | `{match, within, report}`: the follow-up due after the rule's event; `report: missing` (the default): when it does not come, the correlated event is reported `missing`; `report: match`: when it comes in time, the correlated event is reported `matched` (a sequence: A followed by B within t) |

Every field but `name`, `key` (or `asset`) and `window` is optional and changes nothing when absent.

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

## Match tests

A `match` entry may be a test instead of a value or a list; every part given must hold:

| part | holds when |
|---|---|
| `re` | the value matches the regular expression (Rust `regex` syntax, unanchored: `^…$` anchors) |
| `not` | the value is not this value, not one of this list, or does not pass this test |
| `gt` · `ge` · `lt` · `le` | the value reads as a number and compares so |
| `exists` | `true`: the attribute is present; `false`: it is absent |

- A missing attribute passes only `exists: false` and `not`.
- An unknown part, an empty test or a bad regular expression makes the file not hold (CRLT1001E).

```yaml
match:
  host: { re: '^web[0-9]+$' }
  env: { not: [test, dev] }
  latency_ms: { gt: 500, le: 10000 }
  ticket: { exists: false }
```

## Expressions — `when`

`when` is an expression in a subset of CEL (the Common Expression Language), compiled when the rules file is read.

| element | forms |
|---|---|
| values | strings `'…'` or `"…"`, numbers, `true`, `false`, `null`, lists `[a, b]` |
| attributes | `attrs.name`, `attrs["name-with-dashes"]`, or the bare name; a missing attribute is `null` |
| attributes of the event itself | `event.at` (its time, a timestamp), `event.id` |
| operators | `==` `!=` `<` `<=` `>` `>=` `in` `!` `&&` `\|\|`, `+` `-`, parentheses |
| functions | `has(attrs.x)`, `size(x)`, `int(x)`, `double(x)`, `string(x)`, `timestamp(x)` (an RFC 3339 time), `duration(x)` (`90s`, `10m`, `1h`, `1d` as seconds) |
| methods | `x.startsWith(s)`, `x.endsWith(s)`, `x.contains(s)`, `x.matches('regex')` (a literal pattern), `x.size()`, `x.split(sep)` (a string as a list, the parts trimmed, empty parts left out) |
| macros over a list | `l.exists(v, cond)`, `l.all(v, cond)`, `l.map(v, expr)`, `l.filter(v, cond)`; `v` names the element inside the macro |
| methods of a timestamp | `t.getHours()`, `t.getMinutes()`, `t.getDayOfWeek()` (0 = Sunday), `t.getDate()` (day of the month, from 1), `t.getMonth()` (from 0), `t.getFullYear()`, all in UTC |

- Attributes are strings; a string compares numerically with a number when it reads as one.
- An expression that cannot be evaluated for an event is not `true`; `&&` and `||` absorb that when the other side decides, `exists` and `all` when another element decides.
- Timestamps compare with each other; a timestamp minus a timestamp is a number of seconds; a timestamp plus or minus seconds is a timestamp.
- `+` adds numbers (a string that reads as a number counts as one) and joins two strings of which one is no number.
- A literal `timestamp('…')` or `duration('…')` that does not read makes the file not hold; an attribute that does not read as a time makes the expression not `true` for that event.
- Not built: `exists_one`, maps, a time zone argument of the timestamp methods, `*` `/` `%`, the conditional `? :`.
- An expression that does not compile makes the file not hold (CRLT1001E).

```yaml
- name: slow-production
  when: 'int(attrs.latency_ms) > 500 && !(env in ["test", "dev"]) && host.matches("^web")'
  key: [service]
  window: 10m
```

## The window

- Sliding (default): an event joins the open correlated event of its key when it arrives at most `window` after that event's `last_seen`; the correlated event closes when more than `window` has passed since its `last_seen` with no new member.
- Fixed (`mode: fixed`): the correlated event closes `window` after its `first_seen`, whatever joins it.
- `max_duration`: the correlated event closes at `first_seen + max_duration` at the latest (`closed_by: max_duration`); a storm that never pauses becomes successive correlated events.
- Without `max_duration`, a storm that never pauses for a whole sliding window stays one correlated event.
- The next event of the key after a close opens a new correlated event.
- The clock is the latest time the correlator saw: event times, or `tick(now)`.

## Clearing — `resolve`

- An event that matches a rule's `resolve` and has the rule's key attributes is a clearing event of that rule; the rule never takes it.
- It clears its subject in the open correlated event of its key: the key itself, or, for a rule with `asset`, its asset — also when that asset is the root or a symptom of an open correlated event of the rule.
- The correlated event closes when every subject is cleared — its key, or its root asset and every symptom — `closed_by: resolved`, long before its window.
- Until then it is updated: `resolved` lists the cleared subjects, `resolutions` the clearing events.
- A clearing event with nothing open to clear correlates like any other event (usually it passes through as `unmatched`).

## Thresholds, absence and sequence — `min_count`, `expect`

- `min_count: N`: the correlated event is `held` — kept, but not reported (no update) — until it has N members; then it is reported (`opened`). Held when its window closes, it closes silently and stays in the result with `held`.
- `expect: {match, within}`: a correlated event of the rule waits for a follow-up — an event matching `expect.match` with the same key — due `within` after its first member; it is held meanwhile.
- The follow-up in time closes it silently (`closed_by: fulfilled`).
- The follow-up overdue: it is reported (`opened`) with `missing: true` and stays open one `window` after it was due; a late follow-up closes it (`closed_by: resolved`).
- `expect: {match, within, report: match}` is the sequence pattern: A (the rule's event) followed by B (`expect.match`, same key) within `within`.
- The follow-up in time: the correlated event is reported (`opened`) with `matched: true` and the follow-up's id in `resolutions`; it stays open over its `window`, and a further event of the rule joins it (`updated`).
- The follow-up not in time: it closes silently (`closed_by: not_followed`, still `held`); a follow-up after that is an event like any other.
- A sequence rule with `min_count: N` needs N events of the rule before the follow-up (five failed logins, then one that succeeds); with fewer the follow-up closes it silently (`closed_by: fulfilled`, still `held`).
- `expect` and `resolve` exclude each other in one rule (the follow-up is the clearing event).

## Inhibition — `inhibit`

A rules file may list inhibitions (Alertmanager's `inhibit_rules`):

```yaml
inhibit:
  - name: switch-down
    source: { alertname: SwitchDown }
    target: { alertname: [PortDown, LinkFlap] }
    equal: [device]
```

- While an open correlated event holds a `source` event, an event matching `target` with the same values of the `equal` attributes (a missing attribute is the empty value) is inhibited.
- It still correlates; the correlated event it opens carries `inhibited_by` (the source's correlated id) and is not reported.
- When the source's correlated event closes, the inhibited ones still open are released and reported (`opened`).
- An event that matches both source and target is not inhibited by that inhibition; a source event must be taken by a rule.

## Silences and maintenance windows — `silences`

```yaml
silences:
  - name: db-maintenance
    match: { asset: db1 }
    from: 2026-12-27T22:00:00Z
    until: 2026-12-28T02:00:00Z
    note: change 4711
```

- A silence holds from `from` until `until` (exclusive); a maintenance window is a silence on its assets.
- An event that matches a silence holding at the event's time still correlates; the correlated event it opens is not reported (`silenced_by` names the silence).
- When the silence ends and the correlated event is still open, it is reported then (`opened`); one that opened and closed inside the silence is never reported and stays in the result with `silenced_by`.
- An event that joins a correlated event already reported is a member like any other: a silence does not take back what was said.
- A silence needs a name (unique), a match and an `until` after its `from`; the first silence that matches is the one named.
- The consumers keep their own windows where they have them (moni's maintenance windows suppress its problems); `silences` is the correlator's own, for every consumer of a rules file.

## Enrichment — `enrich`

```yaml
enrich: { by: asset, fields: [service, site] }
```

- Before matching, each event gets the attributes of the asset its `by` attribute names, from the asset register: the export's fields and labels (`aoex crlt correlate --assets`, `Topology::attrs` in the library).
- Only `fields` when given; an attribute the event has already is never overwritten.
- Rules then match and key on the added attributes (`key: [service]`).

## Changes as causes — `changes`

```yaml
changes: { match: { kind: change }, asset: asset, lookback: 1h }
```

- An event matching `changes.match` is a change (a deployment, a configuration change) on the asset its `asset` attribute names (default `asset`); it correlates like any other event besides.
- A correlated event that opens on an asset gets the changes of the `lookback` before it on that asset or on an asset it depends on as `changes` — the same asset first, then upstream, the latest first — and the first as its `cause`.

## Statistics

`Stats::of(correlated)` (and `Correlator::stats()`, and `stats` in `aoex crlt correlate --output json`) measures a result:

| field | meaning |
|---|---|
| `events` | member events (each event counted once; clearing events apart) |
| `correlated` | correlated events (merged ones live in their root and are not counted) |
| `ratio` | `events / correlated`, two decimals — the compression |
| `reported` · `held` · `inhibited` | correlated events reported, held, inhibited |
| `resolved` · `merged` · `missing` · `matched` | closed by clearing events, merged into a root, missing follow-ups, sequences reported |
| `clearing` | clearing and follow-up events received |
| `per_rule` | per rule (`unmatched` included): `events` and `correlated` — the hits per rule |

## Root and symptom

A rule with `asset` folds by dependency.

- The dependencies are a `Topology`: asset → the assets it depends on (upstream), walked transitively and cycle-safe.
- The fleet's source of dependencies is the asset-register export of discovery: disc's asset graph exports `AssetRow {identity, kind, labels, depends_on}`; moni and obsv read that export (`--assets`) and hand its edges to the correlator.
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
| `window` | its rule's window; it closes at `last_seen + window` (sliding) or `first_seen + window` (fixed), at most `first_seen + max_duration` |
| `merged_into` | set on one merged into a root's correlated event |
| `mode` · `max_duration` | its rule's window mode (absent = sliding) and maximum duration |
| `closed_by` | why it closed: `window`, `max_duration`, `merged`, `resolved`, `fulfilled`, `not_followed` (absent while open and on a pass-through) |
| `resolved` · `resolutions` | the subjects cleared, the clearing (or follow-up) events received |
| `held` | not reported: below `min_count`, or its expectation not due |
| `expect_until` · `missing` | when the follow-up is due; `true` once it is overdue (reported) |
| `sequence` · `matched` | its rule reports the sequence (`report: match`); `true` once the follow-up came in time (reported) |
| `inhibited_by` | the correlated event whose source inhibits it |
| `silenced_by` | the silence or maintenance window its opening event fell into (not reported until it ends) |
| `cause` · `changes` | the likeliest change, every change of the lookback ranked |

Every field from `mode` on is absent when it is empty or default: a rule without the new fields gives the shape it always gave.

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
| `Topology::with_attrs(asset, attrs)` | an asset's own attributes, for `enrich` |
| `Rule::takes(event)` · `clears` · `follows` | does the rule take the event; is it a clearing event; the expected follow-up |
| `matches_all(match, event)` | does every test of a match map hold |
| `expr::Expr::parse` / `eval` | compile and evaluate a `when` expression |
| `RuleSet::to_yaml` | the rules file written back (reads back the same) |
| `Stats::of(correlated)` / `Correlator::stats()` | the statistics of a result |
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
| `opened` | a new correlated event; a held one reaching `min_count`; a missing follow-up; a matched sequence; an inhibited one released | sends the one notification |
| `updated` | a member joined an open one, or a subject of it was cleared | updates what it sent (count, last seen, members) |
| `closed` | its window or maximum duration passed, it was cleared, or merged into a root (`closed_by`, `merged_into`) | marks it closed |

Held and inhibited correlated events give no updates until they are reported; one closed before it was reported gives none at all.

The Results view shows correlated events with count, first and last seen and members; the failure e-mail goes once per correlated event on `opened` and repeats update it.

## Configuration

Rules are per family: a rules file under `$AO_HOME/config/<family>/correlation.yaml`, named by the family's settings catalogue.

| family | setting | default rules |
|---|---|---|
| moni | `moni.watch.correlation` (`AO_MONI_WATCH_CORRELATION`) | `asset`: key `[asset]`, asset `asset`, window 10m |
| obsv | `obsv.alert.correlation` (`AO_OBSV_ALERT_CORRELATION`) | `alert`: key `[alertname]`, window 5m; `message`: key `[msg_id, family]`, window 5m |
| every family's results | `<family>.results.correlation` (`AO_<FAMILY>_RESULTS_CORRELATION`, file `$AO_HOME/config/<family>/results-correlation.yaml`) | `same`: key `[msg_id, family, step]`, window 10m |

An absent rules file means the family's shipped default rules.

The results rules are read by clap (`command_spec::results::correlation`) for three readers:

- the Results window (guip) and `aoex <family> results list` correlate a run's event messages per declaration; a message's `step` is its record's `step` field, else the step that started its child run, else its command and sub-command;
- the workflow engine keys a failed run's notice by its correlated event (the failure as an event: `msg_id` WFEN0008E, `family`, `step`, `card`, `run_id`), keeping the correlator across runs in `$AO_DATA/wfen/notify/correlation/<family>.json`.
