//! Counters for `/metrics`, in Prometheus's text format. No labels with
//! user data: event types are from a fixed list.

use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering};

use parking_lot::Mutex;
use std::collections::BTreeMap;

/// The relay's counters.
#[derive(Default)]
pub struct Metrics {
    webhooks_accepted: AtomicU64,
    webhooks_rejected: AtomicU64,
    bad_signatures: AtomicU64,
    duplicates: AtomicU64,
    routed: AtomicU64,
    dropped: AtomicU64,
    connections: AtomicU64,
    watches: AtomicU64,
    connects: AtomicU64,
    auth_failures: AtomicU64,
    sign_ins: AtomicU64,
    denied_watches: AtomicU64,
    rate_limited: AtomicU64,
    events: Mutex<BTreeMap<&'static str, u64>>,
}

/// Event types counted by name; anything else counts as `other`.
const KNOWN_EVENTS: &[&str] = &[
    "push",
    "create",
    "delete",
    "pull_request",
    "pull_request_review",
    "pull_request_review_comment",
    "pull_request_review_thread",
    "issues",
    "issue_comment",
    "workflow_run",
    "workflow_job",
    "check_run",
    "check_suite",
    "status",
    "repository",
    "member",
    "team_add",
    "installation",
    "installation_repositories",
    "github_app_authorization",
    "ping",
];

macro_rules! counter {
    ($name:ident, $field:ident) => {
        /// Counts one.
        pub fn $name(&self) {
            self.$field.fetch_add(1, Ordering::Relaxed);
        }
    };
}

impl Metrics {
    counter!(accepted, webhooks_accepted);
    counter!(rejected, webhooks_rejected);
    counter!(bad_signature, bad_signatures);
    counter!(duplicate, duplicates);
    counter!(dropped, dropped);
    counter!(connected, connects);
    counter!(auth_failed, auth_failures);
    counter!(signed_in, sign_ins);
    counter!(denied_watch, denied_watches);
    counter!(limited, rate_limited);

    /// Counts `count` messages routed.
    pub fn routed(&self, count: usize) {
        self.routed
            .fetch_add(u64::try_from(count).unwrap_or(u64::MAX), Ordering::Relaxed);
    }

    /// The live connection count.
    pub fn set_connections(&self, count: usize) {
        self.connections
            .store(u64::try_from(count).unwrap_or(u64::MAX), Ordering::Relaxed);
    }

    /// The live watch count.
    pub fn set_watches(&self, count: usize) {
        self.watches
            .store(u64::try_from(count).unwrap_or(u64::MAX), Ordering::Relaxed);
    }

    /// Counts one webhook of type `event`.
    pub fn event(&self, event: &str) {
        let name = KNOWN_EVENTS
            .iter()
            .find(|known| **known == event)
            .copied()
            .unwrap_or("other");
        *self.events.lock().entry(name).or_default() += 1;
    }

    /// Everything, as Prometheus text.
    pub fn render(&self) -> String {
        let mut out = String::new();
        let mut line = |name: &str, kind: &str, value: u64| {
            let _ = writeln!(
                out,
                "# TYPE openae_relay_{name} {kind}\nopenae_relay_{name} {value}"
            );
        };
        let get = |counter: &AtomicU64| counter.load(Ordering::Relaxed);
        line(
            "webhooks_accepted_total",
            "counter",
            get(&self.webhooks_accepted),
        );
        line(
            "webhooks_rejected_total",
            "counter",
            get(&self.webhooks_rejected),
        );
        line(
            "webhook_bad_signatures_total",
            "counter",
            get(&self.bad_signatures),
        );
        line("webhook_duplicates_total", "counter", get(&self.duplicates));
        line("messages_routed_total", "counter", get(&self.routed));
        line("messages_dropped_total", "counter", get(&self.dropped));
        line("connections", "gauge", get(&self.connections));
        line("watches", "gauge", get(&self.watches));
        line("connects_total", "counter", get(&self.connects));
        line("auth_failures_total", "counter", get(&self.auth_failures));
        line("sign_ins_total", "counter", get(&self.sign_ins));
        line("watches_denied_total", "counter", get(&self.denied_watches));
        line("rate_limited_total", "counter", get(&self.rate_limited));
        let _ = writeln!(out, "# TYPE openae_relay_webhook_events_total counter");
        for (event, count) in self.events.lock().iter() {
            let _ = writeln!(
                out,
                "openae_relay_webhook_events_total{{event=\"{event}\"}} {count}"
            );
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counters_render_as_prometheus_text_without_unknown_labels() {
        let metrics = Metrics::default();
        metrics.accepted();
        metrics.rejected();
        metrics.routed(3);
        metrics.set_connections(2);
        metrics.set_watches(5);
        metrics.event("push");
        metrics.event("push");
        metrics.event("not-a-real-event");

        let output = metrics.render();
        assert!(output.contains("openae_relay_webhooks_accepted_total 1"));
        assert!(output.contains("openae_relay_webhooks_rejected_total 1"));
        assert!(output.contains("openae_relay_messages_routed_total 3"));
        assert!(output.contains("openae_relay_connections 2"));
        assert!(output.contains("openae_relay_watches 5"));
        assert!(output.contains("openae_relay_webhook_events_total{event=\"push\"} 2"));
        assert!(output.contains("openae_relay_webhook_events_total{event=\"other\"} 1"));
        assert!(!output.contains("not-a-real-event"));
    }
}
