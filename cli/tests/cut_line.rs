//! `aoex crlt correlate` over a log whose last line is cut off: the lines
//! that read are correlated, the cut one is counted. tests: correlate

use std::process::{Command, Output, Stdio};

fn correlate(d: &std::path::Path, text: &str) -> Output {
    std::fs::write(d.join("rules.yaml"), "rules:\n  - name: a\n    key: [x]\n    window: 5m\n").unwrap();
    std::fs::write(d.join("events"), text).unwrap();
    let mut c = Command::new(env!("CARGO_BIN_EXE_aoex-crlt"));
    c.args(["correlate", "--rules", "rules.yaml", "--input", "events"]).current_dir(d).env("AO_DATA", d.join("data")).env("AO_MODE", "human").env("AO_WF_STEP", "1").stdin(Stdio::null());
    for v in ["AO_HOME", "AO_OUTPUT", "AO_DRY_RUN", "AO_ASIM_STORE"] {
        c.env_remove(v);
    }
    c.output().unwrap()
}

#[test]
fn a_cut_line_costs_itself_and_no_other() {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(d.path().join("data")).unwrap();
    let event = |i: u32| format!("{{\"id\":\"e{i}\",\"at\":\"2026-01-01T00:00:0{i}Z\",\"attrs\":{{\"x\":\"1\"}}}}\n");
    let o = correlate(d.path(), &format!("{}{}{{\"id\":\"e3\",\"at", event(1), event(2)));
    let said = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    assert!(o.status.success(), "{said}");
    assert!(said.contains("1 object(s) that are no event"), "the cut line is said: {said}");
    // a file of which no line reads is a wrong file
    let o = correlate(d.path(), "not json\nneither\n");
    assert!(!o.status.success() && String::from_utf8_lossy(&o.stderr).contains("line 1"));
}
