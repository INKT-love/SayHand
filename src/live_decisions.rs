//! Match Live decisions to the words they covered, without waiting for earlier decisions.
use std::collections::VecDeque;

const KEPT: usize = 128;

#[derive(Default)]
pub(super) struct Order {
    transcripts: VecDeque<Transcript>,
    sequence: u64,
    applied: u64,
    identified: bool,
    current_version: Option<u64>,
    consumed_version: u64,
    cut_epoch: u64,
    snapshot_end: Option<(u64, usize)>,
}

struct Transcript {
    event: String,
    sequence: u64,
    task: u64,
    end: Option<usize>,
    version: Option<u64>,
}

impl Order {
    pub(super) fn contains(&self, event: &str) -> bool {
        self.transcripts.iter().any(|t| t.event == event)
    }

    pub(super) fn heard(&mut self, event: Option<String>, task: u64, end: Option<usize>) {
        let Some(event) = event.filter(|s| !s.is_empty()) else { return };
        self.identified = true;
        if event.len() > 256 { return }
        self.sequence += 1;
        self.transcripts.push_back(Transcript { event, sequence: self.sequence, task, end, version:None });
        if self.transcripts.len() > KEPT { self.transcripts.pop_front(); }
    }

    /// Equal snapshots acquire source aliases, not a second authorization to run the same words.
    pub(super) fn versioned(&mut self, event: Option<String>, task: u64, end: Option<usize>, version: u64) {
        self.current_version = Some(version);
        if let Some(end) = end { self.snapshot_end = Some((task,end)); }
        let Some(id) = event.as_deref().filter(|id| !id.is_empty()) else { return };
        let sequence = self.transcripts.iter().find(|t| t.version == Some(version)).map(|t| t.sequence);
        if !self.contains(id) { self.heard(event.clone(),task,end); }
        if let Some(t) = self.transcripts.iter_mut().find(|t| t.event == id) {
            t.version = Some(version);
            if let Some(sequence) = sequence { t.sequence = sequence; }
            t.end = if version <= self.consumed_version { None } else { end };
        }
    }

    pub(super) fn same_version(&self, a: Option<&str>, b: Option<&str>, task: u64) -> bool {
        let Some(a) = a.and_then(|id| self.transcripts.iter().find(|t| t.event == id && t.task == task)) else { return false };
        let Some(b) = b.and_then(|id| self.transcripts.iter().find(|t| t.event == id && t.task == task)) else { return false };
        a.version.is_some() && a.version == b.version && a.sequence == b.sequence
    }

    pub(super) fn consume_version(&mut self, version: u64) {
        self.consumed_version = self.consumed_version.max(version);
        for t in &self.transcripts {
            if t.version.is_some_and(|v| v <= version) { self.applied = self.applied.max(t.sequence); }
        }
    }

    pub(super) fn cut_epoch(&self) -> u64 { self.cut_epoch }

    pub(super) fn version_of(&self, source: Option<&str>) -> Option<u64> {
        match source {
            Some(id) => self.transcripts.iter().find(|t| t.event == id)?.version,
            None if !self.identified => self.current_version,
            _ => None,
        }
    }

    /// Missing IDs keep the old behavior only for a session that has never supplied transcript IDs.
    pub(super) fn covered(&self, source: Option<&str>, task: u64, current: usize) -> Option<usize> {
        match source {
            Some(id) => self.transcripts.iter()
                .find(|t| t.event == id && t.task == task && t.sequence > self.applied)
                .and_then(|t| t.end).filter(|end| *end <= current),
            None => (!self.identified && self.current_version.is_none_or(|v| v > self.consumed_version)).then_some(current),
        }
    }

    /// Keep discarded IDs as tombstones: neither a late decision nor a replay may rebind them.
    pub(super) fn forgot(&mut self, task: u64, end: usize) {
        if self.snapshot_end.is_some_and(|(id,at)| id == task && at > end)
            || self.transcripts.iter().any(|t| t.task == task && t.end.is_some_and(|at| at > end))
        {
            self.cut_epoch += 1;
            if let Some((_,at)) = &mut self.snapshot_end { *at = (*at).min(end); }
        }
        for t in self.transcripts.iter_mut().filter(|t| t.task == task) {
            if t.end.is_some_and(|at| at > end) { t.end = None; t.version = None; }
        }
    }

    pub(super) fn applied(&mut self, source: Option<&str>) {
        if let Some(t) = source.and_then(|id| self.transcripts.iter().find(|t| t.event == id)) {
            self.applied = self.applied.max(t.sequence);
            if let Some(version) = t.version { self.consumed_version = self.consumed_version.max(version); }
        } else if source.is_none() && !self.identified && let Some(version) = self.current_version {
            self.consume_version(version);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_newer_answer_supersedes_old_and_duplicate_answers() {
        let mut order = Order::default();
        order.heard(Some("a".into()), 1, Some(12));
        order.heard(Some("b".into()), 1, Some(30));
        assert_eq!(order.covered(Some("b"), 1, 30), Some(30));
        order.applied(Some("b"));
        assert_eq!(order.covered(Some("a"), 1, 30), None);
        assert_eq!(order.covered(Some("b"), 1, 30), None);
    }

    #[test]
    fn merged_decisions_skip_missing_older_ones_and_only_cover_their_source() {
        let mut order = Order::default();
        for (id, end) in [("a", 12), ("b", 30), ("c", 50)] { order.heard(Some(id.into()), 1, Some(end)); }
        assert_eq!(order.covered(Some("a"), 1, 50), Some(12));
        order.applied(Some("a"));
        assert_eq!(order.covered(Some("c"), 1, 50), Some(50));
        order.applied(Some("c"));
        assert_eq!(order.covered(Some("b"), 1, 50), None);
    }

    #[test]
    fn unknown_missing_and_previous_task_sources_cannot_judge_current_words() {
        let mut order = Order::default();
        assert_eq!(order.covered(None, 1, 10), Some(10));
        order.heard(Some("a".into()), 1, Some(12));
        assert_eq!(order.covered(None, 1, 12), None);
        assert_eq!(order.covered(Some("unknown"), 1, 12), None);
        assert_eq!(order.covered(Some("a"), 2, 12), None);
        assert_eq!(Order::default().covered(Some("a"), 1, 12), None, "a new session forgets old IDs");
    }

    #[test]
    fn transcript_history_is_bounded_and_expired_sources_are_not_rebound() {
        let mut order = Order::default();
        for i in 0..KEPT + 20 { order.heard(Some(i.to_string()), 1, Some(i + 1)); }
        assert_eq!(order.transcripts.len(), KEPT);
        assert_eq!(order.covered(Some("0"), 1, 200), None);
        assert!(order.covered(Some(&(KEPT + 19).to_string()), 1, 200).is_some());
    }

    #[test]
    fn snapshot_aliases_share_one_authorization_even_after_history_churn() {
        let mut order = Order::default();
        order.versioned(Some("delta".into()),1,Some(12),1);
        order.versioned(Some("snapshot".into()),1,Some(12),1);
        assert!(order.same_version(Some("delta"),Some("snapshot"),1));
        assert_eq!(order.covered(Some("snapshot"),1,12),Some(12));
        order.applied(Some("snapshot"));
        for i in 0..KEPT+20 { order.versioned(Some(format!("alias-{i}")),1,Some(12),1); }
        assert_eq!(order.covered(Some(&format!("alias-{}",KEPT+19)),1,12),None);
        assert!(order.transcripts.len() <= KEPT);
        order.versioned(Some("new".into()),1,Some(18),2);
        assert_eq!(order.covered(Some("new"),1,18),Some(18));
    }

    #[test]
    fn discarded_versions_and_task_switches_cannot_be_rebound_by_aliases() {
        let mut order = Order::default();
        order.versioned(Some("old".into()),1,Some(12),1);
        order.forgot(1,0);
        assert_eq!(order.covered(Some("old"),1,12),None);
        order.consume_version(1);
        order.versioned(Some("late-alias".into()),2,Some(12),1);
        assert_eq!(order.covered(Some("late-alias"),2,12),None);
        order.versioned(Some("fresh".into()),2,Some(18),2);
        assert_eq!(order.covered(Some("fresh"),2,18),Some(18));
    }
}
