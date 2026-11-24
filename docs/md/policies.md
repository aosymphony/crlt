---
kind: reference
topic: policies
---

# CRLT policies

*The stored, named parameters of the correlator's commands. crlt's parameter policies are the fleet policy (ao-clap `policy-lib`), the same model, store and precedence as in [every family](../../../ao/docs/md/policies.md#parameter-policies-in-every-family). Which events fold together is not a policy: that is the rules file ([`correlation.md`](correlation.md#the-rule)).*

## Parameter policies

- The commands a policy may be set for: `check rules`, `correlate`.
- A policy of `correlate` may hold its rules file, its asset export, its `--now` and `--json`: `aoex crlt set policy --command correlate --name moni-rules --rules $AO_HOME/config/moni/correlation.yaml`.
