import {workspaceEditor} from "./workspace.js";
import {createView} from "./app.js";
import {OperatorState,mergeSelection} from "./state.js";
import {operatorClient,dispatchJob} from "./api.js";
import {setupNewSession} from "./session.js";
import {setupSettings} from "./settings.js";
import {drawExecution} from "./options.js";

export function startOperator(host){
  const runtime=new OperatorState();
  const actions={};
  const view=createView(actions);
  const api=operatorClient(host,runtime);
  const draft = view.$("draft"),
    submit = view.$("submitTurn"),
    banner = view.$("controlBanner");
  const toolbar = document.querySelector(".toolbar");
  document
    .querySelector("#sidebar .heading")
    .insertAdjacentHTML("beforebegin", `<button id="newSession" disabled>${view.icon("edit", 15)} New Session</button>`);
  toolbar
    .querySelector("#mode")
    .insertAdjacentHTML(
      "afterend",
      `<button id="closeSession" title="세션 종료" aria-label="세션 종료" hidden>${view.icon("stop")}</button>`,
    );
  document.body.classList.add("no-review");
  const controller={view,runtime,host,api,drawControls,currentJob,execute,openSession,selectConversation,refresh};
  Object.assign(actions,{drawControls,refresh,locked:()=>runtime.view.locked});
  const sessionDialogBusy=setupNewSession(controller);
  const resetSettings=setupSettings(controller);
  const preferences=workspaceEditor(controller);
  const errors = {
    workspace_settings_invalid:"Repair workspace settings before starting another turn.",
    workspace_settings_forbidden:"Only a workspace operator may change these settings.",
    invalid_profile:"Choose a unique profile name with letters, digits, hyphens, periods or underscores.",
    invalid_claude_profile:"Check Claude Code settings.json and its file permissions. You can still review history and cancel work.",
    effort_unavailable:"This Model does not support the selected Effort. Check session settings.",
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
    runtime.expire();
    host.clear?.();
    resetSettings();
    preferences.reset();
    draft.value="";
    runtime.view.errorMessage=reason || errors.lease_changed;
    view.$("createDialog").close();
    view.$("closeDialog").close();
    document.body.classList.remove("mobile-review", "expanded");
    view.receive({ sessions: [], generation: "—", access: "read", at: Date.now() / 1000 });
    view.$("mode").textContent = "Disconnected";
  }
  function rememberSelection(id){host.remember(id);}
  function selectConversation(id) {
    view.selectedId = id;
    view.selectedTurn = null;
    view.tab = "output";
    view.filter = "all";
    view.panel = "changes";
    view.$("query").value = "";
    rememberSelection(id);
    document.body.classList.remove("mobile-review", "expanded", "menu");
  }
  function currentJob() {
    const owner = view.data?.sessions.find((s) => view.running(view.status(s.turns[0])));
    return owner ? { owner, active: owner.turns[0] } : {};
  }
  function rememberDraft() {
    if (runtime.view.editorId) runtime.scope.drafts.set(runtime.view.editorId, draft.value);
  }
  function resizeComposer() {
    draft.style.height = "auto";
    draft.style.height = Math.min(draft.scrollHeight + 3, 250) + "px";
  }
  function userMessage(t) {
    const text = runtime.scope.sent.get(t.requestTag);
    return text ? `<div class="sent">${view.escapeText(text)}</div>` : "";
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
      ...(view.data.access === "edit"
        ? [
            [
              "edit",
              "작은 변경",
              "README.md에 처음 시작하는 사람을 위한 짧은 사용 예시를 한 개 추가하고 변경 내용을 알려 줘.",
            ],
          ]
        : []),
    ];
    return `<div class="starting">${view.claude}<h1>어떤 작업을 시작할까요?</h1>
     <p>${view.escapeText(view.data.workspace || "현재 작업 폴더")}에서 Claude Code와 대화를 시작하세요.</p>
     <div class="presets">${samples.map(([name, label, text]) => `<button data-sample="${view.escapeText(text)}">${view.icon(name, 15)}${label}</button>`).join("")}</div>
   </div>`;
  }
  function drawControls() {
    preferences.draw();
    const { owner, active } = currentJob();
    const latest = view.session?.turns[0],
      mine = owner && owner === view.session;
    const canQueue =
      mine && active.status === "running" && !active.target && view.data.allowFollowups && !active.pendingTag;
    const stopped = runtime.view.expired || !runtime.view.online || view.data.quarantined;
    const invalidProfile = view.data.execution?.model_catalog?.error;
    const past = view.turn && view.turn !== latest;
    const closingSession = view.session?.closed;
    const needsSession = !view.session || closingSession;
    const id = view.session?.id || "new";
    if (runtime.view.editorId !== id) {
      rememberDraft();
      runtime.view.editorId = id;
      draft.value = runtime.scope.drafts.get(id) || "";
      resizeComposer();
    }
    view.$("denialRecovery").hidden=!view.session?.resumeTurnId;
    view.$("resumeDenied").disabled=!!(stopped||runtime.view.locked||runtime.scope.retry);
    view.$("newSession").disabled = !!invalidProfile || stopped || runtime.view.locked || !!runtime.scope.retry;
    view.$("closeSession").hidden = !view.session || closingSession;
    view.$("closeSession").disabled = stopped || runtime.view.locked || !!mine || !!runtime.scope.retry;
    view.$("railInfo").innerHTML =
      `<div class="row">${view.icon("shield", 16)} Local operator <div class="spacer"></div>${runtime.view.online ? "Connected" : "Disconnected"}</div>`;
    if (!view.turn && !stopped) view.$("transcript").innerHTML = welcome();
    if (view.turn && view.tab === "output") {
      const thread = view.$("transcript").querySelector(".thread");
      if (thread && !thread.querySelector(".sent"))
        thread.insertAdjacentHTML("afterbegin", userMessage(view.turn));
      const older = view.session.turns.filter((t) => t.number < view.turn.number);
      if (thread && older.length && !view.$("earlier")) {
        thread.insertAdjacentHTML(
          "beforebegin",
          `<details class="earlier" id="earlier"><summary>이전 대화 ${older.length}개</summary></details>`,
        );
        const prior=view.$("earlier");
        prior.ontoggle = (e) => {
          const item=e.currentTarget;
          if(!item.isConnected) return;
          if(!item.open) {runtime.view.historySession=null;return;}
          if (view.data.format==="selection" && !view.data.history) {
            runtime.view.historySession=view.session.id;
            void refresh(true);
            return;
          }
          if(item.querySelector("article"))return;
          for (const t of older.slice().reverse())
            item.insertAdjacentHTML(
              "beforeend",
              `<article>${userMessage(t)}<small>Turn ${t.number} · ${view.escapeText(t.status)}</small>${view.markdown(t.output?.answer || t.error || "")}</article>`,
            );
        };
        if(runtime.view.historySession===view.session.id)prior.open=true;
      }
    }
    view.$("activeTask").hidden = !active;
    view.$("taskState").textContent = active
      ? mine
        ? active.approval ? "Awaiting approval" : { queued: "실행 준비 중", running: "실행 중", cancelling: "종료 확인 중" }[active.status]
        : `${view.title(owner)} 실행 중`
      : "";
    view.$("gotoActive").hidden = !!mine;
    view.$("cancelTurn").hidden = !mine;
    view.$("cancelTurn").disabled = runtime.view.locked || stopped || active?.status === "cancelling";
    view.$("queuedTask").hidden = !mine || !active?.pendingTag;
    view.$("queueState").textContent = "성공 후 실행 예약 · " + (runtime.scope.sent.get(active?.pendingTag) || "후속 지시 1개");
    view.$("withdraw").disabled = runtime.view.locked || stopped || active?.status !== "running";
    view.$("createSession").disabled = !!invalidProfile || stopped || runtime.view.locked || !!runtime.scope.retry || sessionDialogBusy();
    const disabled = !!invalidProfile || stopped || runtime.view.locked || !!runtime.scope.retry || !!(active && !canQueue) || past;
    draft.disabled = !!disabled;
    drawExecution(controller,id, disabled, needsSession, mine && active);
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
    view.$("composeMode").innerHTML =
      view.claude + (canQueue ? "성공 후 다음 턴" : needsSession ? "New Session" : "Claude Code");
    submit.innerHTML =
      (canQueue ? "예약" : needsSession ? "새 세션 시작" : "전송") + view.icon(canQueue ? "clock" : "right", 16);
    submit.disabled = !!disabled || !draft.value.trim();
    const issue = runtime.view.expired
      ? runtime.view.errorMessage
      : !runtime.view.online
        ? errors.offline
        : runtime.scope.retry
          ? "응답을 확인하지 못했습니다. 같은 요청 ID로 결과를 다시 확인하세요."
          : runtime.view.errorMessage || (invalidProfile && explain(invalidProfile));
    banner.hidden = !issue && !past;
    banner.replaceChildren(document.createTextNode(issue || "이전 턴을 보고 있습니다."));
    if (!runtime.view.expired && runtime.view.online && (runtime.scope.retry || past)) {
      const button = document.createElement("button");
      button.textContent = runtime.scope.retry ? "같은 요청 재확인" : "최신 턴으로";
      button.onclick = runtime.scope.retry ? () => execute(runtime.scope.retry) : () => view.chooseTurn(latest.number);
      banner.append(button);
    }
  }
  async function refresh(force = false) {
    if (runtime.view.expired || (view.snapshot.desktop && !host.ready()) || (!force && (runtime.view.locked || runtime.view.polling))) return;
    const tick=runtime.beginRead();
    try {
      const previous=view.turn;
      const next = await api("state", {
        format:"selection",
        session_id: view.selectedId || null,
        turn_id:view.selectedTurn || null,
        search_index:!!view.$("query").value.trim(),
        history:!!view.selectedId && view.selectedId===runtime.view.historySession,
        known_turn_id:previous?.id,
        after_seq:previous?.output?.progress ? previous.events : 0,
        output_digest:previous?.outputDigest,
        revision: force || !runtime.view.online ? null : view.data?.revision,
      });
      if (!runtime.accepts(tick)) return;
      const restored = !runtime.view.online;
      runtime.view.online = true;
      view.lastPulse = Date.now() / 1000;
      if (next) {
        mergeSelection(next,previous,view.selectedTurn);
        if (!view.selectedId || !next.sessions.some((s) => s.id === view.selectedId)) view.selectedId = next.sessions[0]?.id;

        view.receive(next);
        if (view.turn?.output?.patch && !view.mobile.matches && view.turn?.id !== runtime.view.reviewedTurn) {
          document.body.classList.remove("no-review");
          runtime.view.reviewedTurn = view.turn.id;
        }
      } else if (restored) drawControls();
      view.refreshTime();
    } catch {
      if (!runtime.accepts(tick)) return;
      runtime.view.online = false;
      if (view.data) drawControls();
      else {
        banner.hidden = false;
        banner.textContent = errors.offline;
      }
    } finally {
      runtime.endRead(tick);
    }
  }
  async function execute(job) {
    if (!job || runtime.view.locked || !runtime.view.online || runtime.view.expired) return;
    runtime.view.locked = true;
    runtime.invalidate();
    runtime.scope.retry = null;
    runtime.view.errorMessage = "";
    drawControls();
    try {
      // Network retries reuse the exact action, request ID, target and prompt.
      while (job) {
        let result;
        for (let i = 0; i < 2; i++) {
          try {
            result = await dispatchJob(api,job);
            break;
          } catch (e) {
            if (!["TypeError", "TimeoutError", "SyntaxError"].includes(e.name)) throw e;
            job.uncertain = true;
            if (i === 1) {
              runtime.scope.retry = job;
              return;
            }
          }
        }
        job = await job.accept?.(result);
      }
    } catch (e) {
      if (!runtime.view.expired) {
        runtime.view.errorMessage = explain(e.message);
        if (view.$("createDialog").open) {
          view.$("nameError").hidden = false;
          view.$("nameError").textContent = runtime.view.errorMessage;
        }
      }
    } finally {
      if (runtime.scope.retry) view.$("createDialog").close();
      if (!runtime.view.expired) await refresh(true);
      runtime.view.locked = false;
      if (runtime.view.expired && view.snapshot.desktop) host.showConnection();
      if (!runtime.view.expired) {
        drawControls();
        if (!draft.disabled && !view.$("createDialog").open && !view.mobile.matches)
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
    const overrides=runtime.scope.choices.get(runtime.view.editorId);
    if (overrides && Object.keys(overrides).length) args.options={...overrides};
    if (follow) Object.assign(args, { turn_id: parent, action: "queue" });
    return {
      name: follow ? "turn_followup" : "turn_start",
      args,
      accept: async (result) => {
        runtime.scope.sent.set(await requestTag(key), text);
        runtime.scope.choices.delete(runtime.view.editorId);
        runtime.scope.drafts.delete(id);
        draft.value = "";
        resizeComposer();
        selectConversation(id);
        if (follow)
          view.toast(result.delivery === "pending" ? "후속 지시가 예약되었습니다." : "예약 상태를 확인했습니다.");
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
        const previous = runtime.view.editorId;
        view.$("createDialog").close();
        selectConversation(result.session_id);
        if (text) {
          runtime.scope.drafts.delete(previous);
          draft.value = "";
          runtime.scope.drafts.set(result.session_id, text);
          return startTurn(result.session_id, text, false);
        }
      },
    };
  }
  function send() {
    if (submit.disabled || runtime.view.locked) return;
    const text = draft.value;
    if (!text.trim() || new TextEncoder().encode(text).length > 65536) {
      view.toast("1~65536 바이트로 입력해 주세요.");
      return;
    }
    const { active } = currentJob();
    if (!view.session || view.session.closed) execute(openSession("", text));
    else execute(startTurn(view.session.id, text, !!active, active?.id));
  }
  draft.oninput = () => {
    rememberDraft();
    resizeComposer();
    submit.disabled = runtime.view.locked || !draft.value.trim() || !runtime.view.online || !!runtime.scope.retry;
  };
  draft.onkeydown = (e) => {
    if (e.key === "Enter" && !e.shiftKey && !e.isComposing && e.keyCode !== 229) {
      e.preventDefault();
      send();
    }
  };
  submit.onclick = send;
  view.$("resumeDenied").onclick=()=>{
    if(view.session?.resumeTurnId) execute({name:"session_resume",args:{session_id:view.session.id,turn_id:view.session.resumeTurnId}});
  };
  view.$("closeSession").onclick = () => {
    runtime.view.closing = view.session.id;
    view.$("closeNote").textContent =
      view.title(view.session) + " 대화는 종료 후에도 볼 수 있습니다. 같은 세션에 추가 지시를 보낼 수 없게 됩니다.";
    view.$("closeDialog").showModal();
  };
  view.$("backClose").onclick = () => view.$("closeDialog").close();
  view.$("confirmClose").onclick = () => {
    view.$("closeDialog").close();
    execute({
      name: "session_close",
      args: { session_id: runtime.view.closing },
      accept: () => view.toast("세션을 종료했습니다."),
    });
  };
  view.$("gotoActive").onclick = () => {
    selectConversation(currentJob().owner.id);
    view.render();void refresh(true);
  };
  view.$("cancelTurn").onclick = () => {
    const { owner, active } = currentJob();
    if (owner !== view.session || !active) return;
    execute({
      name: "turn_cancel",
      args: { session_id: owner.id, turn_id: active.id },
      accept: (r) =>
        view.toast(
          r.status === "cancelling"
            ? "취소를 요청했습니다. 종료를 확인하고 있습니다."
            : "최종 상태를 확인했습니다.",
        ),
    });
  };
  view.$("withdraw").onclick = () => {
    const { owner, active } = currentJob();
    if (owner !== view.session || !active?.pendingTag) return;
    execute({
      name: "withdraw",
      args: { session_id: owner.id, turn_id: active.id, pendingTag: active.pendingTag },
      accept: () => view.toast("예약을 철회했습니다."),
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
      runtime.view.historySession=null;
      if (!runtime.view.locked) refresh(true);
    }
  });
  function beginPolling(initial = true) {
    if (initial) refresh(true);
    setInterval(() => {
      if (!document.hidden && !runtime.view.locked && !runtime.view.expired) refresh();
    }, 900);
    document.addEventListener("visibilitychange", () => {
      if (!document.hidden) refresh();
    });
  }


  function mount(previous,next) {
    resetSettings();
    preferences.reset();
    if (previous&&!runtime.view.expired) rememberDraft();
    runtime.mount(previous,next,view.data?.execution);
    draft.value="";
    view.$("notice").hidden=true;
    view.resetSelection(next?.initial ?? {sessions:[],generation:"—",access:"read",at:Date.now()/1000});
    if(next)delete next.initial;
    if(view.turn?.output?.patch && !view.mobile.matches){
      document.body.classList.remove("no-review");
      runtime.view.reviewedTurn=view.turn.id;
    }
  }
  return {...controller,mount,beginPolling,disableAccess};
}
