// One-shot choices travel with a draft, never with a different workspace.
let runChoices = new Map();
// The catalog already contains Claude Code CLI values and public model aliases.
const noModels = "No model choices in this workspace. Set execution.models in the workspace config.json to enable them.";
function fillChoice(el, entries, selected, disabled) {
  const signature = JSON.stringify(entries);
  if (el.dataset.list !== signature) {
    el.replaceChildren(...entries.map(([value,text]) => new Option(text,value)));
    el.dataset.list = signature;
  }
  el.value = selected ?? "";
  el.disabled = !!disabled;
  el.parentElement.classList.toggle("chosen",!!selected);
}
function drawExecution(id, disabled, fresh, active) {
  const policy = data.execution;
  $("runChoices").hidden = !policy;
  $("executionSettings").hidden=!policy;
  $("executionSettings").disabled=locked||!online||expired||!!retry||data.quarantined;
  if(!policy && $("executionDialog").open) $("executionDialog").close();
  const gate = $("toolApproval");
  const pending = active?.approval;
  gate.hidden = !pending;
  if (!pending) {
    gate.replaceChildren();
    delete gate.dataset.id;
  } else {
    if (gate.dataset.id !== pending.approval_id) {
      gate.dataset.id = pending.approval_id;
      const sid = session.id, tid = active.id;
      gate.innerHTML = `<div class="grant-info"><b>${icon("shield")} File edit request</b><code></code><small></small></div>
        <div class="grant-actions"><button class="negative" data-choice="deny">Deny</button>
        <button class="primary" data-choice="allow">Allow once</button></div>`;
      gate.querySelector("code").textContent = pending.tool+" · "+pending.target;
      gate.querySelector("small").textContent = "Expires at "+new Date(pending.expires_at*1000).toLocaleTimeString()+" · One edit to this file";
      const box=document.createElement("div");
      box.className="review-diff";
      box.textContent="Loading proposed change…";
      gate.append(box);
      const renderPreview=async()=>{
        const request={session_id:sid,turn_id:tid,approval_id:pending.approval_id};
        delete gate.dataset.ready;
        try {
          const result=await api("approval_read",request);
          if (!box.isConnected || gate.dataset.id!==request.approval_id) return;
          if (result.approval_id!==request.approval_id || result.target!==pending.target) throw Error("approval_inactive");
          box.replaceChildren();
          if (result.stale) box.textContent="File changed since the request. Deny it and review a new edit.";
          else {
            if (result.preview==="available") {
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
        if (box.isConnected) drawControls();
      };
      void renderPreview();
      for (const button of gate.querySelectorAll("button[data-choice]")) {
        button.onclick = () => {
          if (session?.id !== sid || currentJob().active?.approval?.approval_id !== pending.approval_id) return;
          execute({name:"approval_respond",args:{session_id:sid,turn_id:tid,
            approval_id:pending.approval_id,decision:button.dataset.choice}});
        };
      }
    }
    for (const button of gate.querySelectorAll("button"))
      button.disabled = locked || !online || !!retry || expired || Date.now()>=pending.expires_at*1000 || (button.dataset.choice==="allow" && gate.dataset.ready!==pending.approval_id);
  }
  if (!policy) return;
  const base = (!fresh && session?.configuration?.effective) || policy.defaults || {};
  const overrides = runChoices.get(id) || {};
  const choice = (element,key,values,label) => {
    const el = $(element);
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
      runChoices.set(id,overrides);
      drawControls();
    };
  };
  choice("runModel","model",policy.models,"Default model");
  choice("runEffort","effort",policy.efforts,"Effort");
  const selection = (!fresh && session?.configuration) || policy.default_settings;
  const modes = selection?.permission_modes || policy.permission_modes;
  choice("runMode","permission_mode",modes,"Permission mode");
}
