---
kind: reference
topic: configs
---

# CRLT configuration

*The correlator has no configuration of its own: a rules file is the configuration of the family that correlates with it. The rules format is in [`correlation.md`](correlation.md#the-rule).*

## The rules files of the families

| Family | Setting | File |
|---|---|---|
| moni | `moni.watch.correlation` (`AO_MONI_WATCH_CORRELATION`) | `$AO_HOME/config/moni/correlation.yaml` |
| obsv | `obsv.alert.correlation` (`AO_OBSV_ALERT_CORRELATION`) | `$AO_HOME/config/obsv/correlation.yaml` |
| every family's results | `<family>.results.correlation` (`AO_<FAMILY>_RESULTS_CORRELATION`) | `$AO_HOME/config/<family>/results-correlation.yaml` |

- `aoex crlt check rules --rules <file>` checks any of them before it is put in force.
- `aoex crlt correlate --rules <file> --input <events>` shows what a changed file would make of events that already happened.

## Environment

- `aoex crlt` reads no environment variable of its own; `AO_HOME` and `AO_DATA` are not read.
