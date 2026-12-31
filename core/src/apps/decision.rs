//! Bounded diagnostics for the routes actually chosen for intercepted TCP and UDP traffic.

use super::owner::Proto;
use std::collections::HashMap;
use std::time::{Duration, Instant};
use uuid::Uuid;

const TARGET: &str = "ttcore::apps::routing";
const REPEAT: Duration = Duration::from_secs(15);
const RATE: u32 = 32;
const MAX_RECENT: usize = 512;

pub(super) fn enabled() -> bool {
    tracing::enabled!(target: TARGET, tracing::Level::INFO)
}

pub(super) fn id(value: Option<&str>) -> Option<Uuid> {
    value.and_then(|value| Uuid::parse_str(value).ok())
}

pub(super) fn basename(path: &str) -> String {
    path.rsplit(['\\', '/']).next().unwrap_or_default().chars().filter(|c| !c.is_control()).take(96).collect()
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(super) struct Source {
    pub proto: Proto,
    pub process: String,
    pub pid: Option<u32>,
    pub owner: &'static str,
    pub whole: bool,
    pub rule: Option<Uuid>,
    pub scope: &'static str,
    pub ignored_parent: Option<Uuid>,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(super) struct Outcome {
    decision: &'static str,
    transport: &'static str,
    reason: &'static str,
    link: Option<Uuid>,
}

impl Outcome {
    pub fn direct(reason: &'static str) -> Self {
        Self { decision: "direct", transport: "os_direct", reason, link: None }
    }

    pub fn link(reason: &'static str, id: &str, tunnel: bool) -> Self {
        Self { decision: "link", transport: if tunnel { "vpn" } else { "link_direct" }, reason, link: self::id(Some(id)) }
    }

    pub fn blocked(reason: &'static str) -> Self {
        Self { decision: "blocked", transport: "", reason, link: None }
    }

    pub fn failed(reason: &'static str, id: Option<&str>) -> Self {
        Self { decision: "failed", transport: "", reason, link: self::id(id) }
    }
}

#[derive(Default)]
pub(super) struct Log {
    window: Option<Instant>,
    count: u32,
    recent: HashMap<(Source, Outcome), Instant>,
}

impl Log {
    pub fn record(&mut self, source: &Source, outcome: &Outcome) {
        if !enabled() || !self.admit(source, outcome, Instant::now()) {
            return;
        }
        tracing::info!(
            target: TARGET,
            proto = ?source.proto,
            process = ?source.process,
            pid = ?source.pid,
            owner = source.owner,
            mode = if source.whole { "whole_pc" } else { "per_app" },
            rule_id = ?source.rule,
            rule_scope = source.scope,
            ignored_parent_rule_id = ?source.ignored_parent,
            decision = outcome.decision,
            reason = outcome.reason,
            transport = outcome.transport,
            link_id = ?outcome.link,
            "App routing decision"
        );
    }

    fn admit(&mut self, source: &Source, outcome: &Outcome, now: Instant) -> bool {
        if self.window.is_none_or(|window| now.duration_since(window) >= Duration::from_secs(1)) {
            self.window = Some(now);
            self.count = 0;
            self.recent.retain(|_, last| now.duration_since(*last) < REPEAT);
        }
        if self.count >= RATE || self.recent.len() >= MAX_RECENT {
            return false;
        }
        let key = (source.clone(), outcome.clone());
        if self.recent.contains_key(&key) {
            return false;
        }
        self.recent.insert(key, now);
        self.count += 1;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_excludes_full_paths_and_untrusted_ids() {
        assert_eq!(basename(r"C:\Users\P\Chrome\chrome.exe"), "chrome.exe");
        assert_eq!(basename("/opt/google/chrome"), "chrome");
        assert!(id(Some(r"C:\Users\P\secret.conf")).is_none());
        let generated = Uuid::new_v4();
        assert_eq!(id(Some(&generated.to_string())), Some(generated));
    }

    #[test]
    fn decisions_are_sampled_with_a_bounded_burst() {
        let mut log = Log::default();
        let now = Instant::now();
        let mut source = Source {
            proto: Proto::Tcp, process: "chrome.exe".into(), pid: Some(1), owner: "process",
            whole: false, rule: None, scope: "", ignored_parent: None,
        };
        let direct = Outcome::direct("no_matching_rule");
        assert!(log.admit(&source, &direct, now));
        assert!(!log.admit(&source, &direct, now + Duration::from_secs(1)));
        assert!(log.admit(&source, &direct, now + REPEAT));
        for pid in 2..=RATE {
            source.pid = Some(pid);
            assert!(log.admit(&source, &direct, now + REPEAT));
        }
        source.pid = Some(RATE + 1);
        assert!(!log.admit(&source, &direct, now + REPEAT));
        assert!(log.admit(&source, &direct, now + REPEAT + Duration::from_secs(1)));
    }
}
