---
kind: reference
topic: commands
---

# CRLT commands

*Every command of the correlator, `aoex crlt` (binary `aoex-crlt`). Sources: the clap tree in `cli/src/main.rs`, the generated surface spec `specs/run/cli/cli.yaml`, the cards in `specs/run/wf/atomic/`. How the correlator folds events: [`correlation.md`](correlation.md).*

## How the commands are classified

- Every command is **atomic**: one compiled command, one generated card in `specs/run/wf/atomic/` (4 cards).
- Every command is verb first: `check rules`, `correlate`, `set policy`, `get policy`.
- No command writes anything: `check rules` and `correlate` read their files and print; only `set policy` stores (a parameter policy, the fleet's).

## check rules

```sh
aoex crlt check rules --rules PATH [--json]
```

- Reads a correlation rules file (`{rules: [{name, match, key, window, asset}]}`) and validates it: every rule named, unique and not `unmatched`; every rule keyed (a `key` or an `asset`); every window positive.
- Lists the rules in the order they take events: name, key, window, asset, the attributes they match on.
- `--json`: `{file, valid, rules: [{name, key, window, asset, match}]}`.
- Exit 0 valid; exit 1 with `CRLT1001E <file>: the rules do not hold — <reason>` when it is not.

## correlate

```sh
aoex crlt correlate --rules PATH --input FILE [--assets FILE] [--now TS] [--json]
```

- Folds an event file into correlated events, offline: a dry run of a rule change against events that already happened.
- `--input`: a JSON array, or one JSON object per line, of `{id, at, attrs}` events; `-` reads stdin. An object that is no event is skipped and said (`CRLT1003W`).
- `--assets`: the asset-register export (`[{identity, depends_on}]`, the one moni and obsv read); its `depends_on` edges are the topology that folds symptoms under their root for a rule that names an asset.
- `--now`: the clock after the last event (RFC 3339); windows that passed before it close. Empty = the latest event's time.
- Text: `<events> event(s) → <n> correlated event(s)`, then one line per correlated event (id, state, count, first … last seen, root and symptoms); the ones merged into a root are left out of the text.
- `--json`: `{events, skipped, correlated: [Correlated]}` — every correlated event, merged ones included (the shape in [`correlation.md`](correlation.md#the-correlated-event)).
- Exit 0; exit 1 when the rules do not hold (`CRLT1001E`); exit 2 when the events do not read (`CRLT1002E`), `--now` is no time (`CRLT1004E`) or the asset export does not read (`CRLT1005E`).

## set policy, get policy

- The fleet's parameter policies (ao-clap `policy-lib`), for `check rules` and `correlate`: [`policies.md`](policies.md).

## The messages

| Id | Text |
|---|---|
| `CRLT1001E` | `{path}: the rules do not hold — {reason}` |
| `CRLT1002E` | `{path}: the events do not read — {reason}` |
| `CRLT1003W` | `{path}: {count} object(s) that are no event ({id, at, attrs}) skipped` |
| `CRLT1004E` | `--now {value}: not an RFC 3339 time (e.g. 2026-11-25T12:00:00Z)` |
| `CRLT1005E` | `{path}: the asset export does not read — {reason}` |

- The catalog is `specs/msgs/messages.yaml`; the blocks 8000–8099 (policy) and 8120–8129 (dry run) are the fleet's.

## The library surface

- The correlator itself is `crlt-lib` (`crlt_lib::correlate`): rules, events, the pure and the incremental form — [`correlation.md`](correlation.md#the-api).
- Its callers: msgh (re-exports it as `msgh_lib::correlate` for one release), moni, prbl, obsv, wfen and ao-clap (the Results correlation).
