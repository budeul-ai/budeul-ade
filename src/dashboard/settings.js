import {fillChoice,noModels} from "./options.js";
export function setupSettings(controller){
  const {view,runtime}=controller;
  // Local imports are projections. File bytes, hooks and credentials never go to MCP.
  const settingsDialog = view.$("executionDialog");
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
    return Array.from(view.$("extensionList").querySelectorAll("input:checked"));
  }
  function settingsHint() {
    const mode = view.$("cfgMode").value || editingSettings.base.permission_mode;
    view.$("permissionHint").textContent = modeHints[mode] || "";
    view.$("extensionCount").textContent = extensionChecks().length + " selected";
  }
  async function previewModes() {
    const scope=editingSettings;
    const version=++scope.version;
    const options={extensions:extensionChecks().map(el=>el.value)};
    if (view.$("cfgRead").checked && !view.$("cfgRead").disabled) options.read_only=true;
    const preview={options};
    if (view.$("cfgProfile").value) preview.profile=view.$("cfgProfile").value;
    view.$("saveSettings").disabled=true;
    view.$("settingsMessage").textContent="";
    try {
      const info=(await controller.api("workspace_capabilities",{preview})).preview;
      if (scope!==editingSettings || version!==scope.version) return;
      if (!info) { view.$("saveSettings").disabled=false; return; }
      const modes=info.permission_modes;
      const selected=view.$("cfgMode").value;
      const fallback=scope.base.permission_mode;
      const values=modes.map(v=>[v,v]);
      if (modes.includes(fallback)) values.unshift(["",fallback+" · Default"]);
      fillChoice(view.$("cfgMode"),values,modes.includes(selected)?selected:values[0]?.[0],!values.length);
      view.$("saveSettings").disabled=!values.length;
      if (!values.length) view.$("settingsMessage").textContent="No permission modes available. Check read-only access and selected extensions.";
      settingsHint();
    } catch {
      if(scope===editingSettings && version===scope.version)
        view.$("settingsMessage").textContent="Could not check permission modes. Reopen settings.";
    }
  }
  function renderSettings(settings) {
    const {policy} = editingSettings;
    const profile = settings.profile || "";
    const base = editingSettings.base = {...policy.defaults,...(profile && policy.profiles[profile])};
    const options = settings.options || {};
    fillChoice(view.$("cfgProfile"),[["","Workspace default"],...Object.keys(policy.profiles).map(k=>[k,k])],profile,false);
    for (const [el,key,values] of [
      ["cfgModel","model",policy.models],
      ["cfgEffort","effort",policy.efforts],
      ["cfgMode","permission_mode",policy.permission_modes]
    ]) {
      const value=base[key];
      const label=value ? value+" · Default" : "Default";
      fillChoice(view.$(el), [["",label],...values.map(v=>[v,v])],options[key],!values.length);
    }
    view.$("modelHint").textContent = policy.models.length ? "" : noModels;
    for (const [el,key] of [["cfgBudget","max_budget_usd"],["cfgTurns","max_turns"],["cfgTime","timeout_seconds"]]){
      view.$(el).value=options[key] ?? "";
      view.$(el).placeholder=String(base[key] ?? "Not set");
      view.$(el).max=policy[key] || (el==="cfgBudget"?1000000:"");
    }
    const inherited=policy.profiles[profile]?.read_only ?? policy.default_read_only;
    view.$("cfgRead").checked=editingSettings.readonly || (options.read_only ?? inherited);
    view.$("cfgRead").disabled=editingSettings.readonly || !!inherited;
    const chosen = options.extensions ?? base.extensions ?? [];
    const list=view.$("extensionList");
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
    view.$("settingsMessage").textContent="";
    settingsHint();
    void previewModes();
  }
  function setupExecutionDialog() {
    const config = !view.session?.closed && view.session?.configuration;
    editingSettings = {version:0,policy:view.data.execution,readonly:view.data.access==="read",
      id:config?.session_id,revision:config?.revision};
    view.$("settingsScope").textContent = (config ? view.title(view.session) : "New Session") + " · Changes apply to future turns";
    view.$("saveSettings").textContent = config ? "Save settings" : "Create Session";
    renderSettings(config?.settings || {});
    if (config?.unavailable) view.$("settingsMessage").textContent="Saved settings are unavailable. Choose settings allowed by this workspace.";
    settingsDialog.showModal();
  }
  view.$("executionSettings").onclick=setupExecutionDialog;
  view.$("cfgProfile").onchange=()=>renderSettings({profile:view.$("cfgProfile").value});
  view.$("resetSettings").onclick=()=>renderSettings({});
  view.$("cancelSettings").onclick=()=>settingsDialog.close();
  view.$("executionForm").onchange=e=>{
    if (!editingSettings) return;
    settingsHint();
    if (e.target.id==="cfgRead" || e.target.closest("#extensionList")) void previewModes();
  };
  view.$("importSettings").onclick=()=>view.$("chooseSettings").click();
  view.$("chooseSettings").onchange=async event=>{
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
        if (typeof value==="string" && value && Array.from(view.$(key).options).some(o=>o.value===value)){
          view.$(key).value=value;
          count++;
        }
      }
      settingsHint();
      view.$("settingsMessage").textContent=count ? count+" settings imported. Review before saving." : "No matching settings for this workspace.";
    } catch {
      if(scope===editingSettings)view.$("settingsMessage").textContent="Choose a valid JSON file up to 256 KiB.";
    }
  };
  view.$("executionForm").onsubmit=event=>{
    event.preventDefault();
    const {id,revision,base}=editingSettings;
    if (!runtime.view.online || runtime.view.locked || runtime.scope.retry || runtime.view.expired || view.$("saveSettings").disabled) return;
    if (id && (view.session?.id!==id || view.session.configuration?.revision!==revision)) {
      view.$("settingsMessage").textContent="Settings changed. Reopen to review the latest values.";
      return;
    }
    const options={};
    for (const [el,key] of [["cfgModel","model"],["cfgEffort","effort"],["cfgMode","permission_mode"],
      ["cfgBudget","max_budget_usd"],["cfgTurns","max_turns"],["cfgTime","timeout_seconds"]]){
      if (view.$(el).value) options[key]=view.$(el).type==="number"?view.$(el).valueAsNumber:view.$(el).value;
    }
    if (view.$("cfgRead").checked && !editingSettings.readonly) options.read_only=true;
    const selected=extensionChecks();
    const ids=selected.map(e=>e.value);
    if (JSON.stringify(ids)!==JSON.stringify(base.extensions||[])) options.extensions=ids;
    const settings={options};
    if (view.$("cfgProfile").value) settings.profile=view.$("cfgProfile").value;
    settingsDialog.close();
    if (!id) {
      const job=controller.openSession("");
      Object.assign(job.args,settings);
      controller.execute(job);
      return;
    }
    controller.execute({name:"session_settings",args:{session_id:id,request_id:crypto.randomUUID(),expected_revision:revision,settings},
      accept:()=>{runtime.scope.choices.delete(id);view.toast("Settings saved for future turns.");}});
  };

  return ()=>{editingSettings=null;settingsDialog.close();};
}
