---
kind: reference
topic: scripts
---

# CRLT scripts

*The shell entry point of the correlator and the shell forms of its cards. The commands themselves are in [`commands.md`](commands.md).*

## The entry point

- `scripts/aoex.sh` delegates every command to the fleet driver: [the entry point](../../../ao/docs/md/scripts.md#the-entry-point).

```sh
aoex sdlc run test --family crlt          # the shell scenario suite
scripts/aoex.sh crlt generate all      # man pages, the CLI spec, the API docs
```

## The shell forms of the cards

- `scripts/wf/atomic/<command>.sh` — one standalone shell form per card of `specs/run/wf/atomic/` (4 of them): the compiled command as plain shell, for a host without the workflow engine.
- How the shell forms are made and run, and the policy scripts every family has: [the shell forms of the cards](../../../ao/docs/md/scripts.md#the-shell-forms-of-the-cards-in-every-family).
- There is no `scripts/wf/base/`: crlt has no workflow cards.

| Script | Card |
|---|---|
| `check.rules.sh` | `check rules` |
| `correlate.sh` | `correlate` |
| `get.policy.sh` | `get policy` |
| `set.policy.sh` | `set policy` |

## The recorded run

- `scripts/recorded-run.sh --assets <export> --out <directory>` fires an alert storm into a real Alertmanager, reads it back through the API (`GET /api/v2/alerts`) and folds it with `aoex crlt correlate` and the dependencies of the asset-register export of discovery.
- The storm is built from the export: the asset with the most dependants (or `--root`) and every asset below it, two alerts each, labelled with the run's id; only these alerts are read back, and they end by themselves after ten minutes.
- `--alertmanager <url>` names an Alertmanager that runs already; without it one is started in a container on the loopback (podman, `--image`) and removed at the end.
- `--rules <file>` replaces the script's rules (one rule per asset with root folding); `--aoex-crlt <program>` names the correlator (default `aoex-crlt` on the PATH, else `aoex crlt`).
- The record in the directory: `alerts.json` (the Alertmanager's answer), `events.jsonl`, `rules.yaml`, `result.json`, `record.json`, `record.md`, `assets.sha256`.
- Exit 0 = recorded (the storm folded into one correlated event under the root); 1 = the fold is not what the rules promise; 2 = usage or something missing; 3 = ran against a stand-in.
- `--alerts-file <file>` takes a saved answer in place of an Alertmanager: the record says stand-in and the exit is 3 (scenario `recorded-run-stand-in`).
- A recorded run needs the export of a real discovery: a hand-written export proves the script, not the correlator on a real estate.

