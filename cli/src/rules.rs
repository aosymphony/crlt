//! RULES AS MANAGED RECORDS: `aoex crlt list rules | show rule | set rule |
//! delete rule` over a family's correlation rules file.
//!
//! - The file: `--file PATH`, else `$AO_HOME/config/<family>/correlation.yaml`
//!   (`$AO_HOME` default `/appl/ao`) — the file moni and obsv read; a
//!   family's Results rules are `--file $AO_HOME/config/<family>/results-correlation.yaml`.
//! - `set rule` adds or replaces one rule (in place, or before `--before`),
//!   `delete rule` removes one; both check the whole file as `check rules`
//!   does before anything is written, write it atomically (a temporary file
//!   renamed over it) in its canonical form, and keep the file's
//!   `inhibit`, `enrich` and `changes`.
//! - Given `--input`, both first fold those events with the file as it is
//!   and as it would be (`aoex crlt correlate`'s dry run of a rule change)
//!   and report the two statistics side by side.
//! - `--dry-run`: everything checked and reported, nothing written.

use std::path::{Path, PathBuf};

use crlt_lib::correlate::{correlate_with, Event, Rule, RuleSet, Stats, Topology};
use serde_json::{json, Value};

use crate::{msg, Fail, Report};

/// Where the rules file is: `--file`, else the family's.
pub fn rules_path(family: &str, file: Option<&Path>, home: Option<String>) -> Result<PathBuf, Fail> {
    if let Some(f) = file.filter(|f| !f.as_os_str().is_empty()) {
        return Ok(f.to_path_buf());
    }
    let family = family.trim();
    if family.is_empty() {
        return Err(Fail(2, msg(1014, &[])));
    }
    if !family.starts_with(|c: char| c.is_ascii_lowercase()) || !family.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') {
        return Err(Fail(2, msg(1017, &[("family", family)])));
    }
    let home = fndn_prim::place::ao_home(&|k| if k == "AO_HOME" { home.clone() } else { None });
    Ok(home.join("config").join(family).join("correlation.yaml"))
}

/// The rules file read and checked; a missing file is CRLT1010E (exit 1).
pub fn read_set(path: &Path, family: &str) -> Result<(RuleSet, String), Fail> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(Fail(1, msg(1010, &[("path", &path.display().to_string()), ("family", family_or(family))]))),
        Err(e) => return Err(Fail(1, msg(1001, &[("path", &path.display().to_string()), ("reason", &e.to_string())]))),
    };
    let set = RuleSet::from_yaml(&text).map_err(|e| Fail(1, msg(1001, &[("path", &path.display().to_string()), ("reason", &e.to_string())])))?;
    Ok((set, text))
}

fn family_or(f: &str) -> &str {
    if f.trim().is_empty() {
        "<family>"
    } else {
        f
    }
}

/// `show rule`: one rule, its position and its YAML.
pub fn show(path: &Path, set: &RuleSet, name: &str) -> Result<Report, Fail> {
    let Some(i) = set.rules.iter().position(|r| r.name == name) else {
        return Err(Fail(1, msg(1011, &[("name", name), ("path", &path.display().to_string())])));
    };
    let r = &set.rules[i];
    let yaml = serde_yaml::to_string(r).map_err(|e| Fail(1, e.to_string()))?;
    Ok(Report {
        json: json!({ "file": path.display().to_string(), "position": i + 1, "of": set.rules.len(), "rule": r }),
        text: format!("{}: rule {} of {}\n{}", path.display(), i + 1, set.rules.len(), yaml.trim_end()),
    })
}

/// A rule read from YAML (`-` = stdin), named `name` (a name in the file
/// must be the same).
pub fn read_rule(src: &Path, name: &str) -> Result<Rule, Fail> {
    let label = src.display().to_string();
    let bad = |reason: String| Fail(2, msg(1012, &[("path", &label), ("reason", &reason)]));
    let text = crate::read_input(src).map_err(bad)?;
    let mut v: serde_yaml::Value = serde_yaml::from_str(&text).map_err(|e| bad(e.to_string()))?;
    // a file of one rule, or a rules file holding exactly that rule
    if let Some(list) = v.get("rules").and_then(|r| r.as_sequence()).cloned() {
        let picked: Vec<_> = list.into_iter().filter(|r| r.get("name").and_then(|n| n.as_str()) == Some(name)).collect();
        v = match <[serde_yaml::Value; 1]>::try_from(picked) {
            Ok([one]) => one,
            Err(_) => return Err(bad(format!("its `rules` hold no rule named {name}"))),
        };
    }
    let Some(m) = v.as_mapping_mut() else { return Err(bad("not a rule (a YAML map: name, match, key, window, …)".into())) };
    match m.get("name").map(|n| n.as_str()) {
        None => {
            m.insert("name".into(), name.into());
        }
        Some(Some(n)) if n == name => {}
        Some(other) => return Err(bad(format!("it names the rule {}, not {name}", other.unwrap_or("?")))),
    }
    serde_yaml::from_value(v).map_err(|e| bad(e.to_string()))
}

/// What a change does: the new set and the words for it.
pub struct Change {
    pub set: RuleSet,
    pub action: &'static str,
    pub position: Option<usize>,
}

/// The set with `rule` added or replaced: in place, or before `before`
/// (moved there when it exists), else appended.
pub fn upsert(path: &Path, set: &RuleSet, rule: Rule, before: Option<&str>) -> Result<Change, Fail> {
    let mut new = set.clone();
    let had = new.rules.iter().position(|r| r.name == rule.name);
    let before = before.map(str::trim).filter(|b| !b.is_empty());
    if let Some(b) = before {
        if b == rule.name {
            return Err(Fail(2, msg(1016, &[("before", b), ("path", &path.display().to_string())])));
        }
        if !new.rules.iter().any(|r| r.name == b) {
            return Err(Fail(2, msg(1016, &[("before", b), ("path", &path.display().to_string())])));
        }
    }
    let at = match (had, before) {
        (Some(i), None) => {
            new.rules[i] = rule;
            i
        }
        (had, Some(b)) => {
            if let Some(i) = had {
                new.rules.remove(i);
            }
            let j = new.rules.iter().position(|r| r.name == b).expect("checked");
            new.rules.insert(j, rule);
            j
        }
        (None, None) => {
            new.rules.push(rule);
            new.rules.len() - 1
        }
    };
    new.validate().map_err(|e| Fail(1, msg(1001, &[("path", &path.display().to_string()), ("reason", &e.to_string())])))?;
    Ok(Change { set: new, action: if had.is_some() { "replaced" } else { "added" }, position: Some(at + 1) })
}

/// The set without the rule `name`.
pub fn remove(path: &Path, set: &RuleSet, name: &str) -> Result<Change, Fail> {
    let Some(i) = set.rules.iter().position(|r| r.name == name) else {
        return Err(Fail(1, msg(1011, &[("name", name), ("path", &path.display().to_string())])));
    };
    let mut new = set.clone();
    new.rules.remove(i);
    Ok(Change { set: new, action: "deleted", position: Some(i + 1) })
}

/// The trial: events folded with the file as it is and as it would be.
pub struct Trial {
    pub events: usize,
    pub before: Stats,
    pub after: Stats,
}

pub fn trial(events: &[Event], topology: &Topology, now: Option<chrono::DateTime<chrono::Utc>>, old: &RuleSet, new: &RuleSet) -> Trial {
    Trial { events: events.len(), before: Stats::of(&correlate_with(events, old, topology, now)), after: Stats::of(&correlate_with(events, new, topology, now)) }
}

/// Write the set atomically (temporary file, rename), the directory made.
pub fn write(path: &Path, set: &RuleSet) -> Result<(), Fail> {
    let fail = |e: String| Fail(1, msg(1013, &[("path", &path.display().to_string()), ("reason", &e)]));
    let yaml = set.to_yaml().map_err(|e| fail(e.to_string()))?;
    if let Some(d) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(d).map_err(|e| fail(e.to_string()))?;
    }
    fndn_prim::durable::atomic_write(path, yaml.as_ref(), 0o666).map_err(|e| {
        fail(e.to_string())
    })
}

/// Does the text carry comments the canonical form drops?
pub fn has_comments(text: &str) -> bool {
    text.lines().any(|l| l.trim_start().starts_with('#'))
}

/// The report of a set or delete (its dry run says DRY RUN first).
pub fn change_report(path: &Path, name: &str, c: &Change, before: usize, trial: Option<&Trial>, dry_run: bool) -> Report {
    let mut j = json!({
        "file": path.display().to_string(),
        "rule": name,
        "action": c.action,
        "position": c.position,
        "rules": { "before": before, "after": c.set.rules.len() },
        "dry_run": dry_run,
        "written": !dry_run,
    });
    let head = if dry_run { "DRY RUN: nothing written — " } else { "" };
    let verb = if dry_run { format!("would be {}", c.action) } else { c.action.to_string() };
    let mut text = format!("{head}{}: rule {name} {verb} (position {}; {} → {} rule(s))", path.display(), c.position.unwrap_or(0), before, c.set.rules.len());
    if let Some(t) = trial {
        let side = |s: &Stats| -> Value { json!({ "correlated": s.correlated, "ratio": s.ratio, "reported": s.reported, "rule": s.per_rule.get(name) }) };
        j["trial"] = json!({ "events": t.events, "before": side(&t.before), "after": side(&t.after) });
        let hits = |s: &Stats| s.per_rule.get(name).map_or("0 → 0".to_string(), |r| format!("{} → {}", r.events, r.correlated));
        text.push_str(&format!(
            "\n  trial on {} event(s): correlated {} → {}, compression {}:1 → {}:1, reported {} → {}; rule {name}: {} before, {} after",
            t.events,
            t.before.correlated,
            t.after.correlated,
            t.before.ratio,
            t.after.ratio,
            t.before.reported,
            t.after.reported,
            hits(&t.before),
            hits(&t.after)
        ));
    }
    Report { json: j, text }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_kept_is_on_the_disk_before_it_has_its_name() {
        let d = std::env::temp_dir().join(format!("ao-crlt-rules-durable-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let before = fndn_prim::durable::written_here();
        assert!(write(&d.join("rules.yaml"), &RuleSet::default()).is_ok());
        assert!(fndn_prim::durable::written_here() > before, "not written through fndn_prim::durable");
        let _ = std::fs::remove_dir_all(&d);
    }

    const SET: &str = "rules:\n  - name: a\n    key: [x]\n    window: 5m\n  - name: b\n    key: [y]\n    window: 5m\ninhibit:\n  - {source: {s: \"1\"}, target: {t: \"1\"}}\n";

    fn set() -> RuleSet {
        RuleSet::from_yaml(SET).unwrap()
    }

    fn rule(y: &str, name: &str) -> Result<Rule, Fail> {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("r.yaml");
        std::fs::write(&p, y).unwrap();
        read_rule(&p, name)
    }

    #[test]
    fn the_rules_file_is_the_family_s_or_the_given_one() {
        assert_eq!(rules_path("moni", None, Some("/h".into())).unwrap(), Path::new("/h/config/moni/correlation.yaml"));
        assert_eq!(rules_path("moni", None, None).unwrap(), Path::new("/appl/ao/config/moni/correlation.yaml"));
        assert_eq!(rules_path("", Some(Path::new("/x/r.yaml")), None).unwrap(), Path::new("/x/r.yaml"));
        let Err(Fail(2, m)) = rules_path("", None, None) else { panic!("no family, no file") };
        assert!(m.starts_with("CRLT1014E"), "{m}");
        for bad in ["../etc", "Moni", "a/b", "-x"] {
            let Err(Fail(2, m)) = rules_path(bad, None, None) else { panic!("{bad} accepted") };
            assert!(m.starts_with("CRLT1017E"), "{m}");
        }
    }

    #[test]
    fn set_adds_replaces_and_moves_a_rule() {
        let p = Path::new("r.yaml");
        let c = upsert(p, &set(), rule("key: [z]\nwindow: 1m\n", "c").unwrap(), None).unwrap();
        assert_eq!((c.action, c.position), ("added", Some(3)));
        assert_eq!(c.set.inhibit.len(), 1, "the file's inhibit is kept");
        let c = upsert(p, &set(), rule("name: a\nkey: [z]\nwindow: 1m\n", "a").unwrap(), None).unwrap();
        assert_eq!((c.action, c.position), ("replaced", Some(1)));
        assert_eq!(c.set.rules[0].key, ["z"]);
        let c = upsert(p, &set(), rule("key: [y]\nwindow: 1m\n", "b").unwrap(), Some("a")).unwrap();
        assert_eq!(c.set.rules.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["b", "a"]);
        assert_eq!((c.action, c.position), ("replaced", Some(1)));
        let c = upsert(p, &set(), rule("key: [q]\nwindow: 1m\n", "c").unwrap(), Some("b")).unwrap();
        assert_eq!(c.set.rules.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["a", "c", "b"]);
        // a rules file holding the one rule reads too
        assert_eq!(rule("rules:\n  - name: c\n    key: [q]\n    window: 1m\n", "c").unwrap().key, ["q"]);
    }

    #[test]
    fn set_refuses_what_does_not_hold() {
        let p = Path::new("r.yaml");
        let Err(Fail(2, m)) = rule("name: other\nkey: [z]\nwindow: 1m\n", "c") else { panic!("another name") };
        assert!(m.starts_with("CRLT1012E") && m.contains("names the rule other"), "{m}");
        let Err(Fail(2, m)) = rule("key: [z]\nwindow: 1m\nfrobnicate: 1\nmatch: {h: {re: '('}}\n", "c") else { panic!("a bad regex") };
        assert!(m.starts_with("CRLT1012E"), "{m}");
        let Err(Fail(2, m)) = rule("- a\n- b\n", "c") else { panic!("a list") };
        assert!(m.contains("not a rule"), "{m}");
        // a rule that reads but whose set does not hold: no key
        let Err(Fail(1, m)) = upsert(p, &set(), rule("key: []\nwindow: 1m\n", "c").unwrap(), None) else { panic!("unkeyed") };
        assert!(m.starts_with("CRLT1001E") && m.contains("no key"), "{m}");
        let Err(Fail(2, m)) = upsert(p, &set(), rule("key: [z]\nwindow: 1m\n", "c").unwrap(), Some("nope")) else { panic!("before nothing") };
        assert!(m.starts_with("CRLT1016E"), "{m}");
    }

    #[test]
    fn delete_removes_one_and_refuses_an_unknown() {
        let p = Path::new("r.yaml");
        let c = remove(p, &set(), "a").unwrap();
        assert_eq!(c.set.rules.len(), 1);
        assert_eq!(c.position, Some(1));
        let Err(Fail(1, m)) = remove(p, &set(), "zz") else { panic!("unknown rule") };
        assert!(m.starts_with("CRLT1011E"), "{m}");
    }

    #[test]
    fn write_is_atomic_and_reads_back_the_same() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("config/moni/correlation.yaml");
        write(&p, &set()).unwrap();
        let (back, text) = read_set(&p, "moni").unwrap();
        assert_eq!(back, set());
        assert!(!has_comments(&text));
        assert_eq!(std::fs::read_dir(p.parent().unwrap()).unwrap().count(), 1, "no temporary file left");
        let Err(Fail(1, m)) = read_set(&d.path().join("none.yaml"), "moni") else { panic!("a missing file") };
        assert!(m.starts_with("CRLT1010E") && m.contains("set rule --family moni"), "{m}");
    }

    #[test]
    fn show_and_the_trial_report() {
        let p = Path::new("r.yaml");
        let r = show(p, &set(), "b").unwrap();
        assert_eq!(r.json["position"], 2);
        assert_eq!(r.json["rule"]["key"][0], "y");
        assert!(r.text.contains("rule 2 of 2\nname: b"), "{}", r.text);
        let at = |m: i64| chrono::DateTime::parse_from_rfc3339("2026-11-25T10:00:00Z").unwrap().with_timezone(&chrono::Utc) + chrono::Duration::minutes(m);
        let ev: Vec<Event> = (0..6).map(|i| Event::new(format!("e{i}"), at(i)).attr("z", "1")).collect();
        let c = upsert(p, &set(), rule("key: [z]\nwindow: 10m\n", "c").unwrap(), None).unwrap();
        let t = trial(&ev, &Topology::default(), None, &set(), &c.set);
        assert_eq!((t.before.correlated, t.after.correlated), (6, 1));
        let r = change_report(p, "c", &c, 2, Some(&t), true);
        assert_eq!(r.json["written"], false);
        assert_eq!(r.json["trial"]["after"]["rule"]["events"], 6);
        assert!(r.text.starts_with("DRY RUN: nothing written — r.yaml: rule c would be added (position 3; 2 → 3 rule(s))"), "{}", r.text);
        assert!(r.text.contains("correlated 6 → 1, compression 1:1 → 6:1"), "{}", r.text);
    }
}
