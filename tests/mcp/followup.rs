use super::*;

#[tokio::test]
async fn followup_promotion_is_atomic_with_parent_success_and_survives_listener_loss() {
    for mode in ["success", "withdraw", "handoff", "cancel", "lost"] {
        let mut host = Host::configured(|cfg| {
            cfg["worker_features"] = json!(["sessions"]);
            cfg["allow_followups"] = json!(true);
        });
        let c = host.client(true).await;
        let sid = open(&c, "s").await;
        let parent = start(&c, &sid, "first", "wait").await;
        let [supervisor, ..] = host.pids().await;
        let mut args = json!({"session_id":sid,"turn_id":parent["turn_id"],"request_id":"second",
            "action":"immediate","prompt":"correction"});
        rejected(&c, "turn_followup", args.clone(), "live_input_unsupported").await;
        args["action"] = json!("queue");
        let pending = call(&c, "turn_followup", args.clone()).await;
        assert_eq!(pending["delivery"], "pending");
        host.start();
        let c = host.client(false).await;
        assert_eq!(pending, call(&c, "turn_followup", args.clone()).await);
        args["prompt"] = json!("different");
        rejected(&c, "turn_followup", args.clone(), "request_conflict").await;
        args.as_object_mut().unwrap().remove("prompt");
        match mode {
            "withdraw" => {
                args["action"] = json!("withdraw");
                assert_eq!(
                    call(&c, "turn_followup", args.clone()).await["delivery"],
                    "withdrawn"
                );
            }
            "cancel" => {
                call(
                    &c,
                    "turn_cancel",
                    json!({"session_id":sid,"turn_id":parent["turn_id"]}),
                )
                .await;
            }
            "handoff" => {
                host.token = Uuid::new_v4().to_string();
                host.issue(2, now() + 100);
            }
            "lost" => kill(Pid::from_raw(supervisor), Signal::SIGKILL).unwrap(),
            _ => (),
        }
        let c = host.client(true).await;
        if mode != "cancel" {
            fs::write(host.work("release"), "go").unwrap();
        }
        let first = finish(&c, &sid, "first").await;
        args["action"] = json!("status");
        let status = call(&c, "turn_followup", args.clone()).await;
        if mode == "success" {
            assert_eq!(status["delivery"], "scheduled");
            let second = finish(&c, &sid, "second").await;
            assert_eq!(second["turn_id"], status["next_turn_id"]);
            assert_eq!(second["answer"], "wait -> correction");
            assert_eq!(host.launches(), 2);
        } else {
            if mode == "lost" {
                assert_eq!(first["status"], "unknown");
                assert_eq!(
                    call(&c, "session_list", json!({})).await["quarantined"],
                    true
                );
            }
            assert_eq!(
                status["delivery"],
                if mode == "withdraw" {
                    "withdrawn"
                } else {
                    "discarded"
                }
            );
            assert_eq!(host.launches(), 1);
        }
        args["action"] = json!("queue");
        args["prompt"] = json!("late");
        args["request_id"] = json!("late");
        rejected(&c, "turn_followup", args, "turn_not_running").await;
        assert!(
            !fs::read_dir(host.root.path().join("data"))
                .unwrap()
                .any(|f| f
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with("pending-"))
        );
    }
}

#[tokio::test]
async fn a_cli_announcing_live_input_cannot_enable_an_unconfirmed_delivery_mode() {
    let host = Host::new();
    let c = host.client(false).await;
    let sid = open(&c, "live").await;
    let parent = start(&c, &sid, "first", "live-fixture").await;
    host.pids().await;
    let mut args = json!({"session_id":sid,"turn_id":parent["turn_id"],"request_id":"second",
        "action":"immediate","prompt":"correction"});
    rejected(&c, "turn_followup", args.clone(), "live_input_unsupported").await;
    args["action"] = json!("queue");
    rejected(&c, "turn_followup", args, "queue_disabled").await;
    fs::write(host.work("release"), "done").unwrap();
    let done = finish(&c, &sid, "first").await;
    assert_eq!(done["answer"], "live-fixture");
    assert_eq!(host.launches(), 1);
}

#[tokio::test]
async fn completion_racing_a_correction_never_redirects_or_starts_twice() {
    for round in 0..4 {
        let h = Host::configured(|cfg| cfg["allow_followups"] = json!(true));
        let c = h.client(round % 2 == 0).await;
        let sid = open(&c, "session").await;
        let parent = start(&c, &sid, "job", "wait").await;
        h.pids().await;
        let args = json!({"session_id":sid,"turn_id":parent["turn_id"],"request_id":"correction","action":"queue","prompt":"correction"});
        let client=post(&h.url,&h.token).json(&json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"turn_followup","arguments":args}}));
        let release = async {
            tokio::task::yield_now().await;
            fs::write(h.work("release"), "go").unwrap();
        };
        let (response, _) = tokio::join!(client.send(), release);
        let body: Value = response.unwrap().json().await.unwrap();
        let result = &body["result"]["structuredContent"];
        assert_eq!(finish(&c, &sid, "job").await["status"], "succeeded");
        if result["error"] == "turn_not_running" {
            assert_eq!(h.launches(), 1);
            rejected(&c, "turn_followup", args, "turn_not_running").await;
        } else {
            assert_eq!(result["delivery"], "pending");
            let child = finish(&c, &sid, "correction").await;
            let replay = call(&c, "turn_followup", args).await;
            assert_eq!(child["turn_id"], replay["next_turn_id"]);
            assert_eq!(child["answer"], "wait -> correction");
            assert_eq!(h.launches(), 2);
        }
    }
}
