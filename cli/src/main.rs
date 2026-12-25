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

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use chrono::{DateTime, Utc};
use clap::{Parser, Subcommand};
use crlt_lib::correlate::{correlate_with, format_window, Correlated, CorrState, Event, RuleSet, Stats, Topology};
use serde_json::{json, Value};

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

/// A failure: its exit code and its catalog message.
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
        Top::GenMan { out } => gen_man(&out).map(|_| ExitCode::SUCCESS).map_err(|e| Fail(2, e)),
        Top::GenSpecsCli { out } => gen_specs_cli(&out).map(|_| ExitCode::SUCCESS).map_err(|e| Fail(2, e)),
    }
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
/// that are no `{id, at, attrs}` event are counted as skipped.
fn read_events(text: &str) -> Result<(Vec<Event>, usize), String> {
    let t = text.trim_start();
    let values: Vec<Value> = if t.starts_with('[') {
        serde_json::from_str(t).map_err(|e| format!("not a JSON array: {e}"))?
    } else {
        t.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .enumerate()
            .map(|(i, l)| serde_json::from_str(l).map_err(|e| format!("line {}: not JSON: {e}", i + 1)))
            .collect::<Result<_, _>>()?
    };
    let mut events = Vec::new();
    let mut skipped = 0;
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
                o.insert("expect".into(), json!({ "match": x.matches.keys().collect::<Vec<_>>(), "within": format_window(x.within) }));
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
            text.push_str(&format!("  expect {} within {}", x.matches.keys().cloned().collect::<Vec<_>>().join(", "), format_window(x.within)));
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
        if c.missing {
            text.push_str("  missing follow-up");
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
            .map(|i| format!("{{\"id\":\"e{i}\",\"at\":\"2026-11-25T10:0{i}:00Z\",\"attrs\":{{\"msg_id\":\"PKMG1042E\",\"family\":\"pkmg\",\"severity\":\"E\"}}}}\n"))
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
        for n in [1001, 1002, 1003, 1004, 1005] {
            assert!(!msg(n, &[]).contains("(no text)"), "CRLT{n}");
        }
    }
}

#[cfg(test)]
mod prim_msg_diff;
