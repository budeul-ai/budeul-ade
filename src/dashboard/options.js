// One-shot choices travel with a draft, never with a different workspace.

// The catalog already contains Claude Code CLI values and public model aliases.
export const noModels = "Use Workspace settings to manage model choices for this workspace.";
export function modelInfo(catalog, id) {
  return catalog?.models?.find(row => row.value === (id || "default"));
}
export function modelLabel(catalog, id, full=false) {
  const row = modelInfo(catalog,id);
  if (!row) return id || "Default model";
  return full && id && row.display_name !== id ? row.display_name + " · " + id : row.display_name;
}
export function modelHint(catalog, id, available) {
  if (catalog?.error==="invalid_claude_profile") return "Check Claude Code settings.json and its file permissions.";
  if (catalog?.preference_unavailable && !id)
    return "Your Claude Code Model is unavailable. Choose another Model or refresh in settings.";
  if (catalog && !catalog.available)
    return "Could not load Claude Code models. Refresh in settings or check the account.";
  if (!available) return noModels;
  const row = modelInfo(catalog,id);
  if (!row) return "";
  return [row.resolved_model, row.efforts?.length===0 ? "Effort unavailable" : ""].filter(Boolean).join(" · ");
}
export function modelEfforts(policy, id) {
  return modelInfo(policy.model_catalog,id)?.efforts ?? policy.efforts;
}
export function inheritedEffort(policy, profile, id) {
  return policy.profiles?.[profile]?.effort ?? policy.default_effort ??
    policy.model_catalog?.model_efforts?.[id || "default"] ??
    (!policy.model_catalog ? policy.defaults?.effort : undefined);
}
export function fillChoice(el, entries, selected, disabled) {
  const signature = JSON.stringify(entries);
  if (el.dataset.list !== signature) {
    el.replaceChildren(...entries.map(([value,text]) => new Option(text,value)));
    el.dataset.list = signature;
  }
  el.value = selected ?? "";
  el.disabled = !!disabled;
  el.parentElement.classList.toggle("chosen",!!selected);
}
// A different Model can make auto available again. Ask the same resolver
// used at launch and drop replies that belong to a different view or draft.
function permissionChoices(controller,id,policy,selection,overrides) {
  const state=controller.runtime.view;
  const current=selection?.permission_modes || policy.permission_modes;
  if (!overrides.model || !policy.model_catalog) {
    state.modePreview=null;
    return current;
  }
  const saved=selection?.settings || {};
  const preview={...saved,options:{...saved.options,...overrides}};
  const key=JSON.stringify([id,preview,policy.model_catalog,policy.permission_modes,
    policy.defaults,policy.profiles?.[saved.profile],selection?.revision]);
  if (state.modePreview?.key!==key) {
    const entry=state.modePreview={key,modes:current};
    controller.api("workspace_capabilities",{preview}).then(result=>{
      if (controller.runtime.view!==state || state.modePreview!==entry) return;
      entry.modes=result.preview?.permission_modes || current;
      controller.drawControls();
    }).catch(()=>{
      // Retain the narrower saved choices. The daemon still checks every start.
      if (state.modePreview===entry) state.modePreview=null;
    });
  }
  return state.modePreview.modes;
}
export function drawExecution(controller,id, disabled, fresh, active) {
  const {view,runtime}=controller;
  const policy = view.data.execution;
  view.$("runChoices").hidden = !policy;
  view.$("executionSettings").hidden=!policy;
  view.$("executionSettings").disabled=runtime.view.locked||!runtime.view.online||runtime.view.expired||!!runtime.scope.retry||view.data.quarantined;
  if(!policy && view.$("executionDialog").open) view.$("executionDialog").close();
  const gate = view.$("toolApproval");
  const pending = active?.approval;
  gate.hidden = !pending;
  if (!pending) {
    gate.replaceChildren();
    delete gate.dataset.id;
  } else {
    if (gate.dataset.id !== pending.approval_id) {
      gate.dataset.id = pending.approval_id;
      const sid = view.session.id, tid = active.id;
      gate.innerHTML = `<div class="grant-info"><b>${view.icon("shield")} File edit request</b><code></code><small></small></div>
        <div class="grant-actions"><button class="negative" data-choice="deny">Deny</button>
        <button class="primary" data-choice="allow">Allow once</button></div>`;
      gate.querySelector("code").textContent = pending.tool+" · "+pending.target;
      gate.querySelector("small").textContent = "Expires at "+new Date(pending.expires_at*1000).toLocaleTimeString()+" · One edit to this file";
      const box=document.createElement("div");
      box.className="review-diff";
      box.textContent="Loading proposed change…";
      gate.append(box);
      let reviewId;
      const renderPreview=async()=>{
        const request={session_id:sid,turn_id:tid,approval_id:pending.approval_id};
        delete gate.dataset.ready;
        reviewId=undefined;
        try {
          const result=await controller.api("approval_read",request);
          if (!box.isConnected || gate.dataset.id!==request.approval_id) return;
          if (result.approval_id!==request.approval_id || result.target!==pending.target) throw Error("approval_inactive");
          box.replaceChildren();
          if (result.stale) box.textContent="File changed since the request. Deny it and review a new edit.";
          else {
            if (result.preview==="available") {
              reviewId=result.review_id;
              const pre=document.createElement("pre");
              for (const line of result.diff.split("\n")){
                const el=document.createElement("span");
                if (line.startsWith("+")) el.className="added";
                if (line.startsWith("-")) el.className="removed";
                el.textContent=line;
                pre.append(el);
              }
              box.append(pre);
            } else box.textContent="Preview withheld. The edit may be sensitive, ambiguous, or too large. Review the target independently.";
            gate.dataset.ready=request.approval_id;
          }
        } catch (error) {
          if (!box.isConnected || gate.dataset.id!==request.approval_id) return;
          box.textContent=error.message==="approval_stale"?"File changed. Deny and request a new edit.":"Preview unavailable. ";
          const again=document.createElement("button");
          again.textContent="Retry preview";
          again.onclick=renderPreview;
          box.append(again);
        }
        if (box.isConnected) controller.drawControls();
      };
      void renderPreview();
      for (const button of gate.querySelectorAll("button[data-choice]")) {
        button.onclick = () => {
          if (view.session?.id !== sid || controller.currentJob().active?.approval?.approval_id !== pending.approval_id) return;
          controller.execute({name:"approval_respond",args:{session_id:sid,turn_id:tid,
            approval_id:pending.approval_id,review_id:reviewId,decision:button.dataset.choice}});
        };
      }
    }
    for (const button of gate.querySelectorAll("button"))
      button.disabled = runtime.view.locked || !runtime.view.online || !!runtime.scope.retry || runtime.view.expired || Date.now()>=pending.expires_at*1000 || (button.dataset.choice==="allow" && gate.dataset.ready!==pending.approval_id);
  }
  if (!policy) return;
  const base = (!fresh && view.session?.configuration?.effective) || policy.defaults || {};
  const overrides = runtime.scope.choices.get(id) || {};
  const catalog = policy.model_catalog;
  const selection = (!fresh && view.session?.configuration) || policy.default_settings;
  const selected = overrides.model || base.model;
  const model = modelInfo(catalog,selected);
  const efforts = modelEfforts(policy,selected);
  const choice = (element,key,values,label,current=base[key]) => {
    const el = view.$(element);
    const text = v => key==="model" ? modelLabel(catalog,v) : v;
    const fallback = text(current) || label;
    const entries = [["",fallback], ...values.filter(v=>v!==current).map(v=>[v,text(v)])];
    // An account refresh must never silently re-route an unsent draft.
    const missing = overrides[key] && !values.includes(overrides[key]);
    if (missing) entries.push([overrides[key],overrides[key]+" · Unavailable"]);
    fillChoice(el,entries, overrides[key]===current ? "" : overrides[key], disabled || (!missing && !values.length));
    el.parentElement.title = el.title = (key==="model" && modelHint(catalog,selected,values.length)) ||
       "This turn only · " + fallback + " by default";
    el.onchange = () => {
      if (el.value) overrides[key] = el.value;
      else delete overrides[key];
      if (key==="model") {
        const next = overrides.model || base.model;
        if (!modelEfforts(policy,next).includes(overrides.effort)) delete overrides.effort;
        if (overrides.permission_mode==="auto" && modelInfo(catalog,next)?.supports_auto===false)
          delete overrides.permission_mode;
      }
      runtime.scope.choices.set(id,overrides);
      controller.drawControls();
    };
  };
  choice("runModel","model",policy.models,"Default model");
  const effort = selection?.settings?.options?.effort ??
    inheritedEffort(policy,selection?.settings?.profile,selected);
  choice("runEffort","effort",efforts,efforts.length ? "Effort" : "No Effort",effort || null);
  const modes = permissionChoices(controller,id,policy,selection,overrides);
  choice("runMode","permission_mode",modes.filter(m=>m!=="auto" || model?.supports_auto!==false),"Permission mode");
}
