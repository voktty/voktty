use super::tests::request;
use super::*;
use std::sync::{Barrier, Mutex};

const CONSENT_TTL: Duration = Duration::from_secs(30);

#[derive(Clone, PartialEq)]
struct Assignment {
    worker: &'static str,
    model: &'static str,
    task: &'static str,
}

struct Consent {
    assignment: Assignment,
    issued: Instant,
    review: String,
}

struct Project {
    registry: Registry,
    review: String,
    pending: HashMap<String, Consent>,
    running: Option<String>,
}

fn assignment(worker: &'static str) -> Assignment {
    Assignment {
        worker,
        model: "simulated",
        task: worker,
    }
}

impl Project {
    fn new(now: Instant) -> Self {
        let mut registry = Registry::default();
        let input = request(Action::Accept);
        assert!(registry.register_agent(
            input.session_id.clone(),
            input.agent_token.clone(),
            Some(input.project.clone()),
            Some("lead".into()),
        ));
        let review = registry.review_split(input, now).unwrap();
        Self {
            registry,
            review,
            pending: HashMap::new(),
            running: None,
        }
    }

    fn consent(&mut self, assignment: Assignment, now: Instant) -> String {
        let id = generate_token().unwrap();
        self.pending.insert(
            id.clone(),
            Consent {
                assignment,
                issued: now,
                review: self.review.clone(),
            },
        );
        id
    }

    fn admit(&mut self, id: &str, assignment: &Assignment, now: Instant) -> bool {
        let Some(grant) = self.pending.get(id) else {
            return false;
        };
        if self.running.is_some()
            || grant.assignment != *assignment
            || !now
                .checked_duration_since(grant.issued)
                .is_some_and(|age| age < CONSENT_TTL)
            || self
                .registry
                .review_split(request(Action::Inspect(grant.review.clone())), now)
                .is_none()
        {
            return false;
        }
        self.pending.remove(id);
        self.running = Some(id.into());
        true
    }

    fn finish(&mut self, id: &str) {
        if self.running.as_deref() == Some(id) {
            self.running = None;
        }
    }
}

#[test]
fn two_consents_compete_for_one_slot_and_completion_cannot_be_replayed() {
    let now = Instant::now();
    let mut project = Project::new(now);
    let jobs = [assignment("editor"), assignment("reader")];
    let ids = jobs.each_ref().map(|job| project.consent(job.clone(), now));
    let shared = Mutex::new(project);
    let barrier = Barrier::new(2);
    let results = std::thread::scope(|scope| {
        let threads = [0, 1].map(|i| {
            let (shared, barrier, ids, jobs) = (&shared, &barrier, &ids, &jobs);
            scope.spawn(move || {
                barrier.wait();
                shared.lock().unwrap().admit(&ids[i], &jobs[i], now)
            })
        });
        threads.map(|thread| thread.join().unwrap())
    });
    assert_ne!(results[0], results[1]);
    let winner = usize::from(results[1]);
    let other = 1 - winner;
    let mut project = shared.into_inner().unwrap();
    project.finish(&ids[winner]);
    assert!(!project.admit(&ids[winner], &jobs[winner], now));
    assert!(project.admit(&ids[other], &jobs[other], now));
    project.finish(&ids[winner]);
    assert_eq!(project.running.as_ref(), Some(&ids[other]));
}

#[test]
fn review_alone_changed_scope_and_expired_consent_never_take_a_slot() {
    let now = Instant::now();
    let mut project = Project::new(now);
    let job = assignment("editor");
    let review = project.review.clone();
    assert!(!project.admit(&review, &job, now));
    let id = project.consent(job.clone(), now);
    for changed in [
        Assignment {
            worker: "other",
            ..job.clone()
        },
        Assignment {
            task: "other",
            ..job.clone()
        },
        Assignment {
            model: "other",
            ..job.clone()
        },
    ] {
        assert!(!project.admit(&id, &changed, now));
    }
    assert!(!project.admit(&id, &job, now + CONSENT_TTL));
    assert!(project.running.is_none());
}

#[test]
fn revocation_while_busy_preserves_the_first_delivery_and_blocks_the_next() {
    let now = Instant::now();
    for revoke in ["consent", "review", "session"] {
        let mut project = Project::new(now);
        let first = assignment("editor");
        let next = assignment("reader");
        let active = project.consent(first.clone(), now);
        let waiting = project.consent(next.clone(), now);
        assert!(project.admit(&active, &first, now));
        assert!(!project.admit(&waiting, &next, now));
        match revoke {
            "consent" => {
                project.pending.remove(&waiting).unwrap();
            }
            "review" => {
                project
                    .registry
                    .review_split(request(Action::Revoke(project.review.clone())), now)
                    .unwrap();
            }
            _ => project.registry.revoke("lead"),
        }
        assert_eq!(project.running.as_ref(), Some(&active));
        project.finish(&active);
        assert!(!project.admit(&waiting, &next, now));
        assert!(!project.admit(&active, &first, now));
    }
}
