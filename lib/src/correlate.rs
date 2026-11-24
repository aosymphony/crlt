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
//! THE WINDOW IS SLIDING: an event joins the open correlated event of its
//! key when it arrives at most `window` after that event's `last_seen`;
//! a correlated event closes when `window` has passed since its
//! `last_seen` with no new member. The next event of the key then opens a
//! new one.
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
//!     .attr("msg_id", "PKMG1042E").attr("family", "pkmg").attr("severity", "E");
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

// ── RULES ──────────────────────────────────────────────────────────────

/// One value or a list of alternatives (`severity: E` or `severity: [E, W]`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum OneOrMany {
    One(String),
    Many(Vec<String>),
}

impl OneOrMany {
    fn accepts(&self, v: &str) -> bool {
        match self {
            OneOrMany::One(s) => s == "*" || s == v,
            OneOrMany::Many(l) => l.iter().any(|s| s == "*" || s == v),
        }
    }
}

/// One correlation rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    /// The rule's name — part of every correlated event's id.
    pub name: String,
    /// Which events the rule takes: attribute → value (or a list of
    /// values; `*` = any value, the attribute present). Empty = every event.
    #[serde(default, rename = "match", skip_serializing_if = "BTreeMap::is_empty")]
    pub matches: BTreeMap<String, OneOrMany>,
    /// The attributes that make events the same. An event that lacks one
    /// of them is not taken by this rule (the next rule may take it).
    pub key: Vec<String>,
    /// How long events fold together (sliding): `90s`, `10m`, `1h`, `1d`,
    /// or plain seconds.
    #[serde(with = "window_serde")]
    pub window: Duration,
    /// The attribute that names the event's asset. Given, the asset is
    /// part of the key and events on assets that depend (transitively, in
    /// the [`Topology`]) on an asset with an open correlated event of this
    /// rule fold under that one as symptoms.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset: Option<String>,
}

impl Rule {
    /// Does the rule take this event?
    pub fn takes(&self, e: &Event) -> bool {
        self.matches.iter().all(|(k, want)| e.attrs.get(k).is_some_and(|v| want.accepts(v)))
            && self.key_attrs().all(|k| e.attrs.contains_key(k))
    }

    /// The key attributes, the asset attribute included.
    fn key_attrs(&self) -> impl Iterator<Item = &String> {
        self.key.iter().chain(self.asset.iter().filter(|a| !self.key.contains(a)))
    }

    fn key_of(&self, e: &Event) -> BTreeMap<String, String> {
        self.key_attrs().map(|k| (k.clone(), e.attrs.get(k).cloned().unwrap_or_default())).collect()
    }
}

/// A rules file: `{rules: [Rule]}`; the first rule that takes an event
/// correlates it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleSet {
    #[serde(default)]
    pub rules: Vec<Rule>,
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

    /// Names unique and non-empty, every key non-empty, windows positive.
    pub fn validate(&self) -> crate::Result<()> {
        let mut seen = BTreeSet::new();
        for r in &self.rules {
            if r.name.trim().is_empty() || r.name == UNMATCHED {
                return Err(crate::Error::Rules(format!("rule name '{}' is empty or reserved", r.name)));
            }
            if !seen.insert(r.name.as_str()) {
                return Err(crate::Error::Rules(format!("rule '{}' is defined twice", r.name)));
            }
            if r.key.is_empty() && r.asset.is_none() {
                return Err(crate::Error::Rules(format!("rule '{}' has no key", r.name)));
            }
            if r.window <= Duration::zero() {
                return Err(crate::Error::Rules(format!("rule '{}': the window must be positive", r.name)));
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

// ── TOPOLOGY ───────────────────────────────────────────────────────────

/// Asset dependencies: asset → the assets it depends on (upstream). The
/// fleet's source is the asset-register export of discovery (ao-disc,
/// `AssetRow.depends_on`); the correlator takes the edges, not the export.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Topology {
    pub depends_on: BTreeMap<String, Vec<String>>,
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
    /// The window of its rule — when it closes: `last_seen + window`.
    #[serde(with = "window_serde")]
    pub window: Duration,
    /// Set when this one was folded into a root's correlated event (it is
    /// closed; its members are the root's now).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merged_into: Option<String>,
}

impl Correlated {
    /// When an open correlated event closes if nothing joins it.
    pub fn closes_at(&self) -> DateTime<Utc> {
        self.last_seen + self.window
    }

    fn asset<'a>(&'a self, rule: &Rule) -> Option<&'a str> {
        rule.asset.as_ref().and_then(|a| self.key.get(a)).map(String::as_str)
    }

    fn add(&mut self, e: &Event) {
        self.members.push(e.id.clone());
        self.count = self.members.len();
        self.first_seen = self.first_seen.min(e.at);
        self.last_seen = self.last_seen.max(e.at);
    }
}

/// What a push or a tick changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "update", content = "event", rename_all = "lowercase")]
pub enum Update {
    /// A new correlated event (send the one notification).
    Opened(Correlated),
    /// A member joined an open one (update what was sent).
    Updated(Correlated),
    /// Its window passed, or it was merged into a root (`merged_into`).
    Closed(Correlated),
}

impl Update {
    pub fn event(&self) -> &Correlated {
        match self {
            Update::Opened(c) | Update::Updated(c) | Update::Closed(c) => c,
        }
    }
}

// ── THE INCREMENTAL CORRELATOR ─────────────────────────────────────────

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
    /// Closed correlated events, in the order they closed.
    #[serde(default)]
    closed: Vec<Correlated>,
    /// The latest time seen (events or ticks) — windows close against it.
    #[serde(default)]
    clock: Option<DateTime<Utc>>,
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

    /// Advance the clock to `now`: every open correlated event whose
    /// window has passed (`now > last_seen + window`) closes.
    pub fn tick(&mut self, now: DateTime<Utc>) -> Vec<Update> {
        let now = self.clock.map_or(now, |c| c.max(now));
        self.clock = Some(now);
        let (gone, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut self.open).into_iter().partition(|c| now > c.closes_at());
        self.open = keep;
        gone.into_iter()
            .map(|mut c| {
                c.state = CorrState::Closed;
                self.closed.push(c.clone());
                Update::Closed(c)
            })
            .collect()
    }

    /// Fold one event in. Its time advances the clock first (closing what
    /// expired); then the first rule that takes it decides:
    /// an open correlated event of its key → it joins (updated);
    /// else, with an asset rule, an open one of the same rule on an asset
    /// it depends on → it joins that one as a symptom (updated);
    /// else a new correlated event opens, and open ones of the same rule on
    /// assets depending on its asset are merged into it (closed, with
    /// `merged_into`). An event no rule takes passes through: opened and
    /// closed at once, one member.
    pub fn push(&mut self, e: Event) -> Vec<Update> {
        let mut out = self.tick(e.at);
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
            };
            out.push(Update::Opened(c.clone()));
            c.state = CorrState::Closed;
            self.closed.push(c.clone());
            out.push(Update::Closed(c));
            return out;
        };
        let rule = self.rules.rules[ri].clone();
        let key = rule.key_of(&e);

        // 1. the open correlated event of its key
        if let Some(c) = self.open.iter_mut().find(|c| c.rule == rule.name && c.key == key) {
            c.add(&e);
            out.push(Update::Updated(c.clone()));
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
                    c.root = c.asset(&rule).map(String::from);
                    out.push(Update::Updated(c.clone()));
                    return out;
                }
            }
        }

        // 3. a new one
        let mut c = Correlated {
            id: format!(
                "{}:{}@{}",
                rule.name,
                key.values().cloned().collect::<Vec<_>>().join("/"),
                e.at.format("%Y%m%dT%H%M%SZ")
            ),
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
                o.state = CorrState::Closed;
                o.merged_into = Some(c.id.clone());
                self.closed.push(o.clone());
                merged.push(Update::Closed(o));
            }
            if !c.symptoms.is_empty() {
                c.root = Some(a.clone());
            }
        }
        self.open.push(c.clone());
        out.extend(merged);
        out.push(Update::Opened(c));
        out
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
/// folding for rules that name an asset) and an optional `now` — given,
/// windows close against it as well. Events are folded in time order
/// (then by id); the result is ordered by first seen (then id).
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
            ev("a", 0, &[("msg_id", "PKMG1042E"), ("family", "pkmg")]),
            ev("b", 3, &[("msg_id", "PKMG1042E"), ("family", "pkmg")]),
            ev("c", 5, &[("msg_id", "PKMG1043E"), ("family", "pkmg")]),
        ];
        let out = correlate(&e, &rules(BY_MSG));
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].members, ["a", "b"]);
        assert_eq!(out[0].count, 2);
        assert_eq!(out[0].first_seen, at(0));
        assert_eq!(out[0].last_seen, at(3));
        assert_eq!(out[0].id, "msg:pkmg/PKMG1042E@20261104T100000Z");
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
            ev("a", 0, &[("severity", "E"), ("family", "pkmg")]),
            ev("b", 1, &[("severity", "W"), ("family", "pkmg"), ("chain", "c1")]),
            ev("c", 1, &[("severity", "I"), ("family", "pkmg"), ("chain", "c1")]),
            ev("d", 2, &[("severity", "I"), ("family", "pkmg")]),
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
