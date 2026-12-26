// Bundled Tauri content only. File pickers, the child process and all
// credentials belong to Rust. Never run HTML or JS from a selected project.
let connection = null;
let connecting = false;
let pollingStarted = false;
const invoke = window.__TAURI__.core.invoke;
const workspaceErrors = {
  no_connection: "",
  profile_unavailable: "이전 연결 파일을 찾을 수 없습니다. 작업 공간을 다시 선택하세요.",
  profile_changed: "설정이 변경되었습니다. 내용을 확인한 뒤 다시 선택하세요.",
  private_file_required: "현재 사용자만 읽고 쓸 수 있는 일반 파일을 선택하세요 (0600).",
  invalid_connection: "ADE에서 만든 open.html 파일이 아닙니다.",
  invalid_workspace: "앱 데이터와 분리된 프로젝트 폴더를 선택하세요.",
  offline: "ADE에 연결할 수 없습니다. 실행 중인 인스턴스나 로컬 설정을 확인하세요.",
  lease_changed: "세션 제어 권한이 만료되었습니다. 새 연결 파일을 선택하세요.",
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
  <button data-source="folder">${icon("folder",20)}<span><b>프로젝트 폴더 열기</b>
    <small>폴더와 모델 환경 JSON을 선택하고 로컬에서 시작합니다.</small></span>${icon("right")}</button>
  <button data-source="local">${icon("terminal",20)}<span><b>로컬 설정 열기</b>
    <small>이미 준비한 config.json으로 포함된 ADE 데몬을 시작합니다.</small></span>${icon("right")}</button>
  <button data-source="attach">${icon("activity",20)}<span><b>실행 중인 ADE 연결</b>
    <small>같은 컴퓨터에서 생성한 비공개 open.html을 선택합니다.</small></span>${icon("right")}</button>
  <p class="connect-error" role="alert" hidden></p>
  <div class="connect-bottom"><span>인증 정보는 앱의 화면으로 전달되지 않습니다.</span>
    <button data-source="resume">다시 연결</button></div>`;
document.body.append(picker);
const switcher = document.createElement("button");
switcher.id="desktopWorkspace";
switcher.title="작업 공간 연결 (⌘ O)";
switcher.setAttribute("aria-label","작업 공간 연결");
switcher.innerHTML=icon("folder",17)+"<span>작업 공간 연결</span><kbd>⌘ O</kbd>";
$("railInfo").before(switcher);
const crumb = document.querySelector(".crumb");
crumb.querySelector("span[data-icon=folder]").hidden=true;
const workspaceButton=document.createElement("button");
workspaceButton.id="chooseWorkspace";
workspaceButton.title=switcher.title;
workspaceButton.setAttribute("aria-label",switcher.title);
workspaceButton.append(crumb.querySelector("span[data-icon=folder]"),$("workspace"));
workspaceButton.firstChild.hidden=false;
crumb.prepend(workspaceButton);
document.querySelector("header .spacer").setAttribute("data-tauri-drag-region","");
document.querySelector(".brand").setAttribute("data-tauri-drag-region","");
$("newSession").disabled=true;
$("newSession").insertAdjacentHTML("beforeend","<kbd>⌘ N</kbd>");
function showConnection(){
  if (locked || connecting) return;
  $("currentEndpoint").textContent=connection?.mcp ? "MCP  "+connection.mcp :
    connection && !expired ? "기존 로컬 ADE 세션에 연결되어 있습니다." : "시작할 방법을 선택하세요.";
  $("dismissConnect").hidden=!connection;
  if (!picker.open) picker.showModal();
}
picker.oncancel=e=>{if(!connection||connecting)e.preventDefault();};
$("dismissConnect").onclick=()=>picker.close();
switcher.onclick=workspaceButton.onclick=showConnection;
function showError(code) {
  const status=picker.querySelector(".connect-error");
  status.textContent=workspaceErrors[code]??workspaceErrors.offline;
  status.hidden=!status.textContent;
}
async function desktopRequest(name,args){
  try {
    const response=await invoke("operation",{id:connection.id,name,args});
    if(response?.error)throw Error(response.error);
    return response;
  }catch(error){
    const message=error.message||String(error);
    if(["lease_changed","lease_invalid_or_expired","workspace_replaced","cannot_open_private_file","profile_changed"].includes(message)){
      disableAccess();showError("lease_changed");showConnection();
      throw Error("lease_changed");
    }
    // Preserve the controller's same-ID recovery on a lost pipe or HTTP reply.
    if(message==="offline")throw new TypeError("offline");
    throw Error(message);
  }
}
async function openConnection(kind){
  if(connecting||locked)return;
  if(connection && kind!=="resume" && (draft.value.trim()||retry||[...drafts.values()].some(s=>s.trim())) &&
     !window.confirm("연결을 변경하면 전송하지 않은 입력이 사라집니다. 계속할까요?"))return;
  connecting=true;
  showError("no_connection");
  picker.querySelectorAll("button").forEach(b=>b.disabled=true);
  try {
    const next=await invoke("connect",{kind});
    if(connection && connection.id!==next.id){
      serial++;
      sessionStorage.removeItem("ade.selected");
      location.reload();
      return;
    }
    connection=next;
    expired=false;
    errorMessage="";
    picker.close();
    if(!pollingStarted){
      pollingStarted=true;
      beginPolling();
    }else await refresh(true);
  }catch(error){
    if(String(error)!=="dismissed")showError(String(error));
  }finally{
    connecting=false;
    picker.querySelectorAll("button").forEach(b=>b.disabled=false);
    if(!connection)showConnection();
  }
}
picker.querySelectorAll("[data-source]").forEach(button=>button.onclick=()=>openConnection(button.dataset.source));
window.desktopAction=command=>{
  if(document.querySelector("dialog[open]"))return;
  if(command==="workspace")showConnection();
  if(!connection)return;
  if(command==="new")$("newSession").click();
  if(command==="review")document.querySelector('[data-action="review"]').click();
  if(command==="search"){menu(true);$("query").select();}
};
const themeButton=document.querySelector('[data-action="theme"]');
if(localStorage.getItem("ade.theme")==="light")themeButton.click();
themeButton.addEventListener("click",()=>queueMicrotask(()=>localStorage.setItem("ade.theme",document.documentElement.dataset.theme)));
openConnection("resume");
