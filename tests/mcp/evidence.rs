use super::*;

fn range(host: &Host, first: &Value, last: &Value, base: &str, name: &str) -> std::process::Output {
    Command::new(BIN)
        .args(["export-range", "--config"])
        .arg(host.config())
        .args([
            "--from",
            first["turn_id"].as_str().unwrap(),
            "--through",
            last["turn_id"].as_str().unwrap(),
            "--base-sha256",
            base,
            "--out",
        ])
        .arg(host.root.path().join(name))
        .output()
        .unwrap()
}

#[tokio::test]
async fn strict_snapshot_rejects_the_wrong_tree_and_range_reproduces_two_edits() {
    let oracle = Host::with_evidence();
    fs::write(oracle.work("demo.txt"), "before\n").unwrap();
    let base = snapshot(&oracle);
    let mut host = Host::configured(|cfg| {
        cfg["tools"] = json!("edit");
        cfg["test_commands"] = json!(["ade-test-unit"]);
        cfg["evidence_files"] = json!(["new.txt", "demo.txt"]);
        cfg["expected_snapshot_sha256"] = json!(base);
    });
    let c = host.client(true).await;
    let check = || {
        Command::new(BIN)
            .args(["check", "--config"])
            .arg(host.config())
            .output()
            .unwrap()
            .status
            .success()
    };
    assert!(!check());
    fs::write(host.work("demo.txt"), "wrong\n").unwrap();
    assert!(!check());
    let bad = open(&c, "bad").await;
    start(&c, &bad, "a", "patch").await;
    assert_eq!(finish(&c, &bad, "a").await["error"], "snapshot_mismatch");
    assert!(!host.work("launches").exists());
    fs::write(host.work("demo.txt"), "before\n").unwrap();
    assert!(check());
    let sid = open(&c, "correct").await;
    start(&c, &sid, "a", "patch").await;
    let first = finish(&c, &sid, "a").await;
    assert_eq!(receipt(&host, &first)["initial_sha256"], base);
    assert!(check());
    host.start();
    let c = host.client(false).await;
    start(&c, &sid, "b", "patch-two").await;
    let second = finish(&c, &sid, "b").await;
    assert_eq!(second["status"], "succeeded");
    let output = range(&host, &first, &second, &base, "review");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let dir = host.root.path().join("review");
    let manifest: Value =
        serde_json::from_slice(&fs::read(dir.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest["complete"], true);
    assert_eq!(manifest["final_sha256"], snapshot(&host));
    for (i, turn) in [&first, &second].iter().enumerate() {
        assert_eq!(manifest["turns"][i]["turn_id"], turn["turn_id"]);
        let path = dir.join(turn["turn_id"].as_str().unwrap());
        assert!(
            Command::new("git")
                .args(["apply", "--no-index"])
                .arg(path.join("changes.patch"))
                .current_dir(oracle.work(""))
                .env("GIT_CEILING_DIRECTORIES", oracle.root.path())
                .status()
                .unwrap()
                .success()
        );
        assert!(path.join("tests.jsonl").is_file());
    }
    assert_eq!(snapshot(&oracle), snapshot(&host));
    assert_eq!(
        fs::read_to_string(oracle.work("demo.txt")).unwrap(),
        "corrected\n"
    );
    assert!(
        !range(&host, &first, &second, &"0".repeat(64), "wrong")
            .status
            .success()
    );
    let other = open(&c, "interloper").await;
    start(&c, &other, "edit", "patch").await;
    finish(&c, &other, "edit").await;
    start(&c, &sid, "c", "patch-two").await;
    let third = finish(&c, &sid, "c").await;
    let out = range(&host, &first, &third, &base, "interleaved");
    assert!(String::from_utf8_lossy(&out.stderr).contains("interleaved_session"));
    let db = rusqlite::Connection::open(host.root.path().join("data/sessions.sqlite3")).unwrap();
    for sql in [
        "UPDATE artifacts SET body='changed' WHERE kind='patch'",
        "DELETE FROM artifacts WHERE kind='patch'",
    ] {
        db.execute(sql, []).unwrap();
        assert!(
            !range(&host, &first, &second, &base, "corrupt")
                .status
                .success()
        );
        assert!(!host.root.path().join("corrupt").exists());
    }
    host.stop();
    let mut cfg: Value = serde_json::from_slice(&fs::read(host.config()).unwrap()).unwrap();
    cfg["generation"] = json!(2);
    private(&host.config(), &cfg);
    assert!(
        !Command::new(BIN)
            .args(["serve", "--config"])
            .arg(host.config())
            .output()
            .unwrap()
            .status
            .success()
    );
}

#[tokio::test]
async fn empty_disabled_withheld_and_discontinuous_evidence_are_distinct() {
    let host = Host::configured(|cfg| cfg["evidence_files"] = json!(["demo.txt"]));
    let c = host.client(true).await;
    let sid = open(&c, "s").await;
    let base = snapshot(&host);
    start(&c, &sid, "a", "read").await;
    let a = finish(&c, &sid, "a").await;
    assert_eq!(receipt(&host, &a)["capture"], "empty");
    fs::write(host.work("demo.txt"), "out-of-band change").unwrap();
    start(&c, &sid, "b", "read again").await;
    let b = finish(&c, &sid, "b").await;
    assert!(range(&host, &a, &b, &base, "gap").status.success());
    let manifest: Value =
        serde_json::from_slice(&fs::read(host.root.path().join("gap/manifest.json")).unwrap())
            .unwrap();
    assert_eq!(manifest["complete"], false);
    assert_eq!(manifest["turns"][1]["continuous"], false);
    fs::write(host.work("demo.txt"), "password=CANARY").unwrap();
    start(&c, &sid, "c", "read only").await;
    let withheld = finish(&c, &sid, "c").await;
    assert_eq!(receipt(&host, &withheld)["capture"], "withheld");
    let other = Host::new();
    let client = other.client(true).await;
    let sid = open(&client, "empty").await;
    start(&client, &sid, "r", "read").await;
    let disabled = finish(&client, &sid, "r").await;
    assert_eq!(receipt(&other, &disabled)["capture"], "disabled");
}
