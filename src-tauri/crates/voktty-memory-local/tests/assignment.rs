#![cfg(any(target_os = "linux", target_os = "macos"))]
use serde_json::json;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Barrier,
};
use voktty_memory_local::{DiscoveryControl, MemoryReadAccess, MemoryWriteAccess};
use voktty_workspace_kit::assignment::AssignmentIdentity;

struct Access(PathBuf);
impl MemoryReadAccess for Access {
    fn allows_metadata(&self, p: &Path) -> bool {
        p.starts_with(&self.0)
    }
    fn allows_read(&self, p: &Path) -> bool {
        self.allows_metadata(p)
    }
    fn allows_enumeration(&self, p: &Path) -> bool {
        self.allows_metadata(p)
    }
}
impl MemoryWriteAccess for Access {
    fn allows_create(&self, p: &Path) -> bool {
        p.starts_with(self.0.join(".voktty/locks"))
    }
    fn allows_remove_staging(&self, p: &Path) -> bool {
        self.allows_create(p)
    }
}

#[test]
fn competing_confirmations_publish_once_and_preserve_foreign_claims() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let access = Access(root.clone());
    for file in voktty_workspace_kit::render_template(
        json!({"project_name":"Test project","created_at":"2026-11-01"})
            .as_object()
            .unwrap(),
    )
    .unwrap()
    {
        let path = root.join(file.path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, file.text).unwrap();
    }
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
    let locks = root.join(".voktty/locks");
    let claim = locks.join("claims.lock");
    assert!(!claim.exists());
    assert!(prepare(Some("stale")).is_err());
    let (_, publish) = prepare(Some(&digest)).unwrap();
    assert!(control.read_reservations(&root, &access).is_err());
    fs::remove_file(&claim).unwrap();
    fs::write(&claim, "foreign").unwrap();
    assert!(publish().is_err());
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
