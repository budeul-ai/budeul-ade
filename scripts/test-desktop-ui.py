#!/usr/bin/env python3
"""Optional Chrome test of the bundled operator page. Rust tests cover the real bridge."""
import os
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

PAGE = Path(__file__).resolve().parents[1] / "desktop/web/index.html"

BRIDGE = """
const fake = window.fake = { entries: [
  {key:"demo",name:"Playground",folder:"/Users/demo/projects/playground",attached:false,editable:true},
  {key:"review",name:"<StoneTread>",attached:true}
], calls: [], opened: [] };
const read = name => JSON.parse(localStorage.getItem("fixture:"+name));
const save = (name, value) => localStorage.setItem("fixture:"+name,JSON.stringify(value));
const snapshotFor = key => {
  const titles = key==="demo" ? ["Latest", "Kanban"] : ["Review"];
  const sessions = titles.map((label,i) => ({
      id:key+i, label, closed:false, number:i+1, turns:[]
  }));
  for (const entry of fake.opened.filter(item=>item.key===key))
    sessions.unshift({id:entry.id,label:entry.args.label,closed:false,number:3,turns:[]});
  sessions.sort((a,b)=>Number(b.id===read(key))-Number(a.id===read(key)));
  const execution = {models:key==="demo"?["sonnet","opus"]:key==="picked"?["haiku","sonnet","opus","claude-fable-5-2[1m]"]:[],efforts:["low","high"],
    permission_modes:["plan","dontAsk"],defaults:{permission_mode:"dontAsk"},profiles:{}};
  return {sessions, execution, workspace:key, generation:1, revision:"initial", access:"read",
      at:Math.floor(Date.now()/1000),quarantined:false};
};
window.__TAURI__ = {core:{Channel:class {},invoke: async (name, args={}) => {
  fake.calls.push([name,args]);
  if(name==="workspaces") return fake.entries;
  if(name==="pending_reviews") return fake.waiting || [];
  if(name==="answer_approval" && args.id==="login") {
    fake.loginReply=args.choice;
    fake.resumeLogin();
    return;
  }
  if(name==="discard_session_folder") return;
  if(name==="pick_session_folder") {
    if(fake.cancelPicker) throw "dismissed";
    if(fake.login) {
      const prompt={title:"Claude Code authentication",action:"Use Claude Code login",chooseLogin:true,details:"Trusted CLI"};
      await new Promise(resolve=>{
        fake.resumeLogin=resolve;
        args.approval.onmessage({id:"login",prompt});
      });
    }
    const id="claude-fable-5-2[1m]";
    return {key:"folder-ticket",name:"New <Project>",folder:"/Users/demo/projects/New <Project>",
      models:["haiku","sonnet","opus",id],defaultModel:id,modelCatalog:{available:true,
      models:[{value:id,display_name:"Fable 5.2 [1m]",resolved_model:"claude-fable-5-2",efforts:["low","xhigh","max"]}]}};

  }
  if(name==="disconnect"){
    delete fake.entries.find(e=>e.key===args.key).instance;
    return;
  }
  if(name==="edit_workspace"){
    if (args.alias===null) fake.entries=fake.entries.filter(e=>e.key!==args.key);
    else fake.entries.find(e=>e.key===args.key).name=args.alias;
    return;
  }
  if(name==="answer_approval"){
    if(args.id!=="one-shot") throw "dismissed";
    fake.answer=args.choice;
    fake.dismiss("dismissed");
    return;
  }
  if(name==="connect"){
    if(args.kind==="local") return new Promise((resolve,reject)=>{
      fake.dismiss=reject;
      args.approval.onmessage({id:"one-shot",prompt:{
        title:"이 설정으로 ADE를 실행할까요?",
        details:"작업 공간  <Example>\\n접근 권한  읽기 전용",
        action:"읽기 전용으로 열기"
      }});
    });
    if(args.kind==="session-folder") {
      if(args.key!=="folder-ticket") throw "invalid_selection";
      if(fake.cancelSetup) throw "dismissed";
      fake.entries.push({key:"picked",name:"New <Project>",folder:"/Users/demo/projects/New <Project>",attached:false});
      args.key="picked";
    }
    const key=args.key||read("active")||"demo";
    if(fake.fail===key) throw "offline";
    save("active",key);
    const item=fake.entries.find(e=>e.key===key);
    item.instance ??= crypto.randomUUID();
    const id=fake.view=crypto.randomUUID();
    return {id,key,folder:item.folder,instance:item.instance,attached:key==="review",initial:snapshotFor(key)};
  }
  if(name==="operation" && args.name==="session_open"){
    if(args.id!==fake.view) throw "stale_connection";
    const id=crypto.randomUUID();
    fake.opened.push({id,key:read("active"),args:args.args});
    return {session_id:id};
  }
  if(name==="remember_selection") {save(read("active"),args.sessionId);return;}
  if(name==="operation" && args.name==="state") {
    if(fake.nextError) {
      const error=fake.nextError;
      fake.nextError=null;
      throw error;
    }
    if(fake.defer) return new Promise(resolve=>{fake.release=resolve;});
    if(args.args.revision) return null;
    return snapshotFor(read("active"));
  }
  if(name==="operation" && args.name==="turn_start") throw "offline";
  if(name==="operation" && args.name==="turn_read") return {status:"succeeded",turn_id:"recovered"};
  throw Error("Unexpected call: "+name);
}}};
"""


def mount_page(page):
    # Serve local files as ES modules at a synthetic origin. No network access.
    def asset(route):
        filename = route.request.url.rsplit("/", 1)[-1]
        assert filename in {p.name for p in PAGE.parent.iterdir() if p.is_file()}
        route.fulfill(path=PAGE.parent / filename)
    page.route("http://127.0.0.1:28763/**", asset)
    page.goto("http://127.0.0.1:28763/index.html")


def verify(browser, width):
    page = browser.new_page(viewport={"width": width, "height": 680}, reduced_motion="reduce")
    page.set_default_timeout(3500)
    errors = []
    page.on("pageerror", lambda err: errors.append(str(err)))
    page.add_init_script(BRIDGE)
    mount_page(page)
    title = page.locator("#title")
    expect(title).to_have_text("Latest")
    if width <= 1120:
        page.click('[data-action="sidebar"]')
    page.locator(".session", has_text="Kanban").click()
    expect(title).to_have_text("Kanban")
    page.reload()
    expect(title).to_have_text("Kanban")
    page.click("#chooseWorkspace")
    page.click('[data-source="local"]')
    sheet = page.locator("#approvalSheet")
    expect(sheet).to_be_visible()
    expect(sheet.locator("dd")).to_have_count(2)
    expect(sheet).to_contain_text("<Example>")
    expect(sheet.locator('[data-reply="cancel"]')).to_be_focused()
    page.keyboard.press("Escape")
    expect(sheet).not_to_be_visible()
    page.wait_for_function("fake.answer==='cancel'")
    expect(title).to_have_text("Kanban")
    entries = page.locator(".recent-entry")
    expect(entries).to_have_count(2)
    assert not page.locator("#recentList stonetread").count()
    assert page.locator("#desktopConnect").evaluate("d=>d.scrollWidth<=d.clientWidth")
    page.get_by_role("button", name="<StoneTread> 관리").click()
    page.fill("#workspaceAlias", "Review repo")
    page.locator("#editWorkspace .primary").click()
    expect(entries.nth(1)).to_contain_text("Review repo")
    page.evaluate("fake.fail='review'")
    entries.nth(1).locator("button").first.click()
    expect(page.locator(".connect-error")).to_be_visible()
    page.click("#dismissConnect")
    expect(title).to_have_text("Kanban")
    draft = page.locator("#draft")
    page.select_option("#runModel","sonnet")
    page.select_option("#runMode","plan")
    page.select_option("#runEffort","high")
    draft.fill("unsent for A")
    page.evaluate("fake.fail=null;fake.defer=true;document.dispatchEvent(new Event('visibilitychange'))")
    page.wait_for_function("!!fake.release")

    def switch(index):
        page.click("#chooseWorkspace")
        entries.nth(index).locator("button").first.click()

    switch(1)
    expect(title).to_have_text("Review")
    expect(draft).to_have_value("")
    page.evaluate("fake.defer=false;fake.release({error:'lease_changed'})")
    expect(draft).to_be_enabled()
    expect(page.locator("#runModel")).to_be_disabled()
    expect(page.locator("#runMode")).to_have_value("")
    draft.fill("unsent for B")
    switch(0)
    expect(title).to_have_text("Kanban")
    expect(draft).to_have_value("unsent for A")
    page.evaluate("fake.waiting=[{key:'review',name:'Review repo',instance:fake.entries[1].instance,count:2}]")
    expect(page.locator("#workspaceApprovals")).to_contain_text("Review repo",timeout=6000)
    page.evaluate("fake.waiting=[]")
    expect(page.locator("#workspaceApprovals")).to_be_hidden(timeout=6000)
    expect(page.locator("#runMode")).to_have_value("plan")
    page.click("#submitTurn")
    expect(draft).to_have_value("")
    commands = page.evaluate("fake.calls.filter(([n])=>n==='operation').map(([,a])=>a)")
    starts = [c for c in commands if c["name"] == "turn_start"]
    reads = [c for c in commands if c["name"] == "turn_read"]
    assert len(starts) == len(reads) == 1
    assert starts[0]["args"]["options"] == {"model":"sonnet","effort":"high","permission_mode":"plan"}
    assert starts[0]["args"]["request_id"] == reads[0]["args"]["request_id"]
    switch(1)
    expect(draft).to_have_value("unsent for B")
    page.click("#chooseWorkspace")
    page.get_by_role("button", name="Playground 관리").click()
    page.click("#disconnectWorkspace")
    page.click("#disconnectWorkspace")
    expect(entries.nth(0)).to_contain_text("미연결")
    page.click("#dismissConnect")
    expect(title).to_have_text("Review")
    assert "unsent" not in page.evaluate("JSON.stringify(localStorage)+JSON.stringify(sessionStorage)")
    page.evaluate("fake.nextError='offline';document.dispatchEvent(new Event('visibilitychange'))")
    expect(draft).to_be_disabled()
    expect(draft).to_be_enabled(timeout=6000)
    expect(draft).to_have_value("unsent for B")
    page.evaluate("fake.nextError='profile_changed';document.dispatchEvent(new Event('visibilitychange'))")
    expect(page.locator("#desktopConnect")).to_be_visible()
    expect(page.locator(".connect-error")).to_contain_text("파일이 변경")
    expect(draft).to_have_value("")
    expect(page.locator("#sessions .session")).to_have_count(0)
    entries.nth(1).locator("button").first.click()
    expect(title).to_have_text("Review")
    expect(draft).to_have_value("")
    assert page.evaluate("fake.calls.filter(([,a])=>a.name==='turn_start').length") == 1
    assert not errors, errors
    page.close()
    print(f"Desktop bookmarks and session restore at {width}px passed")


def session_picker(browser, width):
    page = browser.new_page(viewport={"width":width,"height":680}, reduced_motion="reduce")
    page.set_default_timeout(4000)
    errors = []
    page.on("pageerror", lambda e: errors.append(str(e)))
    page.add_init_script(BRIDGE)
    mount_page(page)
    expect(page.locator("#title")).to_have_text("Latest")
    page.fill("#draft", "only for the original project")
    page.evaluate("desktopAction('new')")
    expect(page.locator("#sessionPath")).to_have_text("/Users/demo/projects/playground")
    page.fill("#sessionName", "Review the scheduler")
    page.select_option("#sessionModel", "sonnet")
    page.select_option("#sessionWorkspace", "review")
    expect(page.locator("#sessionModel")).to_have_value("")
    expect(page.locator("#sessionPath")).to_contain_text("server")
    assert not page.evaluate("fake.opened.length")
    page.evaluate("fake.fail='review'")
    page.click("#createSession")
    expect(page.locator("#nameError")).to_be_visible()
    expect(page.locator("#sessionName")).to_have_value("Review the scheduler")
    assert page.evaluate("JSON.parse(localStorage.getItem('fixture:active'))") == "demo"
    assert not page.evaluate("fake.opened.length")
    page.evaluate("fake.fail=null")
    page.click("#createSession")
    expect(page.locator("#title")).to_have_text("Review the scheduler")
    expect(page.locator("#draft")).to_have_value("")
    assert page.evaluate("fake.opened[0].key") == "review"
    assert set(page.evaluate("fake.opened[0].args")) == {"request_id", "label"}
    page.evaluate("desktopAction('new')")
    expect(page.locator("#sessionModelHint")).to_contain_text("Workspace settings")
    expect(page.locator("#sessionModel")).to_be_disabled()
    page.fill("#sessionName", "Selected folder")
    page.evaluate("fake.cancelPicker=true")
    page.click("#chooseSessionFolder")
    expect(page.locator("#sessionWorkspace")).to_have_value("review")
    page.evaluate("fake.cancelPicker=false;fake.login=true")
    page.click("#chooseSessionFolder")
    expect(page.locator("#approvalSheet [data-reply=file]")).to_be_visible()
    page.click("#approvalSheet [data-reply=confirm]")
    expect(page.locator("#sessionModel option").first).to_have_text("Fable 5.2 [1m] · Default")
    assert page.evaluate("fake.loginReply")=="confirm"
    page.evaluate("fake.login=false")
    expect(page.locator("#sessionPath")).to_have_text("/Users/demo/projects/New <Project>")
    assert not page.locator("#sessionPath project").count()
    assert page.evaluate("JSON.parse(localStorage.getItem('fixture:active'))") == "review"
    page.select_option("#sessionModel", "opus")
    if output := os.environ.get("ADE_QA_OUTPUT"):
        page.screenshot(path=Path(output)/f"session-{width}.png")
    page.evaluate("fake.cancelSetup=true")
    page.click("#createSession")
    expect(page.locator("#createSession")).to_be_disabled()
    assert page.evaluate("fake.opened.length") == 1
    page.evaluate("fake.cancelSetup=false")
    page.click("#chooseSessionFolder")
    page.select_option("#sessionModel", "claude-fable-5-2[1m]")
    expect(page.locator("#sessionModelHint")).to_have_text("claude-fable-5-2")
    page.click("#createSession")
    expect(page.locator("#title")).to_have_text("Selected folder")
    created = page.evaluate("fake.opened[1]")
    assert created["key"] == "picked"
    assert created["args"]["options"] == {"model":"claude-fable-5-2[1m]"}
    assert set(created["args"]) == {"request_id","label","options"}
    assert not page.evaluate("fake.calls.some(([,a])=>a.name==='turn_start')")
    page.evaluate("desktopAction('new')")
    page.select_option("#sessionWorkspace", "demo")
    page.click("#backNew")
    assert page.evaluate("JSON.parse(localStorage.getItem('fixture:active'))") == "picked"
    page.click("#chooseWorkspace")
    page.locator(".recent-entry",has_text="Playground").locator("button").first.click()
    expect(page.locator("#draft")).to_have_value("only for the original project")
    assert not errors, errors
    page.close()
    print(f"New Session target selection, cancellation and isolation at {width}px passed")


if __name__ == "__main__":
    with sync_playwright() as runtime:
        chrome = runtime.chromium.launch(channel="chrome", headless=True)
        try:
            for width in (1370, 840):
                verify(chrome, width)
                session_picker(chrome, width)
        finally:
            chrome.close()
