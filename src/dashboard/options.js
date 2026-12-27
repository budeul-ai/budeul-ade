// One-shot choices travel with a draft, never with a different workspace.

// The catalog already contains Claude Code CLI values and public model aliases.
export const noModels = "Use Workspace settings to manage model choices for this workspace.";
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
  const choice = (element,key,values,label) => {
    const el = view.$(element);
    const current = base[key];
    const fallback = current || label;
    if (!values.includes(overrides[key])) delete overrides[key];
    fillChoice(el,[["",fallback],...values.filter(v=>v!==current).map(v=>[v,v])],
      overrides[key]===current ? "" : overrides[key], disabled || !values.length);
    el.parentElement.title = el.title = !values.length && key==="model" ? noModels :
       "This turn only · " + fallback + " by default";
    el.onchange = () => {
      if (el.value) overrides[key] = el.value;
      else delete overrides[key];
      runtime.scope.choices.set(id,overrides);
      controller.drawControls();
    };
  };
  choice("runModel","model",policy.models,"Default model");
  choice("runEffort","effort",policy.efforts,"Effort");
  const selection = (!fresh && view.session?.configuration) || policy.default_settings;
  const modes = selection?.permission_modes || policy.permission_modes;
  choice("runMode","permission_mode",modes,"Permission mode");
}
