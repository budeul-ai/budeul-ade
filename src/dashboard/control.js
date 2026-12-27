// Interactive commands only. Static exports never include this script.
const access = snapshot.desktop ? null : (() => {
  const key = "ade.console";
  const fragment = location.hash.slice(1);
  if (fragment) history.replaceState(null, "", "/");
  if (/^[a-f0-9]{64}$/.test(fragment)) {
    sessionStorage.setItem(key, fragment);
    sessionStorage.removeItem("ade.selected");
  }
  return sessionStorage.getItem(key);
})();
if (!snapshot.desktop) selectedId = sessionStorage.getItem("ade.selected");
const draft = $("draft"),
  submit = $("submitTurn"),
  banner = $("controlBanner");
let historySession = null;
let drafts = new Map(),
  sent = new Map();
let editorId = null,
  locked = false,
  online = false,
  expired = false;
let polling = false, reviewedTurn = null,
  serial = 0,
  retry = null,
  errorMessage = "",
  closing = null;
const toolbar = document.querySelector(".toolbar");
document
  .querySelector("#sidebar .heading")
  .insertAdjacentHTML("beforebegin", `<button id="newSession">${icon("edit", 15)} New Session</button>`);
toolbar
  .querySelector("#mode")
  .insertAdjacentHTML(
    "afterend",
    `<button id="closeSession" title="세션 종료" aria-label="세션 종료" hidden>${icon("stop")}</button>`,
  );
document.body.classList.add("no-review");
const sessionDialogBusy = setupNewSession();
const errors = {
  model_unavailable: "Model unavailable. Choose a model allowed by this workspace.",
  approval_stale: "The target changed. Deny this request and ask for a new edit.",
  preview_unavailable: "The preview is unavailable. Inspect the file before continuing.",
  approval_inactive: "This approval request has already ended.",
  approval_not_found: "The approval request expired or the workspace changed.",
  execution_policy_changed: "실행 정책이 바뀌었습니다. 현재 작업이 끝난 후 새 설정으로 지시를 보내세요.",
  execution_limit_exceeded: "작업 공간이 허용한 실행 한도를 확인하세요.",
  permission_mode_unavailable: "Permission mode unavailable for these settings.",
  settings_changed: "다른 곳에서 설정을 변경했습니다. 최신 설정을 확인하세요.",
  lease_changed: "접근 권한이 만료되었거나 교체되었습니다. 새 실행 파일로 다시 연결하세요.",
  offline: "서버와 연결이 끊겼습니다. 연결을 복구하고 있습니다.",
  workspace_busy: "다른 턴이 실행 중입니다. 완료된 뒤 다시 전송하세요.",
  workspace_quarantined: "결과가 불확실해 작업 폴더가 격리되었습니다. 재실행하지 마세요.",
  session_closed: "종료된 세션입니다. 새 세션에서 시작하세요.",
  session_busy: "실행 중인 턴이 끝나야 종료할 수 있습니다.",
  followup_pending: "예약된 지시가 있습니다. 먼저 철회하거나 실행을 기다려 주세요.",
  followup_not_found: "예약 상태가 변경되었습니다. 현재 턴을 확인하세요.",
  turn_not_running: "원래 턴이 이미 끝났습니다. 내용을 확인하고 새 턴으로 전송하세요.",
  invalid_arguments:
    "입력한 내용을 확인하세요. 세션 이름은 80자 이내의 문자, 숫자, 공백, 점, 괄호, 하이픈과 밑줄만 사용할 수 있습니다.",
  request_conflict: "같은 요청 ID의 내용이 다릅니다. 원래 요청 상태를 확인하세요.",
};
const explain = (code) => errors[code] || `요청을 처리하지 못했습니다 (${code})`;
function disableAccess(reason) {
  expired = true;
  online = false;
  sessionStorage.removeItem("ade.console");
  drafts.clear();
  runChoices.clear();
  $("executionDialog").close();
  sent.clear();
  draft.value = "";
  retry = null;
  errorMessage = reason || (access || snapshot.desktop ? errors.lease_changed : "비공개 실행 파일 open.html을 열어 연결하세요.");
  $("createDialog").close();
  $("closeDialog").close();
  document.body.classList.remove("mobile-review", "expanded");
  receive({ sessions: [], generation: "—", access: "read", at: Date.now() / 1000 });
  $("mode").textContent = "Disconnected";
}
async function api(name, args = {}) {
  if (snapshot.desktop) return desktopRequest(name,args);
  const response = await fetch("/api", {
    method: "POST",
    headers: { "Content-Type": "application/json", "X-ADE-Console": access },
    body: JSON.stringify({ name, arguments: args }),
    credentials: "omit",
    redirect: "error",
    cache: "no-store",
    signal: AbortSignal.timeout(12000),
  });
  if (response.status === 401 || response.status === 403) {
    disableAccess();
    throw Error("lease_changed");
  }
  if (response.status === 204) return null;
  const result = await response.json();
  if (!response.ok) throw Error(result.error || "server_error");
  return result;
}
function rememberSelection(id) {
  if (snapshot.desktop) window.desktopSelection(id);
  else sessionStorage.setItem("ade.selected", id);
}
function selectConversation(id) {
  selectedId = id;
  selectedTurn = null;
  tab = "output";
  filter = "all";
  panel = "changes";
  $("query").value = "";
  rememberSelection(id);
  document.body.classList.remove("mobile-review", "expanded", "menu");
}
function currentJob() {
  const owner = data?.sessions.find((s) => running(status(s.turns[0])));
  return owner ? { owner, active: owner.turns[0] } : {};
}
function rememberDraft() {
  if (editorId) drafts.set(editorId, draft.value);
}
function resizeComposer() {
  draft.style.height = "auto";
  draft.style.height = Math.min(draft.scrollHeight + 3, 250) + "px";
}
function userMessage(t) {
  const text = sent.get(t.requestTag);
  return text ? `<div class="sent">${escapeText(text)}</div>` : "";
}
function welcome() {
  const samples = [
    [
      "folder",
      "코드 살펴보기",
      "README.md를 읽고 프로젝트의 구조와 주요 파일을 한국어로 설명해 줘. 파일은 수정하지 마.",
    ],
    [
      "search",
      "버그 찾기",
      "테스트를 읽고 실패할 수 있는 경우를 찾아서 원인을 설명해 줘. 아직 코드를 수정하지 마.",
    ],
    ...(data.access === "edit"
      ? [
          [
            "edit",
            "작은 변경",
            "README.md에 처음 시작하는 사람을 위한 짧은 사용 예시를 한 개 추가하고 변경 내용을 알려 줘.",
          ],
        ]
      : []),
  ];
  return `<div class="starting">${claude}<h1>어떤 작업을 시작할까요?</h1>
   <p>${escapeText(data.workspace || "현재 작업 폴더")}에서 Claude Code와 대화를 시작하세요.</p>
   <div class="presets">${samples.map(([name, label, text]) => `<button data-sample="${escapeText(text)}">${icon(name, 15)}${label}</button>`).join("")}</div>
 </div>`;
}
function drawControls() {
  const { owner, active } = currentJob();
  const latest = session?.turns[0],
    mine = owner && owner === session;
  const canQueue =
    mine && active.status === "running" && !active.target && data.allowFollowups && !active.pendingTag;
  const stopped = expired || !online || data.quarantined;
  const past = turn && turn !== latest;
  const closingSession = session?.closed;
  const needsSession = !session || closingSession;
  const id = session?.id || "new";
  if (editorId !== id) {
    rememberDraft();
    editorId = id;
    draft.value = drafts.get(id) || "";
    resizeComposer();
  }
  $("denialRecovery").hidden=!session?.resumeTurnId;
  $("resumeDenied").disabled=!!(stopped||locked||retry);
  $("newSession").disabled = stopped || locked || !!retry;
  $("closeSession").hidden = !session || closingSession;
  $("closeSession").disabled = stopped || locked || !!mine || !!retry;
  $("railInfo").innerHTML =
    `<div class="row">${icon("shield", 16)} Local operator <div class="spacer"></div>${online ? "Connected" : "Disconnected"}</div>`;
  if (!turn && !stopped) $("transcript").innerHTML = welcome();
  if (turn && tab === "output") {
    const thread = $("transcript").querySelector(".thread");
    if (thread && !thread.querySelector(".sent"))
      thread.insertAdjacentHTML("afterbegin", userMessage(turn));
    const older = session.turns.filter((t) => t.number < turn.number);
    if (thread && older.length && !$("earlier")) {
      thread.insertAdjacentHTML(
        "beforebegin",
        `<details class="earlier" id="earlier"><summary>이전 대화 ${older.length}개</summary></details>`,
      );
      const prior=$("earlier");
      prior.ontoggle = (e) => {
        const item=e.currentTarget;
        if(!item.isConnected) return;
        if(!item.open) {historySession=null;return;}
        if (data.format==="selection" && !data.history) {
          historySession=session.id;
          void refresh(true);
          return;
        }
        if(item.querySelector("article"))return;
        for (const t of older.slice().reverse())
          item.insertAdjacentHTML(
            "beforeend",
            `<article>${userMessage(t)}<small>Turn ${t.number} · ${escapeText(t.status)}</small>${markdown(t.output?.answer || t.error || "")}</article>`,
          );
      };
      if(historySession===session.id)prior.open=true;
    }
  }
  $("activeTask").hidden = !active;
  $("taskState").textContent = active
    ? mine
      ? active.approval ? "Awaiting approval" : { queued: "실행 준비 중", running: "실행 중", cancelling: "종료 확인 중" }[active.status]
      : `${title(owner)} 실행 중`
    : "";
  $("gotoActive").hidden = !!mine;
  $("cancelTurn").hidden = !mine;
  $("cancelTurn").disabled = locked || stopped || active?.status === "cancelling";
  $("queuedTask").hidden = !mine || !active?.pendingTag;
  $("queueState").textContent = "성공 후 실행 예약 · " + (sent.get(active?.pendingTag) || "후속 지시 1개");
  $("withdraw").disabled = locked || stopped || active?.status !== "running";
  $("createSession").disabled = stopped || locked || !!retry || sessionDialogBusy();
  const disabled = stopped || locked || !!retry || !!(active && !canQueue) || past;
  draft.disabled = !!disabled;
  drawExecution(id, disabled, needsSession, mine && active);
  draft.placeholder = stopped
    ? "연결을 확인하세요"
    : past
      ? "최신 턴으로 이동해 지시를 입력하세요"
      : active && !mine
        ? "다른 세션이 작업 폴더를 사용 중입니다"
        : active?.pendingTag
          ? "후속 지시가 예약되었습니다"
          : canQueue
            ? "현재 턴이 성공한 뒤 실행할 지시를 입력하세요…"
            : active
              ? "실행 상태를 확인하고 있습니다…"
              : needsSession
                ? "새 세션에서 시작할 작업을 입력하세요…"
                : "Claude Code에 지시를 입력하세요…";
  $("composeMode").innerHTML =
    claude + (canQueue ? "성공 후 다음 턴" : needsSession ? "New Session" : "Claude Code");
  submit.innerHTML =
    (canQueue ? "예약" : needsSession ? "새 세션 시작" : "전송") + icon(canQueue ? "clock" : "right", 16);
  submit.disabled = !!disabled || !draft.value.trim();
  const issue = expired
    ? errorMessage
    : !online
      ? errors.offline
      : retry
        ? "응답을 확인하지 못했습니다. 같은 요청 ID로 결과를 다시 확인하세요."
        : errorMessage;
  banner.hidden = !issue && !past;
  banner.replaceChildren(document.createTextNode(issue || "이전 턴을 보고 있습니다."));
  if (!expired && online && (retry || past)) {
    const button = document.createElement("button");
    button.textContent = retry ? "같은 요청 재확인" : "최신 턴으로";
    button.onclick = retry ? () => execute(retry) : () => chooseTurn(latest.number);
    banner.append(button);
  }
}
async function refresh(force = false) {
  if (expired || (snapshot.desktop && !window.desktopReady()) || (!force && (locked || polling))) return;
  polling = true;
  const tick = ++serial;
  try {
    const previous=turn;
    const next = await api("state", {
      format:"selection",
      session_id: selectedId || null,
      turn_id:selectedTurn || null,
      search_index:!!$("query").value.trim(),
      history:!!selectedId && selectedId===historySession,
      known_turn_id:previous?.id,
      after_seq:previous?.output?.progress ? previous.events : 0,
      output_digest:previous?.outputDigest,
      revision: force || !online ? null : data?.revision,
    });
    if (tick !== serial || expired) return;
    const restored = !online;
    online = true;
    lastPulse = Date.now() / 1000;
    if (next) {
      if(next.format==="selection"){
        const focus=next.sessions[0];
        const detail=focus?.turns.find(t=>t.id===selectedTurn)||focus?.turns[0];
        if(detail?.outputUnchanged){
          if(!previous?.output || previous.id!==detail.id || previous.outputDigest!==detail.outputDigest)throw Error("state_changed");
          detail.output=previous.output;
        }
        if(detail?.output?.afterSeq){
          if(previous?.id!==detail.id || detail.output.afterSeq!==previous.events)throw Error("state_changed");
          detail.output.progress=[...(previous.output?.progress||[]),...detail.output.progress].slice(0,128);
        }
      }
      if (!selectedId || !next.sessions.some((s) => s.id === selectedId)) selectedId = next.sessions[0]?.id;

      receive(next);
      if (turn?.output?.patch && !mobile.matches && turn?.id !== reviewedTurn) {
        document.body.classList.remove("no-review");
        reviewedTurn = turn.id;
      }
    } else if (restored) drawControls();
    refreshTime();
  } catch {
    if (expired || tick !== serial) return;
    online = false;
    if (data) drawControls();
    else {
      banner.hidden = false;
      banner.textContent = errors.offline;
    }
  } finally {
    if (tick === serial) polling = false;
  }
}
async function dispatchJob(job) {
  if (snapshot.desktop && job.uncertain) {
    const {session_id, request_id, turn_id} = job.args;
    try {
      if (job.name === "turn_start")
        return await api("turn_read", {session_id, request_id, view: "status"});
      if (job.name === "turn_followup")
        return await api("turn_followup", {session_id, request_id, turn_id, action: "status"});
    } catch (e) {
      if (!["turn_not_found", "followup_not_found"].includes(e.message)) throw e;
    }
  }
  return api(job.name, job.args);
}
async function execute(job) {
  if (!job || locked || !online || expired) return;
  locked = true;
  serial++;
  retry = null;
  errorMessage = "";
  drawControls();
  try {
    // Network retries reuse the exact action, request ID, target and prompt.
    while (job) {
      let result;
      for (let i = 0; i < 2; i++) {
        try {
          result = await dispatchJob(job);
          break;
        } catch (e) {
          if (!["TypeError", "TimeoutError", "SyntaxError"].includes(e.name)) throw e;
          job.uncertain = true;
          if (i === 1) {
            retry = job;
            return;
          }
        }
      }
      job = await job.accept?.(result);
    }
  } catch (e) {
    if (!expired) {
      errorMessage = explain(e.message);
      if ($("createDialog").open) {
        $("nameError").hidden = false;
        $("nameError").textContent = errorMessage;
      }
    }
  } finally {
    if (retry) $("createDialog").close();
    if (!expired) await refresh(true);
    locked = false;
    if (expired && snapshot.desktop) showConnection();
    if (!expired) {
      drawControls();
      if (!draft.disabled && !$("createDialog").open && !mobile.matches)
        draft.focus({preventScroll:true});
    }
  }
}
async function requestTag(key) {
  const bytes = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(key));
  return Array.from(new Uint8Array(bytes), (v) => v.toString(16).padStart(2, "0")).join("");
}
function startTurn(id, text, follow, parent) {
  const key = crypto.randomUUID();
  const args = { session_id: id, request_id: key, prompt: text };
  const overrides=runChoices.get(editorId);
  if (overrides && Object.keys(overrides).length) args.options={...overrides};
  if (follow) Object.assign(args, { turn_id: parent, action: "queue" });
  return {
    name: follow ? "turn_followup" : "turn_start",
    args,
    accept: async (result) => {
      sent.set(await requestTag(key), text);
      runChoices.delete(editorId);
      drafts.delete(id);
      draft.value = "";
      resizeComposer();
      selectConversation(id);
      if (follow)
        toast(result.delivery === "pending" ? "후속 지시가 예약되었습니다." : "예약 상태를 확인했습니다.");
    },
  };
}
function openSession(label, text) {
  const args = { request_id: crypto.randomUUID() };
  if (label) args.label = label;
  return {
    name: "session_open",
    args,
    accept: (result) => {
      const previous = editorId;
      $("createDialog").close();
      selectConversation(result.session_id);
      if (text) {
        drafts.delete(previous);
        draft.value = "";
        drafts.set(result.session_id, text);
        return startTurn(result.session_id, text, false);
      }
    },
  };
}
function send() {
  if (submit.disabled || locked) return;
  const text = draft.value;
  if (!text.trim() || new TextEncoder().encode(text).length > 65536) {
    toast("1~65536 바이트로 입력해 주세요.");
    return;
  }
  const { active } = currentJob();
  if (!session || session.closed) execute(openSession("", text));
  else execute(startTurn(session.id, text, !!active, active?.id));
}
draft.oninput = () => {
  rememberDraft();
  resizeComposer();
  submit.disabled = locked || !draft.value.trim() || !online || !!retry;
};
draft.onkeydown = (e) => {
  if (e.key === "Enter" && !e.shiftKey && !e.isComposing && e.keyCode !== 229) {
    e.preventDefault();
    send();
  }
};
submit.onclick = send;
$("resumeDenied").onclick=()=>{
  if(session?.resumeTurnId) execute({name:"session_resume",args:{session_id:session.id,turn_id:session.resumeTurnId}});
};
$("closeSession").onclick = () => {
  closing = session.id;
  $("closeNote").textContent =
    title(session) + " 대화는 종료 후에도 볼 수 있습니다. 같은 세션에 추가 지시를 보낼 수 없게 됩니다.";
  $("closeDialog").showModal();
};
$("backClose").onclick = () => $("closeDialog").close();
$("confirmClose").onclick = () => {
  $("closeDialog").close();
  execute({
    name: "session_close",
    args: { session_id: closing },
    accept: () => toast("세션을 종료했습니다."),
  });
};
$("gotoActive").onclick = () => {
  selectConversation(currentJob().owner.id);
  render();void refresh(true);
};
$("cancelTurn").onclick = () => {
  const { owner, active } = currentJob();
  if (owner !== session || !active) return;
  execute({
    name: "turn_cancel",
    args: { session_id: owner.id, turn_id: active.id },
    accept: (r) =>
      toast(
        r.status === "cancelling"
          ? "취소를 요청했습니다. 종료를 확인하고 있습니다."
          : "최종 상태를 확인했습니다.",
      ),
  });
};
$("withdraw").onclick = () => {
  const { owner, active } = currentJob();
  if (owner !== session || !active?.pendingTag) return;
  execute({
    name: "withdraw",
    args: { session_id: owner.id, turn_id: active.id, pendingTag: active.pendingTag },
    accept: () => toast("예약을 철회했습니다."),
  });
};
document.addEventListener("click", (e) => {
  const target = e.target.closest("button");
  if (target?.dataset.sample && !draft.disabled) {
    draft.value = target.dataset.sample;
    draft.oninput();
    draft.focus();
  }
  if (target?.dataset.session) {
    rememberSelection(target.dataset.session);
    historySession=null;
    if (!locked) refresh(true);
  }
});
function beginPolling(initial = true) {
  if (initial) refresh(true);
  setInterval(() => {
    if (!document.hidden && !locked && !expired) refresh();
  }, 900);
  document.addEventListener("visibilitychange", () => {
    if (!document.hidden) refresh();
  });
}

if (!snapshot.desktop) {
  if (access) beginPolling();
  else disableAccess();
}
