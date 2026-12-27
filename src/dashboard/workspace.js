// Public workspace preferences are versioned in ADE. Keep edits local to a
// single modal and listener view until the operator chooses Save.
import {fillChoice,modelEfforts,modelInfo,modelLabel} from "./options.js";

export function workspaceEditor(controller) {
  const {view,runtime,api,execute,currentJob}=controller;
  const {$,icon}=view;
  const dialog=$("workspacePolicy"), form=$("workspaceForm"), note=$("policyMessage");
  const link=document.createElement("button");
  link.id="manageWorkspace";
  link.innerHTML=icon("details",15)+"Workspace settings";
  $("railInfo").before(link);
  let editing=null;
  const selected=()=>$("policyProfile").value;
  const models=()=>[...$("builtinModels").querySelectorAll("input:checked")].map(el=>el.value);
  const allModels=()=>[...new Set([...editing.operator_models,...models()])];
  const notice=text=>{note.hidden=!text;note.textContent=text||"";};

  function updateModel() {
    const policy=editing.effective || view.data.execution;
    const id=$("policyModel").value || (selected() && editing.settings.defaults.model) || editing.operator_defaults?.model;
    const levels=modelEfforts(policy,id);
    const modes=policy.permission_modes.filter(m=>m!=="auto" || modelInfo(policy.model_catalog,id)?.supports_auto!==false);
    for (const [el,values] of [["policyEffort",levels],["policyMode",modes]]) {
      fillChoice($(el),[["","Inherit"],...values.map(m=>[m,m])],
        values.includes($(el).value) ? $(el).value : "", !values.length);
    }
  }
  function changedModels() {
    const value=$("policyModel").value;
    const labels=allModels();
    const catalog=(editing.effective || view.data.execution).model_catalog;
    fillChoice($("policyModel"),[["","Inherit"],...labels.map(m=>[m,modelLabel(catalog,m)])],
      labels.includes(value)?value:"",!labels.length);
    updateModel();
  }
  $("policyModel").onchange=updateModel;

  function showProfile() {
    const key=selected();
    const item=key && key!=="*"?editing.settings.profiles[key]:editing.settings.defaults;
    $("policyNewName").hidden=key!=="*";
    $("deleteProfile").hidden=!key||key==="*";
    $("profileName").required=key==="*";
    $("profileName").value="";
    changedModels();
    const policy=editing.effective || view.data.execution;
    const chosen=key==="*"?{}:item;
    $("policyModel").value=chosen.model || "";
    updateModel();
    $("policyEffort").value=chosen.effort || "";
    $("policyMode").value=chosen.permission_mode || "";
    $("policyRead").checked=view.data.access==="read" || !!chosen.read_only;
    $("policyRead").disabled=view.data.access==="read";
    for(const [el,field] of [["policySteps","max_turns"],["policyBudget","max_budget_usd"],["policyTimeout","timeout_seconds"]]){
      $(el).value=chosen[field]??"";
      $(el).placeholder=String(policy[field]??"Inherit");
      $(el).max=policy[field]||1000000;
    }
    $("savePolicy").textContent=key==="*"?"Create profile":"Save changes";
    notice(editing.unavailable ? "Saved choices no longer match the operator policy. Reset or repair them.":"");
  }

  async function open() {
    if(!runtime.view.online || runtime.view.locked || runtime.view.expired || runtime.scope.retry)return;
    const owner=runtime.view;
    $("executionDialog").close();
    editing=null;
    notice("Loading workspace policy…");
    $("workspaceFields").disabled=true;
    $("savePolicy").disabled=$("clearPolicy").disabled=true;
    dialog.showModal();
    try{
      const result=await api("workspace_settings");
      if(!dialog.open || runtime.view!==owner)return;
      editing=result;
      $("policyTitle").textContent=view.data.workspace || "Current workspace";
      const fixed=result.operator_profiles;
      $("managedProfiles").textContent=fixed.length?"Operator profiles · "+fixed.join(", "):"";
      const container=$("builtinModels");
      container.replaceChildren();
      for (const id of result.builtin_models) {
        const label=document.createElement("label"),box=document.createElement("input");
        box.value=id;
        box.type="checkbox";
        box.checked=result.settings.models.includes(id);
        box.onchange=changedModels;
        label.append(box,document.createTextNode(id));
        container.append(label);
      }
      if(!container.childElementCount) {
        container.textContent=result.operator_models.length?result.operator_models.join(" · "):"No model aliases enabled by the operator.";
      }
      $("catalogNote").textContent=result.builtin_models.length?
        "Enable built-in Claude Code aliases. Model availability depends on your account.":
        result.effective?.model_catalog ? "Model and Effort choices come from the trusted Claude Code installation." :
        "These model aliases are managed by the operator.";
      fillChoice($("policyProfile"),[["","Workspace defaults"],
        ...Object.keys(result.settings.profiles).map(k=>[k,k]),["*","+ New profile"]],"",false);
      showProfile();
      const blocked=!result.can_manage || !!currentJob().active || view.data.quarantined;
      $("workspaceFields").disabled=$("savePolicy").disabled=$("clearPolicy").disabled=blocked;
      if(blocked)notice("Workspace changes require operator access and an idle workspace.");
    }catch(error){
      if(dialog.open && runtime.view===owner)notice("Workspace settings unavailable. Check the daemon version and connection.");
    }
  }
  function commit(settings) {
    if(!editing || $("savePolicy").disabled || runtime.view.locked || runtime.scope.retry)return;
    const args={request_id:crypto.randomUUID(),expected_revision:editing.revision,settings};
    dialog.close();
    execute({name:"workspace_settings",args,accept:()=>{
      runtime.scope.choices.clear();
      view.toast("Workspace settings saved.");
    }});
  }
  function preferences(){
    return {models:models(),defaults:{...editing.settings.defaults},profiles:{...editing.settings.profiles}};
  }
  form.onsubmit=event=>{
    event.preventDefault();
    if(!editing)return;
    const settings=preferences();
    const key=selected()==="*"?$("profileName").value.trim():selected();
    if(selected()==="*" && (!/^[A-Za-z0-9][A-Za-z0-9_.-]{0,39}$/.test(key) ||
        Object.hasOwn(settings.profiles,key)||editing.operator_profiles.includes(key))){
      return notice("Choose a unique profile name of up to 40 characters.");
    }
    const options=key?{...(Object.hasOwn(settings.profiles,key)?settings.profiles[key]:{})}:settings.defaults;
    for(const [el,field] of [["policyModel","model"],["policyMode","permission_mode"],["policyEffort","effort"],
      ["policySteps","max_turns"],["policyBudget","max_budget_usd"],["policyTimeout","timeout_seconds"]]){
      if($(el).value)options[field]=$(el).type==="number"?$(el).valueAsNumber:$(el).value;
      else delete options[field];
    }
    if($("policyRead").checked)options.read_only=true;
    else delete options.read_only;
    if(key)settings.profiles[key]=options;
    if(options.read_only && ["manual","acceptEdits"].includes(options.permission_mode))
      return notice("Choose plan or dontAsk for read-only work.");
    if([settings.defaults,...Object.values(settings.profiles)].some(o=>o.model&&!allModels().includes(o.model)))
      return notice("A profile or workspace default still uses a disabled model.");
    commit(settings);
  };
  $("deleteProfile").onclick=()=>{
    if(!editing||!selected()||selected()==="*")return;
    const settings=preferences();
    delete settings.profiles[selected()];
    commit(settings);
  };
  $("clearPolicy").onclick=()=>{
    if(!editing)return;
    if($("clearPolicy").dataset.confirm==="yes"){commit({});return;}
    $("clearPolicy").dataset.confirm="yes";
    $("clearPolicy").textContent="Confirm reset";
    notice("This clears saved workspace defaults, optional model aliases and custom profiles. Sessions are preserved.");
  };
  $("policyProfile").onchange=showProfile;
  $("cancelPolicy").onclick=()=>dialog.close();
  dialog.onclose=()=>{
    if(!dialog.open){
      editing=null;
      delete $("clearPolicy").dataset.confirm;
      $("clearPolicy").textContent="Reset workspace";
    }
  };
  $("openWorkspacePolicy").onclick=link.onclick=open;
  return {reset:()=>{editing=null;dialog.close();},draw:()=>{
    link.disabled=runtime.view.expired || runtime.view.locked || !runtime.view.online || !!runtime.scope.retry;
  }};
}
