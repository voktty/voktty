use super::tests::request;
use super::*;
use std::sync::{Barrier, Mutex};

const CONSENT_TTL: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, PartialEq)]
struct Budget {
    credits: u64,
    turns: u32,
}

#[derive(Clone, Copy, PartialEq)]
struct Bounds {
    credits: Option<u64>,
    turns: Option<u32>,
    duration: Option<Duration>,
    tools: Option<&'static [&'static str]>,
}

impl Budget {
    fn charge(self, bounds: Bounds, remaining: Duration, allowed: &[&str]) -> Option<Self> {
        let duration = bounds.duration?;
        let turns = bounds.turns?;
        if turns == 0
            || duration.is_zero()
            || duration > remaining
            || bounds.tools?.iter().any(|tool| !allowed.contains(tool))
        {
            return None;
        }
        Some(Self {
            credits: self.credits.checked_sub(bounds.credits?)?,
            turns: self.turns.checked_sub(turns)?,
        })
    }
}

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
    bounds: Bounds,
    reservation: Option<(&'static str, u64)>,
}

struct Project {
    registry: Registry,
    review: String,
    pending: HashMap<String, Consent>,
    running: Option<String>,
    budget: Option<Budget>,
    adapter: Bounds,
    allowed: &'static [&'static str],
    deadline: Instant,
    reservations: HashMap<&'static str, (&'static str, u64)>,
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
            budget: Some(Budget {
                credits: 10,
                turns: 2,
            }),
            adapter: Bounds {
                credits: Some(5),
                turns: Some(1),
                duration: Some(Duration::from_secs(5)),
                tools: Some(&["read"]),
            },
            allowed: &["read"],
            deadline: now + CONSENT_TTL,
            reservations: HashMap::from([("editor", ("editor", 1)), ("reader", ("reader", 1))]),
        }
    }

    fn consent(&mut self, assignment: Assignment, now: Instant) -> String {
        let id = generate_token().unwrap();
        self.pending.insert(
            id.clone(),
            Consent {
                bounds: self.adapter,
                reservation: self.reservations.get(assignment.task).copied(),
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
            || grant.bounds != self.adapter
            || !grant.reservation.is_some_and(|(owner, revision)| {
                owner == assignment.worker
                    && self.reservations.get(assignment.task) == Some(&(owner, revision))
            })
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
        let Some(remaining) = self.budget.and_then(|budget| {
            budget.charge(
                self.adapter,
                self.deadline.checked_duration_since(now)?,
                self.allowed,
            )
        }) else {
            return false;
        };
        self.budget = Some(remaining);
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
fn each_admission_charges_the_shared_budget_once_even_after_completion() {
    let now = Instant::now();
    for (credits, turns) in [(5, 2), (10, 1), (10, 2)] {
        let mut project = Project::new(now);
        project.budget = Some(Budget { credits, turns });
        let first = assignment("editor");
        let second = assignment("reader");
        let active = project.consent(first.clone(), now);
        let waiting = project.consent(second.clone(), now);
        assert!(project.admit(&active, &first, now));
        assert!(!project.admit(&waiting, &second, now));
        project.finish(&active);
        project.finish(&active);
        let after_first = Budget {
            credits: credits - 5,
            turns: turns - 1,
        };
        assert_eq!(project.budget, Some(after_first));
        let enough = credits == 10 && turns == 2;
        let last_start = project.deadline - project.adapter.duration.unwrap();
        assert_eq!(project.admit(&waiting, &second, last_start), enough);
        let expected = if enough {
            Budget {
                credits: 0,
                turns: 0,
            }
        } else {
            after_first
        };
        assert_eq!(project.budget, Some(expected));
    }
}

#[test]
fn unknown_bounds_or_missing_evidence_never_consume_consent_or_budget() {
    let now = Instant::now();
    let job = assignment("editor");
    let cases: &[fn(&mut Project)] = &[
        |p| p.budget = None,
        |p| p.adapter.credits = None,
        |p| p.adapter.turns = None,
        |p| p.adapter.duration = None,
        |p| p.adapter.tools = None,
        |p| p.adapter.turns = Some(0),
        |p| p.adapter.duration = Some(Duration::ZERO),
        |p| p.adapter.tools = Some(&["read", "write"]),
        |p| p.reservations.clear(),
    ];
    for change in cases {
        let mut project = Project::new(now);
        change(&mut project);
        let id = project.consent(job.clone(), now);
        let before = project.budget;
        assert!(!project.admit(&id, &job, now));
        assert_eq!(project.budget, before);
        assert!(project.pending.contains_key(&id));
        assert!(project.running.is_none());
    }
}

#[test]
fn waiting_work_rechecks_adapter_policy_time_and_reservation_generation() {
    let now = Instant::now();
    let cases: &[fn(&mut Project)] = &[
        |p| p.adapter.credits = Some(4),
        |p| p.allowed = &[],
        |p| p.reservations.clear(),
        |p| *p.reservations.get_mut("reader").unwrap() = ("other", 1),
        |p| *p.reservations.get_mut("reader").unwrap() = ("reader", 2),
        |p| p.deadline -= Duration::from_secs(1),
    ];
    for change in cases {
        let mut project = Project::new(now);
        let first = assignment("editor");
        let next = assignment("reader");
        let active = project.consent(first.clone(), now);
        let waiting = project.consent(next.clone(), now);
        assert!(project.admit(&active, &first, now));
        let before = project.budget;
        change(&mut project);
        project.finish(&active);
        assert!(!project.admit(&waiting, &next, now + Duration::from_secs(25)));
        assert_eq!(project.budget, before);
        assert!(project.running.is_none());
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
