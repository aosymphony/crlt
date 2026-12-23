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
