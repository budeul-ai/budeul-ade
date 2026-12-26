use super::*;

#[tokio::test]
async fn followup_promotion_is_atomic_with_parent_success_and_survives_listener_loss() {
    for mode in ["success", "withdraw", "handoff", "cancel", "lost"] {
        let mut host = Host::configured(|cfg| cfg["allow_followups"] = json!(true));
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
