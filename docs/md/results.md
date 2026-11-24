---
kind: reference
topic: results
---

# CRLT results

*The correlator makes the correlated events every family's results show; it keeps none itself. It has no `specs/run/results.yaml`, and its cards carry no `results:`.*

## Correlated events

- Many events that are the same become one correlated event: `id`, `rule`, `key`, `count`, `first_seen`, `last_seen`, `members`, `root`, `symptoms`, `state`, `window`, `merged_into` — [`correlation.md`](correlation.md#the-correlated-event).
- The Results view and `aoex <family> results list` show them per run; moni keeps its problem groups in prbl's store; the workflow engine keeps its failure correlator in `$AO_DATA/wfen/notify/correlation/<family>.json`.

## Outputs

| Command | Result | Where |
|---|---|---|
| `check rules` | the rules, valid or refused | stdout (text or JSON), the refusal on stderr |
| `correlate` | the correlated events of an event file | stdout (text or JSON); nothing is written |
