use super::*;
fn task() -> Task {
    Task {
        assignment_id: "1".repeat(64),
        request_id: "review".into(),
        session_id: Some("session".into()),
        goal: "Review the change.".into(),
        edit: false,
        observe_only: false,
        check: None,
        verify_snapshot: None,
    }
}

fn acknowledge(state: &mut Ledger, job: &Task, tool: &str, key: &str) {
    state.actions.push(json!({"tool":tool}));
    let accepted = json!({"session_id":"session","turn_id":"t","request_id":key,"status":"queued"});
    let response = ModelRequest::new(MODEL, [ChatMessage::tool("begin", accepted.to_string())]);
    state.accept(job, &response).unwrap();
}

#[test]
fn scope_is_bound_before_dispatch_and_only_one_start_is_authorized() {
    let job = task();
    let mut state = Ledger {
        session: job.session_id.clone(),
        ..Default::default()
    };
    let args = json!({"session_id":"session","request_id":"review","prompt":"review","options":job.options()});
    assert!(!state.allow(&job, "turn_start", &args));
    state.connected = true;
    for (key, value) in [
        ("session_id", json!("another")),
        ("options", json!({})),
        ("options", json!({"read_only":true})),
        (
            "options",
            json!({"read_only":true,"model":MODEL,"effort":"low"}),
        ),
        ("options", json!({"read_only":true,"model":"other"})),
        ("request_id", json!("untracked")),
    ] {
        let mut wrong = args.clone();
        wrong[key] = value;
        assert!(!state.allow(&job, "turn_start", &wrong));
    }
    assert!(state.allow(&job, "turn_start", &args));
    assert!(!state.allow(&job, "turn_start", &args));
    assert!(!state.allow(&job, "approval_respond", &args));
    let read = json!({"session_id":"session","request_id":"review","view":"status"});
    assert!(!state.allow(&job, "turn_read", &read));
    acknowledge(&mut state, &job, "turn_start", "review");
    assert!(state.allow(&job, "turn_read", &read));
    let mut mixed = read;
    mixed["turn_id"] = json!("foreign");
    assert!(!state.allow(&job, "turn_read", &mixed));
    assert!(!state.allow(&job, "check_start", &args));
    assert!(!state.allow(
        &job,
        "turn_read",
        &json!({"session_id":"session","turn_id":"foreign","view":"status"})
    ));
}

#[test]
fn editing_requires_manual_review_and_the_exact_model_on_this_turn() {
    let job = Task {
        edit: true,
        ..task()
    };
    let mut state = Ledger {
        session: job.session_id.clone(),
        actions: vec![json!({"tool":"workspace_capabilities"})],
        ..Default::default()
    };
    let mut caps = json!({"assignment_id":job.assignment_id, "caller":{"role":"worker"},
        "access":"edit","quarantined":false,"coding_agent":{"id":"claude_code"},
        "execution":{"defaults":{"model":MODEL,"effort":"max"},"mcp_review":true,
                     "permission_modes":["plan","acceptEdits"]},
        "evidence":{"patch":true,"mcp_artifacts":["turn_receipt","patch"]}});
    let call = |value: &Value| {
        ModelRequest::new(MODEL, [ChatMessage::tool("discovery", value.to_string())])
    };
    assert!(state.accept(&job, &call(&caps)).is_err());
    assert!(!state.connected);
    caps["execution"]["permission_modes"] = json!(["plan", "manual"]);
    state.accept(&job, &call(&caps)).unwrap();
    let mut args = json!({"session_id":"session","request_id":"review","prompt":"fix"});
    assert!(!state.allow(&job, "turn_start", &args));
    args["options"] = json!({"model":MODEL,"effort":"max","permission_mode":"acceptEdits"});
    assert!(!state.allow(&job, "turn_start", &args));
    args["options"]["permission_mode"] = json!("manual");
    assert!(state.allow(&job, "turn_start", &args));
}

#[test]
fn recovery_records_authorize_reads_only_and_omit_the_instruction() {
    let job = Task {
        check: Some("ade-test-unit".into()),
        edit: true,
        session_id: None,
        ..task()
    };
    for checking in [false, true] {
        let input = recovery(&job, "opened", checking);
        assert!(!input.to_string().contains(&job.goal));
        let recovered: Task = serde_json::from_value(input).unwrap();
        assert!(recovered.observe_only && recovered.edit);
        assert_eq!(recovered.assignment_id, job.assignment_id);
        assert_eq!(recovered.session_id.as_deref(), Some("opened"));
        assert_eq!(recovered.request_id, job.request_id);
        assert_eq!(recovered.check.is_some(), checking);
        assert!(recovered.verify_snapshot.is_none());
    }
    let verify = Task {
        edit: false,
        verify_snapshot: Some("b".repeat(64)),
        ..job
    };
    let decoded: Task = serde_json::from_value(recovery(&verify, "s", true)).unwrap();
    assert!(decoded.observe_only && !decoded.edit);
    assert_eq!(decoded.verify_snapshot, verify.verify_snapshot);
    assert_eq!(decoded.check, verify.check);
}

#[test]
fn reading_a_saved_request_cannot_open_a_session_or_start_any_work() {
    let job = Task {
        observe_only: true,
        ..task()
    };
    let mut state = Ledger {
        connected: true,
        submitted: true,
        session: job.session_id.clone(),
        ..Default::default()
    };
    for tool in [
        "session_open",
        "turn_start",
        "turn_cancel",
        "check_start",
        "approval_respond",
        "workspace_settings",
    ] {
        assert!(!state.allow(&job,tool,&json!({"session_id":"session","request_id":"review","prompt":"test","options":{"read_only":true}})));
    }
    assert!(state.allow(
        &job,
        "turn_read",
        &json!({"session_id":"session","request_id":"review","view":"status"})
    ));
}

#[test]
fn an_independent_verifier_can_run_one_named_check_but_never_code() {
    let job = Task {
        verify_snapshot: Some("a".repeat(64)),
        check: Some("ade-test-unit".into()),
        ..task()
    };
    let mut state = Ledger {
        connected: true,
        session: job.session_id.clone(),
        ..Default::default()
    };
    let coding = json!({"session_id":"session","request_id":"review","prompt":"code","options":{"read_only":true}});
    assert!(!state.allow(&job, "turn_start", &coding));
    let mut args = json!({"session_id":"session","request_id":"review-check","target":"another"});
    assert!(!state.allow(&job, "check_start", &args));
    args["target"] = json!("ade-test-unit");
    assert!(state.allow(&job, "check_start", &args));
    assert!(!state.allow(&job, "check_start", &args));
    acknowledge(&mut state, &job, "check_start", "review-check");
    assert!(state.allow(
        &job,
        "turn_read",
        &json!({"session_id":"session","request_id":"review-check","view":"status"})
    ));
    assert!(!state.allow(
        &job,
        "turn_read",
        &json!({"session_id":"session","request_id":"review","view":"status"})
    ));
}

#[test]
fn capability_probe_pins_assignment_and_rejects_a_model_downgrade() {
    let job = task();
    let response = json!({"assignment_id":job.assignment_id,"caller":{"role":"worker"},"quarantined":false,
        "coding_agent":{"id":"claude_code"},"execution":{"defaults":{"model":MODEL,"effort":"max"}},
        "evidence":{"patch":true,"mcp_artifacts":["turn_receipt"]}});
    let mut state = Ledger {
        actions: vec![json!({"tool":"workspace_capabilities"})],
        ..Default::default()
    };
    let input = |response: Value| {
        ModelRequest::new(MODEL, [ChatMessage::tool("call", response.to_string())])
    };
    for (location, invalid) in [
        ("/assignment_id", json!("other")),
        ("/caller/role", json!("settings")),
        ("/quarantined", json!(true)),
        ("/execution/defaults/effort", json!("low")),
        ("/execution/defaults/model", json!("other")),
        ("/evidence/mcp_artifacts", json!([])),
        ("/evidence/patch", json!(false)),
    ] {
        let mut wrong = response.clone();
        *wrong.pointer_mut(location).unwrap() = invalid;
        assert!(state.accept(&job, &input(wrong)).is_err());
        assert!(!state.connected);
    }
    state.accept(&job, &input(response)).unwrap();
    assert!(state.connected);
}

// The strict event check is the only one that returns this error.
const STRICT_REJECTION: &str = "event observation requires the turn-status resource";

// This worker passes every other discovery check. Only its advertised
// resources vary, so no other check can explain a rejection. The same valid
// start is then offered to the dispatch gate.
fn discover(observation: wait::Mode, resources: &[&str]) -> (Ledger, Result<()>, bool) {
    let job = task();
    let caps = json!({"assignment_id":job.assignment_id,"caller":{"role":"worker"},
        "quarantined":false,"coding_agent":{"id":"claude_code"},
        "execution":{"defaults":{"model":MODEL,"effort":"max"}},
        "evidence":{"patch":true,"mcp_artifacts":["turn_receipt"]},"resources":resources});
    let start = json!({"session_id":"session","request_id":"review","prompt":"review",
        "options":job.options()});
    let mut state = Ledger {
        observation,
        session: job.session_id.clone(),
        actions: vec![json!({"tool":"workspace_capabilities"})],
        ..Default::default()
    };
    let reply = ChatMessage::tool("discovery", caps.to_string());
    let outcome = state.accept(&job, &ModelRequest::new(MODEL, [reply]));
    let started = state.allow(&job, "turn_start", &start);
    (state, outcome, started)
}

#[test]
fn strict_events_reject_a_journal_only_worker_before_dispatch() {
    let (state, outcome, started) = discover(wait::Mode::Events, &["ade://workspace/events"]);
    assert_eq!(outcome.unwrap_err().to_string(), STRICT_REJECTION);
    assert!(!state.connected && !state.notifications);
    assert!(!started && !state.submitted);
}

#[test]
fn strict_events_reject_a_near_miss_of_the_turn_status_uri_before_dispatch() {
    let near_miss = format!("{}/", wait::SIGNAL);
    let (state, outcome, started) = discover(wait::Mode::Events, &[&near_miss]);
    assert_eq!(outcome.unwrap_err().to_string(), STRICT_REJECTION);
    assert!(!state.connected && !state.notifications);
    assert!(!started && !state.submitted);
}

#[test]
fn strict_events_connect_the_same_worker_once_it_offers_turn_status() {
    let (state, outcome, started) = discover(wait::Mode::Events, &[wait::SIGNAL]);
    outcome.unwrap();
    assert!(state.connected && state.notifications);
    assert!(started && state.submitted);
}

#[test]
fn default_automatic_mode_accepts_a_worker_without_subscriptions() {
    let (state, outcome, started) = discover(wait::Mode::default(), &[]);
    outcome.unwrap();
    assert!(state.observation == wait::Mode::Auto);
    assert!(state.connected && !state.notifications);
    assert!(started && state.submitted);
}

#[test]
fn a_refused_start_cannot_adopt_an_older_success_for_the_same_key() {
    for (action, key) in [("turn_start", "review"), ("check_start", "review-check")] {
        let job = Task {
            check: (action == "check_start").then(|| "ade-test-unit".into()),
            verify_snapshot: (action == "check_start").then(|| "a".repeat(64)),
            ..task()
        };
        for response in [
            r#"{"error":"request_conflict"}"#,
            "transport error",
            "{}",
            r#"{"session_id":"session","turn_id":"other","request_id":"unrelated","status":"succeeded"}"#,
        ] {
            let mut state = Ledger {
                connected: true,
                session: job.session_id.clone(),
                actions: vec![json!({"tool":action})],
                ..Default::default()
            };
            let start = if action == "turn_start" {
                json!({"session_id":"session","request_id":key,"prompt":"changed","options":job.options()})
            } else {
                json!({"session_id":"session","request_id":key,"target":"ade-test-unit"})
            };
            assert!(state.allow(&job, action, &start));
            let req = ModelRequest::new(MODEL, [ChatMessage::tool("begin", response)]);
            assert!(
                state.accept(&job, &req).is_err(),
                "{action} accepted {response}"
            );
            let past = json!({"session_id":"session","request_id":key,"view":"status"});
            assert!(!state.allow(&job, "turn_read", &past));
            assert!(!state.allow(&job, action, &start));
            assert!(
                state
                    .proof
                    .verify(&job, state.turn.as_deref(), state.check.as_deref())
                    .is_err()
            );
        }
    }
}
