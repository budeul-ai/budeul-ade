export function setupApproval({$,icon,invoke,busy,showError}) {
  // The native command retains the actual selection and checks the file again.
  // This dialog can only answer the one pending choice in this window.
  const approvalSheet = document.createElement("dialog");
  approvalSheet.id = "approvalSheet";
  approvalSheet.setAttribute("aria-labelledby", "approvalTitle");
  approvalSheet.innerHTML = `
    <div class="approval-mark">${icon("shield",20)} budeul ADE</div>
    <h2 id="approvalTitle"></h2><dl></dl>
    <p id="approvalNote">직접 준비한 신뢰할 수 있는 설정인지 확인하세요.</p>
    <div class="dialog-actions">
      <button type="button" data-reply="cancel" autofocus>취소</button>
      <button type="button" data-reply="file" hidden>Use JSON…</button>
      <button type="button" data-reply="edit">편집 허용</button>
      <button type="button" data-reply="confirm" class="primary"></button>
    </div>`;
  document.body.append(approvalSheet);

  function approvalChannel() {
    const channel = new window.__TAURI__.core.Channel();
    channel.onmessage = ({id,prompt}) => {
      if (!busy() || approvalSheet.open) return;
      $("approvalTitle").textContent = prompt.title;
      const list = approvalSheet.querySelector("dl");
      list.replaceChildren();
      for (const line of prompt.details.split("\n")) {
        if (!line) continue;
        const pos = line.indexOf("  ");
        const row = document.createElement("div");
        if (pos > 0) {
          const term = document.createElement("dt");
          term.textContent = line.slice(0,pos);
          row.append(term);
        }
        const desc = document.createElement("dd");
        desc.textContent = pos > 0 ? line.slice(pos+2) : line;
        row.append(desc);
        list.append(row);
      }
      const confirm = approvalSheet.querySelector('[data-reply="confirm"]');
      approvalSheet.querySelector('[data-reply="edit"]').hidden = !prompt.chooseAccess;
      approvalSheet.querySelector('[data-reply="file"]').hidden = !prompt.chooseLogin;
      confirm.textContent = prompt.chooseAccess ? "읽기 전용" : prompt.action;
      const reply = choice => {
        if (!approvalSheet.open) return;
        approvalSheet.close();
        invoke("answer_approval",{id,choice}).catch(()=>showError("dismissed"));
      };
      approvalSheet.oncancel = event => { event.preventDefault(); reply("cancel"); };
      approvalSheet.onclick = event => {
        const choice = event.target.closest("[data-reply]")?.dataset.reply;
        if (choice) reply(prompt.chooseAccess && choice === "confirm" ? "read" : choice);
      };
      approvalSheet.showModal();
    };
    return channel;
  }
  return {approvalSheet,approvalChannel};
}
