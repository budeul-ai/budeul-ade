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
  return {sessions, workspace:key, generation:1, revision:"initial", access:"read",
      at:Math.floor(Date.now()/1000),quarantined:false};
};
window.__TAURI__ = {core:{invoke: async (name, args={}) => {
  fake.calls.push([name,args]);
  if(name==="workspaces") return fake.entries;
  if(name==="edit_workspace"){
    if (args.alias===null) fake.entries=fake.entries.filter(e=>e.key!==args.key);
    else fake.entries.find(e=>e.key===args.key).name=args.alias;
    return;
  }
  if(name==="connect"){
    const key=args.key||read("active")||"demo";
    if(fake.fail===key) throw "offline";
    save("active",key);
    return {id:crypto.randomUUID(),key,attached:key==="review",initial:snapshotFor(key)};
  }
  if(name==="remember_selection") {save(read("active"),args.sessionId);return;}
  if(name==="operation" && args.name==="state") {
    if(fake.defer) return new Promise(resolve=>{fake.release=resolve;});
    if(args.args.revision) return null;
    return snapshotFor(read("active"));
  }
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
