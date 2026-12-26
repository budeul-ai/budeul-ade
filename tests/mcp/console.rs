use super::*;

struct Browser {
    http: reqwest::Client,
    origin: String,
    ticket: String,
}

impl Browser {
    fn connect(host: &mut Host) -> Self {
        let dir = host.root.path().join(Uuid::new_v4().to_string());
        host.start_with_ui(Some(&dir));
        let path = dir.join("open.html");
        for (file, mode) in [(&dir, 0o700), (&path, 0o600)] {
            assert_eq!(
                fs::metadata(file).unwrap().permissions().mode() & 0o777,
                mode
            );
        }
        let file = fs::read_to_string(path).unwrap();
        assert!(!file.contains(&host.token) && !file.contains(SETUP_TOKEN));
        let link = file
            .split_once("location.replace(\"")
            .unwrap()
            .1
            .split('"')
            .next()
            .unwrap();
        let (origin, ticket) = link.split_once("/#").unwrap();
        assert!(origin.starts_with("http://127.0.0.1:"));
        Self {
            http: reqwest::Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(5))
                .build()
                .unwrap(),
            origin: origin.to_owned(),
            ticket: ticket.to_owned(),
        }
    }

    fn request(&self, name: &str, args: Value) -> reqwest::RequestBuilder {
        self.http
            .post(format!("{}/api", self.origin))
            .json(&json!({"name":name,"arguments":args}))
    }

    fn post(&self, name: &str, args: Value) -> reqwest::RequestBuilder {
        self.request(name, args)
            .header("Origin", &self.origin)
            .header("x-ade-console", &self.ticket)
    }

    async fn call(&self, name: &str, args: Value) -> Value {
        let response = self.post(name, args).send().await.unwrap();
        assert_eq!(response.status(), 200, "{name}");
        assert_eq!(response.headers()["cache-control"], "no-store");
        let value: Value = response.json().await.unwrap();
        assert!(!value.to_string().contains("CANARY"));
        value
    }
}

#[tokio::test]
async fn console_is_local_separate_and_fenced_by_the_current_lease() {
    let mut host = Host::subscription();
    let ui = Browser::connect(&mut host);
    let page = ui.http.get(&ui.origin).send().await.unwrap();
    assert_eq!(page.headers()["x-frame-options"], "DENY");
    assert_eq!(page.headers()["referrer-policy"], "no-referrer");
    let html = page.text().await.unwrap();
    for hidden in [&host.token, &ui.ticket, SETUP_TOKEN] {
        assert!(!html.contains(hidden));
    }
    assert_eq!(
        post(&host.url, &ui.ticket).send().await.unwrap().status(),
        401
    );
    let state = || ui.request("state", json!({}));
    for (request, status) in [
        (state(), 403),
        (
            state()
                .header("Origin", "null")
                .header("x-ade-console", &ui.ticket),
            403,
        ),
        (
            state()
                .header("Origin", "https://example.org")
                .header("x-ade-console", &ui.ticket),
            403,
        ),
        (
            state()
                .header("Origin", &ui.origin)
                .header("x-ade-console", &host.token),
            401,
        ),
        (
            ui.post("state", json!({})).header("Host", "evil.invalid"),
            403,
        ),
        (
            ui.post("state", json!({}))
                .header("Sec-Fetch-Site", "cross-site"),
            403,
        ),
        (
            ui.post("state", json!({}))
                .header("x-ade-console", &ui.ticket),
            401,
        ),
        (ui.post("check_start", json!({})), 400),
        (
            ui.post(
                "session_open",
                json!({"request_id":"test","workspace":"outside"}),
            ),
            400,
        ),
    ] {
        assert_eq!(request.send().await.unwrap().status(), status);
    }
    let content = ui.call("state", json!({})).await;
    assert_eq!(content["sessions"], json!([]));
    let rev = &content["revision"];
    assert_eq!(
        ui.post("state", json!({"revision":rev}))
            .send()
            .await
            .unwrap()
            .status(),
        204
    );
    let browser_session = ui
        .call(
            "session_open",
            json!({"request_id":"s","label":"프로젝트 리뷰"}),
        )
        .await;
    let c = host.client(false).await;
    assert_eq!(browser_session["session_id"], open(&c, "s").await);
    host.token = Uuid::new_v4().to_string();
    host.issue(2, now() + 90);
    for action in ["state", "session_open", "turn_start", "turn_cancel"] {
        assert_eq!(
            ui.post(action, json!({"request_id":"stale"}))
                .send()
                .await
                .unwrap()
                .status(),
            401
        );
    }
    let new = Browser::connect(&mut host);
    assert_ne!(new.ticket, ui.ticket);
    let state = new.call("state", json!({})).await;
    assert_eq!(state["sessions"].as_array().unwrap().len(), 1);
    assert_eq!(state["sessions"][0]["label"], "프로젝트 리뷰");
    assert!(!host.work("launches").exists());
}

#[tokio::test]
async fn console_and_mcp_share_replay_cancellation_and_followup_ownership() {
    let mut host = Host::configured(|cfg| cfg["allow_followups"] = json!(true));
    let ui = Browser::connect(&mut host);
    let client = host.client(true).await;
    let sid = open(&client, "cli").await;
    let start_args = json!({"session_id":sid,"request_id":"first","prompt":"wait"});
    let first = ui.call("turn_start", start_args.clone()).await;
    let tid = &first["turn_id"];
    host.pids().await;
    assert_eq!(ui.call("turn_start", start_args).await["turn_id"], *tid);
    assert_eq!(start(&client, &sid, "first", "wait").await["turn_id"], *tid);
    let mut queue = json!({"action":"queue","session_id":sid,"turn_id":tid,
        "request_id":"followup-private","prompt":"never show private input"});
    ui.call("turn_followup", queue.clone()).await;
    let state = ui.call("state", json!({})).await;
    assert!(!state.to_string().contains("private"));
    let tag = &state["sessions"][0]["turns"][0]["pendingTag"];
    let withdraw = json!({"session_id":sid,"turn_id":tid,"pendingTag":tag});
    assert_eq!(
        ui.call("withdraw", withdraw.clone()).await["delivery"],
        "withdrawn"
    );
    queue["request_id"] = json!("replacement");
    call(&client, "turn_followup", queue.clone()).await;
    assert_eq!(
        ui.post("withdraw", withdraw).send().await.unwrap().status(),
        400
    );
    assert_eq!(
        ui.call("turn_cancel", json!({"session_id":sid,"turn_id":tid}))
            .await["status"],
        "cancelling"
    );
    assert_eq!(finish(&client, &sid, "first").await["status"], "cancelled");
    queue["action"] = json!("status");
    queue.as_object_mut().unwrap().remove("prompt");
    assert_eq!(
        call(&client, "turn_followup", queue).await["delivery"],
        "discarded"
    );
    assert_eq!(host.launches(), 1);
}
