---
kind: reference
topic: schedules
---

# CRLT schedules

*The correlator has no schedules. It ships none and nothing in it is scheduled. Schedules are the workflow engine's ([`wfen/docs/md/schedules.md`](../../../wfen/docs/md/schedules.md)).*

## Time in the correlator

- The windows of its rules (sliding, e.g. `10m`) are its only time rule: [`correlation.md`](correlation.md#the-window--sliding).
- Its clock is the latest time it saw: event times, a `tick(now)`, or `aoex crlt correlate --now`.
