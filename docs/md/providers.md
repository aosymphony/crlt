---
kind: reference
topic: providers
---

# CRLT providers

*The correlator uses no provider and keeps no provider catalogue (no `specs/provision/providers.yaml`). It reads events and an asset export it is handed; where they come from is the calling family's.*

## Where its inputs come from

- Events: msgh's message records (`Event::from_record`), moni's problems, obsv's alert-manager alerts, wfen's failed runs — each family makes its own objects events.
- The topology: the asset-register export of discovery (ao-disc, `AssetRow.depends_on`), read by moni and obsv (`--assets`) and by `aoex crlt correlate --assets`.
