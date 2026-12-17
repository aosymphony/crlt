# CRLT examples

What ships under `specs/example`: one runnable workflow per example (`wf/`) and the fixtures they use (`fixtures/`). This page is what the GUI's examples documents window shows for the crlt family.

- Every example runs in its own sandbox: `AO_HOME`, `AO_DATA` and `HOME` are directories of the run; nothing is read from or written to an installation.
- The fixtures: `fixtures/rules.yaml` (two rules: the same failure of a family, and every check on an asset), `fixtures/events.jsonl` (a storm of one failure, a switch with the web server and database behind it, an info message), `fixtures/assets.json` (the asset export: web1 depends on sw1, db1 on web1).
- Names are fictitious: `sw1`, `web1`, `db1`.

## Run them

```sh
aoex sdlc run example --family crlt --list-only true        # the examples by name
aoex sdlc run example --family crlt           # every example, as a smoke test
aoex sdlc run example --family crlt --name correlate
```

## The correlator — group `execute`

| Example | Command | What it shows |
|---|---|---|
| `check-rules` | `check rules` | the example rules validated and listed, as text and JSON |
| `correlate` | `correlate` | the events folded: three failures into one, sw1 → web1 → db1 under their root, an unmatched event passed through; with `--now` every window closed |

## Policies — group `govern`

| Example | Command | What it shows |
|---|---|---|
| `set-policy-get-policy` | `set policy`, `get policy` | a parameter policy of `check rules` set, shown and used with `--policy` |
