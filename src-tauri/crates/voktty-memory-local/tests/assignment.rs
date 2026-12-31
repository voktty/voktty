#![cfg(any(target_os = "linux", target_os = "macos", windows))]
use serde_json::json;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Barrier,
};
use voktty_memory_local::{DiscoveryControl, MemoryReadAccess, MemoryWriteAccess};
use voktty_workspace_kit::assignment::AssignmentIdentity;

struct Access {
    root: PathBuf,
    replace: bool,
    after_staging: Option<fn(&Path, &Path)>,
}
impl MemoryReadAccess for Access {
    fn allows_metadata(&self, p: &Path) -> bool {
        p.starts_with(&self.root)
    }
    fn allows_read(&self, p: &Path) -> bool {
        self.allows_metadata(p)
    }
    fn allows_enumeration(&self, p: &Path) -> bool {
        self.allows_metadata(p)
    }
}
impl MemoryWriteAccess for Access {
    fn allows_replace(&self, p: &Path) -> bool {
        if let Some(action) = self.after_staging {
            let parent = p.parent().unwrap();
            if let Some(stage) = fs::read_dir(parent).unwrap().flatten().find(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".voktty-stage-")
            }) {
                action(p, &stage.path());
            }
        }
        self.replace && self.allows_create(p) && p.extension().is_some_and(|ext| ext == "lock")
    }
    fn allows_create(&self, p: &Path) -> bool {
        p.starts_with(self.root.join(".voktty").join("locks"))
    }
    fn allows_remove_staging(&self, p: &Path) -> bool {
        self.allows_create(p)
    }
}

#[test]
fn reviewed_transfer_preserves_slots_and_rejects_changed_or_replayed_evidence() {
    let (_dir, access) = workspace();
    let root = &access.root;
    let kit = root.join(".voktty").join("kit.json");
    let mut config: serde_json::Value = serde_json::from_slice(&fs::read(&kit).unwrap()).unwrap();
    config["policies"]["resources"] = json!([{"name":"build","slots":1}]);
    fs::write(kit, config.to_string()).unwrap();
    let input = json!({
        "role":"dev","limits":"src","deliverables":"patch","budget":"1h","verification":"unit",
        "reservation":{"agent":"dev","task":"T-42","owner":"first","paths":["src"],
            "resources":["build"],"updatedAt":"2026-11-01T13:20:00Z"}
    })
    .to_string();
    let control = DiscoveryControl::default();
    let prepare = |review| {
        control.prepare_assignment(
            root,
            &access,
            input.as_bytes(),
            AssignmentIdentity::Registered {
                agent: "dev",
                owner: "first",
            },
            review,
        )
    };
    let (review, preview) = prepare(None).unwrap();
    preview().unwrap();
    let (_, publish) = prepare(Some(&review)).unwrap();
    let (_, proof) = publish().unwrap();
    let locks = root.join(".voktty").join("locks");
    let entries = || {
        fs::read_dir(&locks)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect::<std::collections::BTreeSet<_>>()
    };
    let initial = entries();
    let path = initial
        .iter()
        .find(|p| p.extension().is_some_and(|ext| ext == "lock"))
        .unwrap();
    let original = fs::read_to_string(path).unwrap();
    let restricted = Access {
        root: root.clone(),
        replace: false,
        after_staging: None,
    };
    assert!(control
        .prepare_reservation_transfer(root, &restricted, "T-42", &proof, ("second", "dev-2"))
        .is_err());
    assert_eq!(entries(), initial);
    assert_eq!(fs::read_to_string(path).unwrap(), original);
    let transfer =
        || control.prepare_reservation_transfer(root, &access, "T-42", &proof, ("second", "dev-2"));
    drop(transfer().unwrap());
    assert_eq!(entries(), initial);
    assert_eq!(fs::read_to_string(path).unwrap(), original);
    let stale = transfer().unwrap();
    let changed = format!("{original}\n");
    fs::write(path, &changed).unwrap();
    assert!(stale().is_err());
    assert_eq!(fs::read_to_string(path).unwrap(), changed);
    assert_eq!(entries(), initial);
    fs::write(path, &original).unwrap();
    let racing = Access {
        root: root.clone(),
        replace: true,
        after_staging: Some(|target, _| {
            fs::rename(target, target.with_extension("saved")).unwrap();
            fs::write(target, "foreign reservation").unwrap();
        }),
    };
    let pending = control
        .prepare_reservation_transfer(root, &racing, "T-42", &proof, ("second", "dev-2"))
        .unwrap();
    assert!(pending().is_err());
    assert_eq!(fs::read_to_string(path).unwrap(), "foreign reservation");
    let saved = path.with_extension("saved");
    assert_eq!(fs::read_to_string(&saved).unwrap(), original);
    fs::remove_file(path).unwrap();
    fs::rename(saved, path).unwrap();
    assert_eq!(entries(), initial);
    #[cfg(unix)]
    {
        let tampered = Access {
            root: root.clone(),
            replace: true,
            after_staging: Some(|_, stage| {
                let mut bytes = fs::read(stage).unwrap();
                bytes[0] ^= 1;
                fs::write(stage, bytes).unwrap();
            }),
        };
        let pending = control
            .prepare_reservation_transfer(root, &tampered, "T-42", &proof, ("second", "dev-2"))
            .unwrap();
        assert!(pending().is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), original);
        assert_eq!(entries(), initial);
    }
    #[cfg(windows)]
    {
        let mut stream = path.as_os_str().to_owned();
        stream.push(":private");
        fs::write(&stream, "preserve").unwrap();
        let unsupported = transfer().unwrap();
        assert!(unsupported().is_err());
        assert_eq!(fs::read_to_string(&stream).unwrap(), "preserve");
        assert_eq!(fs::read_to_string(path).unwrap(), original);
        assert_eq!(entries(), initial);
        fs::remove_file(stream).unwrap();
    }
    let publish_transfer = transfer().unwrap();
    let next = publish_transfer().unwrap();
    assert_ne!(proof, next);
    assert!(transfer().is_err());
    let records = control.read_reservations(root, &access).unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].reservation.owner, "second");
    assert_eq!(records[0].reservation.agent, "dev-2");
    assert_eq!(records[0].reservation.paths, ["src"]);
    assert_eq!(records[0].resource_slots["build"], 1);
    assert_eq!(entries(), initial);
}

fn workspace() -> (tempfile::TempDir, Access) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let access = Access {
        root: root.clone(),
        replace: true,
        after_staging: None,
    };
    for file in voktty_workspace_kit::render_template(
        json!({"project_name":"Test project","created_at":"2026-11-01"})
            .as_object()
            .unwrap(),
    )
    .unwrap()
    {
        let path = file
            .path
            .split('/')
            .fold(root.clone(), |p, name| p.join(name));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, file.text).unwrap();
    }
    (dir, access)
}

#[test]
fn competing_confirmations_publish_once_and_preserve_foreign_claims() {
    let (_dir, access) = workspace();
    let root = access.root.clone();
    let input=json!({"role":"dev","limits":"src","deliverables":"patch","budget":"1h","verification":"unit",
 "reservation":{"agent":"dev","task":"T-42","owner":"session","paths":["src"],"resources":[],"updatedAt":"2026-11-01T13:20:00Z"}}).to_string();
    let control = DiscoveryControl::default();
    let prepare = |review| {
        control.prepare_assignment(
            &root,
            &access,
            input.as_bytes(),
            AssignmentIdentity::Registered {
                agent: "dev",
                owner: "session",
            },
            review,
        )
    };
    let (digest, preview) = prepare(None).unwrap();
    preview().unwrap();
    let locks = root.join(".voktty").join("locks");
    let claim = locks.join("claims.lock");
    assert!(!claim.exists());
    assert!(prepare(Some("stale")).is_err());
    let (_, publish) = prepare(Some(&digest)).unwrap();
    assert!(control.read_reservations(&root, &access).is_err());
    #[cfg(unix)]
    {
        fs::remove_file(&claim).unwrap();
        fs::write(&claim, "foreign").unwrap();
        assert!(publish().is_err());
    }
    #[cfg(windows)]
    {
        let original = fs::read(&claim).unwrap();
        assert!(fs::remove_file(&claim).is_err());
        assert!(fs::write(&claim, "foreign").is_err());
        assert_eq!(fs::read(&claim).unwrap(), original);
        drop(publish);
        assert!(!claim.exists());
        fs::write(&claim, "foreign").unwrap();
        assert!(prepare(Some(&digest)).is_err());
    }
    assert_eq!(fs::read_to_string(&claim).unwrap(), "foreign");
    fs::remove_file(&claim).unwrap();
    let barrier = Barrier::new(2);
    let run = || {
        barrier.wait();
        prepare(Some(&digest))
            .and_then(|(_, publish)| publish())
            .is_ok()
    };
    std::thread::scope(|s| {
        let a = s.spawn(run);
        let b = s.spawn(run);
        assert_ne!(a.join().unwrap(), b.join().unwrap());
    });
    assert!(!claim.exists());
    assert_eq!(control.read_reservations(&root, &access).unwrap().len(), 1);
    assert!(prepare(Some(&digest)).is_err());
}

#[test]
fn parallel_workers_keep_the_winning_claim_on_conflict_or_cancelled_retry() {
    for (second_path, slots) in [("src/api", 2), ("web", 1), ("web", 2)] {
        let (_dir, access) = workspace();
        let root = &access.root;
        let kit = root.join(".voktty").join("kit.json");
        let mut config: serde_json::Value =
            serde_json::from_slice(&fs::read(&kit).unwrap()).unwrap();
        config["policies"]["resources"] = json!([{"name":"build","slots":slots}]);
        fs::write(kit, config.to_string()).unwrap();
        let control = DiscoveryControl::default();
        let workers = [
            ("api", "session-a", "T-1", "src"),
            ("web", "session-b", "T-2", second_path),
        ];
        let prepare = |i: usize, review: Option<&str>| {
            let (agent, owner, task, path) = workers[i];
            let input=json!({
                "role":"dev","limits":path,"deliverables":"patch","budget":"1h","verification":"unit",
                "reservation":{"agent":agent,"owner":owner,"task":task,"paths":[path],
                    "resources":["build"],"updatedAt":"2026-11-01T13:20:00Z"}
            }).to_string();
            control.prepare_assignment(
                root,
                &access,
                input.as_bytes(),
                AssignmentIdentity::Registered { agent, owner },
                review,
            )
        };
        let reviews = [0, 1].map(|i| {
            let (digest, preview) = prepare(i, None).unwrap();
            assert_eq!(preview().unwrap().0["build"], 1);
            digest
        });
        let barrier = Barrier::new(2);
        let run = |i: usize| {
            barrier.wait();
            prepare(i, Some(&reviews[i]))
                .and_then(|(_, publish)| publish())
                .is_ok()
        };
        let winner = std::thread::scope(|s| {
            let a = s.spawn(|| run(0));
            let b = s.spawn(|| run(1));
            let results = [a.join().unwrap(), b.join().unwrap()];
            assert_ne!(results[0], results[1]);
            usize::from(results[1])
        });
        let loser = 1 - winner;
        let locks = root.join(".voktty").join("locks");
        let saved = control.read_reservations(root, &access).unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].reservation.owner, workers[winner].1);
        assert_eq!(saved[0].resource_slots["build"], 1);
        if slots == 1 || second_path == "src/api" {
            assert!(prepare(loser, None).is_err());
            assert_eq!(control.read_reservations(root, &access).unwrap(), saved);
        } else {
            let (digest, preview) = prepare(loser, None).unwrap();
            assert_eq!(preview().unwrap().0["build"], 2);
            let (_, cancelled) = prepare(loser, Some(&digest)).unwrap();
            drop(cancelled);
            assert_eq!(control.read_reservations(root, &access).unwrap(), saved);
            let (_, publish) = prepare(loser, Some(&digest)).unwrap();
            assert_eq!(publish().unwrap().0["build"], 2);
            let both = control.read_reservations(root, &access).unwrap();
            assert_eq!(both.len(), 2);
            assert!(both.contains(&saved[0]));
        }
        assert!(!locks.join("claims.lock").exists());
    }
}
