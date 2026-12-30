//! `aoex crlt` — THE CORRELATOR (family crlt).
//!
//! The correlator itself is `crlt-lib` (it came from msgh unchanged); this
//! command is its offline surface:
//!
//! - `aoex crlt check rules --rules PATH` — a rules file read and validated
//!   (names unique, every rule keyed, windows positive), its rules listed;
//! - `aoex crlt correlate --rules PATH --input FILE [--assets FILE] [--now TS]`
//!   — an event file folded into correlated events: a dry run of a rule
//!   change against events that already happened. Nothing is written.
//! - `aoex crlt list rules | show rule | set rule | delete rule --family F`
//!   — a family's rules file as managed records ([`rules`]): set and delete
//!   check the whole file first, may try it on events (`--input`), and have
//!   a dry run.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use chrono::{DateTime, Utc};
use clap::{Parser, Subcommand};
use crlt_lib::correlate::{correlate_with, format_window, Correlated, CorrState, Event, RuleSet, Stats, Topology};
use serde_json::{json, Value};

mod rules;

/// The family's message catalog (CRLT<NNNN><severity>).
const MESSAGES: &str = include_str!("../../specs/msgs/messages.yaml");

/// The correlator: rules fold many events into one correlated event — the
/// same key within a sliding window, and, for a rule that names the asset,
/// the events of assets that depend on a failed asset under that one
/// (root and symptoms). `check rules` validates a rules file; `correlate`
/// folds an event file offline — a dry run of a rule change.
#[derive(Parser)]
#[command(name = "aoex-crlt", bin_name = "aoex crlt", version, disable_help_subcommand = true)]
struct Cli {
    #[command(subcommand)]
    command: Top,
}

#[derive(Subcommand)]
enum Top {
    /// Check: rules (a correlation rules file: read and validated).
    Check {
        #[command(subcommand)]
        cmd: CheckCmd,
    },
    /// Fold an event file into correlated events, offline.
    ///
    /// The events (a JSON array, or one JSON object per line: `{id, at,
    /// attrs}`) are folded by the rules in time order (then by id); the
    /// asset export's `depends_on` edges turn on root/symptom folding for
    /// rules that name an asset; `--now` closes the windows that passed
    /// before it (and reports overdue expected follow-ups). The export's
    /// other fields and labels are the assets' attributes for a rules
    /// file's `enrich`. The result carries the statistics: events in,
    /// correlated events out, the compression ratio and the hits per rule.
    /// Nothing is written — a dry run of a rule change against events that
    /// already happened. Exit 1 when the rules do not hold, 2 when a file
    /// does not read.
    #[command(after_long_help = "Examples:\n  aoex crlt correlate --rules rules.yaml --input events.jsonl\n  aoex crlt correlate --rules rules.yaml --input events.json --assets assets.json --now 2026-11-25T12:00:00Z --output json")]
    Correlate {
        /// The correlation rules file (`{rules: [{name, match, when, key,
        /// window, mode, max_duration, asset, resolve, min_count, expect}],
        /// inhibit, enrich, changes}`).
        #[arg(long, value_name = "RULES")]
        rules: PathBuf,
        /// The events: a JSON array or JSON lines of `{id, at, attrs}`;
        /// `-` = stdin.
        #[arg(long, value_name = "INPUT")]
        input: PathBuf,
        /// The asset-register export whose `depends_on` edges are the
        /// topology and whose fields and labels are the assets' attributes
        /// (`[{identity, depends_on, labels, …}]`); empty = no topology.
        #[arg(long, value_name = "ASSETS")]
        assets: Option<PathBuf>,
        /// The clock after the last event (RFC 3339): windows that passed
        /// before it close; empty = the latest event's time.
        #[arg(long, value_name = "NOW")]
        now: Option<String>,
        /// JSON instead of text.
        #[arg(id = "output", long = "output", value_name = "OUTPUT", default_value = "text", value_parser = output_json(), action = clap::ArgAction::Set)]
        json: bool,
    },
    /// List: rules (a family's correlation rules file, in the order they
    /// take events).
    List {
        #[command(subcommand)]
        cmd: ListCmd,
    },
    /// Show: rule (one rule of a family's correlation rules file).
    Show {
        #[command(subcommand)]
        cmd: ShowCmd,
    },
    /// Set: rule (add or replace one rule of a family's correlation rules
    /// file).
    Set {
        #[command(subcommand)]
        cmd: SetCmd,
    },
    /// Delete: rule (remove one rule of a family's correlation rules file).
    Delete {
        #[command(subcommand)]
        cmd: DeleteCmd,
    },
    /// Write the man pages (`aoex-crlt.1`, `aoex-crlt-<verb>.1`).
    #[command(hide = true)]
    GenMan {
        #[arg(long, default_value = "cli/man")]
        out: PathBuf,
    },
    /// Dump the CLI surface spec (`specs/run/cli/cli.yaml`).
    #[command(hide = true, name = "gen-specs-cli")]
    GenSpecsCli {
        #[arg(long, default_value = "specs/run/cli/cli.yaml")]
        out: PathBuf,
    },
}

#[derive(Subcommand)]
enum CheckCmd {
    /// Read and validate a correlation rules file.
    ///
    /// Every rule named (unique, not `unmatched`), keyed (a key or an
    /// asset), with a positive window, every match test and `when`
    /// expression compiled (regex, CEL), `max_duration`, `min_count`,
    /// `expect`, `resolve` in range; inhibitions, enrichment and changes
    /// complete; the rules listed in the order they take events. Exit 1
    /// when the file does not hold.
    #[command(after_long_help = "Examples:\n  aoex crlt check rules --rules $AO_HOME/config/moni/correlation.yaml\n  aoex crlt check rules --rules rules.yaml --output json")]
    Rules {
        /// The correlation rules file (`{rules: [{name, match, when, key,
        /// window, mode, max_duration, asset, resolve, min_count, expect}],
        /// inhibit, enrich, changes}`).
        #[arg(long, value_name = "RULES")]
        rules: PathBuf,
        /// JSON instead of text.
        #[arg(id = "output", long = "output", value_name = "OUTPUT", default_value = "text", value_parser = output_json(), action = clap::ArgAction::Set)]
        json: bool,
    },
}

/// Which rules file: the family's, or one named.
#[derive(clap::Args)]
struct Place {
    /// The family whose rules file it is: `$AO_HOME/config/<family>/correlation.yaml`
    /// (moni, obsv, …); empty when --file names the file.
    #[arg(long, value_name = "FAMILY", default_value = "")]
    family: String,
    /// The rules file itself (a family's Results rules:
    /// `$AO_HOME/config/<family>/results-correlation.yaml`); empty = the
    /// family's.
    #[arg(long, value_name = "FILE")]
    file: Option<PathBuf>,
}

/// Events to try a change on before it is written.
#[derive(clap::Args)]
struct TrialArgs {
    /// Events to fold with the file as it is and as it would be (a JSON
    /// array or JSON lines of `{id, at, attrs}`; `-` = stdin): the two
    /// statistics are reported side by side; empty = no trial.
    #[arg(long, value_name = "INPUT")]
    input: Option<PathBuf>,
    /// The asset-register export for the trial (`[{identity, depends_on,
    /// labels, …}]`); empty = no topology.
    #[arg(long, value_name = "ASSETS")]
    assets: Option<PathBuf>,
    /// The trial's clock after the last event (RFC 3339); empty = the
    /// latest event's time.
    #[arg(long, value_name = "NOW")]
    now: Option<String>,
}

#[derive(Subcommand)]
enum ListCmd {
    /// List the rules of a family's correlation rules file.
    ///
    /// The rules in the order they take events (name, key, window, asset,
    /// match, …), the inhibitions, the enrichment and the changes — what
    /// `check rules` says of the file. Exit 1 when there is no file
    /// (CRLT1010E) or it does not hold (CRLT1001E).
    #[command(after_long_help = "Examples:\n  aoex crlt list rules --family moni\n  aoex crlt list rules --file $AO_HOME/config/clap/results-correlation.yaml --output json")]
    Rules {
        #[command(flatten)]
        place: Place,
        /// JSON instead of text.
        #[arg(id = "output", long = "output", value_name = "OUTPUT", default_value = "text", value_parser = output_json(), action = clap::ArgAction::Set)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum ShowCmd {
    /// Show one rule of a family's correlation rules file.
    ///
    /// Its position among the rules and the rule as YAML (text) or JSON.
    /// Exit 1 when there is no file (CRLT1010E), the file does not hold
    /// (CRLT1001E) or it has no such rule (CRLT1011E).
    #[command(after_long_help = "Examples:\n  aoex crlt show rule --family moni --name by-asset\n  aoex crlt show rule --family obsv --name same-alert --output json")]
    Rule {
        #[command(flatten)]
        place: Place,
        /// The rule's name.
        #[arg(long, value_name = "NAME")]
        name: String,
        /// JSON instead of text.
        #[arg(id = "output", long = "output", value_name = "OUTPUT", default_value = "text", value_parser = output_json(), action = clap::ArgAction::Set)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum SetCmd {
    /// Add or replace one rule of a family's correlation rules file.
    ///
    /// The rule (`--rule`: a YAML map `{match, when, key, window, …}`, or a
    /// rules file holding the rule) replaces the rule of its name in place,
    /// or is added last, or goes before `--before`. The whole file is
    /// checked as `check rules` checks it before anything is written; with
    /// `--input` the events are first folded with the file as it is and as
    /// it would be, and both statistics reported. The file is written
    /// atomically in its canonical form (comments are not kept: CRLT1015W);
    /// its inhibitions, enrichment and changes stay. A missing file is
    /// created. Exit 0; 1 when the result does not hold (CRLT1001E) or
    /// cannot be written (CRLT1013E); 2 when the rule or the events do not
    /// read.
    #[command(after_long_help = "Examples:\n  aoex crlt set rule --family moni --name by-asset --rule by-asset.yaml --input last-day.jsonl --dry-run\n  aoex crlt set rule --family obsv --name same-alert --rule rule.yaml --before by-service")]
    Rule {
        #[command(flatten)]
        place: Place,
        /// The rule's name (a name in --rule must be the same).
        #[arg(long, value_name = "NAME")]
        name: String,
        /// The rule as YAML (`{match, when, key, window, mode, max_duration,
        /// asset, resolve, min_count, expect}`), or a rules file holding it;
        /// `-` = stdin.
        #[arg(long, value_name = "RULE_FILE")]
        rule: PathBuf,
        /// Put the rule before this one (it takes events first); empty =
        /// in place when it exists, else last.
        #[arg(long, value_name = "BEFORE", default_value = "")]
        before: String,
        #[command(flatten)]
        trial: TrialArgs,
        #[arg(long = "dry-run", value_name = "DRY_RUN", num_args = 0..=1, default_missing_value = "true", action = clap::ArgAction::Set, default_value_t = false, help = "true = check the file as it would be, try it on --input and report; nothing written; false (the default) = write it")]
        dry_run: bool,
        /// JSON instead of text.
        #[arg(id = "output", long = "output", value_name = "OUTPUT", default_value = "text", value_parser = output_json(), action = clap::ArgAction::Set)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum DeleteCmd {
    /// Remove one rule of a family's correlation rules file.
    ///
    /// The rest of the file stays as it is (written atomically in its
    /// canonical form); with `--input` the events are first folded with the
    /// file as it is and as it would be. Exit 0; 1 when there is no file
    /// (CRLT1010E), no such rule (CRLT1011E) or it cannot be written
    /// (CRLT1013E).
    #[command(after_long_help = "Examples:\n  aoex crlt delete rule --family moni --name by-asset --dry-run\n  aoex crlt delete rule --file rules.yaml --name noisy --input last-day.jsonl")]
    Rule {
        #[command(flatten)]
        place: Place,
        /// The rule's name.
        #[arg(long, value_name = "NAME")]
        name: String,
        #[command(flatten)]
        trial: TrialArgs,
        #[arg(long = "dry-run", value_name = "DRY_RUN", num_args = 0..=1, default_missing_value = "true", action = clap::ArgAction::Set, default_value_t = false, help = "true = report what the delete would take away (and the trial on --input); nothing written; false (the default) = delete it")]
        dry_run: bool,
        /// JSON instead of text.
        #[arg(id = "output", long = "output", value_name = "OUTPUT", default_value = "text", value_parser = output_json(), action = clap::ArgAction::Set)]
        json: bool,
    },
}

/// A failure: its exit code and its catalog message.
#[derive(Debug)]
struct Fail(u8, String);

/// The catalog's text of message `n`, `{name}` filled from `args`, as
/// `CRLT<NNNN><severity> <text>`.
fn msg(n: u32, args: &[(&str, &str)]) -> String {
    // the catalogue's one parse and render: msgh_lib::Catalog
    match u16::try_from(n).ok().and_then(|n| msgh_lib::Catalog::from_yaml(MESSAGES).ok()?.render(n, args).ok()) {
        Some((id, text)) => format!("{id} {text}"),
        None => format!("CRLT{n:04}E (no text)"),
    }
}

/// THE READS whose verb is no read (the dry-run registry's `class: read`
/// records of crlt, ao-ao specs/catalogs/dry-run.yaml): under the dry
/// run's latch they run — never reported as not run.
const READS: &[&str] = &["correlate"];

fn main() -> ExitCode {
    // the release this binary was built from: `--version`, `info`, the GUI
    command_spec::release_main!();
    // the reads whose verb is no read run under the dry run's latch (READS)
    command_spec::dry_run::declare_reads(READS);
    let cli = command_spec::clap_bridge::parse_with_policy::<Cli>();
    match run(cli) {
        Ok(code) => code,
        Err(Fail(code, m)) => {
            eprintln!("{m}");
            ExitCode::from(code)
        }
    }
}

fn run(cli: Cli) -> Result<ExitCode, Fail> {
    match cli.command {
        Top::Check { cmd: CheckCmd::Rules { rules, json } } => {
            let set = load_rules(&rules)?;
            print_out(&check_rules_report(&rules, &set), json);
            Ok(ExitCode::SUCCESS)
        }
        Top::Correlate { rules, input, assets, now, json } => {
            let set = load_rules(&rules)?;
            let now = match now.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                None => None,
                Some(s) => Some(parse_now(s).ok_or_else(|| Fail(2, msg(1004, &[("value", s)])))?),
            };
            let text = read_input(&input).map_err(|e| Fail(2, msg(1002, &[("path", &input.display().to_string()), ("reason", &e)])))?;
            let (events, skipped) = read_events(&text).map_err(|e| Fail(2, msg(1002, &[("path", &input.display().to_string()), ("reason", &e)])))?;
            if skipped > 0 {
                eprintln!("{}", msg(1003, &[("path", &input.display().to_string()), ("count", &skipped.to_string())]));
            }
            let topology = match assets.as_deref().filter(|p| !p.as_os_str().is_empty()) {
                None => Topology::default(),
                Some(p) => std::fs::read_to_string(p)
                    .map_err(|e| e.to_string())
                    .and_then(|t| topology_of(&t))
                    .map_err(|e| Fail(2, msg(1005, &[("path", &p.display().to_string()), ("reason", &e)])))?,
            };
            let out = correlate_with(&events, &set, &topology, now);
            print_out(&correlate_report(&out, events.len(), skipped), json);
            Ok(ExitCode::SUCCESS)
        }
        Top::List { cmd: ListCmd::Rules { place, json } } => {
            let path = place_path(&place)?;
            let (set, _) = rules::read_set(&path, &place.family)?;
            print_out(&check_rules_report(&path, &set), json);
            Ok(ExitCode::SUCCESS)
        }
        Top::Show { cmd: ShowCmd::Rule { place, name, json } } => {
            let path = place_path(&place)?;
            let (set, _) = rules::read_set(&path, &place.family)?;
            print_out(&rules::show(&path, &set, &name)?, json);
            Ok(ExitCode::SUCCESS)
        }
        Top::Set { cmd: SetCmd::Rule { place, name, rule, before, trial, dry_run, json } } => {
            let path = place_path(&place)?;
            let (set, text) = match rules::read_set(&path, &place.family) {
                Ok(x) => x,
                Err(Fail(1, m)) if m.starts_with("CRLT1010E") => (RuleSet::default(), String::new()),
                Err(e) => return Err(e),
            };
            let r = rules::read_rule(&rule, &name)?;
            let change = rules::upsert(&path, &set, r, Some(before.as_str()))?;
            finish_change(&path, &name, &set, &text, change, &trial, dry_run, json, "set rule")
        }
        Top::Delete { cmd: DeleteCmd::Rule { place, name, trial, dry_run, json } } => {
            let path = place_path(&place)?;
            let (set, text) = rules::read_set(&path, &place.family)?;
            let change = rules::remove(&path, &set, &name)?;
            finish_change(&path, &name, &set, &text, change, &trial, dry_run, json, "delete rule")
        }
        Top::GenMan { out } => gen_man(&out).map(|_| ExitCode::SUCCESS).map_err(|e| Fail(2, e)),
        Top::GenSpecsCli { out } => gen_specs_cli(&out).map(|_| ExitCode::SUCCESS).map_err(|e| Fail(2, e)),
    }
}

fn place_path(p: &Place) -> Result<PathBuf, Fail> {
    rules::rules_path(&p.family, p.file.as_deref(), fndn_prim::place::home_given(&|k| std::env::var(k).ok()).map(|h| h.display().to_string()))
}

/// The events of a trial (`--input`), or none.
fn trial_events(t: &TrialArgs) -> Result<Option<(Vec<Event>, Topology, Option<DateTime<Utc>>)>, Fail> {
    let Some(input) = t.input.as_deref().filter(|p| !p.as_os_str().is_empty()) else { return Ok(None) };
    let now = match t.now.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        None => None,
        Some(s) => Some(parse_now(s).ok_or_else(|| Fail(2, msg(1004, &[("value", s)])))?),
    };
    let label = input.display().to_string();
    let text = read_input(input).map_err(|e| Fail(2, msg(1002, &[("path", &label), ("reason", &e)])))?;
    let (events, skipped) = read_events(&text).map_err(|e| Fail(2, msg(1002, &[("path", &label), ("reason", &e)])))?;
    if skipped > 0 {
        eprintln!("{}", msg(1003, &[("path", &label), ("count", &skipped.to_string())]));
    }
    let topology = match t.assets.as_deref().filter(|p| !p.as_os_str().is_empty()) {
        None => Topology::default(),
        Some(p) => std::fs::read_to_string(p)
            .map_err(|e| e.to_string())
            .and_then(|x| topology_of(&x))
            .map_err(|e| Fail(2, msg(1005, &[("path", &p.display().to_string()), ("reason", &e)])))?,
    };
    Ok(Some((events, topology, now)))
}

/// A set or delete after its change was made and checked: the trial, the
/// write (unless a dry run), the report.
#[allow(clippy::too_many_arguments)]
fn finish_change(path: &Path, name: &str, old: &RuleSet, text: &str, change: rules::Change, t: &TrialArgs, dry_run: bool, json: bool, command: &str) -> Result<ExitCode, Fail> {
    let trial = trial_events(t)?.map(|(events, topo, now)| rules::trial(&events, &topo, now, old, &change.set));
    let report = rules::change_report(path, name, &change, old.rules.len(), trial.as_ref(), dry_run);
    if dry_run {
        command_spec::dry_run::say("crlt", command, command_spec::dry_run::NOTHING_CHANGED, &[("command", command), ("summary", &format!("rule {name} would be {} in {}", change.action, path.display()))]);
    } else {
        if rules::has_comments(text) {
            eprintln!("{}", msg(1015, &[("path", &path.display().to_string())]));
        }
        rules::write(path, &change.set)?;
    }
    print_out(&report, json);
    Ok(ExitCode::SUCCESS)
}

/// The rules, or CRLT1001E (exit 1).
fn load_rules(path: &Path) -> Result<RuleSet, Fail> {
    RuleSet::load(path).map_err(|e| Fail(1, msg(1001, &[("path", &path.display().to_string()), ("reason", &e.to_string())])))
}

fn parse_now(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s).ok().map(|t| t.with_timezone(&Utc))
}

fn read_input(p: &Path) -> Result<String, String> {
    if p.as_os_str() == "-" {
        let mut s = String::new();
        std::io::Read::read_to_string(&mut std::io::stdin(), &mut s).map_err(|e| e.to_string())?;
        return Ok(s);
    }
    std::fs::read_to_string(p).map_err(|e| e.to_string())
}

/// Events from text: a JSON array, or one JSON object per line; objects
/// that are no `{id, at, attrs}` event are counted as skipped, and so are
/// lines that are no JSON (a log cut off in the middle of its last line),
/// unless no line is.
fn read_events(text: &str) -> Result<(Vec<Event>, usize), String> {
    let t = text.trim_start();
    let mut skipped = 0;
    let values: Vec<Value> = if t.starts_with('[') {
        serde_json::from_str(t).map_err(|e| format!("not a JSON array: {e}"))?
    } else {
        let mut read = Vec::new();
        let mut wrong = None;
        for (i, l) in t.lines().map(str::trim).enumerate().filter(|(_, l)| !l.is_empty()) {
            match serde_json::from_str(l) {
                Ok(v) => read.push(v),
                Err(e) => {
                    skipped += 1;
                    wrong.get_or_insert_with(|| format!("line {}: not JSON: {e}", i + 1));
                }
            }
        }
        match wrong {
            Some(w) if read.is_empty() => return Err(w),
            _ => read,
        }
    };
    let mut events = Vec::new();
    for v in values {
        match serde_json::from_value::<Event>(v) {
            Ok(e) => events.push(e),
            Err(_) => skipped += 1,
        }
    }
    Ok((events, skipped))
}

/// The asset-register export: its `depends_on` edges are the topology;
/// each row's other scalar fields and its `labels` are the asset's
/// attributes (a field before a label of the same name).
fn topology_of(text: &str) -> Result<Topology, String> {
    let rows: Vec<Value> = serde_json::from_str(text).map_err(|e| format!("not a JSON array: {e}"))?;
    let mut t = Topology::new(rows.iter().filter_map(|r| {
        let id = r["identity"].as_str()?.to_string();
        let ups: Vec<String> = r["depends_on"].as_array().map(|a| a.iter().filter_map(|u| u.as_str().map(String::from)).collect()).unwrap_or_default();
        Some((id, ups))
    }));
    for r in &rows {
        let (Some(id), Some(obj)) = (r["identity"].as_str(), r.as_object()) else { continue };
        let scalar = |v: &Value| match v {
            Value::String(s) => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            Value::Bool(b) => Some(b.to_string()),
            _ => None,
        };
        let mut attrs: Vec<(String, String)> = obj.iter().filter(|(k, _)| !matches!(k.as_str(), "identity" | "depends_on" | "labels")).filter_map(|(k, v)| Some((k.clone(), scalar(v)?))).collect();
        if let Some(l) = r["labels"].as_object() {
            attrs.extend(l.iter().filter(|(k, _)| !obj.contains_key(k.as_str())).filter_map(|(k, v)| Some((k.clone(), scalar(v)?))));
        }
        if !attrs.is_empty() {
            t = t.with_attrs(id, attrs);
        }
    }
    Ok(t)
}

/// A result: its JSON and its text.
struct Report {
    json: Value,
    text: String,
}

fn print_out(r: &Report, json: bool) {
    if json {
        println!("{}", r.json);
    } else {
        println!("{}", r.text);
    }
}

fn check_rules_report(path: &Path, set: &RuleSet) -> Report {
    let rules: Vec<Value> = set
        .rules
        .iter()
        .map(|r| {
            let mut v = json!({ "name": r.name, "key": r.key, "window": format_window(r.window), "asset": r.asset, "match": r.matches.keys().collect::<Vec<_>>() });
            let o = v.as_object_mut().expect("an object");
            if let Some(w) = &r.when {
                o.insert("when".into(), json!(w.source()));
            }
            if r.mode != crlt_lib::WindowMode::Sliding {
                o.insert("mode".into(), json!("fixed"));
            }
            if let Some(m) = r.max_duration {
                o.insert("max_duration".into(), json!(format_window(m)));
            }
            if !r.resolve.is_empty() {
                o.insert("resolve".into(), json!(r.resolve.keys().collect::<Vec<_>>()));
            }
            if let Some(n) = r.min_count {
                o.insert("min_count".into(), json!(n));
            }
            if let Some(x) = &r.expect {
                o.insert("expect".into(), json!({ "match": x.matches.keys().collect::<Vec<_>>(), "within": format_window(x.within), "report": x.report }));
            }
            v
        })
        .collect();
    let mut text = format!("{}: {} rule(s), valid — the first rule that takes an event correlates it", path.display(), set.rules.len());
    for r in &set.rules {
        text.push_str(&format!("\n  {:<20} key [{}]  window {}", r.name, r.key.join(", "), format_window(r.window)));
        if r.mode != crlt_lib::WindowMode::Sliding {
            text.push_str(" fixed");
        }
        if let Some(m) = r.max_duration {
            text.push_str(&format!("  max {}", format_window(m)));
        }
        if let Some(a) = &r.asset {
            text.push_str(&format!("  asset {a}"));
        }
        if !r.matches.is_empty() {
            text.push_str(&format!("  match {}", r.matches.keys().cloned().collect::<Vec<_>>().join(", ")));
        }
        if let Some(w) = &r.when {
            text.push_str(&format!("  when {}", w.source()));
        }
        if !r.resolve.is_empty() {
            text.push_str(&format!("  resolve {}", r.resolve.keys().cloned().collect::<Vec<_>>().join(", ")));
        }
        if let Some(n) = r.min_count {
            text.push_str(&format!("  min_count {n}"));
        }
        if let Some(x) = &r.expect {
            text.push_str(&format!("  expect {} within {}{}", x.matches.keys().cloned().collect::<Vec<_>>().join(", "), format_window(x.within), if x.report == crlt_lib::correlate::Report::Match { " (report the match)" } else { "" }));
        }
    }
    for (i, x) in set.inhibit.iter().enumerate() {
        let n = x.name.clone().unwrap_or_else(|| format!("#{}", i + 1));
        text.push_str(&format!(
            "\n  inhibit {n}: source {} → target {}  equal [{}]",
            x.source.keys().cloned().collect::<Vec<_>>().join(", "),
            x.target.keys().cloned().collect::<Vec<_>>().join(", "),
            x.equal.join(", ")
        ));
    }
    for x in &set.silences {
        text.push_str(&format!("\n  silence {}: match {}  from {} until {}", x.name, x.matches.keys().cloned().collect::<Vec<_>>().join(", "), x.from.to_rfc3339_opts(chrono::SecondsFormat::Secs, true), x.until.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)));
    }
    if let Some(x) = &set.enrich {
        text.push_str(&format!("\n  enrich by {}  fields [{}]", x.by, if x.fields.is_empty() { "all".to_string() } else { x.fields.join(", ") }));
    }
    if let Some(x) = &set.changes {
        text.push_str(&format!("\n  changes match {}  asset {}  lookback {}", x.matches.keys().cloned().collect::<Vec<_>>().join(", "), x.asset, format_window(x.lookback)));
    }
    let mut j = json!({ "file": path.display().to_string(), "valid": true, "rules": rules });
    if !set.inhibit.is_empty() {
        j["inhibit"] = json!(set.inhibit.iter().map(|x| json!({ "name": x.name, "source": x.source.keys().collect::<Vec<_>>(), "target": x.target.keys().collect::<Vec<_>>(), "equal": x.equal })).collect::<Vec<_>>());
    }
    if !set.silences.is_empty() {
        j["silences"] = json!(set.silences.iter().map(|x| json!({ "name": x.name, "match": x.matches.keys().collect::<Vec<_>>(), "from": x.from, "until": x.until, "note": x.note })).collect::<Vec<_>>());
    }
    if let Some(x) = &set.enrich {
        j["enrich"] = json!({ "by": x.by, "fields": x.fields });
    }
    if let Some(x) = &set.changes {
        j["changes"] = json!({ "match": x.matches.keys().collect::<Vec<_>>(), "asset": x.asset, "lookback": format_window(x.lookback) });
    }
    Report { json: j, text }
}

fn state(s: CorrState) -> &'static str {
    match s {
        CorrState::Open => "open",
        CorrState::Closed => "closed",
    }
}

fn correlate_report(out: &[Correlated], events: usize, skipped: usize) -> Report {
    let live: Vec<&Correlated> = out.iter().filter(|c| c.merged_into.is_none()).collect();
    let stats = Stats::of(out);
    let mut text = format!("{events} event(s) → {} correlated event(s)", live.len());
    if skipped > 0 {
        text.push_str(&format!(" ({skipped} skipped)"));
    }
    for c in &live {
        text.push_str(&format!(
            "\n  {}  {}  count {}  {} … {}",
            c.id,
            state(c.state),
            c.count,
            c.first_seen.format("%Y-%m-%dT%H:%M:%SZ"),
            c.last_seen.format("%Y-%m-%dT%H:%M:%SZ")
        ));
        if let Some(r) = &c.root {
            text.push_str(&format!("  root {r}  symptoms {}", c.symptoms.join(", ")));
        }
        if let Some(why) = c.closed_by {
            text.push_str(&format!("  closed by {}", serde_json::to_value(why).ok().and_then(|v| v.as_str().map(String::from)).unwrap_or_default()));
        }
        if c.held {
            text.push_str("  held");
        }
        if c.matched {
            text.push_str("  matched sequence");
        }
        if c.missing {
            text.push_str("  missing follow-up");
        }
        if let Some(s) = &c.silenced_by {
            text.push_str(&format!("  silenced by {s}"));
        }
        if let Some(i) = &c.inhibited_by {
            text.push_str(&format!("  inhibited by {i}"));
        }
        if let Some(x) = &c.cause {
            text.push_str(&format!("  cause {x}"));
        }
    }
    let per_rule: Vec<String> = stats.per_rule.iter().map(|(r, s)| format!("{r} {} → {}", s.events, s.correlated)).collect();
    text.push_str(&format!("\ncompression {}:1 — {}", stats.ratio, per_rule.join(", ")));
    Report {
        json: json!({ "events": events, "skipped": skipped, "correlated": out, "stats": stats }),
        text,
    }
}

fn gen_specs_cli(out: &Path) -> Result<(), String> {
    use clap::CommandFactory;
    let cmd = command_spec::clap_bridge::with_policy(Cli::command(), "crlt");
    let spec = command_spec::clap_bridge::dump(&cmd, "crlt", "aoex-crlt", false);
    let head = "\
# `crlt` — CLI surface spec: the valid commands at every level (a
# level's children live under its `commands:` wrapper) and every
# parameter (help/type/default/env/possible values).
# Generated by the binary's gen-specs-cli verb from the live clap tree —
# the Rust source stays the single definition. Regenerate after any CLI
# surface change (like gen-man).
";
    let yaml = spec.to_spec_yaml().map_err(|e| e.to_string())?;
    let yaml = command_spec::stamp_kind_markers(&yaml, &[], &[]);
    if let Some(parent) = out.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    std::fs::write(out, format!("{head}{yaml}")).map_err(|e| e.to_string())?;
    println!("wrote {}", out.display());
    Ok(())
}

fn gen_man(out: &Path) -> Result<(), String> {
    use clap::CommandFactory;
    std::fs::create_dir_all(out).map_err(|e| e.to_string())?;
    fn write(cmd: &clap::Command, name: &str, out: &Path) -> Result<(), String> {
        let mut buf = Vec::new();
        clap_mangen::Man::new(cmd.clone().name(name.to_string())).render(&mut buf).map_err(|e| e.to_string())?;
        std::fs::write(out.join(format!("{name}.1")), buf).map_err(|e| e.to_string())?;
        for sub in cmd.get_subcommands().filter(|s| !s.is_hide_set()) {
            write(sub, &format!("{name}-{}", sub.get_name()), out)?;
        }
        Ok(())
    }
    write(&command_spec::clap_bridge::with_policy(Cli::command(), "crlt"), "aoex-crlt", out)
}

/// `--output text|json` read as "JSON wanted" (the commands that took `--json`).
fn output_json() -> impl clap::builder::TypedValueParser<Value = bool> {
    use clap::builder::TypedValueParser as _;
    clap::builder::PossibleValuesParser::new(["text", "json"]).map(|v| v == "json")
}

#[cfg(test)]
mod tests {
    use super::*;

    const RULES: &str = "rules:\n  - name: same-failure\n    match: { severity: E }\n    key: [msg_id, family]\n    window: 10m\n  - name: asset\n    key: [asset]\n    asset: asset\n    window: 10m\n";

    #[test]
    fn check_rules_lists_the_rules() {
        let set = RuleSet::from_yaml(RULES).unwrap();
        let r = check_rules_report(Path::new("r.yaml"), &set);
        assert_eq!(r.json["rules"][0]["name"], "same-failure");
        assert_eq!(r.json["rules"][1]["asset"], "asset");
        assert!(r.text.contains("2 rule(s), valid"), "{}", r.text);
    }

    #[test]
    fn check_rules_refuses_a_bad_file() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("bad.yaml");
        std::fs::write(&p, "rules:\n  - name: a\n    key: []\n    window: 1m\n").unwrap();
        let Err(Fail(code, m)) = load_rules(&p) else { panic!("a rule without a key holds") };
        assert_eq!(code, 1);
        assert!(m.starts_with("CRLT1001E "), "{m}");
        assert!(m.contains("has no key"), "{m}");
    }

    #[test]
    fn correlate_folds_a_storm_into_one_event() {
        let set = RuleSet::from_yaml(RULES).unwrap();
        let lines: String = (0..5)
            .map(|i| format!("{{\"id\":\"e{i}\",\"at\":\"2026-11-25T10:0{i}:00Z\",\"attrs\":{{\"msg_id\":\"PKGM1042E\",\"family\":\"pkgm\",\"severity\":\"E\"}}}}\n"))
            .collect();
        let (events, skipped) = read_events(&format!("{lines}{{\"no\":\"event\"}}\n")).unwrap();
        assert_eq!((events.len(), skipped), (5, 1));
        let out = correlate_with(&events, &set, &Topology::default(), None);
        let r = correlate_report(&out, events.len(), skipped);
        assert_eq!(r.json["correlated"].as_array().unwrap().len(), 1);
        assert_eq!(r.json["correlated"][0]["count"], 5);
    }

    #[test]
    fn correlate_folds_symptoms_under_their_root() {
        let set = RuleSet::from_yaml(RULES).unwrap();
        let (events, _) = read_events(
            r#"[{"id":"ping@sw1","at":"2026-11-25T10:00:00Z","attrs":{"asset":"sw1"}},
                {"id":"http@web1","at":"2026-11-25T10:01:00Z","attrs":{"asset":"web1"}},
                {"id":"sql@db1","at":"2026-11-25T10:02:00Z","attrs":{"asset":"db1"}}]"#,
        )
        .unwrap();
        let topo = topology_of(r#"[{"identity":"web1","depends_on":["sw1"]},{"identity":"db1","depends_on":["web1"]}]"#).unwrap();
        let out = correlate_with(&events, &set, &topo, None);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].root.as_deref(), Some("sw1"));
        assert_eq!(out[0].symptoms, ["web1", "db1"]);
    }

    #[test]
    fn correlate_now_closes_passed_windows() {
        assert!(parse_now("yesterday").is_none());
        let set = RuleSet::from_yaml(RULES).unwrap();
        let (events, _) = read_events(r#"{"id":"a","at":"2026-11-25T10:00:00Z","attrs":{"asset":"sw1"}}"#).unwrap();
        let out = correlate_with(&events, &set, &Topology::default(), parse_now("2026-11-25T11:00:00Z"));
        assert_eq!(out[0].state, CorrState::Closed);
    }

    #[test]
    fn correlate_reports_the_statistics() {
        let set = RuleSet::from_yaml(RULES).unwrap();
        let lines: String = (0..4)
            .map(|i| format!("{{\"id\":\"e{i}\",\"at\":\"2026-11-25T10:0{i}:00Z\",\"attrs\":{{\"msg_id\":\"PKGM1042E\",\"family\":\"pkgm\",\"severity\":\"E\"}}}}\n"))
            .collect();
        let (events, _) = read_events(&lines).unwrap();
        let out = correlate_with(&events, &set, &Topology::default(), None);
        let r = correlate_report(&out, events.len(), 0);
        assert_eq!(r.json["stats"]["ratio"], 4.0);
        assert_eq!(r.json["stats"]["per_rule"]["same-failure"]["events"], 4);
        assert!(r.text.ends_with("compression 4:1 — same-failure 4 → 1"), "{}", r.text);
    }

    #[test]
    fn the_asset_export_gives_attributes_for_enrichment() {
        let t = topology_of(r#"[{"identity":"web1","kind":"server","depends_on":["sw1"],"labels":{"service":"shop","kind":"label-loses"},"site":"fra","n":3}]"#).unwrap();
        assert_eq!(t.depends_on["web1"], ["sw1"]);
        let a = &t.attrs["web1"];
        assert_eq!((a["kind"].as_str(), a["service"].as_str(), a["site"].as_str(), a["n"].as_str()), ("server", "shop", "fra", "3"));
        assert!(!a.contains_key("depends_on") && !a.contains_key("identity"));
    }

    #[test]
    fn check_rules_lists_the_new_fields() {
        let y = "rules:\n  - name: r\n    match: {host: {re: '^web'}}\n    when: 'size(host) > 2'\n    key: [host]\n    window: 10m\n    mode: fixed\n    max_duration: 1h\n    resolve: {state: ok}\n    min_count: 2\ninhibit:\n  - name: sd\n    source: {a: SwitchDown}\n    target: {a: PortDown}\n    equal: [device]\nenrich: {by: asset}\nchanges: {match: {kind: change}, lookback: 1h}\n";
        let set = RuleSet::from_yaml(y).unwrap();
        let r = check_rules_report(Path::new("r.yaml"), &set);
        assert_eq!(r.json["rules"][0]["max_duration"], "1h");
        assert_eq!(r.json["rules"][0]["when"], "size(host) > 2");
        assert_eq!(r.json["inhibit"][0]["equal"][0], "device");
        assert_eq!(r.json["changes"]["asset"], "asset");
        for part in ["window 10m fixed  max 1h", "resolve state", "min_count 2", "inhibit sd: source a → target a  equal [device]", "enrich by asset  fields [all]", "changes match kind  asset asset  lookback 1h"] {
            assert!(r.text.contains(part), "{part} in {}", r.text);
        }
    }

    #[test]
    fn the_catalog_has_every_message_the_command_emits() {
        for n in [1001, 1002, 1003, 1004, 1005, 1010, 1011, 1012, 1013, 1014, 1015, 1016, 1017] {
            assert!(!msg(n, &[]).contains("(no text)"), "CRLT{n}");
        }
    }
}

#[cfg(test)]
mod prim_msg_diff;
