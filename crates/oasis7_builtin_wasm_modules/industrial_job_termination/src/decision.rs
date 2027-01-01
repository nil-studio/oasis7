//! Explicit termination after the host resolves the actor's current binding.
//! Pin the request, paid read point and transcript. Intern typed keys by exact
//! equality (including every root reference field), with no trimming. The job
//! lookup key comes from the root. Do not substitute an embedded job ID.
//! The host still applies the disposition, prepares the production blocker
//! and records its receipt in the original order as one private transaction.
use serde::{Deserialize, Serialize};

type Key = u64;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Root {
    reference: Key,
    owner: Key,
    binding: Key,
    first_sink: bool,
    allows_termination: bool,
    #[serde(deserialize_with = "Option::deserialize")]
    started: Option<u64>,
    factory: Key,
    recipe: Key,
    batches: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Job {
    #[serde(deserialize_with = "Option::deserialize")]
    reference: Option<Key>,
    requester: Key,
    factory: Key,
    recipe: Key,
    batches: u64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Read {
    Pending {
        job_id: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        job: Option<Job>,
    },
    Disposition {
        reference: Key,
        present: bool,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    world: Key,
    reference_world: Key,
    reference: Key,
    actor: Key,
    binding: Key,
    #[serde(deserialize_with = "Option::deserialize")]
    root: Option<Root>,
    reads: Vec<Read>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidPrefix,
    NotAuthorized,
    JobMissing,
    JobNotPending,
    AlreadyDisposed,
    ReadPending { job_id: u64 },
    ReadDisposition { reference: Key },
    PrepareTermination {
        job_id: u64,
        blocker_kind: &'static str,
        effect_role: &'static str,
    },
}

fn evaluate(input: &Input, reads: &mut std::slice::Iter<'_, Read>) -> Decision {
    use self::Decision::*;
    let Some(root) = &input.root else {
        return NotAuthorized;
    };
    if root.reference != input.reference
        || input.reference_world != input.world
        || root.owner != input.actor
        || root.binding != input.binding
        || !root.first_sink
        || !root.allows_termination
    {
        return NotAuthorized;
    }
    let Some(job_id) = root.started else {
        return JobMissing;
    };
    let job = match reads.next() {
        None => return ReadPending { job_id },
        Some(Read::Pending { job_id: key, job }) if *key == job_id => job,
        _ => return InvalidPrefix,
    };
    let Some(job) = job else {
        return JobNotPending;
    };
    if job.reference != Some(input.reference)
        || job.requester != input.actor
        || job.factory != root.factory
        || job.recipe != root.recipe
        || job.batches != root.batches
    {
        return JobNotPending;
    }
    match reads.next() {
        None => ReadDisposition { reference: input.reference },
        Some(Read::Disposition { reference, present }) if *reference == input.reference => {
            if *present {
                AlreadyDisposed
            } else {
                PrepareTermination {
                    job_id,
                    blocker_kind: "industrial_termination",
                    effect_role: "production_termination",
                }
            }
        }
        _ => InvalidPrefix,
    }
}

pub fn decide(input: Input) -> Decision {
    let mut reads = input.reads.iter();
    let result = evaluate(&input, &mut reads);
    if reads.next().is_some() {
        Decision::InvalidPrefix
    } else {
        result
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Input, Job, Read, Root, decide};

    fn request() -> Input {
        Input {
            world: 1,
            reference_world: 1,
            reference: 2,
            actor: 3,
            binding: 4,
            root: Some(Root {
                reference: 2,
                owner: 3,
                binding: 4,
                first_sink: true,
                allows_termination: true,
                started: Some(7),
                factory: 8,
                recipe: 9,
                batches: 10,
            }),
            reads: vec![],
        }
    }

    fn job() -> Job {
        Job { reference: Some(2), requester: 3, factory: 8, recipe: 9, batches: 10 }
    }

    #[test]
    fn authority_precedes_started_job() {
        for field in 0..6 {
            let mut input = request();
            let root = input.root.as_mut().unwrap();
            root.started = None;
            match field {
                0 => root.reference = 10,
                1 => input.world = 2,
                2 => root.owner = 0,
                3 => input.binding = 0,
                4 => root.first_sink = false,
                _ => root.allows_termination = false,
            }
            assert_eq!(decide(input), NotAuthorized);
        }
        let mut input = request();
        input.root.as_mut().unwrap().started = None;
        assert_eq!(decide(input), JobMissing);
    }

    #[test]
    fn completed_job_cannot_be_terminated() {
        let mut input = request();
        input.reads.push(Read::Pending { job_id: 7, job: None });
        assert_eq!(decide(input), JobNotPending);
    }

    #[test]
    fn invalid_job_never_requests_disposition() {
        for field in 0..5 {
            let mut input = request();
            let mut pending = job();
            match field {
                0 => pending.reference = None,
                1 => pending.requester = 0,
                2 => pending.factory = 0,
                3 => pending.recipe = 0,
                _ => pending.batches = 9,
            }
            input.reads.push(Read::Pending { job_id: 7, job: Some(pending) });
            assert_eq!(decide(input), JobNotPending);
        }
    }

    #[test]
    fn ordered_lookups_and_repeat_refusal() {
        assert_eq!(decide(request()), ReadPending { job_id: 7 });
        let valid = || {
            let mut input = request();
            input.reads.push(Read::Pending { job_id: 7, job: Some(job()) });
            input
        };
        assert_eq!(decide(valid()), ReadDisposition { reference: 2 });
        let mut input = valid();
        input.reads.push(Read::Disposition { reference: 2, present: true });
        assert_eq!(decide(input), AlreadyDisposed);
    }

    #[test]
    fn reject_foreign_or_surplus_reads() {
        let mut input = request();
        input.reads.push(Read::Pending { job_id: 8, job: Some(job()) });
        assert_eq!(decide(input), InvalidPrefix);
        let mut input = request();
        input.reads.push(Read::Pending { job_id: 7, job: None });
        input.reads.push(Read::Disposition { reference: 2, present: true });
        assert_eq!(decide(input), InvalidPrefix);
    }
}
