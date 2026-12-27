//! Contract for the tables absent before profiles arrived. Both 0.1.2 and
//! 0.1.3 used PRAGMA user_version=2, so check real shape as well as version.
use super::*;

#[tokio::test]
async fn relaunch_preserves_identifiers_receipts_and_request_outcomes() {
    for with_profiles in [false, true] {
        let mut host = Host::new();
        let c = host.client(true).await;
        let sid = open(&c, "pre-upgrade").await;
        let first = start(&c, &sid, "first", "remember").await;
        let done = finish(&c, &sid, "first").await;
        let saved = receipt(&host, &done);
        host.stop();
        let identity = |db: &rusqlite::Connection| {
            db.query_row(
                "SELECT claude_id FROM sessions WHERE id=?1",
                [sid.as_str().unwrap()],
                |row| row.get::<_, String>(0),
            )
            .unwrap()
        };
        let path = host.root.path().join("data/sessions.sqlite3");
        let provider = {
            let db = rusqlite::Connection::open(&path).unwrap();
            db.execute_batch("DROP TABLE preview_digests; DROP TABLE denied_sessions;")
                .unwrap();
            if !with_profiles {
                db.execute_batch("DROP TABLE approvals; DROP TABLE followup_settings; DROP TABLE turn_settings; DROP TABLE settings_updates; DROP TABLE session_settings;").unwrap();
            }
            db.execute_batch("DROP TABLE workspace_settings; DROP TABLE workspace_updates; PRAGMA user_version=2;").unwrap();
            identity(&db)
        };
        host.start();
        let c = host.client(false).await;
        assert_eq!(open(&c, "pre-upgrade").await, sid);
        assert_eq!(
            start(&c, &sid, "first", "remember").await["turn_id"],
            first["turn_id"]
        );
        let recovered = finish(&c, &sid, "first").await;
        assert_eq!(recovered["artifacts"], done["artifacts"]);
        assert_eq!(receipt(&host, &recovered), saved);
        assert_eq!(host.launches(), 1);
        start(&c, &sid, "second", "continue").await;
        assert_eq!(
            finish(&c, &sid, "second").await["answer"],
            "remember -> continue"
        );
        assert_eq!(host.launches(), 2);
        assert_eq!(
            identity(&rusqlite::Connection::open(&path).unwrap()),
            provider
        );
    }
}

#[test]
fn newer_schema_is_rejected_without_rewrite() {
    let mut host = Host::new();
    host.stop();
    let db = rusqlite::Connection::open(host.root.path().join("data/sessions.sqlite3")).unwrap();
    db.execute_batch("PRAGMA user_version=2000").unwrap();
    let result = Command::new(BIN)
        .arg("serve")
        .arg("--config")
        .arg(host.config())
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("unsupported_database_version"));
    assert_eq!(
        db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        2000
    );
}

#[test]
fn a_mismatched_assignment_rolls_back_every_schema_change() {
    let mut host = Host::new();
    host.stop();
    let db = rusqlite::Connection::open(host.root.path().join("data/sessions.sqlite3")).unwrap();
    db.execute_batch(
        "UPDATE assignment SET binding='a-different-working-tree';
         DROP TABLE workspace_updates;
         DROP TABLE preview_digests;
         PRAGMA user_version=2;",
    )
    .unwrap();
    let before = db
        .query_row("PRAGMA schema_version", [], |r| r.get::<_, i64>(0))
        .unwrap();
    let result = Command::new(BIN)
        .args(["serve", "--config"])
        .arg(host.config())
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("workspace_replaced"));
    assert_eq!(
        db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        2
    );
    assert_eq!(
        db.query_row("PRAGMA schema_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        before
    );
    assert_eq!(db.query_row(
        "SELECT count(*) FROM sqlite_schema WHERE name IN ('workspace_updates','preview_digests')", [],
        |r| r.get::<_,i64>(0)).unwrap(),0);
}

#[tokio::test]
async fn legacy_access_never_becomes_local_by_omission_or_on_upgrade() {
    let mut host = Host::new();
    let client = host.client(false).await;
    let sid = open(&client, "old").await;
    start(&client, &sid, "initial", "before").await;
    let saved = receipt(&host, &finish(&client, &sid, "initial").await);
    host.stop();
    let db = rusqlite::Connection::open(host.root.path().join("data/sessions.sqlite3")).unwrap();
    db.execute_batch("DROP TABLE client_access; PRAGMA user_version=3;")
        .unwrap();
    let path = host.config();
    let old: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let mut changed = old.clone();
    changed.as_object_mut().unwrap().remove("lease_file");
    for local in [false, true] {
        if local {
            changed["access"] = json!("local");
        }
        private(&path, &changed);
        let result = Command::new(BIN)
            .args(["serve", "--config"])
            .arg(&path)
            .arg("--desktop-pipe")
            .output()
            .unwrap();
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).contains(if local {
            "workspace_replaced"
        } else {
            "invalid_access_policy"
        }));
        assert_eq!(
            db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            3
        );
    }
    private(&path, &old);
    host.issue(1, now() - 1);
    host.start();
    assert_eq!(
        post(&host.url, &host.token).send().await.unwrap().status(),
        401
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM client_access", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(
        db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        4
    );
    host.issue(1, 0);
    assert_eq!(
        post(&host.url, &host.token).send().await.unwrap().status(),
        401
    );
    assert_eq!(host.launches(), 1);
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM sessions WHERE id=?1",
            [sid.as_str().unwrap()],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    assert_eq!(saved["status"], "succeeded");
}
