import {startOperator} from "./control.js";
import {setupApproval} from "./approval.js";
import {setupReviewAlerts} from "./alerts.js";
// Bundled Tauri content only. File pickers, the child process and all
// credentials belong to Rust. Never run HTML or JS from a selected project.
let connection = null;
let connecting = false;
let pollingStarted = false;
const invoke=window.__TAURI__.core.invoke;
const host={request:desktopRequest,showConnection};
const controller=startOperator(host);
const {view,runtime}=controller;
let choosingProfile=false;
const context={current:()=>connection,busy:()=>connecting||choosingProfile};
const {approvalSheet,approvalChannel}=setupApproval({$:view.$,icon:view.icon,invoke,busy:context.busy,showError});
const workspaceErrors = {
  no_connection: "",
  dismissed: "요청이 만료되었거나 취소되었습니다.",
  stale_connection: "다른 작업 공간으로 전환되었습니다.",
  connection_busy: "다른 연결 작업이 진행 중입니다.",
  registry_unavailable: "저장된 작업 공간 목록을 읽지 못했습니다.",
  registry_full: "최근 작업 공간을 정리한 뒤 다시 시도하세요.",
  multiple_assignments: "기존 설정이 여러 개입니다. 로컬 설정 열기에서 사용할 config.json을 선택하세요.",
  workspace_connected: "같은 작업 폴더가 열려 있습니다. 기존 연결을 사용하거나 관리 메뉴에서 먼저 연결을 끊으세요.",
  scope_changed: "작업 할당 또는 제어권이 변경됐습니다. 연결을 끊은 뒤 새 설정이나 연결 파일을 직접 선택하세요.",
  unverified_workspace: "데몬에서 할당을 확인할 수 없습니다. 기존 연결을 해제하고 등록 정보를 확인하세요.",
  invalid_alias: "별칭은 60자 이내로 입력하세요.",
  profile_unavailable: "이전 연결 파일을 찾을 수 없습니다. 작업 공간을 다시 선택하세요.",
  launcher_changed: "실행 파일이 변경되었습니다. 권한과 실행 파일을 다시 확인하세요.",
  invalid_claude_profile: "Claude Code 사용자 설정 파일과 인증 방식을 확인하세요.",
  catalog_unavailable: "Claude Code Model을 조회하지 못했습니다. 실행 파일과 설정을 확인하세요.",
  profile_changed: "등록된 파일이 변경됐습니다. 최근 작업 공간에서 변경 내용을 확인하세요.",
  private_file_required: "현재 사용자만 읽고 쓸 수 있는 일반 파일을 선택하세요 (0600).",
  invalid_connection: "ADE에서 만든 open.html 파일이 아닙니다.",
  invalid_workspace: "앱 데이터와 분리된 프로젝트 폴더를 선택하세요.",
  offline: "ADE에 연결할 수 없습니다. 실행 중인 인스턴스나 로컬 설정을 확인하세요.",
  lease_changed: "세션 제어 권한이 만료되거나 교체됐습니다. 새 권한으로 다시 연결하세요.",
  listener_already_running: "이미 실행 중인 작업 공간입니다. 실행 중인 ADE의 open.html을 선택하세요.",
  workspace_replaced: "기존 작업 공간과 설정이 일치하지 않습니다.",
  daemon_missing: "앱에 포함된 ADE 실행 파일을 찾을 수 없습니다.",
  daemon_unavailable: "ADE를 시작하지 못했습니다. 설정 파일과 권한을 확인하세요.",
  configured_file_missing: "설정에 지정한 실행 파일 또는 인증 파일을 찾지 못했습니다.",
  untrusted_launcher_path: "Claude Code 실행 파일과 상위 폴더의 소유권 및 권한을 확인하세요.",
  listen_failed: "MCP 포트가 이미 사용 중입니다.",
};
const picker = document.createElement("dialog");
picker.id = "desktopConnect";
picker.setAttribute("aria-labelledby","workspaceHeading");
picker.innerHTML = `
  <div class="connections-head"><h2 id="workspaceHeading">작업 공간 연결</h2>
    <button id="dismissConnect" aria-label="닫기">✕</button></div>
  <p id="currentEndpoint"></p>
  <section id="recentSection" hidden>
    <h3>최근 작업 공간</h3>
    <div id="recentList"></div>
    <form id="editWorkspace" hidden>
      <label for="workspaceAlias">작업 공간 별칭</label>
      <input id="workspaceAlias" maxlength="60" autocomplete="off" placeholder="비우면 원래 이름이 표시됩니다">
      <div class="dialog-actions">
        <button id="disconnectWorkspace" type="button" class="negative">연결 끊기</button>
        <button id="forgetWorkspace" type="button" class="negative">목록에서 제거</button>
        <span class="spacer"></span><button type="button" id="backToRecent">취소</button>
        <button class="primary">저장</button>
      </div>
      <small id="workspaceNote"></small>
    </form>
  </section>
  <div class="add-sources"><h3>작업 공간 추가</h3>
  <button data-source="folder">${view.icon("folder",20)}<span><b>프로젝트 폴더 열기</b>
    <small>Claude Code login 또는 비공개 JSON으로 시작합니다.</small></span>${view.icon("right")}</button>
  <button data-source="local">${view.icon("terminal",20)}<span><b>로컬 설정 열기</b>
    <small>이미 준비한 config.json으로 포함된 ADE 데몬을 시작합니다.</small></span>${view.icon("right")}</button>
  <button data-source="attach">${view.icon("activity",20)}<span><b>실행 중인 ADE 연결</b>
    <small>같은 컴퓨터에서 생성한 비공개 open.html을 선택합니다.</small></span>${view.icon("right")}</button>
  </div>
  <p class="connect-error" role="alert" hidden></p>
  <div class="connect-bottom"><span>인증 정보는 앱의 화면으로 전달되지 않습니다.</span>
    <button data-source="resume">다시 연결</button></div>`;
document.body.append(picker);
const switcher = document.createElement("button");
switcher.id="desktopWorkspace";
switcher.title="작업 공간 연결 (⌘ O)";
switcher.setAttribute("aria-label","작업 공간 연결");
switcher.innerHTML=view.icon("folder",17)+"<span>작업 공간 연결</span><kbd>⌘ O</kbd>";
view.$("railInfo").before(switcher);
const crumb = document.querySelector(".crumb");
crumb.querySelector("span[data-icon=folder]").hidden=true;
const workspaceButton=document.createElement("button");
workspaceButton.id="chooseWorkspace";
workspaceButton.title=switcher.title;
workspaceButton.setAttribute("aria-label",switcher.title);
workspaceButton.append(crumb.querySelector("span[data-icon=folder]"),view.$("workspace"));
workspaceButton.firstChild.hidden=false;
crumb.prepend(workspaceButton);
document.querySelector("header .spacer").setAttribute("data-tauri-drag-region","");
document.querySelector(".brand").setAttribute("data-tauri-drag-region","");
view.$("newSession").disabled=true;
view.$("newSession").insertAdjacentHTML("beforeend","<kbd>⌘ N</kbd>");
let selectionSequence = 0;
host.remember = sessionId => {
  if (!connection || runtime.view.expired) return;
  const id = connection.id;
  invoke("remember_selection", {id, sessionId, sequence: ++selectionSequence}).catch(() => {
    if (connection?.id === id) view.toast("마지막 세션을 저장하지 못했습니다.");
  });
};

const workspaceIssues = new Map();
const issueLabels = {
  lease_changed: "권한 만료 또는 교체",
  scope_changed: "제어권 변경",
  profile_changed: "파일 변경",
  launcher_changed: "실행 파일 변경",
  profile_unavailable: "파일 없음",
  private_file_required: "파일 권한 확인",
  offline: "연결 끊김",
  workspace_replaced: "다른 작업 공간",
  unverified_workspace: "확인 필요",
};
let listVersion = 0;
let editing = null;
function editRecent(item) {
  editing = item;
  view.$("editWorkspace").hidden = !item;
  view.$("recentList").hidden = !!item;
  if (!item) return;
  view.$("forgetWorkspace").hidden = !!item.instance;
  view.$("disconnectWorkspace").hidden = !item.instance;
  view.$("disconnectWorkspace").textContent = "연결 끊기";
  view.$("workspaceNote").textContent = !item.instance
    ? "목록에서 제거해도 작업 파일과 대화는 유지됩니다."
    : item.attached ? "연결을 끊어도 외부 데몬은 계속 실행됩니다."
    : "연결을 끊으면 이 작업 공간의 MCP 주소가 종료됩니다. 실행 중인 턴은 계속될 수 있습니다.";
  view.$("workspaceAlias").value = item.name;
  view.$("workspaceAlias").select();
}
async function updateRecent(alias) {
  if (!editing || connecting) return;
  try {
    await invoke("edit_workspace", {key: editing.key, alias});
    editRecent(null);
    await showRecent();
  } catch (error) {showError(String(error));}
}
view.$("backToRecent").onclick = () => editRecent(null);
view.$("forgetWorkspace").onclick = () => updateRecent(null);
view.$("editWorkspace").onsubmit = event => {
  event.preventDefault();
  updateRecent(view.$("workspaceAlias").value);
};

async function showRecent() {
  const version = ++listVersion;
  try {
    const entries = await invoke("workspaces");
    if (version !== listVersion || connecting) return;
    view.$("recentList").replaceChildren();
    view.$("recentSection").hidden = !entries.length;
    for (const item of entries) {
      const active = item.key === connection?.key;
      const row = document.createElement("div");
      row.className = "recent-entry";
      const open = document.createElement("button");
      open.setAttribute("aria-current",String(active));
      open.innerHTML = view.icon(item.attached ? "activity" : "folder", 16) +
        '<span><b class="clip"></b><small></small></span>';
      open.querySelector("b").textContent = item.name;
      const kind = item.attached ? "외부 연결" : "앱 관리";
      const problem = issueLabels[workspaceIssues.get(item.key)];
      const status = problem || (active ? (runtime.view.online ? "연결됨" : "연결 끊김") : item.instance ? "열어 둠" : "미연결");
      row.classList.toggle("attention", !!problem);
      const access = item.editable == null || problem ? null : item.editable ? "편집" : "읽기 전용";
      open.querySelector("small").textContent = [kind, access, status].filter(Boolean).join(" · ");
      if (item.mcp) {
        const endpoint = document.createElement("small");
        endpoint.className = "recent-address";
        endpoint.textContent = item.mcp;
        open.querySelector("span").append(endpoint);
      }
      if (active && runtime.view.online && !problem) open.insertAdjacentHTML("beforeend",view.icon("done"));
      open.dataset.reviewKey=item.key;
      alerts.decorate(open,item);
      open.onclick = () => openConnection("recent", item.key);
      const edit = document.createElement("button");
      edit.setAttribute("aria-label",item.name + " 관리");
      edit.innerHTML = view.icon("edit",15);
      edit.onclick = () => editRecent(item);
      row.append(open,edit);
      view.$("recentList").append(row);
    }
  } catch(error) {showError(String(error));}
}

function showConnection(){
  if (runtime.view.locked || connecting) return;
  view.$("currentEndpoint").textContent=connection?.mcp ? "MCP  "+connection.mcp :
    connection && !runtime.view.expired ? "기존 로컬 ADE 세션에 연결되어 있습니다." : "시작할 방법을 선택하세요.";
  view.$("dismissConnect").hidden=!connection;
  editRecent(null);
  showRecent();
  if (!picker.open) picker.showModal();
}
picker.oncancel=e=>{if(!connection||connecting)e.preventDefault();};
view.$("dismissConnect").onclick=()=>picker.close();
switcher.onclick=workspaceButton.onclick=showConnection;
function showError(code) {
  const status=picker.querySelector(".connect-error");
  status.textContent=workspaceErrors[code]??workspaceErrors.offline;
  status.hidden=!status.textContent;
}
// Drafts and uncertain operations never cross an instance or survive app exit.

let offlineAttempts = 0, retryAt = 0;
host.ready = () => !!connection && !connecting && performance.now() >= retryAt;
function mountWorkspace(next) {
  alerts.clear();
  const previous=connection;
  connection=next;
  offlineAttempts=retryAt=selectionSequence=0;
  if(next)workspaceIssues.delete(next.key);
  workspaceButton.title=next?.folder||switcher.title;
  controller.mount(previous,next);
}

view.$("disconnectWorkspace").onclick = async event => {
  if (!editing?.instance || connecting || runtime.view.locked) return;
  const button = event.currentTarget;
  if (button.textContent !== "연결 끊기 확인") {
    button.textContent = "연결 끊기 확인";
    view.$("workspaceNote").textContent += " 저장하지 않은 입력도 지워집니다.";
    return;
  }
  const {key,instance} = editing;
  connecting = true;
  try {
    await invoke("disconnect", {key,instance});
    if (connection?.instance === instance) mountWorkspace(null);
    runtime.forget(instance);
    workspaceIssues.delete(key);
    showError("no_connection");
  } catch(error) {showError(String(error));}
  finally {connecting = false; showConnection();}
};

async function desktopRequest(name,args){
  const id=connection?.id;
  if(!id) throw Error("no_connection");
  try {
    const response=await invoke("operation",{id,name,args});
    if (id !== connection?.id) throw Error("stale_connection");
    if(response?.error && !response.turn_id)throw Error(response.error);
    if (name === "state") {
      if (response?.mcp) connection.mcp=response.mcp;
      offlineAttempts = retryAt = 0;
      workspaceIssues.delete(connection.key);
    }
    return response;
  }catch(error){
    if (id !== connection?.id) throw Error("stale_connection");
    const message=error.message||String(error);
    if (Object.hasOwn(issueLabels,message)) workspaceIssues.set(connection.key,message);
    if(message==="offline"){
      if(name==="state"){
        // Use the existing timer. Only status reads resume automatically.
        retryAt = performance.now() + Math.min(15000, 900 * 2 ** Math.min(offlineAttempts++,5));
      }
      throw new TypeError("offline");
    }
    if (["lease_changed","workspace_replaced","profile_changed","profile_unavailable",
         "private_file_required","launcher_changed","configured_file_missing",
         "invalid_workspace","invalid_connection","expected_absolute_file"].includes(message)) {
      runtime.forget(connection.instance);
      controller.disableAccess(workspaceErrors[message]);
      showError(message);
      showConnection();
    }
    throw Error(message);
  }
}
async function connectWorkspace(kind, key) {
  if (connecting || runtime.view.locked) throw "connection_busy";
  connecting = true;
  runtime.invalidate();
  try {
    const next = await invoke("connect", {kind, key, approval:approvalChannel()});
    mountWorkspace(next);
    if (!pollingStarted) {
      pollingStarted = true;
      controller.beginPolling(false);
    }
  } finally {
    if (approvalSheet.open) approvalSheet.close();
    connecting = false;
  }
}
async function openConnection(kind, key = null) {
  if (connecting || runtime.view.locked) return;
  showError("no_connection");
  picker.querySelectorAll("button").forEach(b=>b.disabled=true);
  try {
    await connectWorkspace(kind, key);
    picker.close();
  } catch (error) {
    const code=String(error);
    if (code!=="dismissed") {
      if(key && Object.hasOwn(issueLabels,code)) workspaceIssues.set(key,code);
      showError(code);
    }
  } finally {
    picker.querySelectorAll("button").forEach(b=>b.disabled=false);
    if (!connection) showConnection();
    else if (picker.open) showRecent();
  }
}
// Use the same connection checks as the workspace switcher. Session requests
// run only after the selected listener has returned its own validated state.
host.sessionWorkspaces = {
  current: () => ({key:connection.key, folder:connection.folder, attached:connection.attached}),
  list: async () => (await invoke("workspaces")).map(item => {
    const previous = runtime.lookup(item.instance);
    return {...item, models:previous?.models, modelCatalog:previous?.modelCatalog, defaultModel:previous?.defaultModel};
  }),
  pick: async () => {
    choosingProfile=true;
    try {return await invoke("pick_session_folder", {id:connection.id, approval:approvalChannel()});}
    finally {choosingProfile=false;if (approvalSheet.open)approvalSheet.close();}
  },
  discard: key => invoke("discard_session_folder", {key}).catch(() => {}),
  connect: (key, picked) => connectWorkspace(picked ? "session-folder" : "recent", key),
  error: code => code === "dismissed" ? "Folder setup cancelled. Choose a folder to try again." :
    workspaceErrors[String(code)] || "Could not open this workspace."
};
picker.querySelectorAll("[data-source]").forEach(button=>button.onclick=()=>openConnection(button.dataset.source));
window.desktopAction=command=>{
  if(document.querySelector("dialog[open]"))return;
  if(command==="workspace")showConnection();
  if(!connection)return;
  if(command==="new")view.$("newSession").click();
  if(command==="review")document.querySelector('[data-action="review"]').click();
  if(command==="search"){view.menu(true);view.$("query").select();}
};
const themeButton=document.querySelector('[data-action="theme"]');
if(localStorage.getItem("ade.theme")==="light")themeButton.click();
themeButton.addEventListener("click",()=>queueMicrotask(()=>localStorage.setItem("ade.theme",document.documentElement.dataset.theme)));
const alerts=setupReviewAlerts({switcher,workspaceButton,invoke,openConnection,context,controller});
openConnection("resume");
