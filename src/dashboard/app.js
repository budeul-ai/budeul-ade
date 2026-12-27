export function createView(actions={}) {
  // Only fixed SVG paths are rendered. Provider text is escaped, including markdown and diffs.
  const paths = {
    leftPane: "M4 4H20Q21 4 21 6V18Q21 20 19 20H5Q3 20 3 18V6Q3 4 4 4ZM9 4V20",
    rightPane: "M4 4H20Q21 4 21 6V18Q21 20 19 20H5Q3 20 3 18V6Q3 4 4 4ZM15 4V20",
    sun: "M17 12a5 5 0 1 1-10 0a5 5 0 1 1 10 0M12 2v2m0 16v2M2 12h2m16 0h2M5 5l1.5 1.5m11 11L19 19M5 19l1.5-1.5m11-11L19 5",
    moon: "M20.8 14A9 9 0 0 1 10 3.2 9 9 0 1 0 20.8 14Z",
    folder: "M3 6q0-2 2-2h5l2 3h7q2 0 2 2v9q0 2-2 2H5q-2 0-2-2ZM3 10h18",
    search: "M17 10a7 7 0 1 1-14 0 7 7 0 1 1 14 0M15 15l6 6",
    left: "m14.5 6-6 6 6 6",
    right: "m9.5 6 6 6-6 6",
    down: "m6 9 6 6 6-6",
    arrowDown: "M12 3v17m-7-7 7 7 7-7",
    terminal: "m4 6 6 6-6 6m9 0h7",
    clock: "M3 11a9 9 0 1 1 2.6 7M3 5v6h6M12 7v5l3 2",
    diff: "M4 4H20V20H4ZM8 9h8m-4-3v6m-4 4h8",
    file: "M5 3h9l5 5v13H5ZM14 3v6h5M10 12l-2 2 2 2m4-4 2 2-2 2",
    tests: "M9 3h6m-5 0v6L4 19q-1 2 1.5 2h13q2.5 0 1.5-2L14 9V3M8 14h8",
    details: "M4 5h16M4 12h16M4 19h16M8 3v4m8 3v4m-6 3v4",
    expand: "M9 4H4v5m11-5h5v5M4 15v5h5m6 0h5v-5",
    shrink: "M4 9h5V4m6 0v5h5M4 15h5v5m6 0v-5h5",
    copy: "M9 8h11v13H9ZM5 16H4V3h11v2",
    done: "M21 12a9 9 0 1 1-18 0 9 9 0 1 1 18 0M8 12l3 3 5-6",
    stop: "M21 12a9 9 0 1 1-18 0 9 9 0 1 1 18 0M6 18 18 6",
    error: "M21 12a9 9 0 1 1-18 0 9 9 0 1 1 18 0M12 7v6m0 3v.5",
    idle: "M20 12a8 8 0 1 1-16 0 8 8 0 1 1 16 0",
    active: "M21 12a9 9 0 1 1-9-9m4 1 1 .5m2.5 2.7.4.8M10 9l5 3-5 3Z",
    monitor: "M3 4h18v13H3ZM12 17v4m-4 0h8",
    shield: "M12 3 4 6v5q0 7 8 10 8-3 8-10V6ZM9 12l2 2 4-5",
    edit: "M4 20l4-1L21 6l-3-3L5 16ZM15 6l3 3M12 20h9",
    activity: "M2 12h5l3-8 4 16 3-8h5",
  };
  const $ = (id) => document.getElementById(id);
  const all = (s) => document.querySelectorAll(s);
  const icon = (name, size = 16) =>
    `<svg width="${size}" height="${size}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linejoin="round" stroke-linecap="round" aria-hidden="true"><path d="${paths[name]}"/></svg>`;
  const claude = `<svg width="25" height="25" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true" class="claude">${Array.from({ length: 13 }, (_, i) => `<path transform="rotate(${(i * 360) / 13} 12 12)" d="M10.8 12 11.4 ${i % 3 === 0 ? 2 : 0.7}h1.6l.35 11.3Z"/>`).join("")}</svg>`;
  all("[data-icon]").forEach((n) => (n.innerHTML = icon(n.dataset.icon)));
  const escapeText = (value) =>
    String(value).replace(
      /[&<>"']/g,
      (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c],
    );
  const clock = (at) => new Date(at * 1000).toLocaleTimeString("en-GB");
  const dateTime = (at) => new Date(at * 1000).toLocaleString("en-GB");
  const pad = (n) => String(n).padStart(2, "0");
  const running = (s) => ["queued", "running", "cancelling"].includes(s);
  const status = (t) => t?.status || "idle";
  const title = (s) => s.label || `Session ${pad(s.number)}`;
  const color = (s) =>
    ({ succeeded: "good", unknown: "bad", failed: "bad", cancelled: "warn", cancelling: "warn", idle: "muted" })[
      s
    ] || "good";
  const stateIcon = (s) =>
    `<span class="row ${color(s)}" title="${escapeText(s)}">${icon({ succeeded: "done", failed: "error", unknown: "error", cancelled: "stop", idle: "idle" }[s] || "active", 15)}</span>`;
  const badge = (s) =>
    `<span class="status ${color(s)}">${stateIcon(s)}${escapeText(s[0].toUpperCase() + s.slice(1))}</span>`;
  const empty = (name, text) => `<div class="empty">${icon(name, 22)}${escapeText(text)}</div>`;
  const copy = (text, description = "Copy", label = "") =>
    `<button title="${description}" aria-label="${description}" data-copy="${escapeText(text)}">${escapeText(label)}${icon("copy", 14)}</button>`;
  const duration = (t) => {
    const seconds = Math.max(0, (t.end ?? (watch ? Math.floor(Date.now() / 1000) : data.at)) - t.start);
    return seconds === 0
      ? "&lt;1s"
      : seconds < 60
        ? seconds + "s"
        : Math.floor(seconds / 60) + "m " + (seconds % 60) + "s";
  };
  const row = (name, text) => `<span class="row">${icon(name, 14)}${escapeText(text)}</span>`;
  function syntax(text) {
    // Highlight tokens only; never evaluate a language, accept HTML or linkify URLs.
    const token =
      /\/\/.*|"(?:[^"\\]|\\.)*"|\b(?:let|fn|if|pub|return|const|async|struct|use|mut|match|def|import|else|for|true|false|function|class)\b|\b[A-Z]\w*|\b[a-z_]\w*!?(?=\()|\b\d+\b/g;
    let start = 0,
      result = "";
    for (const m of text.matchAll(token)) {
      const word = m[0],
        type = word.startsWith("//")
          ? "comment"
          : /^["0-9]/.test(word)
            ? "lit"
            : /^[A-Z]/.test(word)
              ? "type"
              : text[m.index + word.length] === "("
                ? "fn"
                : "kw";
      result += escapeText(text.slice(start, m.index)) + `<span class="${type}">${escapeText(word)}</span>`;
      start = m.index + word.length;
    }
    return result + escapeText(text.slice(start));
  }
  function inline(text) {
    return escapeText(text)
      .replace(/\x60([^\x60\n]+)\x60/g, "<code>$1</code>")
      .replace(/\*\*([^*\n]+)\*\*/g, "<strong>$1</strong>");
  }
  function codebox(label, code, highlight = true) {
    return `<div class="codebox"><div class="codehead">${escapeText(label)}<button data-action="copy-code" title="Copy code" aria-label="Copy code">${icon("copy", 14)}</button></div><pre>${highlight ? code.split("\n").map(syntax).join("\n") : escapeText(code)}</pre></div>`;
  }
  function markdown(text) {
    const lines = text.split("\n"),
      blocks = [];
    for (let i = 0; i < lines.length; ) {
      const line = lines[i++];
      if (!line.trim()) continue;
      if (line.startsWith("\x60\x60\x60")) {
        const code = [];
        while (i < lines.length && !lines[i].startsWith("\x60\x60\x60")) code.push(lines[i++]);
        i++;
        blocks.push(codebox(line.slice(3).trim() || "code", code.join("\n")));
      } else if (/^#{1,6} /.test(line)) blocks.push(`<h3>${inline(line.replace(/^#+ /, ""))}</h3>`);
      else if (/^[-*] /.test(line)) {
        const items = [line];
        while (i < lines.length && /^[-*] /.test(lines[i])) items.push(lines[i++]);
        blocks.push("<ul>" + items.map((s) => `<li>${inline(s.slice(2))}</li>`).join("") + "</ul>");
      } else {
        const paragraph = [line];
        while (i < lines.length && lines[i].trim() && !/^(?:\x60{3}|#{1,6} |[-*] )/.test(lines[i]))
          paragraph.push(lines[i++]);
        blocks.push(`<p>${inline(paragraph.join("\n"))}</p>`);
      }
    }
    return `<div class="message">${blocks.join("")}</div>`;
  }
  function parsePatch(patch) {
    const files = [];
    let file,
      old = 0,
      fresh = 0,
      started = false;
    for (const line of (patch || "").split("\n")) {
      if (line.startsWith("diff --git ")) {
        file = { name: line.split(" b/").pop(), add: 0, del: 0, lines: [] };
        files.push(file);
        started = false;
      } else if (file) {
        const header = line.match(/^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/);
        if (header) {
          old = Number(header[1]);
          fresh = Number(header[2]);
          started = true;
          file.lines.push({ header: line });
        } else if (started && /^[+ -]/.test(line)) {
          const add = line[0] === "+",
            rem = line[0] === "-";
          if (add) file.add++;
          if (rem) file.del++;
          file.lines.push({
            kind: add ? "add" : rem ? "rem" : "",
            old: add ? "" : old++,
            fresh: rem ? "" : fresh++,
            code: line.slice(1),
            mark: line[0],
          });
        }
      }
    }
    return files;
  }
  const tally = (files) =>
    `<span class="changes"><span class="plus">+${files.reduce((n, f) => n + f.add, 0)}</span><span class="minus">−${files.reduce((n, f) => n + f.del, 0)}</span></span>`;
  function diff(files, turn) {
    if (!files.length) {
      const reason = {
        withheld: "Evidence withheld by the output filter.",
        disabled: "File capture is disabled.",
        empty: "No changes to the approved files.",
      };
      return empty(
        "diff",
        reason[turn.capture] ||
          (running(turn.status) ? "The patch will be recorded when execution ends." : "No patch recorded."),
      );
    }
    const contents = files
      .map((f, index) => {
        const id = turn.id + ":" + index,
          expanded = !folded.has(id);
        const lines = expanded
          ? f.lines
              .slice(0, 1500)
              .map((l) =>
                l.header
                  ? `<div class="hunk">${escapeText(l.header)}</div>`
                  : `<div class="diff-line ${l.kind}"><del>${l.old}</del><ins>${l.fresh}</ins><i>${l.mark}</i><span>${syntax(l.code)}</span></div>`,
              )
              .join("")
          : "";
        return `<button class="file-title" data-file="${index}" aria-expanded="${expanded}">${icon(expanded ? "down" : "right", 14)}${icon("file", 15)}<span class="clip">${escapeText(f.name)}</span><span class="spacer"></span>${tally([f])}</button><div class="diff"><div class="diff-inner">${lines || '<div class="hunk">Empty file</div>'}</div>${f.lines.length > 1500 ? '<p class="note">Showing 1,500 lines. Copy the patch for all lines.</p>' : ""}</div>`;
      })
      .join("");
    return `<div class="summary row">${files.length} file${files.length === 1 ? "" : "s"} changed ${tally(files)}<span class="spacer"></span><button data-action="copy-patch" title="Copy patch" aria-label="Copy patch">${icon("copy", 14)}</button></div>${contents}`;
  }
  const testName = (r) => r.command || r.target || "Test output";
  function testState(test, t) {
    if (test.reported_error === true || (t.target && t.status === "failed")) return "failed";
    if (test.reported_error === false || (t.target && t.status === "succeeded")) return "succeeded";
    return "idle";
  }
  function tests(logs, t) {
    if (!logs.length)
      return empty(
        "tests",
        t.capture === "withheld" ? "Test output withheld." : "No approved test output for this turn.",
      );
    return `<div class="test-panel"><div class="meta">${t.target ? "Isolated check" : "CLI-reported results · verify independently"}</div>${logs.map((r) => codebox(testName(r), r.text + (r.truncated ? "\n[truncated]" : ""), false)).join("")}</div>`;
  }
  function details(s, t) {
    const fact = (k, v) => `<div class="fact"><span>${k}</span><span>${v}</span></div>`;
    const run = t.execution?.options;
    const choices=run ? [["Profile",t.execution.profile],["Model choice",run.model],["Effort",run.effort],
      ["Permissions",run.permission_mode],["Step limit",run.max_turns],["Timeout (s)",run.timeout_seconds],
      ["Budget (USD)",run.max_budget_usd],["Extensions",run.extensions?.join(", ")]]
      .filter(([,v])=>v).map(([k,v])=>fact(k,escapeText(v))).join("") : "";
    return `<div class="details"><h3>Session</h3>${fact("ID", copy(s.id, "Copy session ID", s.id.slice(0, 12) + "…"))}${fact("Status", s.closed ? "Closed" : "Open")}${fact("Generation", data.generation)}
   <h3>Turn ${t.number}</h3>${fact("ID", copy(t.id, "Copy turn ID", t.id.slice(0, 12) + "…"))}${fact("State", escapeText(t.states.join(" → ")))}${fact("Started", dateTime(t.start))}${fact("Finished", t.end ? dateTime(t.end) : "—")}${fact("Exit code", t.exit ?? "—")}${fact("Reported cost", t.cost == null ? "—" : "$" + t.cost.toFixed(4))}
   ${t.target ? fact("Target", escapeText(t.target)) : fact("Reported model", escapeText(t.output?.model?.observed || "Unavailable"))}
   ${t.output?.model?.cli_selection ? fact("CLI model selection",escapeText(t.output.model.cli_selection)) : ""}
   ${choices}
   ${t.followup ? fact("Follow-up", escapeText(t.followup)) : ""}
   <h3>Evidence · SHA-256</h3>${fact("File capture", escapeText(t.capture || "Pending"))}
   ${t.artifacts.map((a) => fact(escapeText(a.kind), copy(a.sha256, "Copy digest", a.sha256.slice(0, 16) + "…"))).join("")}</div>`;
  }

  const snapshot = JSON.parse($("state").textContent);
  const interactive = snapshot?.control === true;
  const watch = snapshot === null || interactive;
  let data, session, turn, selectedId, selectedTurn;
  let filter = "all",
    tab = "output",
    panel = "changes",
    lastPulse = 0,
    noticeTimer;
  const folded = new Set();
  const narrow = matchMedia("(max-width:1120px)"),
    mobile = matchMedia("(max-width:820px)");
  function sessionList() {
    const q = $("query").value.toLowerCase().trim();
    const sessions = data.sessions.filter((s) => {
      const state = status(s.turns[0]);
      const matches =
        filter === "all" ||
        (filter === "active" ? running(state) : ["failed", "cancelled", "unknown"].includes(state));
      return (
        matches && (title(s).toLowerCase().includes(q) || s.id.includes(q) || s.turns.some((t) => t.id.includes(q)))
      );
    });
    $("count").textContent = sessions.length;
    $("sessions").innerHTML =
      sessions
        .map((s) => {
          const v = s.turns[0],
            n = v?.number ?? 0;
          return `<button class="session" data-session="${escapeText(s.id)}" aria-pressed="${s === session}" title="${escapeText(title(s))}">${stateIcon(status(v))}<b class="clip">${escapeText(title(s))}</b>
          <small>${n} turn${n === 1 ? "" : "s"} · ${s.closed ? "Closed" : "Open"}<time>${v ? clock(v.end || v.start).slice(0, 5) : ""}</time></small></button>`;
        })
        .join("") || empty("search", data.sessions.length ? "No matching sessions." : "No sessions yet.");
    all("[data-filter]").forEach((b) => b.setAttribute("aria-pressed", b.dataset.filter === filter));
  }
  function turnHistory() {
    return (
      '<div class="history">' +
      session.turns
        .map(
          (
            t,
          ) => `<button data-turn="${t.number}" aria-pressed="${t === turn}">${stateIcon(t.status)}<strong>Turn ${t.number}</strong>
    <span class="clip">${escapeText(t.target || "Claude Code")}</span><span class="spacer"></span><time>${clock(t.start)}</time>${icon("right", 14)}</button>`,
        )
        .join("") +
      "</div>"
    );
  }
  function outputNotice(t) {
    if (data.metadataOnly) return "This view contains metadata only.";
    if (!t.output && data.format==="selection" && !t.requestTag) return "Loading turn…";
    if (!t.output) return "Output falls outside this view’s size limit. Read the turn through MCP.";
    if (t.output.unverified) return "Receipt or artifact verification failed. Output is hidden.";
    return "";
  }
  function transcript(t, files, logs) {
    const provider = t.target ? row("tests", t.target) : claude + "<h2>Claude Code</h2>";
    const head = `<div class="agent">${provider}${badge(t.status)}<div class="spacer"></div><time>${clock(t.start)}</time></div>`;
    const notice = outputNotice(t);
    const notes = {
      unknown: "The process outcome is unknown. Do not retry this turn.",
      cancelled: "Termination confirmed. Check for partial edits.",
      cancelling: "Waiting for termination confirmation.",
      failed: t.error === "permission_denied"
        ? "Permission denied. Check the workspace, allowed tools and any partial edits." +
          (!session?.closed ? " Continue with a new instruction in this session." :
          session.resumeTurnId ? " You can resume the earlier conversation without repeating this turn." : " Use New Session to start over.")
        : "Execution failed. Inspect any partial changes before continuing.",
      queued: "Waiting for the supervisor.",
      running: "Waiting for output…",
    };
    const progress = (t.output?.progress || [])
      .map(({ kind, text }) =>
        kind === "tool"
          ? `<div class="progress"><div class="tool-event">${icon("terminal", 14)} Tool request <code>${escapeText(text)}</code></div></div>`
          : `<div class="progress">${markdown(text)}</div>`,
      )
      .join("");
    const edits = files.length
      ? `<button data-panel="changes">${icon("file", 15)}<b>${files.length} file${files.length === 1 ? "" : "s"} changed</b> ${tally(files)} ${icon("right", 13)}</button>`
      : "";
    const checks = logs
      .map(
        (r) =>
          `<button data-panel="tests">${stateIcon(testState(r, t))}<code>${escapeText(testName(r))}</code>${icon("right", 13)}</button>`,
      )
      .join("");
    const actions = edits || checks ? `<div class="execution">${edits}${checks}</div>` : "";
    const answer = t.output?.answer;
    const final = answer
      ? `<div class="answer-heading">Final response<button aria-label="Copy answer" title="Copy answer" data-action="copy-answer">${icon("copy", 14)}</button></div>${markdown(answer)}`
      : "";
    const state = notes[t.status] || "";
    const explanation = state
      ? `<p class="note">${state} ${t.error ? `<code>${escapeText(t.error)}</code>` : ""}</p>`
      : "";
    return `<div class="thread">${head}${notice ? empty("shield", notice) : progress + actions + final}${explanation}</div>`;
  }
  function renderReview(files, logs) {
    const buttons = [
      ["changes", "diff", "Changes"],
      ["tests", "tests", "Tests"],
      ["details", "details", "Details"],
    ]
      .map(
        ([key, glyph, name]) =>
          `<button data-panel="${key}" aria-pressed="${panel === key}">${icon(glyph, 15)}${name}${key === "changes" && files.length ? `<span class="count">${files.length}</span>` : ""}</button>`,
      )
      .join("");
    $("reviewTabs").innerHTML = buttons;
    $("mobileTabs").innerHTML = `<button data-action="output" aria-pressed="true">Output</button>` + buttons;
    if (!document.body.classList.contains("mobile-review"))
      $("mobileTabs")
        .querySelectorAll("[data-panel]")
        .forEach((b) => b.setAttribute("aria-pressed", false));
    else $("mobileTabs").firstElementChild.setAttribute("aria-pressed", false);
    const t = turn;
    const notice = t ? outputNotice(t) : "No turn selected.";
    $("inspect").innerHTML =
      panel === "details" && t
        ? details(session, t)
        : notice
          ? empty("shield", notice)
          : panel === "changes"
            ? diff(files, t)
            : tests(logs, t);
    const test = logs.at(-1);
    $("testSummary").innerHTML =
      test && panel === "changes"
        ? `<button class="test-row" data-panel="tests">${stateIcon(testState(test, t))}<code class="clip">${escapeText(testName(test))}</code><div class="spacer"></div>View log ${icon("right", 13)}</button>`
        : "";
  }
  function syncExpand() {
    const btn = document.querySelector('[data-action="expand"]'),
      expanded = document.body.classList.contains("expanded");
    btn.innerHTML = icon(expanded ? "shrink" : "expand");
    btn.title = expanded ? "Restore width" : "Expand review";
    btn.setAttribute("aria-label", btn.title);
  }
  function render(keep = false) {
    syncExpand();
    const transcriptPane = $("transcript"),
      inspect = $("inspect");
    const scroll = transcriptPane.scrollTop,
      otherScroll = inspect.scrollTop;
    const atBottom = transcriptPane.scrollHeight - transcriptPane.clientHeight - scroll < 42;
    const old = turn;
    session = data.sessions.find((s) => s.id === selectedId) || data.sessions[0];
    turn = session?.turns.find((t) => t.id === selectedTurn) || session?.turns[0];
    const files = parsePatch(turn?.output?.patch);
    const logs = turn?.output?.tests || [];
    $("workspace").textContent = data.workspace || "Workspace";
    $("title").textContent = session ? title(session) : "Sessions";
    $("warning").hidden = !data.quarantined;
    $("warning").textContent = data.quarantined
      ? "Assignment quarantined. Check the supervisor and workspace before retiring this assignment. Never replay the unknown turn."
      : "";
    $("railInfo").innerHTML =
      `<div class="row">${icon("shield", 16)} Local operator <div class="spacer"></div>Read-only</div>`;
    $("status").innerHTML =
      row(data.access === "edit" ? "edit" : "shield", data.access === "edit" ? "Edit enabled" : "Read access") +
      `<span class="optional">Generation ${data.generation}</span>` +
      (turn ? `<span class="optional">${turn.events} events</span>` : "");
    $("clock").innerHTML = turn
      ? `<span class="optional">${turn.cost == null ? "" : "$" + turn.cost.toFixed(4)}</span><span id="duration">${duration(turn)}</span> <button aria-label="Copy turn ID" title="Copy turn ID" data-copy="${escapeText(turn.id)}">#${escapeText(turn.id.slice(0, 8))}${icon("copy", 12)}</button>`
      : "";
    sessionList();
    all("[data-tab]").forEach((b) => b.setAttribute("aria-pressed", b.dataset.tab === tab));
    $("turnSelect").innerHTML = (session?.turns || [])
      .map(
        (t) =>
          `<option value="${t.number}" ${t === turn ? "selected" : ""}>Turn ${t.number} · ${escapeText(t.status)}</option>`,
      )
      .join("");
    $("turnLabel").textContent = turn ? `Turn ${turn.number} of ${session.turns[0].number}` : "";
    document.querySelector(".turn-picker").hidden = !turn;
    const i = session?.turns.indexOf(turn);
    document.querySelector('[data-action="prev"]').disabled = !turn || i >= session.turns.length - 1;
    document.querySelector('[data-action="next"]').disabled = !turn || i === 0;
    transcriptPane.innerHTML = !turn
      ? empty("terminal", session ? "This session has no turns yet." : "Open a session through MCP to begin.")
      : tab === "history"
        ? turnHistory()
        : transcript(turn, files, logs);
    renderReview(files, logs);
    if (keep && turn && turn.id === old?.id) {
      transcriptPane.scrollTop = atBottom && running(old.status) ? transcriptPane.scrollHeight : scroll;
      inspect.scrollTop = otherScroll;
    } else {
      transcriptPane.scrollTop = 0;
      inspect.scrollTop = 0;
    }
    if(interactive)actions.drawControls();
    jumpVisibility();
    refreshTime();
  }
  function jumpVisibility() {
    const p = $("transcript");
    document.querySelector(".jump").hidden = p.scrollHeight - p.scrollTop - p.clientHeight < 90;
  }
  $("transcript").onscroll = jumpVisibility;
  function refreshTime() {
    const paused = watch && Date.now() / 1000 - lastPulse > 5;
    if (!paused && turn && $("duration")) $("duration").innerHTML = duration(turn);
    const mode = watch ? (paused ? "Updates paused" : "Live") : "Snapshot";
    $("mode").innerHTML =
      `<span class="row ${watch && !paused ? "live" : ""}">${icon(watch ? "activity" : "clock", 14)}${mode} · ${clock(watch ? lastPulse : data.at)}</span>`;
  }
  function toast(text) {
    $("notice").textContent = text;
    $("notice").hidden = false;
    clearTimeout(noticeTimer);
    noticeTimer = setTimeout(() => ($("notice").hidden = true), 1800);
  }
  async function copyValue(text) {
    try {
      await navigator.clipboard.writeText(text);
      toast("Copied to clipboard");
    } catch {
      toast("Clipboard unavailable. Select text to copy.");
    }
  }
  function chooseTurn(number) {
    const next = session.turns.find((t) => t.number === Number(number));
    if (!next) return;
    selectedId = session.id;
    selectedTurn = next === session.turns[0] ? null : next.id;
    tab = "output";
    render();
    if(interactive)void actions.refresh(true);
  }
  function menu(show) {
    if (narrow.matches) document.body.classList.toggle("menu", show);
    else document.body.classList.toggle("hide-sidebar", !show);
  }
  $("query").oninput = () => {
    sessionList();
    if (interactive && data?.format==="selection" && !actions.locked()) void actions.refresh(true);
  };
  $("turnSelect").onchange = (e) => chooseTurn(e.target.value);
  if (!navigator.platform.includes("Mac")) $("shortcut").textContent = "Ctrl K";
  document.onkeydown = (e) => {
    if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
      e.preventDefault();
      menu(true);
      $("query").select();
    }
    if (e.key === "Escape") {
      document.body.classList.remove("menu", "expanded");
      syncExpand();
      $("query").blur();
    }
  };
  function showPanel(key) {
    panel = key;
    document.body.classList.remove("no-review");
    document.body.classList.add("mobile-review");
    renderReview(parsePatch(turn?.output?.patch), turn?.output?.tests || []);
    $("inspect").scrollTop = 0;
  }
  document.onclick = (e) => {
    const button = e.target.closest("button");
    if (!button) return;
    const d = button.dataset,
      body = document.body.classList;
    if (d.copy) return copyValue(d.copy);
    if (d.session) {
      selectedId = d.session;
      selectedTurn = null;
      tab = "output";
      panel = "changes";
      body.remove("menu", "mobile-review", "expanded");
      render();
      return;
    }
    if (d.turn) return chooseTurn(d.turn);
    if (d.filter) {
      filter = d.filter;
      sessionList();
      return;
    }
    if (d.tab) {
      tab = mobile.matches && tab === d.tab ? "output" : d.tab;
      render();
      return;
    }
    if (d.panel) return showPanel(d.panel);
    if (d.file) {
      const key = turn.id + ":" + d.file;
      if (folded.has(key)) folded.delete(key);
      else folded.add(key);
      const pos = $("inspect").scrollTop;
      showPanel("changes");
      $("inspect").scrollTop = pos;
      return;
    }
    switch (d.action) {
      case "prev":
        chooseTurn(turn.number - 1);
        break;
      case "next":
        chooseTurn(turn.number + 1);
        break;
      case "sidebar":
        menu(narrow.matches ? !body.contains("menu") : body.contains("hide-sidebar"));
        break;
      case "collapse":
        menu(false);
        break;
      case "theme": {
        const light = document.documentElement.dataset.theme === "dark";
        document.documentElement.dataset.theme = light ? "light" : "dark";
        button.innerHTML = icon(light ? "moon" : "sun");
        break;
      }
      case "expand":
        body.toggle("expanded");
        syncExpand();
        break;
      case "review":
        body.remove("expanded");
        body.toggle("no-review");
        syncExpand();
        break;
      case "output":
        body.remove("mobile-review");
        tab = "output";
        render();
        break;
      case "jump":
        $("transcript").scrollTop = $("transcript").scrollHeight;
        break;
      case "copy-code":
        copyValue(button.closest(".codebox").querySelector("pre").textContent);
        break;
      case "copy-patch":
        copyValue(turn.output.patch);
        break;
      case "copy-answer":
        copyValue(turn.output.answer);
        break;
    }
  };
  function split(width) {
    const total = $("split").parentElement.clientWidth;
    $("review").style.setProperty("--review", Math.min(65, Math.max(33, (width * 100) / total)) + "%");
  }
  $("split").onpointerdown = (e) => {
    $("split").setPointerCapture(e.pointerId);
    document.body.classList.add("sizing");
  };
  $("split").onpointermove = (e) => {
    if ($("split").hasPointerCapture(e.pointerId)) split(innerWidth - e.clientX);
  };
  $("split").onlostpointercapture = () => document.body.classList.remove("sizing");
  $("split").onkeydown = (e) => {
    if (["ArrowLeft", "ArrowRight"].includes(e.key))
      split($("review").clientWidth + (e.key === "ArrowLeft" ? 20 : -20));
  };
  $("split").ondblclick = () => $("review").style.removeProperty("--review");
  narrow.onchange = () => document.body.classList.remove("hide-sidebar", "menu");
  mobile.onchange = () => document.body.classList.remove("expanded", "mobile-review", "no-review");
  window.addEventListener("resize", jumpVisibility);
  let revision = null;
  function load(name) {
    const script = document.createElement("script");
    script.src = name + ".js?" + Date.now();
    script.onload = script.onerror = () => script.remove();
    document.head.appendChild(script);
  }
  function pulse(v, at) {
    lastPulse = at;
    if (v !== revision || !data) {
      revision = v;
      load("state");
    }
    refreshTime();
  }
  function receive(value) {
    data = value;
    render(true);
  }
  if (interactive) {
    // The optional operator script starts polling after its controls are mounted.
  } else if (watch) {
    Object.assign(window,{receive,pulse});
    load("watch");
    setInterval(() => {
      if (!document.hidden) {
        load("watch");
        refreshTime();
      }
    }, 1000);
  } else receive(snapshot);

  function resetSelection(initial){
    selectedId=initial.sessions[0]?.id;
    selectedTurn=null;
    folded.clear();
    tab="output";filter="all";panel="changes";
    $("query").value="";
    lastPulse=Date.now()/1000;
    document.body.classList.remove("expanded","mobile-review","menu");
    document.body.classList.add("no-review");
    receive(initial);
  }
  return {$,icon,snapshot,claude,escapeText,running,status,title,markdown,menu,mobile,receive,refreshTime,toast,chooseTurn,render,resetSelection,
  get data(){return data;},
  get session(){return session;},
  get turn(){return turn;},
  get selectedId(){return selectedId;},set selectedId(value){selectedId=value;},
  get selectedTurn(){return selectedTurn;},set selectedTurn(value){selectedTurn=value;},
  get lastPulse(){return lastPulse;},set lastPulse(value){lastPulse=value;},
  get tab(){return tab;},set tab(value){tab=value;},
  get panel(){return panel;},set panel(value){panel=value;},
  get filter(){return filter;},set filter(value){filter=value;},
  };
}
