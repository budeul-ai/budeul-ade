#!/usr/bin/env python3
"""Optional Chrome test of the bundled operator page. Rust tests cover the real bridge."""
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

PAGE = Path(__file__).resolve().parents[1] / "desktop/web/index.html"

BRIDGE = """
const fake = window.fake = { entries: [
  {key:"demo",name:"Playground",attached:false},
  {key:"review",name:"<StoneTread>",attached:true}
], calls: [] };
const read = name => JSON.parse(localStorage.getItem("fixture:"+name));
const save = (name, value) => localStorage.setItem("fixture:"+name,JSON.stringify(value));
const snapshotFor = key => {
  const titles = key==="demo" ? ["Latest", "Kanban"] : ["Review"];
  const sessions = titles.map((label,i) => ({
      id:key+i, label, closed:false, number:i+1, turns:[]
  }));
  sessions.sort((a,b)=>Number(b.id===read(key))-Number(a.id===read(key)));
  const execution = {models:key==="demo"?["sonnet","opus"]:[],efforts:["low","high"],
    permission_modes:["plan","dontAsk"],defaults:{permission_mode:"dontAsk"},profiles:{}};
  return {sessions, execution, workspace:key, generation:1, revision:"initial", access:"read",
      at:Math.floor(Date.now()/1000),quarantined:false};
};
window.__TAURI__ = {core:{Channel:class {},invoke: async (name, args={}) => {
  fake.calls.push([name,args]);
  if(name==="workspaces") return fake.entries;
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
    const key=args.key||read("active")||"demo";
    if(fake.fail===key) throw "offline";
    save("active",key);
    const item=fake.entries.find(e=>e.key===key);
    item.instance ??= crypto.randomUUID();
    return {id:crypto.randomUUID(),key,instance:item.instance,attached:key==="review",initial:snapshotFor(key)};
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


def verify(browser, width):
    page = browser.new_page(viewport={"width": width, "height": 680}, reduced_motion="reduce")
    page.set_default_timeout(3500)
    errors = []
    page.on("pageerror", lambda err: errors.append(str(err)))
    page.add_init_script(BRIDGE)
    page.goto(PAGE.as_uri())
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
    page.evaluate("fake.fail=null;fake.defer=true;void refresh(true)")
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
    page.evaluate("fake.nextError='offline';void refresh(true)")
    expect(draft).to_be_disabled()
    expect(draft).to_be_enabled(timeout=6000)
    expect(draft).to_have_value("unsent for B")
    page.evaluate("fake.nextError='profile_changed';void refresh(true)")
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


if __name__ == "__main__":
    with sync_playwright() as runtime:
        chrome = runtime.chromium.launch(channel="chrome", headless=True)
        try:
            for width in (1370, 840):
                verify(chrome, width)
        finally:
            chrome.close()
