//! The model's stop signal never certifies the job. Check the bytes that
//! actually traversed the toolset against the corresponding status records.
use super::*;
use std::collections::BTreeMap;

fn snapshot_hash(value: &Value) -> bool {
    value
        .as_str()
        .is_some_and(|hash| hash.len() == 64 && hash.bytes().all(|c| c.is_ascii_hexdigit()))
}

#[derive(Default)]
pub(super) struct Evidence {
    turns: BTreeMap<String, Turn>,
}

#[derive(Default)]
struct Turn {
    status: Value,
    answer: Body,
    files: BTreeMap<String, Body>,
}

#[derive(Default)]
struct Body {
    text: String,
    next: Option<String>,
    complete: bool,
}
impl Body {
    fn page(&mut self, cursor: Option<&str>, row: &Value, key: &str) -> Result<()> {
        if cursor.is_none() {
            *self = Self::default();
        }
        if cursor != self.next.as_deref() {
            return Err("discontinuous page".into());
        }
        let chunk = row[key].as_str().ok_or("missing chunk")?;
        if chunk.is_empty() || self.text.len() + chunk.len() > 512 * 1024 {
            return Err("invalid page size".into());
        }
        self.text.push_str(chunk);
        self.complete = !row["has_more"].as_bool().ok_or("missing page state")?;
        self.next = if self.complete {
            None
        } else {
            Some(
                row["next_page_token"]
                    .as_str()
                    .ok_or("missing page token")?
                    .to_owned(),
            )
        };
        Ok(())
    }
}

impl Turn {
    fn file(&self, kind: &str) -> Result<&str> {
        let body = self
            .files
            .get(kind)
            .filter(|b| b.complete)
            .ok_or("incomplete evidence")?;
        let digest = headless::digest(&body.text);
        let matched = self.status["artifacts"].as_array().is_some_and(|items| {
            items.iter().any(|item| {
                item["kind"] == kind
                    && item["readable"] == true
                    && item["id"] == self.status["turn_id"]
                    && item["sha256"] == digest
            })
        });
        if !matched {
            return Err("unverified artifact".into());
        }
        Ok(&body.text)
    }

    fn receipt(&self, answer: bool) -> Result<Value> {
        if self.status["status"] != "succeeded" || self.status["exit_code"] != 0 {
            return Err("no successful terminal status".into());
        }
        let mut status = self.status.clone();
        if answer {
            if !self.answer.complete {
                return Err("incomplete answer".into());
            }
            status["answer"] = json!(self.answer.text);
        }
        let body = self.file("turn_receipt")?;
        headless::verify_receipt(&status, body)?;
        let receipt: Value = serde_json::from_str(body)?;
        if receipt["cli_exit_code"] != status["exit_code"]
            || receipt["execution"] != status["execution"]
            || receipt["check"] != status["check"]
        {
            return Err("receipt disagrees with the recorded execution".into());
        }
        Ok(receipt)
    }
}

impl Evidence {
    pub(super) fn succeeded(&self, id: &str) -> bool {
        self.turns
            .get(id)
            .is_some_and(|t| t.status["status"] == "succeeded")
    }
    pub(super) fn readable(&self, args: &Value) -> bool {
        args["turn_id"]
            .as_str()
            .and_then(|id| self.turns.get(id))
            .and_then(|turn| turn.status["artifacts"].as_array())
            .is_some_and(|refs| {
                refs.iter().any(|a| {
                    a["readable"] == true
                        && a["id"] == args["turn_id"]
                        && a["kind"] == args["kind"]
                        && a["sha256"] == args["sha256"]
                })
            })
    }
    pub(super) fn observe(
        &mut self,
        session: Option<&str>,
        event: &Value,
        row: &Value,
        cursor: Option<&str>,
    ) -> Result<()> {
        let Some(tid) = row["turn_id"].as_str() else {
            return Ok(());
        };
        if session.is_none() || session != row["session_id"].as_str() {
            return Err("unrelated evidence".into());
        }
        let entry = self.turns.entry(tid.to_owned()).or_default();
        match event["tool"].as_str() {
            Some("turn_read") if event["view"] == "status" => entry.status = row.clone(),
            Some("turn_read") if event["view"] == "answer" && row["status"] == "succeeded" => {
                entry.answer.page(cursor, row, "answer_chunk")?;
            }
            Some("artifact_read") => {
                let kind = row["kind"].as_str().ok_or("missing kind")?;
                if event["kind"] != kind {
                    return Err("artifact kind mismatch".into());
                }
                let file = entry.files.entry(kind.to_owned()).or_default();
                file.page(cursor, row, "artifact_chunk")?;
                if file.complete
                    && (row["total_bytes"] != file.text.len()
                        || row["sha256"] != headless::digest(&file.text))
                {
                    return Err("artifact hash or length mismatch".into());
                }
            }
            _ => (),
        }
        Ok(())
    }
    pub(super) fn verify(
        &self,
        task: &Task,
        turn: Option<&str>,
        check: Option<&str>,
    ) -> Result<Value> {
        if let (Some(snapshot), Some(target)) = (&task.verify_snapshot, &task.check) {
            return self.verify_check(check, target, &Value::String(snapshot.clone()), true);
        }
        let code = turn
            .and_then(|id| self.turns.get(id))
            .ok_or("missing coding turn")?;
        let receipt = code.receipt(true)?;
        if !snapshot_hash(&receipt["before_sha256"])
            || !snapshot_hash(&receipt["after_sha256"])
            || receipt["evidence_withheld"] != false
        {
            return Err("missing or invalid snapshot evidence".into());
        }
        let model = &receipt["model"];
        if model["observed"] != MODEL
            || model["requested"] != MODEL
            || model["requested_effort"] != "max"
            || (!model["observed_effort"].is_null() && model["observed_effort"] != "max")
            || code.status["execution"]["options"]["model"] != MODEL
            || code.status["execution"]["options"]["effort"] != "max"
        {
            return Err("coding model or effort did not match".into());
        }
        let mut proof = json!({
            "model":MODEL, "requested_effort":"max", "answer_sha256":receipt["answer_sha256"],
            "receipt_sha256":headless::digest(code.file("turn_receipt")?),
            "base_revision":receipt["base_revision"], "initial_sha256":receipt["initial_sha256"],
            "before_sha256":receipt["before_sha256"], "after_sha256":receipt["after_sha256"]
        });
        if task.edit {
            if receipt["capture"] != "patch"
                || receipt["execution"]["options"]["permission_mode"] != "manual"
                || receipt["execution"]["options"]["read_only"] != false
                || receipt["before_sha256"] == receipt["after_sha256"]
            {
                return Err("missing patch".into());
            }
            proof["patch_sha256"] = json!(headless::digest(code.file("patch")?));
        } else if receipt["capture"] != "empty"
            || receipt["execution"]["options"]["read_only"] != true
            || receipt["before_sha256"] != receipt["after_sha256"]
        {
            return Err("review was not read-only".into());
        }
        if let Some(target) = &task.check {
            proof["check"] = self.verify_check(check, target, &receipt["after_sha256"], false)?;
        }
        Ok(proof)
    }

    fn verify_check(
        &self,
        check: Option<&str>,
        target: &str,
        snapshot: &Value,
        independent: bool,
    ) -> Result<Value> {
        let test = check
            .and_then(|id| self.turns.get(id))
            .ok_or("missing check")?;
        let receipt = test.receipt(false)?;
        if !snapshot_hash(snapshot)
            || test.status["check"]["target"] != target
            || test.status["check"]["snapshot_sha256"] != *snapshot
            || receipt["before_sha256"] != *snapshot
            || receipt["after_sha256"] != *snapshot
            || (independent && receipt["initial_sha256"] != *snapshot)
        {
            return Err("check snapshot mismatch".into());
        }
        let proof = json!({"snapshot_sha256":snapshot,"tests_sha256":headless::digest(test.file("tests")?),
            "target":target, "base_revision":receipt["base_revision"],
            "receipt_sha256":headless::digest(test.file("turn_receipt")?)});

        Ok(proof)
    }
}

#[test]
fn model_completion_does_not_replace_the_evidence() {
    let task = Task {
        assignment_id: "a".repeat(64),
        request_id: "r".into(),
        goal: "review".into(),
        session_id: Some("s".into()),
        edit: false,
        observe_only: true,
        check: None,
        verify_snapshot: None,
    };
    let mut evidence = Evidence::default();
    let event = json!({"tool":"turn_read","view":"status"});
    let mut row = json!({"session_id":"s","turn_id":"t","status":"running"});
    evidence.observe(Some("s"), &event, &row, None).unwrap();
    assert!(evidence.verify(&task, Some("t"), None).is_err());
    row["status"] = json!("succeeded");
    row["exit_code"] = json!(0);
    evidence.observe(Some("s"), &event, &row, None).unwrap();
    assert!(evidence.verify(&task, Some("t"), None).is_err());
}

#[test]
fn collect_only_contiguous_complete_pages() {
    let mut body = Body::default();
    let a = json!({"text":"버","has_more":true,"next_page_token":"next"});
    let b = json!({"text":"들","has_more":false});
    body.page(None, &a, "text").unwrap();
    assert!(!body.complete);
    assert!(body.page(Some("different"), &b, "text").is_err());
    body.page(Some("next"), &b, "text").unwrap();
    assert!(body.complete);
    assert_eq!(body.text, "버들");
}

#[test]
fn verification_requires_the_matching_receipt_and_stored_answer() {
    let task = Task {
        assignment_id: "a".repeat(64),
        request_id: "r".into(),
        goal: "review".into(),
        session_id: Some("s".into()),
        edit: false,
        observe_only: true,
        check: None,
        verify_snapshot: None,
    };
    let answer = "버들";
    let execution = json!({"options":{"model":MODEL,"effort":"max","read_only":true}});
    let receipt = json!({"model":{"observed":MODEL,"requested":MODEL,"requested_effort":"max"},"session_id":"s",
        "execution":execution,"cli_exit_code":0, "capture":"empty","evidence_withheld":false,
        "before_sha256":"a".repeat(64),"after_sha256":"a".repeat(64),
        "turn_id":"t","status":"succeeded","answer_sha256":headless::digest(answer),"artifacts":[]})
    .to_string();
    let hash = headless::digest(&receipt);
    let status = json!({"session_id":"s","turn_id":"t","request_id":"r","status":"succeeded","exit_code":0,
        "execution":execution,"artifacts":[
        {"id":"t","kind":"turn_receipt","sha256":hash,"readable":true}]});
    let mut proof = Evidence::default();
    proof
        .observe(
            Some("s"),
            &json!({"tool":"turn_read","view":"status"}),
            &status,
            None,
        )
        .unwrap();
    let mut reference = json!({"turn_id":"t","kind":"turn_receipt","sha256":hash});
    assert!(proof.readable(&reference));
    reference["sha256"] = json!("different");
    assert!(!proof.readable(&reference));
    let data = json!({"session_id":"s","turn_id":"t","kind":"turn_receipt","sha256":hash,"total_bytes":receipt.len(),
        "artifact_chunk":receipt,"has_more":false});
    proof
        .observe(
            Some("s"),
            &json!({"tool":"artifact_read","kind":"turn_receipt"}),
            &data,
            None,
        )
        .unwrap();
    assert!(proof.verify(&task, Some("t"), None).is_err());
    for (body, verified) in [("edited after capture", false), (answer, true)] {
        let reply = json!({"turn_id":"t","session_id":"s","status":"succeeded","has_more":false,"answer_chunk":body});
        proof
            .observe(
                Some("s"),
                &json!({"tool":"turn_read","view":"answer"}),
                &reply,
                None,
            )
            .unwrap();
        assert_eq!(proof.verify(&task, Some("t"), None).is_ok(), verified);
    }
    // Neither two absent hashes nor two equal malformed strings establish
    // that the approved snapshot was unchanged.
    for invalid in [Value::Null, json!("x".repeat(64)), json!("short")] {
        let mut altered: Value = serde_json::from_str(&receipt).unwrap();
        altered["before_sha256"] = invalid.clone();
        altered["after_sha256"] = invalid;
        let turn = proof.turns.get_mut("t").unwrap();
        let text = altered.to_string();
        turn.files.get_mut("turn_receipt").unwrap().text = text.clone();
        turn.status["artifacts"][0]["sha256"] = json!(headless::digest(&text));
        assert!(proof.verify(&task, Some("t"), None).is_err());
    }
    // Even when the digest is valid for the returned bytes, the execution
    // must agree with the requested model, scope and outcome.
    for (field, value) in [
        ("/model/requested", json!("other")),
        ("/model/observed", json!("other")),
        ("/model/requested_effort", json!("low")),
        ("/model/observed_effort", json!("high")),
        ("/execution/options/read_only", json!(false)),
        ("/cli_exit_code", json!(1)),
    ] {
        let mut altered: Value = serde_json::from_str(&receipt).unwrap();
        altered["model"]["observed_effort"] = Value::Null;
        *altered.pointer_mut(field).unwrap() = value;
        let turn = proof.turns.get_mut("t").unwrap();
        let text = altered.to_string();
        turn.files.get_mut("turn_receipt").unwrap().text = text.clone();
        turn.status["artifacts"][0]["sha256"] = json!(headless::digest(&text));
        turn.status["execution"] = altered["execution"].clone();
        assert!(proof.verify(&task, Some("t"), None).is_err(), "{field}");
    }
}

#[test]
fn independent_checks_bind_the_named_target_the_input_and_the_log() {
    let hash = "b".repeat(64);
    let task = Task {
        assignment_id: "a".repeat(64),
        request_id: "r".into(),
        session_id: Some("s".into()),
        edit: false,
        observe_only: false,
        check: Some("ade-test-unit".into()),
        verify_snapshot: Some(hash.clone()),
        goal: "test".into(),
    };
    let log = String::from("{\"target\":\"ade-test-unit\",\"text\":\"passed\"}\n");
    let log_ref = json!({"id":"check","kind":"tests","sha256":headless::digest(&log)});
    let meta = json!({"snapshot_sha256":hash,"target":"ade-test-unit"});
    let receipt = json!({"session_id":"s","turn_id":"check","status":"succeeded","cli_exit_code":0,"artifacts":[log_ref],
        "initial_sha256":hash,"before_sha256":hash,"after_sha256":hash,"check":meta,"answer_sha256":null});
    let mut log_ref = log_ref;
    log_ref["readable"] = json!(true);
    for change in [
        "none",
        "before_sha256",
        "initial_sha256",
        "after_sha256",
        "target",
        "log",
        "failed",
        "nonzero",
    ] {
        let mut doc = receipt.clone();
        let mut actual = log.clone();
        match change {
            "none" => (),
            "log" => actual.push('x'),
            "failed" => doc["status"] = json!("failed"),
            "nonzero" => doc["cli_exit_code"] = json!(1),
            "target" => doc["check"]["target"] = json!("another-check"),
            field => doc[field] = json!("c".repeat(64)),
        }
        let text = doc.to_string();
        let status = json!({"session_id":"s","turn_id":"check","status":doc["status"],"exit_code":doc["cli_exit_code"],"check":doc["check"],
            "artifacts":[log_ref,{"id":"check","kind":"turn_receipt","sha256":headless::digest(&text),"readable":true}]});
        let complete = |text| Body {
            text,
            complete: true,
            next: None,
        };
        let mut evidence = Evidence::default();
        evidence.turns.insert(
            "check".into(),
            Turn {
                status,
                answer: Body::default(),
                files: BTreeMap::from([
                    ("turn_receipt".into(), complete(text)),
                    ("tests".into(), complete(actual)),
                ]),
            },
        );
        assert_eq!(
            evidence.verify(&task, None, Some("check")).is_ok(),
            change == "none",
            "{change}"
        );
    }
}

#[test]
fn verified_edits_require_the_complete_patch_and_distinct_valid_snapshots() {
    let job = Task {
        assignment_id: "1".repeat(64),
        request_id: "job".into(),
        session_id: Some("s".into()),
        edit: true,
        observe_only: false,
        goal: "edit".into(),
        check: None,
        verify_snapshot: None,
    };
    let patch = "a small approved change";
    let answer = "changed";
    let before = "a".repeat(64);
    let after = "b".repeat(64);
    let execution = json!({"options":{"model":MODEL,"effort":"max","read_only":false,"permission_mode":"manual"}});
    let patch_ref = json!({"id":"t","kind":"patch","sha256":headless::digest(patch)});
    let receipt = json!({"session_id":"s","turn_id":"t","status":"succeeded","cli_exit_code":0,"execution":execution,
        "model":{"requested":MODEL,"observed":MODEL,"requested_effort":"max"},
        "before_sha256":before,"after_sha256":after,"capture":"patch","evidence_withheld":false,
        "answer_sha256":headless::digest(answer),"artifacts":[patch_ref]});
    let mut patch_ref = patch_ref;
    patch_ref["readable"] = json!(true);
    let body = |text: &str| Body {
        text: text.into(),
        complete: true,
        next: None,
    };
    for change in ["valid", "same", "missing", "incomplete", "withheld"] {
        let mut doc = receipt.clone();
        let mut file = body(patch);
        match change {
            "same" => doc["before_sha256"] = json!(after),
            "missing" => doc["after_sha256"] = Value::Null,
            "incomplete" => file.complete = false,
            "withheld" => doc["evidence_withheld"] = json!(true),
            _ => (),
        }
        let text = doc.to_string();
        let status = json!({"session_id":"s","turn_id":"t","status":"succeeded","exit_code":0,
            "execution":execution,"artifacts":[patch_ref,{"id":"t","kind":"turn_receipt",
            "sha256":headless::digest(&text),"readable":true}]});
        let mut proof = Evidence::default();
        proof.turns.insert(
            "t".into(),
            Turn {
                status,
                answer: body(answer),
                files: BTreeMap::from([
                    ("turn_receipt".into(), body(&text)),
                    ("patch".into(), file),
                ]),
            },
        );
        let result = proof.verify(&job, Some("t"), None);
        assert_eq!(result.is_ok(), change == "valid", "{change}");
        if let Ok(verified) = result {
            assert_eq!(verified["patch_sha256"], headless::digest(patch));
            assert_eq!(verified["after_sha256"], after);
        }
    }
}
