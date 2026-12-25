//! UNDER THE DRY RUN'S LATCH (`AO_DRY_RUN=1`, ao-clap `command_spec::dry_run`)
//! `aoex crlt` runs its reads whose verb is no read (the binary's declared
//! READS, the dry-run registry's `class: read` records of crlt) and never
//! runs a change for real: `set policy`, `set rule` and `delete rule` give their own dry run, nothing stored — even told `--dry-run false`. The
//! call as the engine's step runs it (`AO_WF_STEP`: the leaf parses it); a
//! scratch AO_DATA, never the live estate.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

/// The declared reads, each with what its own run says (stdout or stderr).
const READS: &[(&[&str], &str)] = &[
    (&["correlate", "--rules", "/nonexistent", "--input", "/nonexistent"], "CRLT1001E"),
];

/// Changes, each with what its dry run says.
const CHANGES: &[(&[&str], &str)] = &[
    (&["set", "policy", "--command", "correlate", "--name", "p1"], "nothing changed"),
    (&["set", "rule", "--file", "rules.yaml", "--name", "b", "--rule", "rule.yaml"], "would be added"),
    (&["delete", "rule", "--file", "rules.yaml", "--name", "a"], "would be deleted"),
];

/// The rules file the rule commands' dry runs leave as it is.
const RULES: &str = "rules:\n  - name: a\n    key: [x]\n    window: 5m\n";

fn scratch() -> PathBuf {
    let d = std::env::temp_dir().join(format!("crlt-dry-run-latch-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("data")).unwrap();
    d
}

fn fam(t: &Path, latched: bool, args: &[&str]) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_aoex-crlt"));
    c.args(args).current_dir(t).env("AO_DATA", t.join("data")).env("AO_MODE", "human").env("AO_WF_STEP", "1").stdin(Stdio::null());
    for v in ["AO_HOME", "AO_OUTPUT", "AO_DRY_RUN", "AO_ASIM_STORE"] {
        c.env_remove(v);
    }
    if latched {
        c.env("AO_DRY_RUN", "1");
    }
    c.output().unwrap()
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn both(o: &Output) -> String {
    format!("{}{}", out(o), err(o))
}

#[test]
fn under_the_latch_a_change_is_reported_and_a_read_runs() {
    let t = scratch();
    std::fs::write(t.join("rules.yaml"), RULES).unwrap();
    std::fs::write(t.join("rule.yaml"), "key: [y]\nwindow: 1m\n").unwrap();
    for flag in [&[][..], &["--dry-run", "true"], &["--dry-run", "false"], &["--dry-run=false"]] {
        // A READ whose verb is no read: it runs — its own answer, no report
        for (call, says) in READS {
            let call: Vec<&str> = call.iter().chain(flag).copied().collect();
            let o = fam(&t, true, &call);
            assert!(!out(&o).contains("DRY RUN") && !err(&o).contains("8120I") && both(&o).contains(says), "{call:?}: {}{}", out(&o), err(&o));
        }
        // A CHANGE: reported, not run
        for (call, says) in CHANGES {
            let call: Vec<&str> = call.iter().chain(flag).copied().collect();
            let o = fam(&t, true, &call);
            assert!(o.status.success() && out(&o).contains("DRY RUN") && both(&o).contains(says), "{call:?}: {}{}", out(&o), err(&o));
        }
    }
    assert_eq!(std::fs::read_to_string(t.join("rules.yaml")).unwrap(), RULES, "a dry run wrote the rules file");
    let _ = std::fs::remove_dir_all(&t);
}
