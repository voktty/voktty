use super::limits::{Bounds, Budget};
use super::tests::request;
use super::*;
use crate::modules::harness::host::LocalChildFixture;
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
    bounds: Bounds<'static>,
    reservation: Option<(&'static str, u64)>,
}

struct Run {
    id: String,
    grant: Consent,
    started: Instant,
    remaining: Budget,
    stopping: bool,
    child: Option<LocalChildFixture>,
}

enum Event {
    Tick,
    Turn { credits: u64, tool: &'static str },
    Partial(&'static str),
}

struct Project {
    registry: Registry,
    review: String,
    pending: HashMap<String, Consent>,
    running: Option<Run>,
    partial: HashMap<String, &'static str>,
    budget: Option<Budget>,
    adapter: Bounds<'static>,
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
            partial: HashMap::new(),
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
        let Some((remaining, reserved)) = self.budget.and_then(|budget| {
            budget.reserve(
                self.adapter,
                self.deadline.checked_duration_since(now)?,
                self.allowed,
            )
        }) else {
            return false;
        };
        self.budget = Some(remaining);
        self.running = Some(Run {
            id: id.into(),
            grant: self.pending.remove(id).unwrap(),
            started: now,
            remaining: reserved,
            stopping: false,
            child: None,
        });
        true
    }

    fn stop(&mut self, id: &str) {
        self.pending.remove(id);
        if let Some(run) = self.running.as_mut().filter(|run| run.id == id) {
            run.stopping = true;
        }
    }

    fn event(&mut self, id: &str, now: Instant, event: Event) -> bool {
        let Some(run) = self.running.as_mut().filter(|run| run.id == id) else {
            return false;
        };
        let grant = &run.grant;
        if run.stopping
            || now >= self.deadline
            || !now
                .checked_duration_since(run.started)
                .is_some_and(|age| age < grant.bounds.duration.unwrap())
            || self.adapter != grant.bounds
            || grant
                .bounds
                .tools
                .unwrap()
                .iter()
                .any(|tool| !self.allowed.contains(tool))
            || self.reservations.get(grant.assignment.task) != grant.reservation.as_ref()
            || self
                .registry
                .review_split(request(Action::Inspect(grant.review.clone())), now)
                .is_none()
        {
            run.stopping = true;
            return false;
        }
        match event {
            Event::Tick => {}
            Event::Turn { credits, tool } => {
                let Some(next) = run.remaining.turn(credits, tool, grant.bounds) else {
                    run.stopping = true;
                    return false;
                };
                run.remaining = next;
            }
            Event::Partial(result) => {
                if Some(run.remaining.turns) == grant.bounds.turns {
                    return false;
                }
                self.partial.insert(id.into(), result);
            }
        }
        true
    }

    fn confirm_exit(&mut self, id: &str) {
        if self.running.as_ref().is_some_and(|run| {
            run.id == id && run.child.as_ref().is_none_or(LocalChildFixture::retired)
        }) {
            self.running = None;
        }
    }
}

#[test]
fn local_slot_requires_the_original_wait_even_after_another_child_exits() {
    let now = Instant::now();
    let mut project = Project::new(now);
    let first = assignment("editor");
    let next = assignment("reader");
    let active = project.consent(first.clone(), now);
    let waiting = project.consent(next.clone(), now);
    assert!(project.admit(&active, &first, now));
    project.running.as_mut().unwrap().child = Some(LocalChildFixture::start());
    project.stop(&active);
    let mut other = LocalChildFixture::start();
    other.close_input_and_wait();
    assert!(other.reaped());
    project.confirm_exit(&active);
    assert!(!project.admit(&waiting, &next, now));
    let child = project.running.as_mut().unwrap().child.as_mut().unwrap();
    assert!(!child.reaped());
    child.close_input_and_wait();
    project.confirm_exit(&active);
    #[cfg(any(unix, windows))]
    assert!(project.admit(&waiting, &next, now));
    #[cfg(not(any(unix, windows)))]
    assert!(!project.admit(&waiting, &next, now));
}

#[cfg(any(unix, windows))]
#[test]
fn reaped_leader_does_not_release_the_slot_while_its_group_survives() {
    let now = Instant::now();
    let mut project = Project::new(now);
    let first = assignment("editor");
    let next = assignment("reader");
    let active = project.consent(first.clone(), now);
    let waiting = project.consent(next.clone(), now);
    assert!(project.admit(&active, &first, now));
    let child = LocalChildFixture::with_descendant();
    child.wait_for_leader();
    assert!(child.reaped());
    assert!(!child.retired());
    project.running.as_mut().unwrap().child = Some(child);
    project.stop(&active);
    project.confirm_exit(&active);
    assert!(!project.admit(&waiting, &next, now));
    let child = project.running.as_mut().unwrap().child.as_mut().unwrap();
    child.release_descendant();
    assert!(child.retired());
    project.confirm_exit(&active);
    assert!(project.admit(&waiting, &next, now));
}

#[test]
fn stop_waits_for_matching_exit_and_preserves_partial_work_across_reuse() {
    let now = Instant::now();
    let mut project = Project::new(now);
    let first = assignment("editor");
    let next = assignment("reader");
    let active = project.consent(first.clone(), now);
    let waiting = project.consent(next.clone(), now);
    assert!(project.admit(&active, &first, now));
    assert!(!project.event(&active, now, Event::Partial("premature")));
    assert!(project.event(&active, now, turn(5, "read")));
    assert!(project.event(&active, now, Event::Partial("draft")));
    let balance = project.budget;
    project.stop(&active);
    project.stop(&active);
    project.confirm_exit(&waiting);
    assert!(!project.event(&active, now, Event::Partial("late")));
    assert!(!project.admit(&waiting, &next, now));
    assert_eq!(project.budget, balance);
    project.confirm_exit(&active);
    assert!(project.admit(&waiting, &next, now));
    project.stop(&active);
    project.confirm_exit(&active);
    assert!(!project.event(&active, now, Event::Partial("stale")));
    assert!(project.event(&waiting, now, turn(5, "read")));
    assert!(project.event(&waiting, now, Event::Partial("second")));
    assert_eq!(project.partial[&active], "draft");
    assert_eq!(project.partial[&waiting], "second");
}

fn turn(credits: u64, tool: &'static str) -> Event {
    Event::Turn { credits, tool }
}

#[test]
fn exceeding_either_run_limit_or_requesting_an_unapproved_tool_stops_work() {
    let now = Instant::now();
    for (turns, denied) in [
        (2, turn(3, "read")),
        (1, turn(1, "read")),
        (2, turn(1, "write")),
    ] {
        let mut project = Project::new(now);
        project.adapter.turns = Some(turns);
        project.allowed = &["read", "write"];
        let job = assignment("editor");
        let id = project.consent(job.clone(), now);
        assert!(project.admit(&id, &job, now));
        assert!(project.event(&id, now, turn(3, "read")));
        let before = project.running.as_ref().unwrap().remaining;
        assert!(!project.event(&id, now, denied));
        assert!(!project.event(&id, now, Event::Tick));
        let run = project.running.as_ref().unwrap();
        assert!(run.stopping);
        assert_eq!(run.remaining, before);
    }
}

#[test]
fn idle_runs_stop_at_the_deadline_or_when_authority_changes() {
    let now = Instant::now();
    let cases: &[fn(&mut Project)] = &[
        |p| p.registry.revoke("lead"),
        |p| p.allowed = &[],
        |p| p.adapter.credits = None,
        |p| p.reservations.clear(),
        |p| p.deadline -= Duration::from_secs(26),
    ];
    for change in cases.iter().map(Some).chain([None]) {
        let mut project = Project::new(now);
        let job = assignment("editor");
        let id = project.consent(job.clone(), now);
        assert!(project.admit(&id, &job, now));
        let before = now + Duration::from_secs(4);
        assert!(project.event(&id, before, Event::Tick));
        let check = if let Some(change) = change {
            change(&mut project);
            before
        } else {
            now + Duration::from_secs(5)
        };
        assert!(!project.event(&id, check, Event::Tick));
        assert!(!project.event(&id, check, turn(1, "read")));
        assert!(project.running.as_ref().unwrap().stopping);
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
        project.confirm_exit(&active);
        project.confirm_exit(&active);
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
        project.confirm_exit(&active);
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
    project.confirm_exit(&ids[winner]);
    assert!(!project.admit(&ids[winner], &jobs[winner], now));
    assert!(project.admit(&ids[other], &jobs[other], now));
    project.confirm_exit(&ids[winner]);
    assert_eq!(project.running.as_ref().unwrap().id, ids[other]);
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
                project.stop(&waiting);
            }
            "review" => {
                project
                    .registry
                    .review_split(request(Action::Revoke(project.review.clone())), now)
                    .unwrap();
            }
            _ => project.registry.revoke("lead"),
        }
        assert_eq!(project.running.as_ref().unwrap().id, active);
        project.confirm_exit(&active);
        assert!(!project.admit(&waiting, &next, now));
        assert!(!project.admit(&active, &first, now));
    }
}
