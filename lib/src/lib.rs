//! # crlt — the AO correlator
//!
//! Rules fold many events into ONE correlated event (key, sliding or fixed
//! window, optional root/symptom over the asset topology, clearing events,
//! thresholds, absence, inhibition, enrichment, change candidates) — the one correlator
//! moni, obsv, prbl, the workflow engine and the Results view use; pure
//! functions over an event list plus an incremental form ([`correlate`]).
//!
//! It came from msgh unchanged (`msgh_lib::correlate`, with its tests);
//! msgh re-exports this crate as `msgh_lib::correlate` for one release.
//! A message record becomes an event through [`correlate::AsEvent`], which
//! msgh implements for its `MsgRecord`.

pub mod correlate;
pub mod expr;

pub use correlate::{
    correlate, correlate_with, matches_all, membership, AsEvent, Changes, CloseReason, Correlated, Correlator, CorrState, Enrich, Event, Expect, Inhibit, OneOrMany, Rule, RuleSet,
    RuleStats, Stats, Test, Topology, Update, WindowMode, UNMATCHED,
};

/// crlt's error type.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("correlation rules: {0}")]
    Rules(String),
    #[error("rules io: {0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, Error>;
