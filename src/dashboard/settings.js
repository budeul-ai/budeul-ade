// Local imports are projections. File bytes, hooks and credentials never go to MCP.
const settingsDialog = $("executionDialog");
let editingSettings = null;
const modeHints = {
  plan:"읽기 도구로 탐색하고 구현 계획을 작성합니다.",
  manual:"파일 쓰기와 편집 전에 한 번씩 승인을 받습니다. 응답이 없으면 작업이 만료됩니다.",
  acceptEdits:"허용된 작업 폴더의 파일 편집을 자동 수락합니다.",
  dontAsk:"사전에 허용한 동작만 실행하고 추가 승인이 필요한 동작은 거부합니다.",
  auto:"지원하는 모델에서 Claude가 작업 위험도를 평가합니다."
};
const featureNames = {mcp:"MCP 서버",hook:"훅",plugin:"플러그인",agent:"에이전트",
  skill:"스킬 지침",system_prompt:"시스템 지침",context:"컨텍스트"};
function extensionChecks() {
  return Array.from($("extensionList").querySelectorAll("input:checked"));
}
function settingsHint() {
  const mode = $("cfgMode").value || editingSettings.base.permission_mode;
  $("permissionHint").textContent = modeHints[mode] || "";
  $("extensionCount").textContent = extensionChecks().length + "개 선택";
}
async function previewModes() {
  const scope=editingSettings;
  const version=++scope.version;
  const options={extensions:extensionChecks().map(el=>el.value)};
  if ($("cfgRead").checked && !$("cfgRead").disabled) options.read_only=true;
  const preview={options};
  if ($("cfgProfile").value) preview.profile=$("cfgProfile").value;
  $("saveSettings").disabled=true;
  $("settingsMessage").textContent="";
  try {
    const info=(await api("workspace_capabilities",{preview})).preview;
    if (scope!==editingSettings || version!==scope.version) return;
    if (!info) { $("saveSettings").disabled=false; return; }
    const modes=info.permission_modes;
    const selected=$("cfgMode").value;
    const fallback=scope.base.permission_mode;
    const values=modes.map(v=>[v,modeNames[v]||v]);
    if (modes.includes(fallback)) values.unshift(["",modeNames[fallback]+" · 기본"]);
    fillChoice($("cfgMode"),values,modes.includes(selected)?selected:values[0]?.[0],!values.length);
    $("saveSettings").disabled=!values.length;
    if (!values.length) $("settingsMessage").textContent="현재 설정으로 실행 가능한 권한 모드가 없습니다. 읽기 전용 설정과 선택한 확장을 확인하세요.";
    settingsHint();
  } catch {
    if(scope===editingSettings && version===scope.version)
      $("settingsMessage").textContent="권한을 확인하지 못했습니다. 설정을 다시 여세요.";
  }
}
function renderSettings(settings) {
  const {policy} = editingSettings;
  const profile = settings.profile || "";
  const base = editingSettings.base = {...policy.defaults,...(profile && policy.profiles[profile])};
  const options = settings.options || {};
  fillChoice($("cfgProfile"),[["","워크스페이스 기본값"],...Object.keys(policy.profiles).map(k=>[k,k])],profile,false);
  for (const [el,key,values,names] of [
    ["cfgModel","model",policy.models,{}],
    ["cfgEffort","effort",policy.efforts,effortNames],
    ["cfgMode","permission_mode",policy.permission_modes,modeNames]
  ]) {
    const value=base[key];
    const label=value ? names[value] || value : "기본값";
    fillChoice($(el), [["",label+" · 기본"],...values.map(v=>[v,names[v]||v])],options[key],!values.length);
  }
  for (const [el,key] of [["cfgBudget","max_budget_usd"],["cfgTurns","max_turns"],["cfgTime","timeout_seconds"]]){
    $(el).value=options[key] ?? "";
    $(el).placeholder=String(base[key] ?? "미지정");
    $(el).max=policy[key] || (el==="cfgBudget"?1000000:"");
  }
  const inherited=policy.profiles[profile]?.read_only ?? policy.default_read_only;
  $("cfgRead").checked=editingSettings.readonly || (options.read_only ?? inherited);
  $("cfgRead").disabled=editingSettings.readonly || !!inherited;
  const chosen = options.extensions ?? base.extensions ?? [];
  const list=$("extensionList");
  list.replaceChildren();
  for (const ext of policy.extensions || []) {
    const label = document.createElement("label");
    const box=document.createElement("input");
    box.type="checkbox";
    box.value=ext.id;
    box.checked=chosen.includes(ext.id);
    const name=document.createElement("small");
    name.textContent=featureNames[ext.kind]+(ext.isolated?" · 격리 실행":"");
    label.append(box,document.createTextNode(ext.id),name);
    list.append(label);
  }
  if (!list.childElementCount) list.textContent="등록된 확장이 없습니다.";
  $("settingsMessage").textContent="";
  settingsHint();
  void previewModes();
}
function setupExecutionDialog() {
  const config = !session?.closed && session?.configuration;
  editingSettings = {version:0,policy:data.execution,readonly:data.access==="read",
    id:config?.session_id,revision:config?.revision};
  $("settingsScope").textContent = (config ? title(session) : "새 세션") + " · 실행 중인 턴은 유지됩니다";
  $("saveSettings").textContent = config ? "세션에 저장" : "이 설정으로 세션 열기";
  renderSettings(config?.settings || {});
  if (config?.unavailable) $("settingsMessage").textContent="저장한 설정이 현재 정책과 맞지 않습니다. 항목을 다시 선택하세요.";
  settingsDialog.showModal();
}
$("executionSettings").onclick=setupExecutionDialog;
$("cfgProfile").onchange=()=>renderSettings({profile:$("cfgProfile").value});
$("resetSettings").onclick=()=>renderSettings({});
$("cancelSettings").onclick=()=>settingsDialog.close();
$("executionForm").onchange=e=>{
  if (!editingSettings) return;
  settingsHint();
  if (e.target.id==="cfgRead" || e.target.closest("#extensionList")) void previewModes();
};
$("importSettings").onclick=()=>$("chooseSettings").click();
$("chooseSettings").onchange=async event=>{
  const file=event.target.files?.[0], scope=editingSettings;
  event.target.value="";
  if (!file) return;
  try{
    if (file.size>262144) throw Error();
    const src=JSON.parse(await file.text());
    if (!settingsDialog.open || scope!==editingSettings) return;
    const mode=src.permissions?.defaultMode;
    let count=0;
    for (const [key,value] of [["cfgModel",src.model],["cfgEffort",src.effortLevel],["cfgMode",mode==="default"?"manual":mode]]) {
      if (typeof value==="string" && value && Array.from($(key).options).some(o=>o.value===value)){
        $(key).value=value;
        count++;
      }
    }
    settingsHint();
    $("settingsMessage").textContent=count ? count+"개 항목을 가져왔습니다. 저장 전에 확인하세요." : "현재 작업 공간에서 가져올 수 있는 항목이 없습니다.";
  } catch {
    if(scope===editingSettings)$("settingsMessage").textContent="256 KiB 이하의 올바른 JSON 파일을 선택하세요.";
  }
};
$("executionForm").onsubmit=event=>{
  event.preventDefault();
  const {id,revision,base}=editingSettings;
  if (!online || locked || retry || expired || $("saveSettings").disabled) return;
  if (id && (session?.id!==id || session.configuration?.revision!==revision)) {
    $("settingsMessage").textContent="다른 곳에서 설정을 변경했습니다. 닫고 최신 설정을 다시 확인하세요.";
    return;
  }
  const options={};
  for (const [el,key] of [["cfgModel","model"],["cfgEffort","effort"],["cfgMode","permission_mode"],
    ["cfgBudget","max_budget_usd"],["cfgTurns","max_turns"],["cfgTime","timeout_seconds"]]){
    if ($(el).value) options[key]=$(el).type==="number"?$(el).valueAsNumber:$(el).value;
  }
  if ($("cfgRead").checked && !editingSettings.readonly) options.read_only=true;
  const selected=extensionChecks();
  const ids=selected.map(e=>e.value);
  if (JSON.stringify(ids)!==JSON.stringify(base.extensions||[])) options.extensions=ids;
  const settings={options};
  if ($("cfgProfile").value) settings.profile=$("cfgProfile").value;
  settingsDialog.close();
  if (!id) {
    const job=openSession("");
    Object.assign(job.args,settings);
    execute(job);
    return;
  }
  execute({name:"session_settings",args:{session_id:id,request_id:crypto.randomUUID(),expected_revision:revision,settings},
    accept:()=>{runChoices.delete(id);toast("다음 실행부터 저장한 설정을 사용합니다.");}});
};
