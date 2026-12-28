#!/usr/bin/env python3
"""Optional local Chrome/Playwright test. Run after cargo build --locked."""

import json
import os
import subprocess
import tempfile
import time
from pathlib import Path

from playwright.sync_api import sync_playwright
from smoke import connect, finish

ROOT = Path(__file__).resolve().parents[1]


def check_icon(page):
    href = page.locator('link[rel="icon"]').get_attribute("href")
    assert href == (ROOT / "src/dashboard/ade-32.uri").read_text()
    assert page.evaluate("""async src => {
        const icon = new Image();
        icon.src = src;
        await icon.decode();
        return [icon.naturalWidth, icon.naturalHeight];
    }""", href) == [32, 32]


def check(browser, url, width):
    page = browser.new_page(viewport={"width": width, "height": 840}, reduced_motion="reduce")
    page.set_default_timeout(3500)
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))
    page.on(
        "request", lambda request: errors.append("unexpected request") if request.url != url else None
    )
    page.goto(url)
    check_icon(page)
    mark = page.locator(".brand > svg")
    assert mark.count() == 1 and mark.is_visible()
    box = mark.bounding_box()
    assert box["width"] == box["height"] == 25
    mobile = width <= 820
    nav = "#mobileTabs" if mobile else "#reviewTabs"
    assert page.locator(".agent").is_visible()
    assert page.locator(".answer-heading").count() == 1
    assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
    assert page.locator(".session").count() == 7
    assert "Retries now return" in page.locator("#transcript").inner_text()
    page.click('[data-action="prev"]')
    assert "The listener can lose" in page.locator("#transcript").inner_text()
    page.click('[data-tab="history"]')
    page.click('[data-turn="2"]')
    page.click(nav + ' [data-panel="changes"]')
    assert page.locator(".diff-line.add").count() == 11
    assert page.locator(".diff-line.rem").count() == 2
    page.locator(".file-title").first.click()
    assert not page.locator(".diff").first.is_visible()
    page.locator(".file-title").first.click()
    page.click(".test-row")
    assert "3 passed" in page.locator(".test-panel").inner_text()
    page.click(nav + ' [data-panel="details"]')
    assert "turn_receipt" in page.locator(".details").inner_text()
    if mobile:
        page.click('#mobileTabs [data-action="output"]')
    else:
        page.click('[data-action="expand"]')
        assert not page.locator("#console").is_visible()
        page.keyboard.press("Escape")
        assert page.locator("#console").is_visible()
        splitter = page.locator("#split")
        splitter.focus()
        before = splitter.bounding_box()["x"]
        page.keyboard.press("ArrowLeft")
        assert splitter.bounding_box()["x"] < before
    page.click('[data-action="theme"]')
    assert page.locator("html").get_attribute("data-theme") == "light"
    page.keyboard.press("Control+k")
    page.fill("#query", "SQLite")
    assert page.locator(".session").count() == 1
    page.locator(".session").first.click()
    assert "WAL snapshot" in page.locator("#transcript").inner_text()
    page.keyboard.press("Control+k")
    page.fill("#query", "")
    page.click('[data-filter="review"]')
    assert page.locator(".session").count() == 2
    page.click('[data-filter="active"]')
    assert page.locator(".session").count() == 0
    assert not errors, errors
    page.close()
    print(f"{width}px passed")


def check_updates(browser, root):
    """The same document should show progress before the answer and keep focus."""
    binary = Path(os.getenv("CARGO_TARGET_DIR", ROOT / "target")) / "debug/budeul-ade"
    subprocess.run(
        ["python3", ROOT / "scripts/workspace.py", "init", root, ROOT / "fixtures/claude.py"], check=True
    )
    config = root / "config.json"
    config.write_text(json.dumps({**json.loads(config.read_text()), "listen": "127.0.0.1:0"}))
    listener = subprocess.Popen([binary, "serve", "--config", config], stdout=subprocess.PIPE, text=True)
    try:
        url = listener.stdout.readline().strip().removeprefix("listening on ")
        assert url.startswith("http://127.0.0.1:")
        call = connect(url, (root / "client.token").read_text().strip())
        sid = call("session_open", request_id="dashboard")["session_id"]
        directory = root / "view"
        writer = subprocess.Popen(
            [binary, "dashboard", "--config", config, "--out", directory, "--watch"]
        )
        try:
            page = browser.new_page(viewport={"width": 1280, "height": 800})
            page.set_default_timeout(7500)
            for _ in range(100):
                if (directory / "watch.js").exists():
                    break
                time.sleep(0.025)
            page.goto((directory / "index.html").as_uri())
            page.locator("#transcript .empty").wait_for()
            mounted = page.evaluate("performance.timeOrigin")
            call("turn_start", session_id=sid, request_id="first", prompt="dashboard-live")
            page.get_by_text("Checking the execution lock.").wait_for()
            page.locator(".tool-event", has_text="Read").wait_for()
            assert not page.locator(".answer-heading").count()
            page.click('[data-action="theme"]')
            page.click('#reviewTabs [data-panel="details"]')
            (root / "work/release").touch()
            assert finish(call, sid, "first")["status"] == "succeeded"
            page.get_by_text("The execution lock is held by the supervisor.").wait_for()
            assert page.locator(".details").is_visible()
            assert page.locator("html").get_attribute("data-theme") == "light"
            assert page.evaluate("performance.timeOrigin") == mounted
            page.close()
            print("Live progress, final answer and view continuity passed")
        finally:
            writer.terminate()
            writer.wait(timeout=5)
    finally:
        (root / "work/release").touch()
        listener.terminate()
        listener.wait(timeout=5)


def check_operator(browser, root):
    """Use a separate workspace so a UI test never touches a real operator's session."""
    binary = Path(os.getenv("CARGO_TARGET_DIR", ROOT / "target")) / "debug/budeul-ade"
    subprocess.run(
        ["python3", ROOT / "scripts/workspace.py", "init", root, ROOT / "fixtures/claude.py"], check=True
    )
    config = root / "config.json"
    options = dict(json.loads(config.read_text()), listen="127.0.0.1:0", allow_followups=True,
                   tools="edit", execution={"models":{"quick":"sonnet"}, "profiles":{"review":{"permission_mode":"plan"},"explore":{"read_only":True}},
                   "extensions":{"guide":{"kind":"context","text":"public fixture guide"}}})
    config.write_text(json.dumps(options))
    ui = root / "console"
    listener = subprocess.Popen(
        [binary, "serve", "--config", config, "--ui", ui], stdout=subprocess.PIPE, text=True
    )
    page = browser.new_page(viewport={"width": 1300, "height": 820})
    page.set_default_timeout(8000)
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))
    lost = []
    review_ids = []

    def drop_first_reply(route):
        if route.request.post_data_json["name"] == "approval_respond":
            review_ids.append(route.request.post_data_json["arguments"].get("review_id"))
        if not lost and route.request.post_data_json["name"] == "turn_start":
            # Drop the response only after the server has committed the request.
            assert route.fetch().status == 200
            lost.append(True)
            route.abort()
        else:
            route.continue_()

    def send(text):
        page.fill("#draft", text)
        page.click("#submitTurn")

    try:
        assert listener.stdout.readline().startswith("listening on http://127.0.0.1:")
        page.goto((ui / "open.html").as_uri())
        page.locator(".starting").wait_for()
        check_icon(page)
        assert "#" not in page.url
        page.route("**/api", drop_first_reply)
        page.click("#newSession")
        assert page.locator("#chooseSessionFolder").is_hidden()
        assert page.locator("#sessionWorkspace").is_disabled()
        assert page.locator("#runMode option").all_text_contents() == ["dontAsk", "plan", "acceptEdits", "manual"]
        assert page.locator("#runEffort option").all_text_contents() == ["Effort", "low", "medium", "high", "xhigh", "max"]
        page.select_option("#sessionModel", "quick")
        page.fill("#sessionName", "콘솔 검증")
        page.click("#createSession")
        page.locator("#title", has_text="콘솔 검증").wait_for()
        page.locator("#runModel option", has_text="quick").wait_for(state="attached")
        page.click("#executionSettings")
        assert page.input_value("#cfgModel") == "quick"
        assert page.locator("#cfgMode option[value=acceptEdits]").inner_text() == "acceptEdits"
        page.select_option("#cfgProfile","explore")
        page.locator("#cfgMode option[value=manual]").wait_for(state="detached")
        assert page.locator("#cfgMode option[value=acceptEdits]").count()==0
        page.click("#saveSettings")
        page.locator("#runMode option[value=manual]").wait_for(state="detached")
        assert page.locator("#runMode option[value=acceptEdits]").count()==0
        page.click("#executionSettings")
        page.select_option("#cfgProfile","review")
        page.locator("#cfgMode option[value=manual]").wait_for(state="attached")
        page.locator("#chooseSettings").set_input_files({"name":"settings.json","mimeType":"application/json",
            "buffer":b'{"model":"quick","effortLevel":"high","env":{"SECRET":"do-not-emit"}}'})
        page.locator("#settingsMessage", has_text="2 settings").wait_for()
        page.click("#extensionsPanel summary")
        page.check("#extensionList input")
        page.click("#saveSettings")
        page.locator("#runModel option",has_text="Default model").wait_for(state="detached")
        page.locator("#runMode option[value=manual]").wait_for(state="attached")
        page.reload()
        page.click("#executionSettings")
        assert page.input_value("#cfgProfile") == "review"
        assert page.input_value("#cfgModel") == "quick"
        assert page.input_value("#cfgEffort") == "high"
        assert page.is_checked("#extensionList input")
        if screenshots := os.environ.get("ADE_QA_OUTPUT"):
            page.screenshot(path=Path(screenshots)/"settings.png")
        page.click("#resetSettings")
        page.click("#saveSettings")
        page.locator("#runModel option", has_text="Default model").first.wait_for(state="attached")
        page.click("#manageWorkspace")
        page.select_option("#policyProfile","*")
        page.fill("#profileName","qa-review")
        page.select_option("#policyModel","quick")
        page.select_option("#policyEffort","low")
        page.select_option("#policyMode","plan")
        if screenshots:
            page.screenshot(path=Path(screenshots)/"workspace.png")
        page.click("#savePolicy")
        page.locator("#cfgProfile").wait_for(state="attached")
        page.click("#executionSettings")
        page.locator("#cfgProfile option[value=qa-review]").wait_for(state="attached")
        page.click("#openWorkspacePolicy")
        page.select_option("#policyProfile","qa-review")
        assert page.input_value("#policyMode")=="plan"
        page.click("#deleteProfile")
        page.locator("#workspacePolicy").wait_for(state="hidden")
        send("wait")
        page.locator(".agent .status", has_text="Running").wait_for()
        # running means the supervisor claimed the request. The fixture may
        # still be starting when the first browser status response arrives.
        for _ in range(150):
            if (root / "work/pids").exists():
                break
            time.sleep(0.025)
        assert lost and (root / "work/launches").read_text().splitlines() == ["launch"]
        send("withdraw me")
        page.locator("#withdraw").wait_for()
        page.reload()
        page.click("#withdraw")
        page.locator("#withdraw").wait_for(state="hidden")
        send("follow")
        page.locator("#withdraw").wait_for()
        (root / "work/release").touch()
        page.locator("#transcript", has_text="wait -> follow").wait_for()
        assert (root / "work/launches").read_text().splitlines() == ["launch", "launch"]
        page.click("#closeSession")
        page.click("#confirmClose")
        page.locator("#closeSession").wait_for(state="hidden")
        (root / "work/release").unlink()
        page.set_viewport_size({"width": 390, "height": 820})
        # Sending from a closed conversation explicitly starts a fresh session.
        send("wait")
        page.locator(".agent .status", has_text="Running").wait_for()
        send("never run")
        page.locator("#withdraw").wait_for()
        page.click("#cancelTurn")
        page.locator(".agent .status", has_text="Cancelled").wait_for()
        assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
        assert (root / "work/launches").read_text().splitlines() == ["launch"] * 3
        page.select_option("#runMode","manual")
        send("request a write")
        page.locator("#toolApproval", has_text="review.txt").wait_for()
        page.locator(".review-diff .added", has_text="PRIVATE_INPUT").wait_for()
        assert not page.locator("#transcript",has_text="PRIVATE_INPUT").count()
        assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
        if screenshots:
            page.screenshot(path=Path(screenshots)/"approval.png")
        page.click('[data-choice="allow"]')
        page.locator("#transcript",has_text="approved").wait_for()
        assert (root/"work/review.txt").read_text()=="approved"
        assert len(review_ids)==1 and isinstance(review_ids[0],str) and len(review_ids[0])==64
        (root / "lease.json").unlink()
        page.locator("#controlBanner", has_text="접근 권한").wait_for()
        assert page.locator("#draft").is_disabled()
        assert not errors, errors
        print("Operator console replay, follow-up, withdrawal, close, cancel and revocation passed")
    finally:
        page.close()
        (root / "work/release").touch()
        listener.terminate()
        listener.wait(timeout=8)


def check_profiles(browser, root):
    binary = Path(os.getenv("CARGO_TARGET_DIR", ROOT / "target")) / "debug/budeul-ade"
    subprocess.run(["python3", ROOT / "scripts/workspace.py","init",root,ROOT / "fixtures/claude.py","--ephemeral-port"],check=True)
    cfg=root/"config.json"
    cfg.write_text(json.dumps({**json.loads(cfg.read_text()), "worker_features":["settings"]}))
    before=cfg.read_bytes()
    listener=subprocess.Popen([binary,"serve","--config",cfg,"--ui",root/"console"],stdout=subprocess.PIPE,text=True)
    page=browser.new_page(viewport={"width":1160,"height":770})
    page.set_default_timeout(6000)
    errors=[]
    page.on("pageerror",lambda error: errors.append(str(error)))
    try:
        address=listener.stdout.readline().strip().removeprefix("listening on ")
        assert address.startswith("http://127.0.0.1:")
        call=connect(address,(root/"client.token").read_text().strip())
        sid=call("session_open",request_id="legacy")["session_id"]
        page.goto((root/"console/open.html").as_uri())
        page.click("#manageWorkspace")
        page.check('#builtinModels input[value=sonnet]')
        page.select_option("#policyModel","sonnet")
        page.click("#savePolicy")
        page.locator("#runModel option",has_text="sonnet").first.wait_for(state="attached")
        assert call("session_settings",session_id=sid)["effective"]["model"]=="sonnet"
        assert call("workspace_settings")["can_manage"] is False
        assert cfg.read_bytes()==before
        page.reload()
        page.click("#manageWorkspace")
        page.locator('#builtinModels input[value=sonnet]').wait_for()
        assert page.is_checked('#builtinModels input[value=sonnet]')
        assert page.input_value("#policyModel")=="sonnet"
        page.click("#clearPolicy")
        page.click("#clearPolicy")
        page.locator("#runModel option",has_text="Default model").first.wait_for(state="attached")
        assert call("workspace_settings")["revision"]==2
        assert not errors,errors
        print("Existing workspace alias, defaults and reset through operator and MCP passed")
    finally:
        page.close()
        listener.terminate()
        listener.wait(timeout=8)


def check_personal_catalog(browser,root):
    binary=Path(os.getenv("CARGO_TARGET_DIR", ROOT / "target"))/"debug/budeul-ade"
    subprocess.run(["python3",ROOT/"scripts/workspace.py","local",root,ROOT/"fixtures/claude.py","--ephemeral-port"],check=True)
    cfg=root/"config.json"
    prefs=root/"settings.json"
    model="claude-fable-5-2[1m]"
    prefs.write_text(json.dumps({"model":model, "permissions":{"defaultMode":"plan"},
        "modelSettings":{"claude-fable-5-2":{"effortLevel":"xhigh"},"claude-sonnet-5-6":{"effortLevel":"medium"}},
        "hooks":"CANARY","mcpServers":"CANARY","env":{"SECRET":"CANARY"}}))
    prefs.chmod(0o600)
    cfg.write_text(json.dumps(dict(json.loads(cfg.read_bytes()),tools="edit",model_discovery=True,
        claude_settings=True,claude_settings_file=str(prefs.resolve()),execution={"auto":True})))
    page=browser.new_page(viewport={"width":1300,"height":820})
    errors=[]
    page.set_default_timeout(8000)
    page.on("pageerror",lambda e:errors.append(str(e)))
    ui=root/"console"
    listener=subprocess.Popen([binary,"serve","--config",cfg,"--ui",ui],stdout=subprocess.PIPE,text=True)
    try:
        assert listener.stdout.readline().startswith("listening on http://127.0.0.1:")
        page.goto((ui/"open.html").as_uri())
        page.click("#newSession")
        assert page.locator("#sessionModel option").first.inner_text()=="Fable 5.2 [1m] · Default"
        assert page.locator("#sessionModelHint").inner_text()=="claude-fable-5-2"
        if output:=os.environ.get("ADE_QA_OUTPUT"):
            page.screenshot(path=Path(output)/"personal-model.png")
        page.fill("#sessionName","Personal profile")
        page.click("#createSession")
        page.locator("#title",has_text="Personal profile").wait_for()
        assert page.locator("#runModel option").first.inner_text()=="Fable 5.2 [1m]"
        assert page.locator("#runMode option").first.inner_text()=="plan"
        assert page.locator("#runEffort option").all_text_contents()==["xhigh","low","max"]
        assert not page.locator("#runMode option[value=auto]").count()
        page.select_option("#runModel","sonnet")
        page.locator("#runMode option[value=auto]").wait_for(state="attached")
        assert page.locator("#runEffort option").all_text_contents()==["medium","low"]
        page.select_option("#runModel","future")
        assert page.locator("#runEffort").is_disabled()
        page.select_option("#runModel","")
        page.locator("#runMode option[value=auto]").wait_for(state="detached")
        page.click("#executionSettings")
        page.locator("#cfgMode option[value=manual]").wait_for(state="attached")
        assert page.locator("#cfgEffort option").all_text_contents()==["xhigh · Default","low","xhigh","max"]
        page.select_option("#cfgModel","sonnet")
        page.locator("#cfgMode option[value=auto]").wait_for(state="attached")
        assert page.locator("#cfgEffort option").all_text_contents()==["medium · Default","low","medium"]
        page.locator("#chooseSettings").set_input_files({"name":"settings.json","mimeType":"application/json","buffer":prefs.read_bytes()})
        page.locator("#settingsMessage",has_text="3 settings").wait_for()
        assert page.input_value("#cfgEffort")=="xhigh" and page.input_value("#cfgModel")==model
        before=len((root/"data/probe-count").read_text().splitlines())
        page.click("#refreshModels")
        page.locator("#refreshModels:enabled").wait_for()
        assert page.input_value("#cfgEffort")=="xhigh" and page.input_value("#cfgModel")==model
        assert len((root/"data/probe-count").read_text().splitlines())==before+1
        assert "CANARY" not in page.content()
        if output:
            page.screenshot(path=Path(output)/"personal-settings.png")
        page.click("#openWorkspacePolicy")
        page.locator("#policyModel option[value=sonnet]").wait_for(state="attached")
        page.select_option("#policyModel","sonnet")
        assert page.locator("#policyEffort option").all_text_contents()==["Inherit","low","medium"]
        page.click("#cancelPolicy")
        saved=prefs.read_bytes()
        prefs.write_text("{broken")
        page.locator("#controlBanner",has_text="settings.json").wait_for()
        assert page.locator("#newSession").is_disabled()
        assert page.locator("#title").inner_text()=="Personal profile"
        prefs.write_bytes(saved)
        page.locator("#newSession:enabled").wait_for()
        assert not (root/"work/launches").exists()
        assert not errors,errors
        print("Personal catalog, model-specific Effort, safe import, refresh, profile and session controls passed")
    finally:
        page.close()
        listener.terminate()
        listener.wait(timeout=8)


def main():
    with tempfile.TemporaryDirectory() as tmp, sync_playwright() as driver:
        demo = Path(tmp) / "view"
        subprocess.run(["python3", ROOT / "scripts/smoke.py", "--dashboard", demo], check=True)
        assert (ROOT / "src/dashboard/ade.svg").read_text() in (demo / "index.html").read_text()
        browser = driver.chromium.launch(channel="chrome", headless=True)
        try:
            for width in (1440, 1280, 1130, 1024, 834, 768, 390, 320):
                check(browser, (demo / "index.html").as_uri(), width)
            check_updates(browser, Path(tmp) / "live")
            check_operator(browser, Path(tmp) / "operator")
            check_profiles(browser,Path(tmp)/"legacy")
            check_personal_catalog(browser,Path(tmp).resolve()/"personal")
        finally:
            browser.close()


if __name__ == "__main__":
    main()
