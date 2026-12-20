//! What keeps a bad input from growing the output without limit: the time of
//! a report against this host's clock, a ceiling on the source tracks held,
//! and a ceiling on the system tracks published per second.
//!
//! A track ends when the tick clock has passed its last report's `time_ms` by
//! the pack's `stale_ms`. A report stamped ahead of that clock therefore keeps
//! its track, and what is published for it, until the clock reaches the stamp,
//! and every later report with a right time is refused as out of order. A
//! source whose clock is hours ahead would hold every track it ever sent for
//! hours. So with `clock: wall` a report more than `limits.time_ahead_ms` ahead
//! takes the time it was received: its track then ends `stale_ms` after the
//! last report arrived, whatever the source's clock says.

use std::collections::{BTreeMap, BTreeSet};

use crate::config::Limits;
use crate::json::Json;
use crate::pipeline::Output;
use crate::replay;

/// The sources counted by name; reports of any further source count as `other`.
const MAX_SOURCES: usize = 1000;

pub struct Guard {
    time_ahead_ms: i64,
    max_tracks: usize,
    /// The source tracks correlate holds.
    live: BTreeSet<String>,
    /// Reports given their receive time, per source.
    pub ahead: BTreeMap<String, u64>,
    /// Reports of a new source track refused at `max_tracks`.
    pub refused: u64,
}

impl Guard {
    pub fn new(l: &Limits) -> Guard {
        Guard { time_ahead_ms: l.time_ahead_ms, max_tracks: l.max_tracks, live: BTreeSet::new(), ahead: BTreeMap::new(), refused: 0 }
    }

    pub fn live(&self) -> usize {
        self.live.len()
    }

    /// Takes one report before the pipeline does; `wall_ms` is the time it was
    /// received, `None` on the input clock. False: the report is refused.
    pub fn admit(&mut self, report: &mut Json, wall_ms: Option<i64>) -> bool {
        let source = report.get("track.source_id").and_then(|v| v.as_str()).unwrap_or("").to_string();
        if let Some(uid) = report.get("uid").and_then(|v| v.as_str()) {
            if self.live.len() >= self.max_tracks && !self.live.contains(&format!("{source}/{uid}")) {
                self.refused += 1;
                if self.refused == 1 || self.refused % 10_000 == 0 {
                    eprintln!("limits.max_tracks: {} source tracks are held; a new one from {source:?} is refused ({} reports so far)", self.live.len(), self.refused);
                }
                return false;
            }
        }
        if let (Some(now), Some(t)) = (wall_ms, replay::report_time(report)) {
            let ahead = t.saturating_sub(now);
            if ahead > self.time_ahead_ms {
                if let Json::Obj(m) = report {
                    m.insert("time_ms".into(), Json::Int(now));
                }
                let name = if self.ahead.len() < MAX_SOURCES || self.ahead.contains_key(&source) { source } else { "other".into() };
                let n = self.ahead.entry(name.clone()).or_default();
                *n += 1;
                if *n == 1 || *n % 10_000 == 0 {
                    eprintln!("source {name:?} stamps its reports {ahead} ms ahead of this host's clock; they take their receive time ({n} so far). Check the clock of that source.");
                }
            }
        }
        true
    }

    /// Follows the source tracks correlate makes and drops.
    pub fn note(&mut self, out: &Output) {
        for e in out.stages.iter().filter(|s| s.function == "correlate").flat_map(|s| s.events.iter()) {
            let Some(entity) = e.get("entity").and_then(|v| v.as_str()) else { continue };
            match e.get("ev").and_then(|v| v.as_str()) {
                Some("new") => {
                    self.live.insert(entity.to_string());
                }
                Some("drop") => {
                    self.live.remove(entity);
                }
                _ => {}
            }
        }
    }

    /// Correlate started again with no state (another pack).
    pub fn clear(&mut self) {
        self.live.clear();
    }
}

/// The ceiling on system tracks published per second. Above it the whole set
/// goes out less often, so no track is missing from what is published.
pub struct TrackRate {
    per_s: i64,
    last: Option<(i64, i64)>,
    /// Ticks whose track set was held back.
    pub held: u64,
}

impl TrackRate {
    pub fn new(per_s: u32) -> TrackRate {
        TrackRate { per_s: per_s as i64, last: None, held: 0 }
    }

    /// Whether a set may go out at tick `now`: the last set of `n` tracks
    /// takes `n / per_s` seconds. A clock that went back starts again.
    pub fn open(&mut self, now: i64) -> bool {
        match self.last {
            Some((at, n)) if now >= at && (now - at).saturating_mul(self.per_s) < n.saturating_mul(1000) => {
                self.held += 1;
                false
            }
            _ => true,
        }
    }

    pub fn sent(&mut self, now: i64, tracks: usize) {
        self.last = Some((now, tracks as i64));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::parse;
    use crate::pipeline::{load_stage, Pipeline, Stage};

    const T0: i64 = 1_000_000_000_000;
    const HOUR: i64 = 3_600_000;

    fn limits() -> Limits {
        Limits::default()
    }

    fn pipeline() -> Pipeline {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../packs/correlate-assign-time");
        Pipeline::new(vec![Stage { function: "correlate".into(), pack: "correlate-assign-time".into(), engine: load_stage("correlate", &dir).unwrap() }])
    }

    fn report(i: usize, t: i64) -> Json {
        parse(&format!("{{\"track.source_id\":\"radar-1\",\"uid\":\"T{i}\",\"time_ms\":{t},\"lat\":{},\"lon\":20.0}}", 1.0 + i as f64 * 0.1)).unwrap()
    }

    fn systems(out: &Output) -> usize {
        out.stages.iter().flat_map(|s| s.events.iter()).filter(|e| e.get("ev").and_then(|v| v.as_str()) == Some("system")).count()
    }

    /// Twenty tracks report for ten seconds with a clock `ahead` of this
    /// host's, for ten more with a right one, then nothing. Returns the system
    /// tracks at the last report and a minute later.
    fn run(ahead: i64, guard: Option<&mut Guard>) -> (usize, usize) {
        let mut p = pipeline();
        let mut guard = guard;
        let (mut at_end, mut later) = (0, 0);
        for s in 0..80i64 {
            let now = T0 + s * 1000;
            for i in 0..20 {
                if s >= 20 {
                    break;
                }
                let mut r = report(i, if s < 10 { now + ahead } else { now });
                if let Some(g) = guard.as_deref_mut() {
                    assert!(g.admit(&mut r, Some(now)));
                }
                let out = p.ingest(&r);
                if let Some(g) = guard.as_deref_mut() {
                    g.note(&out);
                }
            }
            let out = p.tick(now + 999);
            if let Some(g) = guard.as_deref_mut() {
                g.note(&out);
            }
            match s {
                19 => at_end = systems(&out),
                79 => later = systems(&out),
                _ => {}
            }
        }
        (at_end, later)
    }

    #[test]
    fn a_source_clock_ahead_does_not_keep_tracks_alive() {
        // Without the guard the tracks outlive their input: this is the fault.
        assert_eq!(run(8 * HOUR, None), (20, 20));
        let mut g = Guard::new(&limits());
        assert_eq!(run(8 * HOUR, Some(&mut g)), (20, 0));
        assert_eq!(g.ahead.get("radar-1"), Some(&200), "each report stamped ahead is counted");
        assert_eq!(g.live(), 0);
        // A right clock: nothing is restamped.
        let mut g = Guard::new(&limits());
        assert_eq!(run(0, Some(&mut g)), (20, 0));
        assert!(g.ahead.is_empty());
    }

    #[test]
    fn only_a_time_past_the_limit_is_replaced() {
        let mut g = Guard::new(&limits());
        let ahead = limits().time_ahead_ms;
        for (t, want) in [(T0 - HOUR, T0 - HOUR), (T0, T0), (T0 + ahead, T0 + ahead), (T0 + ahead + 1, T0), (i64::MAX, T0)] {
            let mut r = report(0, t);
            assert!(g.admit(&mut r, Some(T0)));
            assert_eq!(replay::report_time(&r), Some(want));
        }
        // The input clock follows the reports: there is no other time to compare with.
        let mut r = report(0, T0 + HOUR);
        assert!(g.admit(&mut r, None));
        assert_eq!(replay::report_time(&r), Some(T0 + HOUR));
    }

    #[test]
    fn a_new_track_past_the_ceiling_is_refused_until_one_ends() {
        let mut g = Guard::new(&Limits { max_tracks: 3, ..limits() });
        let mut p = pipeline();
        let feed = |g: &mut Guard, p: &mut Pipeline, i: usize, now: i64| {
            let mut r = report(i, now);
            let ok = g.admit(&mut r, Some(now));
            if ok {
                let out = p.ingest(&r);
                g.note(&out);
            }
            ok
        };
        for i in 0..3 {
            assert!(feed(&mut g, &mut p, i, T0));
        }
        assert!(!feed(&mut g, &mut p, 3, T0), "a fourth track");
        assert!(feed(&mut g, &mut p, 0, T0 + 1000), "a track already held goes on");
        assert_eq!((g.live(), g.refused), (3, 1));
        for s in 1..60 {
            let out = p.tick(T0 + s * 1000);
            g.note(&out);
        }
        assert_eq!(g.live(), 0);
        assert!(feed(&mut g, &mut p, 3, T0 + 60_000), "there is room again");
    }

    #[test]
    fn past_the_rate_the_whole_set_goes_out_less_often() {
        let sent = |per_s: u32, tracks: usize| {
            let mut r = TrackRate::new(per_s);
            let n = (0..60i64).filter(|s| {
                let open = r.open(T0 + s * 1000);
                if open {
                    r.sent(T0 + s * 1000, tracks);
                }
                open
            });
            (n.count(), r.held)
        };
        assert_eq!(sent(1000, 1000), (60, 0), "at the ceiling every tick publishes");
        assert_eq!(sent(1000, 3000), (20, 40), "three times over it, every third tick");
        let mut r = TrackRate::new(10);
        r.sent(T0, 1000);
        assert!(!r.open(T0 + 1000));
        assert!(r.open(T0 - 1000), "the clock went back");
    }
}
