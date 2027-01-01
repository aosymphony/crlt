---
kind: reference
title: CRLT — examples of every command
---

# CRLT: examples of every command

6 commands, 16 examples. Find the task in the list, copy the call, change the names.

Names, paths and addresses are examples (`example.com`, `192.0.2.x`, `/srv/demo`). A secret is always a reference (`safe://…`, `file:…`, `env:…`), never a value.

What stands behind an example:

- **tested in** a scenario: the test suite runs a call with these parameters; names and paths are replaced here. *Needs the real system* means the scenario runs only where that system is present.
- **checked against the command's parameters**: every name and value is accepted, but nobody ran this call in a test.

Every parameter of a command: `aoex crlt <command> --help`. The tests: [`tests.md`](tests.md).

## Find a task

**Look** (see, changing nothing)

| You want to | Command |
|---|---|
| List the rules of a family's correlation rules file | [`list rules`](#crlt-list-rules) |
| Show one rule of a family's correlation rules file | [`show rule`](#crlt-show-rule) |
| Fold an event file into correlated events, offline | [`correlate`](#crlt-correlate) |

**Check** (judge whether it is right)

| You want to | Command |
|---|---|
| Read and validate a correlation rules file | [`check rules`](#crlt-check-rules) |

**Make & delete** (AO makes something new, or deletes it)

| You want to | Command |
|---|---|
| Remove one rule of a family's correlation rules file | [`delete rule`](#crlt-delete-rule) |

**Change** (change something that exists)

| You want to | Command |
|---|---|
| Add or replace one rule of a family's correlation rules file | [`set rule`](#crlt-set-rule) |

## Look

### crlt list rules

**List the rules of a family's correlation rules file**

```sh
aoex crlt list rules
```

Result: Exit 1 when there is no file (CRLT1010E) or it does not hold (CRLT1001E). Checked against the command's parameters.

**The answer as JSON, for a script; only one family**

```sh
aoex crlt list rules --family moni --output json
```

Shows: `--family`, `--output json`. Tested in [`manage-rules`](../../specs/test/cli/wf/manage-rules.yaml).

### crlt show rule

**Show one rule of a family's correlation rules file**

```sh
aoex crlt show rule --family moni --name same-failure
```

Shows: `--family`, `--name`. Result: The text `rule 2 of 2`. Tested in [`manage-rules`](../../specs/test/cli/wf/manage-rules.yaml).

**The answer as JSON, for a script**

```sh
aoex crlt show rule --family moni --name by-asset --output json
```

Shows: `--output json`. Tested in [`manage-rules`](../../specs/test/cli/wf/manage-rules.yaml).

### crlt correlate

**Fold an event file into correlated events, offline**

```sh
aoex crlt correlate --rules /srv/demo/seq.yaml --input /srv/demo/seq.jsonl
```

Result: The text `matched sequence`. Tested in [`correlate-patterns`](../../specs/test/cli/wf/correlate-patterns.yaml).

**The asset-register export whose `depends_on` edges are the topology and whose fields and**

```sh
aoex crlt correlate \
  --rules /srv/demo/context.yaml \
  --input /srv/demo/fails.jsonl \
  --assets /srv/demo/assets.json
```

Shows: `--assets`. Result: The text `cause deploy-db1`. Tested in [`correlate-context`](../../specs/test/cli/wf/correlate-context.yaml).

**The answer as JSON, for a script**

```sh
aoex crlt correlate --rules /srv/demo/rules.yaml --input - --output json
```

Shows: `--output json`. Tested in [`correlate-storm`](../../specs/test/cli/wf/correlate-storm.yaml).

## Check

### crlt check rules

**Read and validate a correlation rules file**

```sh
aoex crlt check rules --rules /srv/demo/cel.yaml
```

Result: The text `when host.matches`. Tested in [`correlate-match`](../../specs/test/cli/wf/correlate-match.yaml).

**The answer as JSON, for a script**

```sh
aoex crlt check rules --rules /srv/demo/rules.yaml --output json
```

Shows: `--output json`. Tested in [`check-rules`](../../specs/test/cli/wf/check-rules.yaml).

**Refused: until must be after from**

```sh
aoex crlt check rules --rules /srv/demo/bad.yaml
```

Shows: a call the command does not accept. Result: The text `until must be after from`. Tested in [`correlate-silences`](../../specs/test/cli/wf/correlate-silences.yaml).

## Make & delete

### crlt delete rule

**Remove one rule of a family's correlation rules file**

```sh
aoex crlt delete rule --family moni --name by-asset
```

Shows: `--family`, `--name`. Result: The text `rule by-asset deleted`. Tested in [`manage-rules`](../../specs/test/cli/wf/manage-rules.yaml).

**See what would happen, and change nothing**

```sh
aoex crlt delete rule --family moni --name by-asset --dry-run true
```

Shows: `--dry-run true`. Result: What it would do; nothing is changed. Tested in [`manage-rules`](../../specs/test/cli/wf/manage-rules.yaml).

**The answer as JSON, for a script**

```sh
aoex crlt delete rule --name demo --output json
```

Shows: `--output json`. Checked against the command's parameters.

## Change

### crlt set rule

**Add or replace one rule of a family's correlation rules file**

```sh
aoex crlt set rule --family moni --name same-failure --rule /srv/demo/same-failure.yaml
```

Shows: `--family`, `--name`, `--rule`. Result: The text `rule same-failure added (position 1; 0 → 1 rule(s))`. Tested in [`manage-rules`](../../specs/test/cli/wf/manage-rules.yaml).

**See what would happen, and change nothing**

```sh
aoex crlt set rule \
  --family moni \
  --name same-failure \
  --rule /srv/demo/same-failure.yaml \
  --input /srv/demo/day.jsonl \
  --dry-run true \
  --output json
```

Shows: `--input`, `--dry-run true`, `--output json`. Result: What it would do; nothing is changed. Tested in [`manage-rules`](../../specs/test/cli/wf/manage-rules.yaml).

**Put the rule before this one**

```sh
aoex crlt set rule \
  --family moni \
  --name by-asset \
  --rule /srv/demo/by-asset.yaml \
  --before same-failure
```

Shows: `--before`. Tested in [`manage-rules`](../../specs/test/cli/wf/manage-rules.yaml).

## Without an example

- `delete policy`, `get policy`, `set policy`: the same in every family
