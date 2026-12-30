//! # Event correlation — many events, one correlated event.
//!
//! THE ONE CORRELATOR of the fleet (family crlt; it came from msgh
//! unchanged). moni groups its problems with it, obsv its alerts and
//! message records, and the Results view and the failure e-mail read its
//! output.
//!
//! - An [`Event`] is an id, a time and flat string attributes
//!   ([`Event::from_record`] makes one of a record that implements
//!   [`AsEvent`] — msgh's `MsgRecord` does).
//! - A [`Rule`] says which events it takes (`match`), which attributes make
//!   them the same (`key`), how long they fold together (`window`) and,
//!   optionally, which attribute names the asset (`asset`) so that events on
//!   assets that depend on a failed asset fold under it (root/symptom over a
//!   [`Topology`]).
//! - A [`Correlated`] event is the result: id, rule, key, count, first and
//!   last seen, the member ids, the root asset when symptoms were folded,
//!   and its state (open, or closed once its window has passed).
//!
//! THE WINDOW SLIDES by default: an event joins the open correlated event
//! of its key when it arrives at most `window` after that event's
//! `last_seen`; a correlated event closes when `window` has passed since
//! its `last_seen` with no new member. The next event of the key then
//! opens a new one. `mode: fixed` counts the window from the first member;
//! `max_duration` cuts a storm that never pauses.
//!
//! A rule may further: test attributes (regex, negation, numbers,
//! presence — [`Test`]) and carry a CEL expression (`when`,
//! [`crate::expr`]); clear (`resolve`: an OK event closes the correlated
//! event); hold until a count (`min_count`); expect a follow-up
//! (`expect`: absence reported as `missing`, or with `report: match` the
//! sequence — A followed by B — reported as `matched`). A rules file may add
//! inhibitions ([`Inhibit`]), enrichment from the asset register
//! ([`Enrich`]) and change events as root candidates ([`Changes`]).
//! [`Stats`] measures a result: compression and hits per rule.
//!
//! Two forms, one behaviour:
//!
//! - [`correlate`] / [`correlate_with`] — pure functions over an event list
//!   (sorted by time, then id, before folding), deterministic;
//! - [`Correlator`] — the incremental form for streams: [`Correlator::push`]
//!   one event, [`Correlator::tick`] the clock; both return the
//!   [`Update`]s (opened · updated · closed) a consumer acts on — a
//!   notifier sends once on `opened` and updates on `updated`.
//!
//! ```
//! use crlt_lib::correlate::{correlate, Event, RuleSet};
//!
//! let rules = RuleSet::from_yaml(r#"
//! rules:
//!   - name: same-failure
//!     match: { severity: E }
//!     key: [msg_id, family]
//!     window: 10m
//! "#).unwrap();
//! let at = |s: &str| chrono::DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&chrono::Utc);
//! let ev = |id: &str, t: &str| Event::new(id, at(t))
//!     .attr("msg_id", "PKGM1042E").attr("family", "pkgm").attr("severity", "E");
//! let out = correlate(&[ev("a", "2026-11-04T10:00:00Z"), ev("b", "2026-11-04T10:04:00Z")], &rules);
//! assert_eq!(out.len(), 1);
//! assert_eq!(out[0].count, 2);
//! assert_eq!(out[0].members, ["a", "b"]);
//! ```

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

/// The rule name a correlated event carries when no rule took its event:
/// such an event passes through as a correlated event of one member.
pub const UNMATCHED: &str = "unmatched";

// ── EVENT ──────────────────────────────────────────────────────────────

/// One event to correlate: a unique id, its time, flat attributes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    pub id: String,
    pub at: DateTime<Utc>,
    #[serde(default)]
    pub attrs: BTreeMap<String, String>,
}

impl Event {
    pub fn new(id: impl Into<String>, at: DateTime<Utc>) -> Self {
        Self { id: id.into(), at, attrs: BTreeMap::new() }
    }

    /// Builder: set one attribute.
    pub fn attr(mut self, k: impl Into<String>, v: impl Into<String>) -> Self {
        self.attrs.insert(k.into(), v.into());
        self
    }

    /// A message record as an event. The id is `<msg id>@<ts>` (plus
    /// `#<run id>` when the record carries one); the attributes are
    /// `msg_id`, `family`, `severity` (the letter), `command`, `sub`,
    /// `run_id`, `node`, `user` where present, then every entry of the
    /// record's `fields` (strings as they are, other values as JSON) that
    /// does not shadow one of those. `None` when the timestamp is not
    /// RFC 3339. The mapping is the record's ([`AsEvent`]; msgh implements
    /// it for `MsgRecord`).
    pub fn from_record<R: AsEvent + ?Sized>(r: &R) -> Option<Self> {
        r.to_event()
    }
}

/// A record that becomes an [`Event`] — msgh's `MsgRecord` (the mapping
/// [`Event::from_record`] describes).
pub trait AsEvent {
    fn to_event(&self) -> Option<Event>;
}

// ── MATCHING ───────────────────────────────────────────────────────────

/// One value, a list of alternatives, or a test (`severity: E`,
/// `severity: [E, W]`, `host: {re: '^web'}`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum OneOrMany {
    One(String),
    Many(Vec<String>),
    /// A test: regex, negation, numeric comparison, presence.
    Test(Test),
}

impl OneOrMany {
    /// Does an attribute's value (`None` = the event lacks it) pass? A
    /// value or a list never passes a missing attribute; `*` = present.
    pub fn accepts(&self, v: Option<&str>) -> bool {
        match self {
            OneOrMany::One(s) => v.is_some_and(|v| s == "*" || s == v),
            OneOrMany::Many(l) => v.is_some_and(|v| l.iter().any(|s| s == "*" || s == v)),
            OneOrMany::Test(t) => t.holds(v),
        }
    }

    fn validate(&self, what: &str) -> crate::Result<()> {
        match self {
            OneOrMany::Test(t) => t.validate(what),
            _ => Ok(()),
        }
    }
}

/// A test on one attribute: every given part must hold.
///
/// - `re` — the value matches the regular expression (Rust `regex`
///   syntax, unanchored: `^…$` to anchor);
/// - `not` — the value is not this value, not one of this list, or does
///   not pass this test; a missing attribute is "not" anything;
/// - `gt` · `ge` · `lt` · `le` — the value reads as a number and compares
///   so;
/// - `exists` — `true`: the attribute is present; `false`: it is absent.
///
/// A missing attribute passes only `exists: false` and `not`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Test {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub re: Option<Pattern>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not: Option<Box<OneOrMany>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gt: Option<Num>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ge: Option<Num>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lt: Option<Num>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub le: Option<Num>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exists: Option<bool>,
}

impl Test {
    fn numeric(&self) -> bool {
        self.gt.is_some() || self.ge.is_some() || self.lt.is_some() || self.le.is_some()
    }

    /// Does the value (`None` = missing) pass every part?
    pub fn holds(&self, v: Option<&str>) -> bool {
        if self.exists.is_some_and(|e| e != v.is_some()) {
            return false;
        }
        let Some(v) = v else {
            return self.re.is_none() && !self.numeric() && (self.exists == Some(false) || self.not.is_some());
        };
        if self.re.as_ref().is_some_and(|p| !p.re.is_match(v)) {
            return false;
        }
        if self.not.as_ref().is_some_and(|n| n.accepts(Some(v))) {
            return false;
        }
        if self.numeric() {
            let Ok(x) = v.trim().parse::<f64>() else { return false };
            let ok = self.gt.is_none_or(|n| x > n.0) && self.ge.is_none_or(|n| x >= n.0) && self.lt.is_none_or(|n| x < n.0) && self.le.is_none_or(|n| x <= n.0);
            if !ok {
                return false;
            }
        }
        true
    }

    fn validate(&self, what: &str) -> crate::Result<()> {
        if *self == Test::default() {
            return Err(crate::Error::Rules(format!("{what}: an empty test (re, not, gt, ge, lt, le, exists)")));
        }
        if let Some(n) = &self.not {
            n.validate(what)?;
        }
        Ok(())
    }
}

/// A compiled regular expression that reads and writes as its source.
#[derive(Debug, Clone)]
pub struct Pattern {
    src: String,
    re: regex::Regex,
}

impl Pattern {
    pub fn new(src: &str) -> crate::Result<Self> {
        regex::Regex::new(src).map(|re| Self { src: src.into(), re }).map_err(|e| crate::Error::Rules(format!("bad regex '{src}': {e}")))
    }

    pub fn as_str(&self) -> &str {
        &self.src
    }
}

impl PartialEq for Pattern {
    fn eq(&self, o: &Self) -> bool {
        self.src == o.src
    }
}
impl Eq for Pattern {}

impl Serialize for Pattern {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.src)
    }
}

impl<'de> Deserialize<'de> for Pattern {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Pattern::new(&String::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

/// A number of a test (`gt: 500`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Num(pub f64);
impl Eq for Num {}

/// Every test of a match map holds for the event (empty = every event).
pub fn matches_all(m: &BTreeMap<String, OneOrMany>, e: &Event) -> bool {
    m.iter().all(|(k, want)| want.accepts(e.attrs.get(k).map(String::as_str)))
}

// ── RULES ──────────────────────────────────────────────────────────────

/// How a correlated event's window runs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WindowMode {
    /// Each new member extends it: it closes `window` after its last member.
    #[default]
    Sliding,
    /// Counted from its first member: it closes `window` after that.
    Fixed,
}

impl WindowMode {
    fn is_sliding(&self) -> bool {
        *self == WindowMode::Sliding
    }
}

/// What an expectation reports.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Report {
    /// The absence: the follow-up did not come in time (`missing`).
    #[default]
    Missing,
    /// The sequence: the follow-up came in time (`matched`); its absence
    /// is nothing to say.
    Match,
}

impl Report {
    fn is_missing(&self) -> bool {
        *self == Report::Missing
    }
}

/// An expectation: after the rule's event, an event matching `match` with
/// the same key is due within `within`. The absence pattern (`report:
/// missing`, the default): when it does not come, the correlated event is
/// reported (`missing`). The sequence pattern (`report: match`): when it
/// comes in time — A followed by B within t — the correlated event is
/// reported (`matched`); when it does not, nothing is said.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Expect {
    /// Which event is the follow-up (with the rule's key attributes).
    #[serde(rename = "match")]
    pub matches: BTreeMap<String, OneOrMany>,
    /// How long after the first event of the key it is due.
    #[serde(with = "window_serde")]
    pub within: Duration,
    /// What is reported: the follow-up's absence (`missing`, the default)
    /// or its coming in time (`match`).
    #[serde(default, skip_serializing_if = "Report::is_missing")]
    pub report: Report,
}

/// One correlation rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    /// The rule's name — part of every correlated event's id.
    pub name: String,
    /// Which events the rule takes: attribute → value (or a list of
    /// values; `*` = any value, the attribute present; or a [`Test`]).
    /// Empty = every event.
    #[serde(default, rename = "match", skip_serializing_if = "BTreeMap::is_empty")]
    pub matches: BTreeMap<String, OneOrMany>,
    /// A CEL expression the event must make `true` as well
    /// ([`crate::expr`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<crate::expr::Expr>,
    /// The attributes that make events the same. An event that lacks one
    /// of them is not taken by this rule (the next rule may take it).
    pub key: Vec<String>,
    /// How long events fold together: `90s`, `10m`, `1h`, `1d`, or plain
    /// seconds.
    #[serde(with = "window_serde")]
    pub window: Duration,
    /// `sliding` (default) or `fixed` (counted from the first member).
    #[serde(default, skip_serializing_if = "WindowMode::is_sliding")]
    pub mode: WindowMode,
    /// The longest a correlated event of this rule stays open, whatever
    /// joins it: a storm that never pauses is cut into successive events.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "opt_window_serde")]
    pub max_duration: Option<Duration>,
    /// The attribute that names the event's asset. Given, the asset is
    /// part of the key and events on assets that depend (transitively, in
    /// the [`Topology`]) on an asset with an open correlated event of this
    /// rule fold under that one as symptoms.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset: Option<String>,
    /// Which events clear (OK, resolved): such an event with the rule's
    /// key resolves its subject in the open correlated event; when every
    /// subject (the key, or the root and each symptom asset) is resolved,
    /// the correlated event closes (`closed_by: resolved`). The rule never
    /// takes a clearing event.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub resolve: BTreeMap<String, OneOrMany>,
    /// Count threshold: the correlated event is held (not reported) until
    /// it has this many members within its window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_count: Option<usize>,
    /// Absence pattern: the follow-up due after the rule's event.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect: Option<Expect>,
}

impl Rule {
    /// Does the rule take this event? Its `match` and `when` hold, it has
    /// every key attribute, and it is no clearing or follow-up event of
    /// the rule.
    pub fn takes(&self, e: &Event) -> bool {
        matches_all(&self.matches, e)
            && self.key_attrs().all(|k| e.attrs.contains_key(k))
            && self.when.as_ref().is_none_or(|w| w.eval(e))
            && !self.clears(e)
            && !self.follows(e)
    }

    /// Is the event a clearing event of this rule (its `resolve` holds)?
    pub fn clears(&self, e: &Event) -> bool {
        !self.resolve.is_empty() && matches_all(&self.resolve, e)
    }

    /// Is the event the follow-up this rule expects?
    pub fn follows(&self, e: &Event) -> bool {
        self.expect.as_ref().is_some_and(|x| matches_all(&x.matches, e))
    }

    /// The key attributes, the asset attribute included.
    fn key_attrs(&self) -> impl Iterator<Item = &String> {
        self.key.iter().chain(self.asset.iter().filter(|a| !self.key.contains(a)))
    }

    fn has_key(&self, e: &Event) -> bool {
        self.key_attrs().all(|k| e.attrs.contains_key(k))
    }

    fn key_of(&self, e: &Event) -> BTreeMap<String, String> {
        self.key_attrs().map(|k| (k.clone(), e.attrs.get(k).cloned().unwrap_or_default())).collect()
    }

    fn validate(&self) -> crate::Result<()> {
        let r = &self.name;
        let bad = |m: String| Err(crate::Error::Rules(format!("rule '{r}': {m}")));
        if self.key.is_empty() && self.asset.is_none() {
            return Err(crate::Error::Rules(format!("rule '{r}' has no key")));
        }
        if self.window <= Duration::zero() {
            return Err(crate::Error::Rules(format!("rule '{r}': the window must be positive")));
        }
        for (k, t) in self.matches.iter().chain(self.resolve.iter()) {
            t.validate(&format!("rule '{r}', {k}"))?;
        }
        if self.max_duration.is_some_and(|m| m <= Duration::zero()) {
            return bad("max_duration must be positive".into());
        }
        if self.min_count == Some(0) {
            return bad("min_count must be at least 1".into());
        }
        if let Some(x) = &self.expect {
            if x.matches.is_empty() {
                return bad("expect needs a match (the follow-up event)".into());
            }
            for (k, t) in &x.matches {
                t.validate(&format!("rule '{r}', expect {k}"))?;
            }
            if !self.resolve.is_empty() {
                return bad("expect and resolve exclude each other (the follow-up is the clearing event)".into());
            }
        }
        Ok(())
    }
}

/// An inhibition: while an open correlated event holds a `source` event,
/// events matching `target` with the same values of the `equal`
/// attributes are inhibited — they still correlate, but the correlated
/// event they open is not reported (`inhibited_by` names the source's)
/// until the source closes. An event matching both is not inhibited by
/// it (Alertmanager's `inhibit_rules`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Inhibit {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub source: BTreeMap<String, OneOrMany>,
    pub target: BTreeMap<String, OneOrMany>,
    /// Attributes that must have equal values on source and target (a
    /// missing attribute is the empty value).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub equal: Vec<String>,
}

/// A silence — a maintenance window is one: from `from` until `until`
/// (exclusive) an event matching `match` still correlates, but the
/// correlated event it opens is not reported (`silenced_by` names the
/// silence). When the silence ends and the correlated event is still open,
/// it is reported then. An event that joins a correlated event already
/// reported is a member like any other.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Silence {
    pub name: String,
    #[serde(rename = "match")]
    pub matches: BTreeMap<String, OneOrMany>,
    pub from: DateTime<Utc>,
    pub until: DateTime<Utc>,
    /// Why (a change number, who asked for it).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
}

impl Silence {
    /// Does it hold at `at`?
    pub fn active(&self, at: DateTime<Utc>) -> bool {
        self.from <= at && at < self.until
    }
}

/// Enrichment: before matching, each event gets the attributes of its
/// asset from the asset register ([`Topology::attrs`]) — the asset named by
/// the event's attribute `by`; only `fields` when given; an attribute the
/// event has already is never overwritten.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Enrich {
    pub by: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<String>,
}

/// Change events as root candidates: an event matching `match` is a
/// change (a deployment, a configuration change) on the asset its `asset`
/// attribute names. A correlated event that opens on an asset gets the
/// changes of the `lookback` before it on that asset or an asset it
/// depends on as `changes` (the same asset first, then upstream, the
/// latest first), the first as its `cause`. Change events correlate as
/// any other event besides.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Changes {
    #[serde(rename = "match")]
    pub matches: BTreeMap<String, OneOrMany>,
    #[serde(default = "default_asset_attr")]
    pub asset: String,
    #[serde(with = "window_serde")]
    pub lookback: Duration,
}

fn default_asset_attr() -> String {
    "asset".into()
}

/// A rules file: `{rules: [Rule], inhibit, enrich, changes}`; the first
/// rule that takes an event correlates it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleSet {
    #[serde(default)]
    pub rules: Vec<Rule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inhibit: Vec<Inhibit>,
    /// Silences and maintenance windows ([`Silence`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub silences: Vec<Silence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enrich: Option<Enrich>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changes: Option<Changes>,
}

impl RuleSet {
    pub fn from_yaml(yaml: &str) -> crate::Result<Self> {
        let set: RuleSet = serde_yaml::from_str(yaml).map_err(|e| crate::Error::Rules(e.to_string()))?;
        set.validate()?;
        Ok(set)
    }

    pub fn load(path: &std::path::Path) -> crate::Result<Self> {
        Self::from_yaml(&std::fs::read_to_string(path)?)
    }

    /// The rules file as YAML (what `from_yaml` reads back the same).
    pub fn to_yaml(&self) -> crate::Result<String> {
        serde_yaml::to_string(self).map_err(|e| crate::Error::Rules(e.to_string()))
    }

    /// Names unique and non-empty, every key non-empty, windows positive,
    /// every test non-empty, every new field in range.
    pub fn validate(&self) -> crate::Result<()> {
        let mut seen = BTreeSet::new();
        for r in &self.rules {
            if r.name.trim().is_empty() || r.name == UNMATCHED {
                return Err(crate::Error::Rules(format!("rule name '{}' is empty or reserved", r.name)));
            }
            if !seen.insert(r.name.as_str()) {
                return Err(crate::Error::Rules(format!("rule '{}' is defined twice", r.name)));
            }
            r.validate()?;
        }
        for (i, x) in self.inhibit.iter().enumerate() {
            let n = x.name.clone().unwrap_or_else(|| format!("#{}", i + 1));
            if x.source.is_empty() || x.target.is_empty() {
                return Err(crate::Error::Rules(format!("inhibit {n}: source and target need a match each")));
            }
            for (k, t) in x.source.iter().chain(x.target.iter()) {
                t.validate(&format!("inhibit {n}, {k}"))?;
            }
        }
        let mut names = BTreeSet::new();
        for x in &self.silences {
            if x.name.trim().is_empty() {
                return Err(crate::Error::Rules("a silence has no name".into()));
            }
            if !names.insert(x.name.as_str()) {
                return Err(crate::Error::Rules(format!("silence '{}' is defined twice", x.name)));
            }
            if x.matches.is_empty() {
                return Err(crate::Error::Rules(format!("silence '{}': a match is needed (which events it silences)", x.name)));
            }
            for (k, t) in &x.matches {
                t.validate(&format!("silence '{}', {k}", x.name))?;
            }
            if x.until <= x.from {
                return Err(crate::Error::Rules(format!("silence '{}': until must be after from", x.name)));
            }
        }
        if let Some(x) = &self.enrich {
            if x.by.trim().is_empty() {
                return Err(crate::Error::Rules("enrich: by names no attribute".into()));
            }
        }
        if let Some(x) = &self.changes {
            if x.matches.is_empty() {
                return Err(crate::Error::Rules("changes: a match is needed (which events are changes)".into()));
            }
            if x.lookback <= Duration::zero() {
                return Err(crate::Error::Rules("changes: the lookback must be positive".into()));
            }
        }
        Ok(())
    }

    /// The same rules with every window set to `w` (`--window` on a
    /// command line).
    pub fn with_window(mut self, w: Duration) -> Self {
        for r in &mut self.rules {
            r.window = w;
        }
        self
    }

    fn rule_for(&self, e: &Event) -> Option<usize> {
        self.rules.iter().position(|r| r.takes(e))
    }
}

/// Parse a window: `90s`, `10m`, `1h`, `1d`, `2w`, or plain seconds.
pub fn parse_window(s: &str) -> crate::Result<Duration> {
    let s = s.trim();
    let bad = || crate::Error::Rules(format!("bad window '{s}' (expected e.g. 300, 90s, 10m, 1h, 1d)"));
    let (num, unit) = match s.find(|c: char| !c.is_ascii_digit()) {
        Some(i) => s.split_at(i),
        None => (s, "s"),
    };
    let n: i64 = num.parse().map_err(|_| bad())?;
    let secs = match unit {
        "s" => n,
        "m" => n * 60,
        "h" => n * 3600,
        "d" => n * 86_400,
        "w" => n * 604_800,
        _ => return Err(bad()),
    };
    if secs <= 0 {
        return Err(bad());
    }
    Ok(Duration::seconds(secs))
}

/// Render a window the way [`parse_window`] reads it (largest exact unit).
pub fn format_window(d: Duration) -> String {
    let s = d.num_seconds();
    for (unit, n) in [("w", 604_800), ("d", 86_400), ("h", 3600), ("m", 60)] {
        if s % n == 0 && s >= n {
            return format!("{}{unit}", s / n);
        }
    }
    format!("{s}s")
}

mod window_serde {
    use chrono::Duration;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(d: &Duration, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&super::format_window(*d))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Duration, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum W {
            N(i64),
            S(String),
        }
        match W::deserialize(d)? {
            W::N(n) => super::parse_window(&n.to_string()),
            W::S(s) => super::parse_window(&s),
        }
        .map_err(serde::de::Error::custom)
    }
}

/// The window inside saved state: as [`window_serde`], and zero reads back
/// (an unmatched event has no window; a rule's window is never zero).
mod state_window_serde {
    use chrono::Duration;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(d: &Duration, s: S) -> Result<S::Ok, S::Error> {
        super::window_serde::serialize(d, s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Duration, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum W {
            N(i64),
            S(String),
        }
        let s = match W::deserialize(d)? {
            W::N(n) => n.to_string(),
            W::S(s) => s,
        };
        if matches!(s.trim(), "0" | "0s") {
            return Ok(Duration::zero());
        }
        super::parse_window(&s).map_err(serde::de::Error::custom)
    }
}

mod opt_window_serde {
    use chrono::Duration;
    use serde::{Deserializer, Serializer};

    pub fn serialize<S: Serializer>(d: &Option<Duration>, s: S) -> Result<S::Ok, S::Error> {
        match d {
            Some(d) => s.serialize_str(&super::format_window(*d)),
            None => s.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Duration>, D::Error> {
        super::window_serde::deserialize(d).map(Some)
    }
}

// ── TOPOLOGY ───────────────────────────────────────────────────────────

/// Asset dependencies: asset → the assets it depends on (upstream). The
/// fleet's source is the asset-register export of discovery (ao-disc,
/// `AssetRow.depends_on`); the correlator takes the edges, not the export.
/// `attrs` holds the assets' own attributes (owner, service, site …) for
/// enrichment ([`Enrich`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Topology {
    pub depends_on: BTreeMap<String, Vec<String>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub attrs: BTreeMap<String, BTreeMap<String, String>>,
}

impl Topology {
    pub fn new<I, A, U>(edges: I) -> Self
    where
        I: IntoIterator<Item = (A, U)>,
        A: Into<String>,
        U: IntoIterator,
        U::Item: Into<String>,
    {
        let mut t = Topology::default();
        for (a, ups) in edges {
            t.depends_on.entry(a.into()).or_default().extend(ups.into_iter().map(Into::into));
        }
        t
    }

    /// Builder: an asset's own attributes.
    pub fn with_attrs<K: Into<String>, V: Into<String>>(mut self, asset: impl Into<String>, attrs: impl IntoIterator<Item = (K, V)>) -> Self {
        self.attrs.entry(asset.into()).or_default().extend(attrs.into_iter().map(|(k, v)| (k.into(), v.into())));
        self
    }

    pub fn is_empty(&self) -> bool {
        self.depends_on.values().all(Vec::is_empty)
    }

    /// Every asset `asset` depends on, transitively (cycle-safe), itself
    /// excluded.
    pub fn upstream(&self, asset: &str) -> BTreeSet<String> {
        let mut seen = BTreeSet::new();
        let mut stack: Vec<&str> = self.depends_on.get(asset).map(|v| v.iter().map(String::as_str).collect()).unwrap_or_default();
        while let Some(u) = stack.pop() {
            if u == asset || !seen.insert(u.to_string()) {
                continue;
            }
            if let Some(next) = self.depends_on.get(u) {
                stack.extend(next.iter().map(String::as_str));
            }
        }
        seen
    }
}

// ── THE CORRELATED EVENT ───────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CorrState {
    /// Its window is running: a new event of its key joins it.
    Open,
    /// Its window passed (or it was merged into a root): it takes no more.
    Closed,
}

/// Why a correlated event closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloseReason {
    /// Its window passed with no new member.
    Window,
    /// It reached its rule's `max_duration`.
    MaxDuration,
    /// It was merged into a root's correlated event (`merged_into`).
    Merged,
    /// Every subject was cleared by a clearing event (`resolve`), or the
    /// missing follow-up came late.
    Resolved,
    /// The expected follow-up came in time (nothing was reported).
    Fulfilled,
    /// The follow-up of a sequence rule (`expect` with `report: match`)
    /// did not come in time (nothing was reported).
    NotFollowed,
}

/// One correlated event — what many events folded into.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Correlated {
    /// `<rule>:<key values joined by />@<time of the opening event>`
    /// (`%Y%m%dT%H%M%SZ`) — stable, readable, a notifier's dedup key.
    pub id: String,
    /// The rule that correlated it ([`UNMATCHED`] for a pass-through).
    pub rule: String,
    /// The key attributes and their values.
    pub key: BTreeMap<String, String>,
    /// How many events it holds (= `members.len()`).
    pub count: usize,
    pub first_seen: DateTime<Utc>,
    pub last_seen: DateTime<Utc>,
    /// The member event ids, in the order they joined.
    pub members: Vec<String>,
    /// The root asset — set when events of assets depending on it were
    /// folded under it (then `symptoms` names those assets).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
    /// The dependent assets folded under `root`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub symptoms: Vec<String>,
    pub state: CorrState,
    /// The window of its rule — when it closes: `last_seen + window`
    /// (sliding) or `first_seen + window` (fixed), at most `first_seen +
    /// max_duration`. Zero on an unmatched event (it closes at once).
    #[serde(with = "state_window_serde")]
    pub window: Duration,
    /// Set when this one was folded into a root's correlated event (it is
    /// closed; its members are the root's now).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merged_into: Option<String>,
    /// Its rule's window mode (absent = sliding).
    #[serde(default, skip_serializing_if = "WindowMode::is_sliding")]
    pub mode: WindowMode,
    /// Its rule's maximum duration.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "opt_window_serde")]
    pub max_duration: Option<Duration>,
    /// Why it closed (absent while open, and on a pass-through).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed_by: Option<CloseReason>,
    /// The subjects cleared so far (the key, or root and symptom assets).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub resolved: Vec<String>,
    /// The ids of the clearing (or follow-up) events it received.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub resolutions: Vec<String>,
    /// Held: not reported — below its rule's `min_count`, or its
    /// expectation not yet due.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub held: bool,
    /// When the expected follow-up is due (rules with `expect`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect_until: Option<DateTime<Utc>>,
    /// The expected follow-up did not come in time: reported.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub missing: bool,
    /// Its rule reports the sequence (`expect` with `report: match`): held
    /// until the follow-up comes, silent when it does not.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sequence: bool,
    /// The follow-up of a sequence rule came in time — A followed by B
    /// within t: reported (the follow-up's id is in `resolutions`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub matched: bool,
    /// The correlated event whose source event inhibits this one: not
    /// reported until that one closes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inhibited_by: Option<String>,
    /// The silence (or maintenance window) its opening event fell into:
    /// not reported until that silence ends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub silenced_by: Option<String>,
    /// The likeliest cause among the recent changes (a change event id).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<String>,
    /// Every change of the lookback on its asset or upstream, ranked.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changes: Vec<String>,
}

impl Correlated {
    /// When an open correlated event closes if nothing joins it (for a
    /// pending expectation: when it is due).
    pub fn closes_at(&self) -> DateTime<Utc> {
        if let Some(due) = self.expect_until {
            return if self.missing { due + self.window } else { due };
        }
        let base = self.window_end();
        match self.max_duration {
            Some(m) => base.min(self.first_seen + m),
            None => base,
        }
    }

    fn window_end(&self) -> DateTime<Utc> {
        match self.mode {
            WindowMode::Sliding => self.last_seen + self.window,
            WindowMode::Fixed => self.first_seen + self.window,
        }
    }

    /// Reported to a notifier? Not while held, inhibited or silenced.
    pub fn reported(&self) -> bool {
        !self.held && self.inhibited_by.is_none() && self.silenced_by.is_none()
    }

    fn expiry_reason(&self) -> CloseReason {
        if self.sequence && self.expect_until.is_some() {
            return CloseReason::NotFollowed;
        }
        match self.max_duration {
            Some(m) if self.expect_until.is_none() && self.first_seen + m < self.window_end() => CloseReason::MaxDuration,
            _ => CloseReason::Window,
        }
    }

    fn asset<'a>(&'a self, rule: &Rule) -> Option<&'a str> {
        rule.asset.as_ref().and_then(|a| self.key.get(a)).map(String::as_str)
    }

    /// What must be cleared before it closes: its asset and each symptom,
    /// or its key.
    fn subjects(&self, rule: &Rule) -> Vec<String> {
        match self.asset(rule) {
            Some(a) => std::iter::once(a.to_string()).chain(self.symptoms.iter().cloned()).collect(),
            None => vec![key_string(&self.key)],
        }
    }

    fn add(&mut self, e: &Event) {
        // the same event brought again is one event
        if !self.members.contains(&e.id) {
            self.members.push(e.id.clone());
        }
        self.count = self.members.len();
        self.first_seen = self.first_seen.min(e.at);
        self.last_seen = self.last_seen.max(e.at);
    }

    fn close(&mut self, why: CloseReason) {
        self.state = CorrState::Closed;
        self.closed_by = Some(why);
    }
}

fn key_string(k: &BTreeMap<String, String>) -> String {
    k.values().cloned().collect::<Vec<_>>().join("/")
}

/// What a push or a tick changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "update", content = "event", rename_all = "lowercase")]
pub enum Update {
    /// A new correlated event (send the one notification) — also a held
    /// one reaching its threshold, an inhibited one released, a missing
    /// follow-up.
    Opened(Correlated),
    /// A member joined an open one, or a subject of it was cleared (update
    /// what was sent).
    Updated(Correlated),
    /// It closed: window, maximum duration, cleared, or merged into a root
    /// (`closed_by`, `merged_into`).
    Closed(Correlated),
}

impl Update {
    pub fn event(&self) -> &Correlated {
        match self {
            Update::Opened(c) | Update::Updated(c) | Update::Closed(c) => c,
        }
    }
}

// ── STATISTICS ─────────────────────────────────────────────────────────

/// Correlation effectiveness of a result: events in, correlated events
/// out, the compression ratio and the hits per rule.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Stats {
    /// Member events (every event correlated once; clearing events apart).
    pub events: usize,
    /// Correlated events (merged ones not counted: they live in their root).
    pub correlated: usize,
    /// `events / correlated` (0 when nothing correlated), two decimals.
    pub ratio: f64,
    /// Correlated events reported (not held, not inhibited).
    pub reported: usize,
    /// Held: below `min_count`, or a fulfilled expectation.
    pub held: usize,
    /// Inhibited by a source.
    pub inhibited: usize,
    /// Silenced (a silence or maintenance window held when they ended or
    /// at the result's clock).
    #[serde(default)]
    pub silenced: usize,
    /// Closed by clearing events.
    pub resolved: usize,
    /// Merged into a root.
    pub merged: usize,
    /// Missing follow-ups reported.
    pub missing: usize,
    /// Sequences reported (A followed by B in time).
    #[serde(default)]
    pub matched: usize,
    /// Clearing and follow-up events received.
    pub clearing: usize,
    /// Per rule (`unmatched` included): events and correlated events.
    pub per_rule: BTreeMap<String, RuleStats>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RuleStats {
    pub events: usize,
    pub correlated: usize,
}

impl Stats {
    /// The statistics of a correlation result.
    pub fn of(correlated: &[Correlated]) -> Self {
        let mut s = Stats::default();
        for c in correlated {
            s.clearing += c.resolutions.len();
            if c.merged_into.is_some() {
                s.merged += 1;
                continue;
            }
            s.events += c.count;
            s.correlated += 1;
            s.reported += usize::from(c.reported());
            s.held += usize::from(c.held);
            s.inhibited += usize::from(c.inhibited_by.is_some());
            s.silenced += usize::from(c.silenced_by.is_some());
            s.resolved += usize::from(c.closed_by == Some(CloseReason::Resolved));
            s.missing += usize::from(c.missing);
            s.matched += usize::from(c.matched);
            let r = s.per_rule.entry(c.rule.clone()).or_default();
            r.events += c.count;
            r.correlated += 1;
        }
        if s.correlated > 0 {
            s.ratio = (s.events as f64 / s.correlated as f64 * 100.0).round() / 100.0;
        }
        s
    }
}

// ── THE INCREMENTAL CORRELATOR ─────────────────────────────────────────

/// An open correlated event holding a source event of an inhibition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Source {
    inhibit: usize,
    corr: String,
    equal: Vec<String>,
}

/// A change event seen (for [`Changes`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ChangeSeen {
    id: String,
    at: DateTime<Utc>,
    asset: String,
}

/// How many closed correlated events a kept state holds.
pub const KEPT_CLOSED: usize = 1_000;

fn last_closed<S: serde::Serializer>(all: &[Correlated], s: S) -> Result<S::Ok, S::Error> {
    all[all.len().saturating_sub(KEPT_CLOSED)..].serialize(s)
}

/// The incremental form: feed events as they come; its state serialises
/// (a standing process keeps it across restarts).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Correlator {
    rules: RuleSet,
    #[serde(default)]
    topology: Topology,
    /// Open correlated events, in the order they opened.
    #[serde(default)]
    open: Vec<Correlated>,
    /// Closed correlated events, in the order they closed. The state keeps
    /// the last [`KEPT_CLOSED`] of them: a standing process runs for years.
    #[serde(default, serialize_with = "last_closed")]
    closed: Vec<Correlated>,
    /// The latest time seen (events or ticks) — windows close against it.
    #[serde(default)]
    clock: Option<DateTime<Utc>>,
    /// The open sources of inhibitions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    sources: Vec<Source>,
    /// The change events of the lookback.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    changes: Vec<ChangeSeen>,
}

impl Correlator {
    pub fn new(rules: RuleSet) -> Self {
        Self { rules, ..Default::default() }
    }

    pub fn with_topology(mut self, t: Topology) -> Self {
        self.topology = t;
        self
    }

    pub fn rules(&self) -> &RuleSet {
        &self.rules
    }

    /// The open correlated events.
    pub fn open(&self) -> &[Correlated] {
        &self.open
    }

    /// The closed correlated events.
    pub fn closed(&self) -> &[Correlated] {
        &self.closed
    }

    /// Every correlated event, closed and open, ordered by first seen
    /// (then id).
    pub fn all(&self) -> Vec<Correlated> {
        let mut v: Vec<Correlated> = self.closed.iter().chain(self.open.iter()).cloned().collect();
        v.sort_by(|a, b| a.first_seen.cmp(&b.first_seen).then_with(|| a.id.cmp(&b.id)));
        v
    }

    /// The statistics of everything correlated so far.
    pub fn stats(&self) -> Stats {
        Stats::of(&self.all())
    }

    /// Advance the clock to `now`: every open correlated event whose
    /// window has passed (`now > closes_at`) closes; a pending
    /// expectation whose follow-up is overdue is reported (`missing`).
    pub fn tick(&mut self, now: DateTime<Utc>) -> Vec<Update> {
        let now = self.clock.map_or(now, |c| c.max(now));
        self.clock = Some(now);
        let mut out = Vec::new();
        let mut gone = Vec::new();
        for mut c in std::mem::take(&mut self.open) {
            // its silence ended while it was still open: reported (also when
            // the clock comes here only after its own window — it was open
            // when the silence ended, so a stream and a list agree)
            if let Some(n) = c.silenced_by.clone() {
                let until = self.rules.silences.iter().find(|s| s.name == n).map(|s| s.until);
                if until.is_none_or(|u| u <= now && u <= c.closes_at()) {
                    c.silenced_by = None;
                    if c.reported() {
                        out.push(Update::Opened(c.clone()));
                    }
                }
            }
            if now > c.closes_at() && c.expect_until.is_some() && !c.missing && !c.sequence {
                c.missing = true;
                c.held = false;
                if c.reported() {
                    out.push(Update::Opened(c.clone()));
                }
            }
            if now > c.closes_at() {
                let why = c.expiry_reason();
                c.close(why);
                if c.reported() {
                    out.push(Update::Closed(c.clone()));
                }
                gone.push(c.id.clone());
                self.closed.push(c);
            } else {
                self.open.push(c);
            }
        }
        if let Some(ch) = &self.rules.changes {
            let from = now - ch.lookback;
            self.changes.retain(|c| c.at >= from);
        }
        self.release(&gone, &mut out);
        out
    }

    /// Sources that closed: their inhibited correlated events are released
    /// (reported now, unless held).
    fn release(&mut self, gone: &[String], out: &mut Vec<Update>) {
        if gone.is_empty() {
            return;
        }
        self.sources.retain(|s| !gone.contains(&s.corr));
        for c in &mut self.open {
            if c.inhibited_by.as_ref().is_some_and(|i| gone.contains(i)) {
                c.inhibited_by = None;
                if c.reported() {
                    out.push(Update::Opened(c.clone()));
                }
            }
        }
    }

    /// Fold one event in. Its time advances the clock first (closing what
    /// expired). Then:
    /// a clearing event of a rule (`resolve`) clears its subject in the
    /// open correlated event of its key (closing it when all are cleared);
    /// an expected follow-up (`expect`) closes the pending one;
    /// else the first rule that takes it decides:
    /// an open correlated event of its key → it joins (updated);
    /// else, with an asset rule, an open one of the same rule on an asset
    /// it depends on → it joins that one as a symptom (updated);
    /// else a new correlated event opens, and open ones of the same rule on
    /// assets depending on its asset are merged into it (closed, with
    /// `merged_into`). An event no rule takes passes through: opened and
    /// closed at once, one member. Held and inhibited correlated events
    /// give no updates until they are reported.
    pub fn push(&mut self, e: Event) -> Vec<Update> {
        let mut out = self.tick(e.at);
        let e = self.enrich(e);
        self.note_change(&e);
        if self.settle(&e, &mut out) {
            return out;
        }
        let Some(ri) = self.rules.rule_for(&e) else {
            let mut c = Correlated {
                id: format!("{UNMATCHED}:{}", e.id),
                rule: UNMATCHED.into(),
                key: BTreeMap::from([("id".to_string(), e.id.clone())]),
                count: 1,
                first_seen: e.at,
                last_seen: e.at,
                members: vec![e.id.clone()],
                root: None,
                symptoms: vec![],
                state: CorrState::Open,
                window: Duration::zero(),
                merged_into: None,
                mode: WindowMode::Sliding,
                max_duration: None,
                closed_by: None,
                resolved: vec![],
                resolutions: vec![],
                held: false,
                expect_until: None,
                missing: false,
                sequence: false,
                matched: false,
                inhibited_by: None,
                silenced_by: self.silence_of(&e),
                cause: None,
                changes: vec![],
            };
            // a silence holds for an event no rule takes too
            let reported = c.reported();
            if reported {
                out.push(Update::Opened(c.clone()));
            }
            c.state = CorrState::Closed;
            self.closed.push(c.clone());
            if reported {
                out.push(Update::Closed(c));
            }
            return out;
        };
        let rule = self.rules.rules[ri].clone();
        let key = rule.key_of(&e);
        let inhibitor = self.inhibitor_of(&e);
        // an event no silence holds wakes the silenced one it joins
        let heard = self.silence_of(&e).is_none();

        // 1. the open correlated event of its key
        if let Some(c) = self.open.iter_mut().find(|c| c.rule == rule.name && c.key == key) {
            c.add(&e);
            // cleared before and broken again: it must be cleared again
            let subject = c.asset(&rule).map(String::from).unwrap_or_else(|| key_string(&key));
            c.resolved.retain(|r| *r != subject);
            let id = c.id.clone();
            Self::grown(c, &rule, heard, &mut out);
            self.note_source(&e, &id);
            return out;
        }

        // 2. a root upstream of its asset
        let asset = rule.asset.as_ref().and_then(|a| e.attrs.get(a)).cloned();
        if let Some(a) = &asset {
            let up = self.topology.upstream(a);
            if !up.is_empty() {
                let root = self
                    .open
                    .iter_mut()
                    .filter(|c| c.rule == rule.name && c.asset(&rule).is_some_and(|x| up.contains(x)))
                    .min_by(|x, y| x.first_seen.cmp(&y.first_seen).then_with(|| x.id.cmp(&y.id)));
                if let Some(c) = root {
                    c.add(&e);
                    if !c.symptoms.contains(a) {
                        c.symptoms.push(a.clone());
                    }
                    c.resolved.retain(|r| r != a);
                    c.root = c.asset(&rule).map(String::from);
                    let id = c.id.clone();
                    Self::grown(c, &rule, heard, &mut out);
                    self.note_source(&e, &id);
                    return out;
                }
            }
        }

        // 3. a new one
        let mut c = Correlated {
            id: format!("{}:{}@{}", rule.name, key_string(&key), e.at.format("%Y%m%dT%H%M%SZ")),
            rule: rule.name.clone(),
            key,
            count: 0,
            first_seen: e.at,
            last_seen: e.at,
            members: vec![],
            root: None,
            symptoms: vec![],
            state: CorrState::Open,
            window: rule.window,
            merged_into: None,
            mode: rule.mode,
            max_duration: rule.max_duration,
            closed_by: None,
            resolved: vec![],
            resolutions: vec![],
            held: false,
            expect_until: rule.expect.as_ref().map(|x| e.at + x.within),
            missing: false,
            sequence: rule.expect.as_ref().is_some_and(|x| x.report == Report::Match),
            matched: false,
            inhibited_by: inhibitor,
            silenced_by: self.silence_of(&e),
            cause: None,
            changes: vec![],
        };
        c.add(&e);
        let mut merged = vec![];
        if let Some(a) = &asset {
            let (fold, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut self.open).into_iter().partition(|o| {
                o.rule == rule.name && o.asset(&rule).is_some_and(|x| self.topology.upstream(x).contains(a))
            });
            self.open = keep;
            for mut o in fold {
                c.members.extend(o.members.iter().cloned());
                c.count = c.members.len();
                c.first_seen = c.first_seen.min(o.first_seen);
                c.last_seen = c.last_seen.max(o.last_seen);
                for s in o.asset(&rule).map(String::from).into_iter().chain(o.symptoms.iter().cloned()) {
                    if !c.symptoms.contains(&s) {
                        c.symptoms.push(s);
                    }
                }
                c.resolved.extend(o.resolved.iter().filter(|r| !c.resolved.contains(r)).cloned().collect::<Vec<_>>());
                c.resolutions.extend(o.resolutions.iter().cloned());
                o.close(CloseReason::Merged);
                o.merged_into = Some(c.id.clone());
                let was_reported = o.reported();
                self.closed.push(o.clone());
                if was_reported {
                    merged.push(Update::Closed(o));
                }
            }
            if !c.symptoms.is_empty() {
                c.root = Some(a.clone());
            }
        }
        c.held = rule.expect.is_some() || rule.min_count.is_some_and(|m| c.count < m);
        let change_asset = asset.clone().or_else(|| self.rules.changes.as_ref().and_then(|ch| e.attrs.get(&ch.asset).cloned()));
        if let Some(a) = change_asset {
            c.changes = self.changes_before(&a, c.first_seen);
            c.cause = c.changes.first().cloned();
        }
        let id = c.id.clone();
        let reported = c.reported();
        self.open.push(c.clone());
        out.extend(merged);
        if reported {
            out.push(Update::Opened(c));
        }
        self.note_source(&e, &id);
        out
    }

    /// After a member joined: a held one that reached its threshold is
    /// reported (opened), a silenced one that got a member no silence holds
    /// (`heard`) too, a reported one updated.
    fn grown(c: &mut Correlated, rule: &Rule, heard: bool, out: &mut Vec<Update>) {
        let woken = heard && c.silenced_by.take().is_some();
        if c.held && c.expect_until.is_none() && rule.min_count.is_none_or(|m| c.count >= m) {
            c.held = false;
            if c.reported() {
                out.push(Update::Opened(c.clone()));
            }
        } else if c.reported() {
            out.push(if woken { Update::Opened(c.clone()) } else { Update::Updated(c.clone()) });
        }
    }

    /// The event's asset attributes added (enrich), never overwriting.
    fn enrich(&self, mut e: Event) -> Event {
        let Some(x) = &self.rules.enrich else { return e };
        let Some(m) = e.attrs.get(&x.by).and_then(|a| self.topology.attrs.get(a)) else { return e };
        for (k, v) in m {
            if (x.fields.is_empty() || x.fields.contains(k)) && !e.attrs.contains_key(k) {
                e.attrs.insert(k.clone(), v.clone());
            }
        }
        e
    }

    /// A change event is remembered for the lookback.
    fn note_change(&mut self, e: &Event) {
        let Some(ch) = &self.rules.changes else { return };
        if matches_all(&ch.matches, e) {
            if let Some(a) = e.attrs.get(&ch.asset) {
                self.changes.push(ChangeSeen { id: e.id.clone(), at: e.at, asset: a.clone() });
            }
        }
    }

    /// The changes of the lookback before `at` on `asset` (first, the
    /// latest first), then on its upstream assets (the latest first).
    fn changes_before(&self, asset: &str, at: DateTime<Utc>) -> Vec<String> {
        let Some(ch) = &self.rules.changes else { return vec![] };
        let up = self.topology.upstream(asset);
        let mut v: Vec<(u8, DateTime<Utc>, &str)> = self
            .changes
            .iter()
            .filter(|c| c.at <= at && c.at >= at - ch.lookback)
            .filter_map(|c| {
                if c.asset == asset {
                    Some((0, c.at, c.id.as_str()))
                } else if up.contains(&c.asset) {
                    Some((1, c.at, c.id.as_str()))
                } else {
                    None
                }
            })
            .collect();
        v.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)).then(a.2.cmp(b.2)));
        v.into_iter().map(|x| x.2.to_string()).collect()
    }

    fn equal_values(x: &Inhibit, e: &Event) -> Vec<String> {
        x.equal.iter().map(|k| e.attrs.get(k).cloned().unwrap_or_default()).collect()
    }

    /// The open correlated event whose source inhibits this event, if any.
    /// The first silence that holds at the event's time and matches it.
    fn silence_of(&self, e: &Event) -> Option<String> {
        self.rules.silences.iter().find(|s| s.active(e.at) && matches_all(&s.matches, e)).map(|s| s.name.clone())
    }

    fn inhibitor_of(&self, e: &Event) -> Option<String> {
        self.rules.inhibit.iter().enumerate().find_map(|(i, x)| {
            if !matches_all(&x.target, e) || matches_all(&x.source, e) {
                return None;
            }
            let eq = Self::equal_values(x, e);
            self.sources
                .iter()
                .filter(|s| s.inhibit == i && s.equal == eq)
                .find(|s| self.open.iter().any(|c| c.id == s.corr && !c.held))
                .map(|s| s.corr.clone())
        })
    }

    /// The event went into `corr`: it is a source for every inhibition
    /// whose source it matches.
    fn note_source(&mut self, e: &Event, corr: &str) {
        for (i, x) in self.rules.inhibit.iter().enumerate() {
            if matches_all(&x.source, e) {
                let s = Source { inhibit: i, corr: corr.to_string(), equal: Self::equal_values(x, e) };
                if !self.sources.contains(&s) {
                    self.sources.push(s);
                }
            }
        }
    }

    /// A clearing event (`resolve`) or an expected follow-up (`expect`)
    /// of the first rule that has an open correlated event for it. True
    /// when the event was used so.
    fn settle(&mut self, e: &Event, out: &mut Vec<Update>) -> bool {
        for ri in 0..self.rules.rules.len() {
            let r = &self.rules.rules[ri];
            let (clears, follows) = (r.clears(e), r.follows(e));
            if !(clears || follows) || !r.has_key(e) {
                continue;
            }
            let rule = r.clone();
            let key = rule.key_of(e);
            let asset = rule.asset.as_ref().and_then(|a| e.attrs.get(a)).cloned();
            let pos = self.open.iter().position(|c| c.rule == rule.name && c.key == key).or_else(|| {
                let a = asset.as_ref()?;
                self.open.iter().position(|c| c.rule == rule.name && (c.root.as_ref() == Some(a) || c.symptoms.contains(a)))
            });
            let Some(pos) = pos else { continue };
            let c = &mut self.open[pos];
            if follows && c.expect_until.is_none() {
                continue;
            }
            c.resolutions.push(e.id.clone());
            // the sequence is complete — A (`min_count` times) followed by B
            // in time: reported now; it stays open over its window (a
            // further A joins it). Fewer A: B ends it below, nothing said
            if follows && c.sequence && rule.min_count.is_none_or(|m| c.count >= m) {
                c.matched = true;
                c.held = false;
                c.expect_until = None;
                c.last_seen = c.last_seen.max(e.at);
                if c.reported() {
                    out.push(Update::Opened(c.clone()));
                }
                return true;
            }
            let done = if follows {
                Some(if c.missing { CloseReason::Resolved } else { CloseReason::Fulfilled })
            } else {
                let subject = asset.clone().unwrap_or_else(|| key_string(&key));
                if !c.resolved.contains(&subject) {
                    c.resolved.push(subject);
                }
                c.subjects(&rule).iter().all(|s| c.resolved.contains(s)).then_some(CloseReason::Resolved)
            };
            match done {
                Some(why) => {
                    let mut c = self.open.remove(pos);
                    c.close(why);
                    if c.reported() {
                        out.push(Update::Closed(c.clone()));
                    }
                    let id = c.id.clone();
                    self.closed.push(c);
                    self.release(&[id], out);
                }
                None => {
                    if c.reported() {
                        out.push(Update::Updated(c.clone()));
                    }
                }
            }
            return true;
        }
        false
    }
}

// ── THE PURE FORM ──────────────────────────────────────────────────────

/// Correlate an event list with the rules (no topology). The clock ends
/// at the latest event, so a correlated event whose window passed before
/// it is closed, the rest open.
pub fn correlate(events: &[Event], rules: &RuleSet) -> Vec<Correlated> {
    correlate_with(events, rules, &Topology::default(), None)
}

/// Correlate an event list with the rules, the topology (root/symptom
/// folding for rules that name an asset, the assets' attributes for
/// enrichment) and an optional `now` — given, windows close against it as
/// well. Events are folded in time order (then by id); the result is
/// ordered by first seen (then id).
pub fn correlate_with(events: &[Event], rules: &RuleSet, topology: &Topology, now: Option<DateTime<Utc>>) -> Vec<Correlated> {
    let mut sorted: Vec<&Event> = events.iter().collect();
    sorted.sort_by(|a, b| a.at.cmp(&b.at).then_with(|| a.id.cmp(&b.id)));
    let mut c = Correlator::new(rules.clone()).with_topology(topology.clone());
    for e in sorted {
        c.push(e.clone());
    }
    if let Some(n) = now {
        c.tick(n);
    }
    c.all()
}

/// Which correlated event each member belongs to: event id → correlated
/// id (merged ones resolved to the event they were merged into).
pub fn membership(correlated: &[Correlated]) -> BTreeMap<String, String> {
    let mut m = BTreeMap::new();
    for c in correlated.iter().filter(|c| c.merged_into.is_none()) {
        for id in &c.members {
            m.insert(id.clone(), c.id.clone());
        }
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kept_state_does_not_grow_for_ever() {
        let mut c = Correlator::new(rules("rules:\n  - name: a\n    key: [x]\n    window: 1m\n"));
        for i in 0..KEPT_CLOSED as i64 + 50 {
            c.push(ev(&format!("e{i}"), i * 5, &[("x", &i.to_string())]));
        }
        assert!(c.closed().len() > KEPT_CLOSED, "this run still answers with all of them");
        let last = c.closed().last().unwrap().id.clone();
        let again: Correlator = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert_eq!((again.closed().len(), again.closed().last().unwrap().id.clone(), again.open().len()), (KEPT_CLOSED, last, c.open().len()));
    }

    fn at(min: i64) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-11-04T10:00:00Z").unwrap().with_timezone(&Utc) + Duration::minutes(min)
    }

    fn ev(id: &str, min: i64, attrs: &[(&str, &str)]) -> Event {
        let mut e = Event::new(id, at(min));
        for (k, v) in attrs {
            e = e.attr(*k, *v);
        }
        e
    }

    fn rules(y: &str) -> RuleSet {
        RuleSet::from_yaml(y).unwrap()
    }

    const BY_MSG: &str = "rules:\n  - name: msg\n    key: [msg_id, family]\n    window: 10m\n";

    #[test]
    fn same_key_within_the_window_folds() {
        let e = [
            ev("a", 0, &[("msg_id", "PKGM1042E"), ("family", "pkgm")]),
            ev("b", 3, &[("msg_id", "PKGM1042E"), ("family", "pkgm")]),
            ev("c", 5, &[("msg_id", "PKGM1043E"), ("family", "pkgm")]),
        ];
        let out = correlate(&e, &rules(BY_MSG));
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].members, ["a", "b"]);
        assert_eq!(out[0].count, 2);
        assert_eq!(out[0].first_seen, at(0));
        assert_eq!(out[0].last_seen, at(3));
        assert_eq!(out[0].id, "msg:pkgm/PKGM1042E@20261104T100000Z");
        assert_eq!(out[1].members, ["c"]);
        assert!(out.iter().all(|c| c.state == CorrState::Open));
    }

    #[test]
    fn the_window_slides_and_closes() {
        // 0, 9, 18: each within 10m of the previous → one event (sliding);
        // 30 is 12m after 18 → the first closed, a new one opens
        let k = [("msg_id", "X0001E"), ("family", "x")];
        let e = [ev("a", 0, &k), ev("b", 9, &k), ev("c", 18, &k), ev("d", 30, &k)];
        let out = correlate(&e, &rules(BY_MSG));
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].members, ["a", "b", "c"]);
        assert_eq!(out[0].state, CorrState::Closed);
        assert_eq!(out[1].members, ["d"]);
        assert_eq!(out[1].state, CorrState::Open);
        // now past the last window: closed too
        let out = correlate_with(&e, &rules(BY_MSG), &Topology::default(), Some(at(41)));
        assert!(out.iter().all(|c| c.state == CorrState::Closed));
        // exactly at last_seen + window it is still open
        let out = correlate_with(&e, &rules(BY_MSG), &Topology::default(), Some(at(40)));
        assert_eq!(out[1].state, CorrState::Open);
    }

    #[test]
    fn deterministic_whatever_the_input_order() {
        let k = [("msg_id", "X0001E"), ("family", "x")];
        let a = [ev("a", 0, &k), ev("b", 2, &k), ev("c", 1, &[("msg_id", "Y0001E"), ("family", "y")])];
        let mut b = a.clone();
        b.reverse();
        assert_eq!(correlate(&a, &rules(BY_MSG)), correlate(&b, &rules(BY_MSG)));
    }

    #[test]
    fn match_filters_and_first_rule_wins_and_unmatched_pass_through() {
        let y = "rules:\n  - name: errors\n    match: {severity: [E, W]}\n    key: [family]\n    window: 5m\n  - name: chain\n    key: [chain]\n    window: 5m\n";
        let e = [
            ev("a", 0, &[("severity", "E"), ("family", "pkgm")]),
            ev("b", 1, &[("severity", "W"), ("family", "pkgm"), ("chain", "c1")]),
            ev("c", 1, &[("severity", "I"), ("family", "pkgm"), ("chain", "c1")]),
            ev("d", 2, &[("severity", "I"), ("family", "pkgm")]),
        ];
        let out = correlate(&e, &rules(y));
        let by_rule = |r: &str| out.iter().filter(|c| c.rule == r).cloned().collect::<Vec<_>>();
        assert_eq!(by_rule("errors")[0].members, ["a", "b"]);
        assert_eq!(by_rule("chain")[0].members, ["c"]);
        let un = by_rule(UNMATCHED);
        assert_eq!(un.len(), 1);
        assert_eq!(un[0].members, ["d"]);
        assert_eq!(un[0].state, CorrState::Closed);
    }

    #[test]
    fn symptoms_fold_under_their_root() {
        // web1 and db1 depend on sw1; sw1 fails first
        let y = "rules:\n  - name: asset\n    key: [check]\n    asset: asset\n    window: 10m\n";
        let topo = Topology::new([("web1", vec!["db1"]), ("db1", vec!["sw1"])]);
        let e = [
            ev("p1", 0, &[("check", "ping"), ("asset", "sw1")]),
            ev("p2", 1, &[("check", "http"), ("asset", "web1")]),
            ev("p3", 2, &[("check", "sql"), ("asset", "db1")]),
            ev("p4", 3, &[("check", "ping"), ("asset", "other")]),
        ];
        let out = correlate_with(&e, &rules(y), &topo, None);
        assert_eq!(out.len(), 2);
        let root = &out[0];
        assert_eq!(root.members, ["p1", "p2", "p3"]);
        assert_eq!(root.root.as_deref(), Some("sw1"));
        assert_eq!(root.symptoms, ["web1", "db1"]);
        assert_eq!(out[1].members, ["p4"]);
        assert_eq!(out[1].root, None);
    }

    #[test]
    fn a_late_root_absorbs_its_symptoms() {
        let y = "rules:\n  - name: asset\n    key: [asset]\n    asset: asset\n    window: 10m\n";
        let topo = Topology::new([("web1", vec!["sw1"])]);
        let e = [ev("s", 0, &[("asset", "web1")]), ev("r", 1, &[("asset", "sw1")]), ev("s2", 2, &[("asset", "web1")])];
        let out = correlate_with(&e, &rules(y), &topo, None);
        let live: Vec<_> = out.iter().filter(|c| c.merged_into.is_none()).collect();
        assert_eq!(live.len(), 1);
        assert_eq!(live[0].members, ["r", "s", "s2"]);
        assert_eq!(live[0].first_seen, at(0));
        assert_eq!(live[0].root.as_deref(), Some("sw1"));
        let merged: Vec<_> = out.iter().filter(|c| c.merged_into.is_some()).collect();
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].state, CorrState::Closed);
        assert_eq!(merged[0].merged_into.as_deref(), Some(live[0].id.as_str()));
        let m = membership(&out);
        assert_eq!(m["s"], live[0].id);
    }

    #[test]
    fn incremental_updates_say_what_to_send() {
        let mut c = Correlator::new(rules(BY_MSG));
        let k = [("msg_id", "X0001E"), ("family", "x")];
        let u = c.push(ev("a", 0, &k));
        assert!(matches!(&u[..], [Update::Opened(x)] if x.count == 1));
        let u = c.push(ev("b", 1, &k));
        assert!(matches!(&u[..], [Update::Updated(x)] if x.count == 2));
        assert!(c.tick(at(5)).is_empty());
        let u = c.tick(at(12));
        assert!(matches!(&u[..], [Update::Closed(x)] if x.members == ["a", "b"]));
        assert!(c.open().is_empty());
        // the state round-trips
        let back: Correlator = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert_eq!(back.all(), c.all());
        // the pure form agrees with the stream
        assert_eq!(correlate_with(&[ev("a", 0, &k), ev("b", 1, &k)], &rules(BY_MSG), &Topology::default(), Some(at(12))), c.all());
    }

    #[test]
    fn rules_validate_and_windows_parse() {
        assert_eq!(parse_window("300").unwrap(), Duration::seconds(300));
        assert_eq!(parse_window("300s").unwrap(), Duration::minutes(5));
        assert_eq!(parse_window("10m").unwrap(), Duration::minutes(10));
        assert_eq!(parse_window("1h").unwrap(), Duration::hours(1));
        assert!(parse_window("0").is_err());
        assert!(parse_window("5x").is_err());
        assert!(parse_window("").is_err());
        assert_eq!(format_window(Duration::seconds(300)), "5m");
        assert_eq!(format_window(Duration::seconds(90)), "90s");
        assert!(RuleSet::from_yaml("rules:\n  - name: a\n    key: []\n    window: 1m\n").is_err());
        assert!(RuleSet::from_yaml("rules:\n  - name: a\n    key: [x]\n    window: 1m\n  - name: a\n    key: [y]\n    window: 1m\n").is_err());
        assert!(RuleSet::from_yaml("rules:\n  - name: a\n    key: [x]\n    window: 0s\n").is_err());
        let r = rules("rules:\n  - name: a\n    key: [x]\n    window: 600\n");
        assert_eq!(r.rules[0].window, Duration::minutes(10));
        assert_eq!(r.clone().with_window(Duration::seconds(30)).rules[0].window, Duration::seconds(30));
    }

    // ── resolve (C14) ──

    #[test]
    fn a_clearing_event_closes_the_correlated_event() {
        let y = "rules:\n  - name: check\n    match: {state: [fail]}\n    key: [check, host]\n    window: 30m\n    resolve: {state: [ok, resolved]}\n";
        let k = |id: &str, m: i64, st: &str| ev(id, m, &[("check", "disk"), ("host", "h1"), ("state", st)]);
        // a flap: 3 failures, then the OK — closed before the window, resolved
        let e = [k("f1", 0, "fail"), k("f2", 1, "fail"), k("f3", 2, "fail"), k("ok1", 3, "ok"), k("f4", 5, "fail"), k("ok2", 6, "ok"), k("ok3", 7, "ok")];
        let out = correlate(&e, &rules(y));
        let check: Vec<_> = out.iter().filter(|c| c.rule == "check").collect();
        assert_eq!(check.len(), 2, "{out:#?}");
        assert_eq!(check[0].members, ["f1", "f2", "f3"]);
        assert_eq!(check[0].state, CorrState::Closed);
        assert_eq!(check[0].closed_by, Some(CloseReason::Resolved));
        assert_eq!(check[0].resolutions, ["ok1"]);
        assert_eq!(check[1].members, ["f4"]);
        assert_eq!(check[1].closed_by, Some(CloseReason::Resolved));
        // ok3 had nothing left to clear: the rule never takes a clearing
        // event, so it passes through like any event no rule takes
        assert!(out.iter().any(|c| c.rule == UNMATCHED && c.members == ["ok3"]));
        // the stream says it: updated never, closed once each
        let mut c = Correlator::new(rules(y));
        c.push(k("f1", 0, "fail"));
        let u = c.push(k("ok1", 1, "ok"));
        assert!(matches!(&u[..], [Update::Closed(x)] if x.closed_by == Some(CloseReason::Resolved)));
    }

    #[test]
    fn a_root_closes_when_it_and_every_symptom_are_cleared() {
        let y = "rules:\n  - name: asset\n    match: {state: fail}\n    key: [asset]\n    asset: asset\n    window: 30m\n    resolve: {state: ok}\n";
        let topo = Topology::new([("web1", vec!["sw1"])]);
        let e = [
            ev("sw", 0, &[("asset", "sw1"), ("state", "fail")]),
            ev("web", 1, &[("asset", "web1"), ("state", "fail")]),
            ev("ok-sw", 2, &[("asset", "sw1"), ("state", "ok")]),
        ];
        let out = correlate_with(&e, &rules(y), &topo, None);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].state, CorrState::Open);
        assert_eq!(out[0].resolved, ["sw1"]);
        let mut e2 = e.to_vec();
        e2.push(ev("ok-web", 3, &[("asset", "web1"), ("state", "ok")]));
        let out = correlate_with(&e2, &rules(y), &topo, None);
        assert_eq!(out[0].closed_by, Some(CloseReason::Resolved));
        assert_eq!(out[0].resolutions, ["ok-sw", "ok-web"]);
    }

    // ── match (C2) ──

    #[test]
    fn match_tests_regex_negation_numbers_presence() {
        let y = r#"rules:
  - name: t
    match:
      host: {re: '^web[0-9]+$'}
      env: {not: [test, dev]}
      latency_ms: {gt: 500, le: 2000}
      ticket: {exists: false}
    key: [host]
    window: 5m
"#;
        let r = &rules(y).rules[0];
        let base = [("host", "web12"), ("env", "prod"), ("latency_ms", "900")];
        assert!(r.takes(&ev("a", 0, &base)));
        let with = |k: &'static str, v: &'static str| {
            let mut e = ev("a", 0, &base);
            e.attrs.insert(k.into(), v.into());
            e
        };
        assert!(!r.takes(&with("host", "db1")));
        assert!(!r.takes(&with("env", "test")));
        assert!(!r.takes(&with("latency_ms", "400")));
        assert!(!r.takes(&with("latency_ms", "2001")));
        assert!(!r.takes(&with("latency_ms", "slow")));
        assert!(!r.takes(&with("ticket", "T-1")));
        // a missing attribute passes `not` and `exists: false`, nothing else
        let mut no_env = ev("a", 0, &base);
        no_env.attrs.remove("env");
        assert!(r.takes(&no_env));
        let mut no_lat = ev("a", 0, &base);
        no_lat.attrs.remove("latency_ms");
        assert!(!r.takes(&no_lat));
        // the plain forms mean what they meant
        let old = rules("rules:\n  - name: o\n    match: {severity: [E, W], chain: '*'}\n    key: [family]\n    window: 5m\n");
        assert!(old.rules[0].takes(&ev("a", 0, &[("severity", "W"), ("chain", "c"), ("family", "f")])));
        assert!(!old.rules[0].takes(&ev("a", 0, &[("severity", "W"), ("family", "f")])));
        // the rules file round-trips
        let set = rules(y);
        assert_eq!(RuleSet::from_yaml(&set.to_yaml().unwrap()).unwrap(), set);
    }

    #[test]
    fn bad_tests_do_not_hold() {
        for bad in [
            "rules:\n  - name: a\n    match: {h: {re: '('}}\n    key: [x]\n    window: 1m\n",
            "rules:\n  - name: a\n    match: {h: {regex: 'x'}}\n    key: [x]\n    window: 1m\n",
            "rules:\n  - name: a\n    match: {h: {}}\n    key: [x]\n    window: 1m\n",
            "rules:\n  - name: a\n    key: [x]\n    window: 1m\n    when: 'x =='\n",
            "rules:\n  - name: a\n    key: [x]\n    window: 1m\n    max_duration: 0s\n",
            "rules:\n  - name: a\n    key: [x]\n    window: 1m\n    min_count: 0\n",
            "rules:\n  - name: a\n    key: [x]\n    window: 1m\n    expect: {match: {}, within: 5m}\n",
            "rules:\n  - name: a\n    key: [x]\n    window: 1m\n    expect: {match: {s: ok}, within: 5m}\n    resolve: {s: ok}\n",
            "rules: []\ninhibit:\n  - source: {}\n    target: {a: b}\n",
            "rules: []\nenrich: {by: ''}\n",
            "rules: []\nchanges: {match: {kind: change}, lookback: 0s}\n",
        ] {
            assert!(RuleSet::from_yaml(bad).is_err(), "held: {bad}");
        }
    }

    // ── window (C5) ──

    #[test]
    fn max_duration_cuts_a_storm_and_fixed_counts_from_the_first() {
        // an event a minute for two hours, window 10m, max_duration 30m → 4
        let y = "rules:\n  - name: s\n    key: [k]\n    window: 10m\n    max_duration: 30m\n";
        let e: Vec<Event> = (0..120).map(|m| ev(&format!("e{m:03}"), m, &[("k", "x")])).collect();
        let out = correlate(&e, &rules(y));
        assert_eq!(out.len(), 4, "{:?}", out.iter().map(|c| (c.first_seen, c.count)).collect::<Vec<_>>());
        assert_eq!(out[0].count, 31);
        assert_eq!(out[0].closed_by, Some(CloseReason::MaxDuration));
        assert_eq!(out[3].state, CorrState::Open);
        // the default storm stays one
        let out = correlate(&e, &rules("rules:\n  - name: s\n    key: [k]\n    window: 10m\n"));
        assert_eq!(out.len(), 1);
        // fixed: 0..9 in the first, 10..19 in the next (closes at first + 10m)
        let out = correlate(&e[..20], &rules("rules:\n  - name: s\n    key: [k]\n    window: 9m\n    mode: fixed\n"));
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].count, 10);
        assert_eq!(out[0].closed_by, Some(CloseReason::Window));
        assert_eq!(out[0].mode, WindowMode::Fixed);
    }

    // ── stats (C24) ──

    #[test]
    fn stats_say_compression_and_hits_per_rule() {
        let k = [("msg_id", "X0001E"), ("family", "x")];
        let mut e: Vec<Event> = (0..40).map(|i| ev(&format!("s{i:02}"), i / 4, &k)).collect();
        e.push(ev("other", 3, &[("severity", "I")]));
        let out = correlate(&e, &rules(BY_MSG));
        let s = Stats::of(&out);
        assert_eq!((s.events, s.correlated, s.reported), (41, 2, 2));
        assert_eq!(s.ratio, 20.5);
        assert_eq!(s.per_rule["msg"], RuleStats { events: 40, correlated: 1 });
        assert_eq!(s.per_rule[UNMATCHED], RuleStats { events: 1, correlated: 1 });
        let mut c = Correlator::new(rules(BY_MSG));
        for x in &e {
            c.push(x.clone());
        }
        assert_eq!(c.stats(), s);
        assert_eq!(Stats::of(&[]).ratio, 0.0);
    }

    // ── enrich (C19) ──

    #[test]
    fn enrichment_adds_asset_attributes_before_matching() {
        let y = "enrich: {by: asset, fields: [service, site]}\nrules:\n  - name: by-service\n    match: {site: fra}\n    key: [service]\n    window: 10m\n";
        let topo = Topology::default().with_attrs("web1", [("service", "shop"), ("site", "fra"), ("owner", "ops")]).with_attrs("web2", [("service", "shop"), ("site", "fra")]);
        let e = [ev("a", 0, &[("asset", "web1")]), ev("b", 1, &[("asset", "web2")]), ev("c", 2, &[("asset", "web2"), ("site", "muc")])];
        let out = correlate_with(&e, &rules(y), &topo, None);
        let shop: Vec<_> = out.iter().filter(|c| c.rule == "by-service").collect();
        assert_eq!(shop.len(), 1);
        assert_eq!(shop[0].members, ["a", "b"]);
        assert_eq!(shop[0].key["service"], "shop");
        // c keeps its own site: not taken
        assert!(out.iter().any(|c| c.rule == UNMATCHED && c.members == ["c"]));
    }

    // ── patterns (C15, C16) ──

    #[test]
    fn min_count_holds_until_the_threshold() {
        let y = "rules:\n  - name: n\n    key: [k]\n    window: 5m\n    min_count: 3\n";
        let mut c = Correlator::new(rules(y));
        assert!(c.push(ev("a", 0, &[("k", "x")])).is_empty());
        assert!(c.push(ev("b", 1, &[("k", "x")])).is_empty());
        let u = c.push(ev("c", 2, &[("k", "x")]));
        assert!(matches!(&u[..], [Update::Opened(x)] if x.count == 3 && !x.held), "{u:?}");
        assert!(matches!(&c.push(ev("d", 3, &[("k", "x")]))[..], [Update::Updated(_)]));
        // two only: held, closes silently, still in the result
        let out = correlate_with(&[ev("a", 0, &[("k", "y")]), ev("b", 1, &[("k", "y")])], &rules(y), &Topology::default(), Some(at(30)));
        assert!(out[0].held && out[0].state == CorrState::Closed);
        assert_eq!(Stats::of(&out).reported, 0);
    }

    #[test]
    fn an_expected_follow_up_that_does_not_come_is_reported() {
        let y = "rules:\n  - name: backup\n    match: {msg: started}\n    key: [job]\n    window: 1h\n    expect: {match: {msg: done}, within: 30m}\n";
        let start = |id: &str, m: i64, job: &str| ev(id, m, &[("msg", "started"), ("job", job)]);
        let done = |id: &str, m: i64, job: &str| ev(id, m, &[("msg", "done"), ("job", job)]);
        let mut c = Correlator::new(rules(y));
        assert!(c.push(start("s1", 0, "j1")).is_empty());
        assert!(c.push(start("s2", 0, "j2")).is_empty());
        // j1 done in time: fulfilled, nothing said
        assert!(c.push(done("d1", 10, "j1")).is_empty());
        // j2 overdue at 31: reported as missing
        let u = c.tick(at(31));
        assert!(matches!(&u[..], [Update::Opened(x)] if x.missing && x.key["job"] == "j2"), "{u:?}");
        // it comes late: resolved
        let u = c.push(done("d2", 40, "j2"));
        assert!(matches!(&u[..], [Update::Closed(x)] if x.closed_by == Some(CloseReason::Resolved)), "{u:?}");
        let all = c.all();
        assert_eq!(all.iter().find(|x| x.key["job"] == "j1").unwrap().closed_by, Some(CloseReason::Fulfilled));
        // the pure form agrees
        let e = [start("s1", 0, "j1"), start("s2", 0, "j2"), done("d1", 10, "j1"), done("d2", 40, "j2")];
        assert_eq!(correlate_with(&e, &rules(y), &Topology::default(), Some(at(40))), all);
        // never comes: missing, then closes a window after it was due
        let out = correlate_with(&[start("s", 0, "j3")], &rules(y), &Topology::default(), Some(at(91)));
        assert!(out[0].missing && out[0].state == CorrState::Closed);
    }

    /// Five wrong passwords, then the right one: that is the pattern; twice wrong, then right, is a person.
    #[test]
    fn a_sequence_with_a_threshold_needs_that_many_before_the_follow_up() {
        let y = "rules:\n  - name: guessed\n    match: {msg: login-failed}\n    key: [user]\n    window: 10m\n    min_count: 3\n    expect: {match: {msg: login-ok}, within: 5m, report: match}\n";
        let fail = |id: &str, m: i64, user: &str| ev(id, m, &[("msg", "login-failed"), ("user", user)]);
        let ok = |id: &str, m: i64, user: &str| ev(id, m, &[("msg", "login-ok"), ("user", user)]);
        let mut c = Correlator::new(rules(y));
        for e in [fail("a1", 0, "ann"), fail("a2", 1, "ann"), fail("b1", 1, "bob"), fail("b2", 1, "bob"), fail("b3", 2, "bob")] {
            assert!(c.push(e).is_empty());
        }
        assert!(c.push(ok("a-ok", 3, "ann")).is_empty(), "two are too few");
        assert!(matches!(&c.push(ok("b-ok", 3, "bob"))[..], [Update::Opened(x)] if x.matched && x.count == 3), "three, then the right one");
        let ann = c.all().into_iter().find(|x| x.key["user"] == "ann").unwrap();
        assert!(ann.held && !ann.matched && ann.closed_by == Some(CloseReason::Fulfilled), "{ann:?}");
        // the account begins anew
        assert!(c.push(fail("a3", 4, "ann")).is_empty());
        assert!(c.push(ok("a-ok2", 4, "ann")).is_empty());
    }

    #[test]
    fn a_sequence_is_reported_when_the_follow_up_comes_in_time() {
        let y = "rules:\n  - name: brute\n    match: {msg: login-failed}\n    key: [user]\n    window: 10m\n    expect: {match: {msg: login-ok}, within: 5m, report: match}\n";
        let fail = |id: &str, m: i64, user: &str| ev(id, m, &[("msg", "login-failed"), ("user", user)]);
        let ok = |id: &str, m: i64, user: &str| ev(id, m, &[("msg", "login-ok"), ("user", user)]);
        let rs = rules(y);
        assert_eq!(rs.rules[0].expect.as_ref().unwrap().report, Report::Match);
        // written back with its report; the absence form stays as it was written
        assert!(rs.to_yaml().unwrap().contains("report: match"));
        assert!(!rules("rules:\n  - name: b\n    match: {msg: started}\n    key: [job]\n    window: 1h\n    expect: {match: {msg: done}, within: 30m}\n").to_yaml().unwrap().contains("report"));
        let mut c = Correlator::new(rs.clone());
        // A alone: held, nothing said
        assert!(c.push(fail("f1", 0, "ann")).is_empty());
        assert!(c.push(fail("g1", 0, "bob")).is_empty());
        assert!(c.push(fail("f2", 1, "ann")).is_empty());
        // B in time: the sequence is reported once, with the follow-up's id
        let u = c.push(ok("o1", 3, "ann"));
        assert!(matches!(&u[..], [Update::Opened(x)] if x.matched && !x.held && !x.missing && x.count == 2 && x.resolutions == ["o1"] && x.key["user"] == "ann"), "{u:?}");
        // a further A of the key joins the reported one while its window runs
        assert!(matches!(&c.push(fail("f3", 4, "ann"))[..], [Update::Updated(x)] if x.count == 3));
        // bob's B never comes: due at 5, closes silently
        assert!(c.tick(at(6)).is_empty());
        let all = c.all();
        let bob = all.iter().find(|x| x.key["user"] == "bob").unwrap();
        assert!(bob.held && !bob.matched && !bob.missing && bob.state == CorrState::Closed && bob.closed_by == Some(CloseReason::NotFollowed), "{bob:?}");
        // a B after the time is no match: it passes through like any event
        let u = c.push(ok("o2", 9, "bob"));
        assert!(matches!(&u[..], [Update::Opened(x), ..] if x.rule == UNMATCHED), "{u:?}");
        // the matched one closes with its window
        let u = c.tick(at(30));
        assert!(u.iter().any(|x| matches!(x, Update::Closed(k) if k.matched && k.closed_by == Some(CloseReason::Window))), "{u:?}");
        // the statistics count it; the pure form agrees
        let e = [fail("f1", 0, "ann"), fail("f2", 1, "ann"), fail("g1", 0, "bob"), ok("o1", 3, "ann"), fail("f3", 4, "ann"), ok("o2", 9, "bob")];
        let pure = correlate_with(&e, &rs, &Topology::default(), Some(at(30)));
        assert_eq!(pure, c.all());
        let s = Stats::of(&pure);
        assert_eq!((s.matched, s.missing, s.held), (1, 0, 1), "{s:?}");
    }

    // ── silences and maintenance windows (C13) ──

    #[test]
    fn a_silence_keeps_a_correlated_event_unreported_until_it_ends() {
        let y = "rules:\n  - name: asset\n    key: [asset]\n    window: 30m\nsilences:\n  - name: db-maintenance\n    match: {asset: db1}\n    from: 2026-11-04T10:00:00Z\n    until: 2026-11-04T10:20:00Z\n    note: change 4711\n";
        let rs = rules(y);
        assert!(rs.to_yaml().unwrap().contains("db-maintenance"));
        let mut c = Correlator::new(rs.clone());
        // inside the window: correlated, not reported
        assert!(c.push(ev("d1", 5, &[("asset", "db1")])).is_empty());
        assert!(c.push(ev("d2", 6, &[("asset", "db1")])).is_empty());
        assert_eq!(c.open()[0].silenced_by.as_deref(), Some("db-maintenance"));
        // another asset is not silenced
        assert!(matches!(&c.push(ev("w1", 7, &[("asset", "web1")]))[..], [Update::Opened(x)] if x.silenced_by.is_none()));
        // the window ends and the problem is still there: reported now, once
        let u = c.tick(at(20));
        assert!(matches!(&u[..], [Update::Opened(x)] if x.key["asset"] == "db1" && x.count == 2 && x.silenced_by.is_none()), "{u:?}");
        assert!(matches!(&c.push(ev("d3", 21, &[("asset", "db1")]))[..], [Update::Updated(x)] if x.count == 3));
        // one that opens and closes inside the window is never reported, and counted
        let quiet = "rules:\n  - name: asset\n    key: [asset]\n    window: 2m\nsilences:\n  - name: db-maintenance\n    match: {asset: db1}\n    from: 2026-11-04T10:00:00Z\n    until: 2026-11-04T10:20:00Z\n";
        let out = correlate_with(&[ev("d1", 5, &[("asset", "db1")])], &rules(quiet), &Topology::default(), Some(at(30)));
        assert!(out[0].state == CorrState::Closed && out[0].silenced_by.as_deref() == Some("db-maintenance") && !out[0].reported());
        assert_eq!((Stats::of(&out).silenced, Stats::of(&out).reported), (1, 0));
        // the clock comes back only after everything closed: it was open when the silence ended, so it was reported
        let late = correlate_with(&[ev("d1", 5, &[("asset", "db1")])], &rs, &Topology::default(), Some(at(120)));
        assert!(late[0].state == CorrState::Closed && late[0].silenced_by.is_none() && late[0].reported());
        // an event after the window is reported at once; the pure form agrees with the stream
        assert!(matches!(&Correlator::new(rs.clone()).push(ev("d9", 20, &[("asset", "db1")]))[..], [Update::Opened(x)] if x.silenced_by.is_none()));
        let e = [ev("d1", 5, &[("asset", "db1")]), ev("d2", 6, &[("asset", "db1")]), ev("w1", 7, &[("asset", "web1")]), ev("d3", 21, &[("asset", "db1")])];
        assert_eq!(correlate_with(&e, &rs, &Topology::default(), Some(at(21))), c.all());
    }

    #[test]
    fn a_silence_hides_what_it_names_and_nothing_else() {
        let y = "rules:\n  - name: asset\n    key: [asset]\n    window: 30m\n    match: {asset: db1}\nsilences:\n  - name: small-ones\n    match: {severity: warning}\n    from: 2026-11-04T10:00:00Z\n    until: 2026-11-04T12:00:00Z\n";
        let mut c = Correlator::new(rules(y));
        assert!(c.push(ev("w", 1, &[("asset", "db1"), ("severity", "warning")])).is_empty());
        // the critical one joins it and is heard
        let u = c.push(ev("x", 2, &[("asset", "db1"), ("severity", "critical")]));
        assert!(matches!(&u[..], [Update::Opened(x)] if x.count == 2 && x.silenced_by.is_none()), "{u:?}");
        assert!(matches!(&c.push(ev("w2", 3, &[("asset", "db1"), ("severity", "warning")]))[..], [Update::Updated(_)]));
        // an event no rule takes is silenced as well
        assert!(c.push(ev("o", 4, &[("asset", "web1"), ("severity", "warning")])).is_empty());
        assert_eq!(c.push(ev("p", 5, &[("asset", "web1"), ("severity", "critical")])).len(), 2);
    }

    #[test]
    fn what_was_cleared_and_breaks_again_is_not_over() {
        let y = "rules:\n  - name: asset\n    key: [site]\n    asset: asset\n    window: 60m\n    match: {state: down}\n    resolve: {state: up}\n";
        let y = &y.replace("key: [site]", "key: [asset]");
        let topo = Topology::new([("web1".to_string(), vec!["sw1".to_string()])]);
        let mut c = Correlator::new(rules(y)).with_topology(topo);
        let e = |id: &str, min, asset: &str, state: &str| ev(id, min, &[("asset", asset), ("state", state)]);
        c.push(e("1", 0, "sw1", "down"));
        c.push(e("2", 1, "web1", "down"));
        c.push(e("3", 2, "web1", "up"));
        c.push(e("4", 3, "web1", "down"));
        c.push(e("5", 4, "sw1", "up"));
        assert_eq!(c.open().len(), 1, "web1 is down");
        c.push(e("6", 5, "web1", "up"));
        assert!(c.open().is_empty() && c.closed()[0].closed_by == Some(CloseReason::Resolved));
    }

    #[test]
    fn one_event_brought_three_times_is_one_event() {
        let mut c = Correlator::new(rules("rules:\n  - name: burst\n    key: [asset]\n    window: 30m\n    min_count: 3\n"));
        for min in 0..3 {
            assert!(c.push(ev("same", min, &[("asset", "db1")])).is_empty());
        }
        assert_eq!((c.open()[0].count, c.open()[0].last_seen), (1, at(2)));
    }

    #[test]
    fn a_silence_that_does_not_hold_is_refused() {
        let bad = |y: &str| RuleSet::from_yaml(&format!("rules:\n  - name: a\n    key: [x]\n    window: 5m\nsilences:\n{y}")).unwrap_err().to_string();
        assert!(bad("  - {name: s, match: {}, from: 2026-11-04T10:00:00Z, until: 2026-11-04T11:00:00Z}\n").contains("a match is needed"));
        assert!(bad("  - {name: s, match: {x: \"1\"}, from: 2026-11-04T11:00:00Z, until: 2026-11-04T10:00:00Z}\n").contains("until must be after from"));
        assert!(bad("  - {name: s, match: {x: \"1\"}, from: 2026-11-04T10:00:00Z, until: 2026-11-04T11:00:00Z}\n  - {name: s, match: {x: \"2\"}, from: 2026-11-04T10:00:00Z, until: 2026-11-04T11:00:00Z}\n").contains("defined twice"));
        assert!(bad("  - {name: '', match: {x: \"1\"}, from: 2026-11-04T10:00:00Z, until: 2026-11-04T11:00:00Z}\n").contains("no name"));
    }

    // ── inhibit (C12) ──

    #[test]
    fn a_switch_down_inhibits_its_port_alerts() {
        let y = "rules:\n  - name: alert\n    key: [alertname, device]\n    window: 10m\ninhibit:\n  - name: switch-down\n    source: {alertname: SwitchDown}\n    target: {alertname: [PortDown, LinkFlap]}\n    equal: [device]\n";
        let mut c = Correlator::new(rules(y));
        let u = c.push(ev("sd", 0, &[("alertname", "SwitchDown"), ("device", "sw1")]));
        assert!(matches!(&u[..], [Update::Opened(_)]));
        // same device: inhibited, silent
        assert!(c.push(ev("p1", 1, &[("alertname", "PortDown"), ("device", "sw1")])).is_empty());
        assert!(c.push(ev("p2", 2, &[("alertname", "PortDown"), ("device", "sw1")])).is_empty());
        // another device: reported
        assert!(matches!(&c.push(ev("p3", 2, &[("alertname", "PortDown"), ("device", "sw2")]))[..], [Update::Opened(x)] if x.inhibited_by.is_none()));
        let held = c.open().iter().find(|x| x.key["device"] == "sw1" && x.key["alertname"] == "PortDown").unwrap();
        assert_eq!(held.inhibited_by.as_deref(), Some("alert:SwitchDown/sw1@20261104T100000Z"));
        assert_eq!(c.stats().inhibited, 1);
        // the source closes (window) while the port alert still runs → released
        c.push(ev("p4", 9, &[("alertname", "PortDown"), ("device", "sw1")]));
        let u = c.tick(at(11));
        assert!(u.iter().any(|x| matches!(x, Update::Closed(y) if y.key["alertname"] == "SwitchDown")));
        assert!(u.iter().any(|x| matches!(x, Update::Opened(y) if y.key["alertname"] == "PortDown" && y.inhibited_by.is_none())), "{u:?}");
    }

    // ── cel (C3) ──

    #[test]
    fn a_when_expression_narrows_a_rule() {
        let y = "rules:\n  - name: slow\n    when: 'int(attrs.latency_ms) > 500 && !host.startsWith(\"test\")'\n    key: [host]\n    window: 5m\n";
        let set = rules(y);
        assert!(set.rules[0].takes(&ev("a", 0, &[("host", "web1"), ("latency_ms", "900")])));
        assert!(!set.rules[0].takes(&ev("a", 0, &[("host", "test1"), ("latency_ms", "900")])));
        assert!(!set.rules[0].takes(&ev("a", 0, &[("host", "web1"), ("latency_ms", "90")])));
        assert_eq!(RuleSet::from_yaml(&set.to_yaml().unwrap()).unwrap(), set);
    }

    // ── changes (C18) ──

    #[test]
    fn a_recent_change_upstream_is_the_cause() {
        let y = "changes: {match: {kind: change}, asset: asset, lookback: 1h}\nrules:\n  - name: asset\n    match: {kind: fail}\n    key: [asset]\n    asset: asset\n    window: 10m\n";
        let topo = Topology::new([("web1", vec!["db1"])]);
        let e = [
            ev("chg-old", -120, &[("kind", "change"), ("asset", "web1")]),
            ev("chg-db", -20, &[("kind", "change"), ("asset", "db1")]),
            ev("chg-web", -10, &[("kind", "change"), ("asset", "web1")]),
            ev("chg-other", -5, &[("kind", "change"), ("asset", "x9")]),
            ev("f", 0, &[("kind", "fail"), ("asset", "web1")]),
        ];
        let out = correlate_with(&e, &rules(y), &topo, None);
        let f = out.iter().find(|c| c.rule == "asset").unwrap();
        assert_eq!(f.cause.as_deref(), Some("chg-web"));
        assert_eq!(f.changes, ["chg-web", "chg-db"]);
    }

    #[test]
    fn every_field_is_deterministic_and_the_forms_agree() {
        // one file with every new field; the events shuffled give the same
        // result, and the stream fed in time order gives it too
        let y = r#"enrich: {by: asset, fields: [site]}
changes: {match: {kind: change}, lookback: 1h}
inhibit:
  - {source: {alertname: SwitchDown}, target: {alertname: PortDown}, equal: [device]}
rules:
  - name: down
    match: {kind: fail, site: {re: '^f'}}
    when: 'alertname != "Noise"'
    key: [alertname, device]
    asset: asset
    window: 10m
    max_duration: 30m
    resolve: {kind: ok}
  - name: burst
    match: {kind: burst}
    key: [device]
    window: 5m
    mode: fixed
    min_count: 2
  - name: job
    match: {kind: start}
    key: [job]
    window: 1h
    expect: {match: {kind: done}, within: 20m}
"#;
        let set = rules(y);
        let topo = Topology::new([("web1", vec!["sw1"])]).with_attrs("sw1", [("site", "fra")]).with_attrs("web1", [("site", "fra")]);
        let fail = |id: &str, m: i64, a: &str, an: &str, dev: &str, asset: &str| ev(id, m, &[("kind", "fail"), ("alertname", an), ("device", dev), ("asset", asset)]).attr("x", a);
        let mut e = vec![
            ev("chg", -5, &[("kind", "change"), ("asset", "sw1")]),
            fail("sd", 0, "1", "SwitchDown", "sw1", "sw1"),
            fail("pd", 1, "2", "PortDown", "sw1", "web1"),
            ev("ok", 3, &[("kind", "ok"), ("alertname", "SwitchDown"), ("device", "sw1"), ("asset", "sw1")]),
            ev("b1", 2, &[("kind", "burst"), ("device", "d1")]),
            ev("b2", 4, &[("kind", "burst"), ("device", "d1")]),
            ev("s1", 0, &[("kind", "start"), ("job", "j1")]),
            ev("s2", 0, &[("kind", "start"), ("job", "j2")]),
            ev("d1", 10, &[("kind", "done"), ("job", "j1")]),
        ];
        let now = Some(at(45));
        let a = correlate_with(&e, &set, &topo, now);
        e.reverse();
        assert_eq!(correlate_with(&e, &set, &topo, now), a);
        e.rotate_left(4);
        assert_eq!(correlate_with(&e, &set, &topo, now), a);
        e.sort_by(|x, y| x.at.cmp(&y.at).then_with(|| x.id.cmp(&y.id)));
        let mut c = Correlator::new(set.clone()).with_topology(topo.clone());
        for x in &e {
            c.push(x.clone());
        }
        c.tick(at(45));
        assert_eq!(c.all(), a);
        // and the state round-trips with every new field in it
        let back: Correlator = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert_eq!(back.all(), a);
        assert!(a.iter().any(|x| x.missing), "{a:#?}");
        assert!(a.iter().any(|x| x.closed_by == Some(CloseReason::Fulfilled)));
        assert!(a.iter().any(|x| x.rule == "burst" && !x.held && x.count == 2));
        assert!(a.iter().any(|x| x.cause.as_deref() == Some("chg")));
    }

    #[test]
    fn rules_without_new_fields_give_what_they_gave() {
        // the old shape: no new field serialised for an open correlated event
        let out = correlate(&[ev("a", 0, &[("msg_id", "X0001E"), ("family", "x")])], &rules(BY_MSG));
        let v = serde_json::to_value(&out[0]).unwrap();
        let keys: BTreeSet<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, BTreeSet::from(["id", "rule", "key", "count", "first_seen", "last_seen", "members", "state", "window"]));
        // an old state file (no sources, no changes) reads
        let c: Correlator = serde_json::from_str(r#"{"rules":{"rules":[]},"open":[],"closed":[]}"#).unwrap();
        assert!(c.all().is_empty());
    }

    #[test]
    fn the_correlated_shape_serialises() {
        let out = correlate(&[ev("a", 0, &[("msg_id", "X0001E"), ("family", "x")])], &rules(BY_MSG));
        let v = serde_json::to_value(&out[0]).unwrap();
        for k in ["id", "rule", "key", "count", "first_seen", "last_seen", "members", "state", "window"] {
            assert!(v.get(k).is_some(), "{k} in {v}");
        }
        assert_eq!(v["state"], "open");
        assert_eq!(v["window"], "10m");
        assert!(v.get("root").is_none());
        let back: Correlated = serde_json::from_value(v).unwrap();
        assert_eq!(back, out[0]);
    }
}
