// Local imports are projections. File bytes, hooks and credentials never go to MCP.
const settingsDialog = $("executionDialog");
let editingSettings = null;
const modeHints = {
  plan:"Explore with read-only tools. Claude Code may resolve model aliases differently in plan mode.",
  manual:"Ask before each file edit. Requests expire if unanswered.",
  acceptEdits:"Automatically accept file edits allowed by this workspace.",
  dontAsk:"Deny actions that would require confirmation.",
  auto:"Let Claude review actions on supported models."
};
const featureNames = {mcp:"MCP server",hook:"Hook",plugin:"Plugin",agent:"Agent",
  skill:"Skill",system_prompt:"System prompt",context:"Context"};
function extensionChecks() {
  return Array.from($("extensionList").querySelectorAll("input:checked"));
}
function settingsHint() {
  const mode = $("cfgMode").value || editingSettings.base.permission_mode;
  $("permissionHint").textContent = modeHints[mode] || "";
  $("extensionCount").textContent = extensionChecks().length + " selected";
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
    const values=modes.map(v=>[v,v]);
    if (modes.includes(fallback)) values.unshift(["",fallback+" · Default"]);
    fillChoice($("cfgMode"),values,modes.includes(selected)?selected:values[0]?.[0],!values.length);
    $("saveSettings").disabled=!values.length;
    if (!values.length) $("settingsMessage").textContent="No permission modes available. Check read-only access and selected extensions.";
    settingsHint();
  } catch {
    if(scope===editingSettings && version===scope.version)
      $("settingsMessage").textContent="Could not check permission modes. Reopen settings.";
  }
}
function renderSettings(settings) {
  const {policy} = editingSettings;
  const profile = settings.profile || "";
  const base = editingSettings.base = {...policy.defaults,...(profile && policy.profiles[profile])};
  const options = settings.options || {};
  fillChoice($("cfgProfile"),[["","Workspace default"],...Object.keys(policy.profiles).map(k=>[k,k])],profile,false);
  for (const [el,key,values] of [
    ["cfgModel","model",policy.models],
    ["cfgEffort","effort",policy.efforts],
    ["cfgMode","permission_mode",policy.permission_modes]
  ]) {
    const value=base[key];
    const label=value ? value+" · Default" : "Default";
    fillChoice($(el), [["",label],...values.map(v=>[v,v])],options[key],!values.length);
  }
  $("modelHint").textContent = policy.models.length ? "" : noModels;
  for (const [el,key] of [["cfgBudget","max_budget_usd"],["cfgTurns","max_turns"],["cfgTime","timeout_seconds"]]){
    $(el).value=options[key] ?? "";
    $(el).placeholder=String(base[key] ?? "Not set");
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
    name.textContent=featureNames[ext.kind]+(ext.isolated?" · Isolated":"");
    label.append(box,document.createTextNode(ext.id),name);
    list.append(label);
  }
  if (!list.childElementCount) list.textContent="No extensions configured.";
  $("settingsMessage").textContent="";
  settingsHint();
  void previewModes();
}
function setupExecutionDialog() {
  const config = !session?.closed && session?.configuration;
  editingSettings = {version:0,policy:data.execution,readonly:data.access==="read",
    id:config?.session_id,revision:config?.revision};
  $("settingsScope").textContent = (config ? title(session) : "New Session") + " · Changes apply to future turns";
  $("saveSettings").textContent = config ? "Save settings" : "Create Session";
  renderSettings(config?.settings || {});
  if (config?.unavailable) $("settingsMessage").textContent="Saved settings are unavailable. Choose settings allowed by this workspace.";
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
    $("settingsMessage").textContent=count ? count+" settings imported. Review before saving." : "No matching settings for this workspace.";
  } catch {
    if(scope===editingSettings)$("settingsMessage").textContent="Choose a valid JSON file up to 256 KiB.";
  }
};
$("executionForm").onsubmit=event=>{
  event.preventDefault();
  const {id,revision,base}=editingSettings;
  if (!online || locked || retry || expired || $("saveSettings").disabled) return;
  if (id && (session?.id!==id || session.configuration?.revision!==revision)) {
    $("settingsMessage").textContent="Settings changed. Reopen to review the latest values.";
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
    accept:()=>{runChoices.delete(id);toast("Settings saved for future turns.");}});
};
