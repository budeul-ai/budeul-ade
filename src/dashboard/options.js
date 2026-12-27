// One-shot choices travel with a draft, never with a different workspace.
let runChoices = new Map();
const modeNames = { dontAsk:"사전 허용만", manual:"수동 승인", plan:"계획", acceptEdits:"편집 수락", auto:"자동" };
const effortNames = {low:"Low",medium:"Medium",high:"High",xhigh:"Extra high",max:"Max"};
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
      gate.innerHTML = `<div class="grant-info"><b>${icon("shield")} 파일 변경 승인 요청</b><code></code><small></small></div>
        <div class="grant-actions"><button class="negative" data-choice="deny">거부</button>
        <button class="primary" data-choice="allow">이번만 허용</button></div>`;
      gate.querySelector("code").textContent = pending.tool+" · "+pending.target;
      gate.querySelector("small").textContent = new Date(pending.expires_at*1000).toLocaleTimeString()+"까지 응답 가능 · 이 파일에 대한 변경 1회";
      for (const button of gate.querySelectorAll("button")) {
        button.onclick = () => {
          if (session?.id !== sid || currentJob().active?.approval?.approval_id !== pending.approval_id) return;
          execute({name:"approval_respond",args:{session_id:sid,turn_id:tid,
            approval_id:pending.approval_id,decision:button.dataset.choice}});
        };
      }
    }
    for (const button of gate.querySelectorAll("button"))
      button.disabled = locked || !online || !!retry || expired || Date.now()>=pending.expires_at*1000;
  }
  if (!policy) return;
  const base = (!fresh && session?.configuration?.effective) || policy.defaults;
  const overrides = runChoices.get(id) || {};
  const choice = (element,key,values,label,names={}) => {
    const el = $(element);
    const current = base[key];
    const fallback = current ? (names[current] || current) : label;
    fillChoice(el,[["",fallback],...values.filter(v=>v!==current).map(v=>[v,names[v] || v])],
      overrides[key]===current ? "" : overrides[key], disabled || !values.length);
    el.title = !values.length ? "작업 공간에서 지정한 기본값을 사용합니다" :
       "이번 실행에만 적용 · 기본값 "+fallback;
    el.onchange = () => {
      if (el.value) overrides[key] = el.value;
      else delete overrides[key];
      runChoices.set(id,overrides);
      drawControls();
    };
  };
  choice("runModel","model",policy.models,"기본 모델");
  choice("runEffort","effort",policy.efforts,"추론 강도",effortNames);
  const selection = (!fresh && session?.configuration) || policy.default_settings;
  const modes = selection?.permission_modes || policy.permission_modes;
  if (overrides.permission_mode && !modes.includes(overrides.permission_mode))
    delete overrides.permission_mode;
  choice("runMode","permission_mode",modes,"권한",modeNames);
}
