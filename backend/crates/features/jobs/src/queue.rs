use std::collections::BTreeSet;

pub const GIB_PER_SLOT: u64 = 12;
pub const MAX_DEFAULT_SLOTS: u32 = 3;
const BYTES_PER_GIB: u64 = 1024 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedJob {
    pub id: String,
    pub seq: u64,
    pub locks: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Held {
    pub slots_used: u32,
    pub locks: BTreeSet<String>,
}

pub fn default_slots_for_memory(total_bytes: u64) -> u32 {
    let per_slot = GIB_PER_SLOT * BYTES_PER_GIB;
    let derived = total_bytes / per_slot;
    u32::try_from(derived)
        .unwrap_or(MAX_DEFAULT_SLOTS)
        .clamp(1, MAX_DEFAULT_SLOTS)
}

pub fn admit(jobs: &[QueuedJob], slots: u32, held: &Held) -> Vec<String> {
    if slots == 0 || held.slots_used >= slots {
        return Vec::new();
    }
    let mut order: Vec<&QueuedJob> = jobs.iter().collect();
    order.sort_by(|a, b| a.seq.cmp(&b.seq).then_with(|| a.id.cmp(&b.id)));
    let mut used = held.slots_used;
    let mut blocked_locks = held.locks.clone();
    let mut admitted = Vec::new();
    for job in order {
        if used >= slots {
            break;
        }
        let conflict = job.locks.iter().any(|lock| blocked_locks.contains(lock));
        if conflict {
            for lock in &job.locks {
                blocked_locks.insert(lock.clone());
            }
            continue;
        }
        for lock in &job.locks {
            blocked_locks.insert(lock.clone());
        }
        used += 1;
        admitted.push(job.id.clone());
    }
    admitted
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(id: &str, seq: u64, locks: &[&str]) -> QueuedJob {
        QueuedJob {
            id: id.to_owned(),
            seq,
            locks: locks.iter().map(|lock| (*lock).to_owned()).collect(),
        }
    }

    fn held(slots_used: u32, locks: &[&str]) -> Held {
        Held {
            slots_used,
            locks: locks.iter().map(|lock| (*lock).to_owned()).collect(),
        }
    }

    #[test]
    fn admits_oldest_seq_first_up_to_slot_limit() {
        let jobs = [job("c", 3, &[]), job("a", 1, &[]), job("b", 2, &[])];
        assert_eq!(admit(&jobs, 2, &held(0, &[])), vec!["a", "b"]);
        assert_eq!(admit(&jobs, 2, &held(1, &[])), vec!["a"]);
        assert_eq!(admit(&jobs, 2, &held(2, &[])), Vec::<String>::new());
    }

    #[test]
    fn zero_slots_pauses_all_admission() {
        let jobs = [job("a", 1, &[])];
        assert_eq!(admit(&jobs, 0, &held(0, &[])), Vec::<String>::new());
    }

    #[test]
    fn two_lock_job_does_not_starve_under_alternating_one_lock_jobs() {
        let jobs = [
            job("two", 1, &["alpha", "beta"]),
            job("beta-only", 2, &["beta"]),
            job("unrelated", 3, &["gamma"]),
        ];
        assert_eq!(admit(&jobs, 2, &held(1, &["alpha"])), vec!["unrelated"]);
        assert_eq!(admit(&jobs, 2, &held(1, &["gamma"])), vec!["two"]);
    }

    #[test]
    fn later_same_lock_job_is_blocked_behind_admitted_earlier_job() {
        let jobs = [
            job("first", 1, &["gate"]),
            job("second", 2, &["gate"]),
            job("third", 3, &[]),
        ];
        assert_eq!(admit(&jobs, 2, &held(0, &[])), vec!["first", "third"]);
    }

    #[test]
    fn default_slots_scales_by_12_gib_clamped_1_to_3() {
        let gib = 1024 * 1024 * 1024;
        assert_eq!(default_slots_for_memory(8 * gib), 1);
        assert_eq!(default_slots_for_memory(16 * gib), 1);
        assert_eq!(default_slots_for_memory(24 * gib), 2);
        assert_eq!(default_slots_for_memory(36 * gib), 3);
        assert_eq!(default_slots_for_memory(64 * gib), 3);
    }
}
