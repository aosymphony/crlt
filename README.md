# ao-crlt — the correlator

**Many events that are the same become ONE correlated event: the same key within a sliding window, and, over the asset topology, the failures behind a failed asset folded under it as its symptoms.**

- The one correlator of the fleet: moni groups its problems with it, prbl its occurrences, obsv its alerts and message records, the workflow engine its failure notices; the Results view and the failure e-mail read what it makes.
- It came from msgh unchanged (`msgh_lib::correlate`, with its tests); msgh re-exports it as `msgh_lib::correlate` for one release, so its callers did not change.
- The design: [docs/md/correlation.md](docs/md/correlation.md).

## What is here

| Crate | What it holds |
|---|---|
| `crlt-lib` | the correlator (`crlt_lib::correlate`): `RuleSet` and `Rule` (match, key, sliding window, asset), `Event` (`from_record` over `AsEvent`, which msgh implements for its records), `Topology`, `Correlated`; the pure form `correlate` / `correlate_with` / `membership`; the incremental `Correlator` (`push`, `tick`, its `Update`s opened · updated · closed) |
| `aoex-crlt` | `aoex crlt check rules` (a rules file validated, its rules listed) and `aoex crlt correlate` (an event file folded offline — a dry run of a rule change; text or JSON) |

> **substrate · inner** · kind library · surfaces: embedded (`crlt-lib`), CLI (`aoex crlt`)

## Usage

```sh
aoex crlt check rules --rules $AO_HOME/config/moni/correlation.yaml
aoex crlt correlate --rules rules.yaml --input events.jsonl --assets assets.json --now 2026-11-25T12:00:00Z --json
```

```rust
use crlt_lib::correlate::{correlate, Event, RuleSet};

let rules = RuleSet::load("rules.yaml".as_ref())?;
let out = correlate(&events, &rules); // Vec<Correlated>
```

- The commands: [docs/md/commands.md](docs/md/commands.md); the tests: [docs/md/tests.md](docs/md/tests.md).
- `cargo test --workspace` runs the unit tests; `scripts/aoex.sh crlt test cli` the scenarios (`specs/test/cli/`).

## Family graphs

Rust-dependents:

- ao-msgh — re-exports the correlator and makes a message record an event;
- through msgh: ao-moni, ao-prbl, ao-obsv, ao-wfen and ao-clap (the Results correlation).

wf-dependencies: none — crlt is below the workflow plane.
