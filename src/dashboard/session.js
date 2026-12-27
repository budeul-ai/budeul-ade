import {fillChoice,modelHint,modelLabel} from "./options.js";
// New Session chooses an assignment before session_open. Only a native view
// can pick another working directory. No path is part of a session request.
export function setupNewSession(controller) {
  const {view,runtime}=controller;
  const dialog = view.$("createDialog"), workspace = view.$("sessionWorkspace"), model = view.$("sessionModel");
  const browse = view.$("chooseSessionFolder"), create = view.$("createSession"), name = view.$("sessionName");
  let form = null;
  const selected = () => form?.items.get(workspace.value);
  function message(text = "") {
    view.$("nameError").textContent = text;
    view.$("nameError").hidden = !text;
  }
  function busy(value) {
    form.busy = value;
    workspace.disabled = value || form.items.size < 2;
    name.disabled = browse.disabled = view.$("backNew").disabled = value;
    model.disabled = value || !selected()?.models?.length;
    create.disabled = value || !selected() || runtime.view.locked || !!runtime.scope.retry || !runtime.view.online || runtime.view.expired || view.data.quarantined;
  }
  function showTarget() {
    const item = selected();
    const folder = item.folder || (item.attached ? "Workspace folder managed by the connected ADE server." :
      "This console uses the configured workspace.");
    view.$("sessionPath").textContent = folder;
    const models = item.models || [];
    const catalog = item.modelCatalog;
    const fallback = item.defaultModel || catalog?.default_model ?
      modelLabel(catalog,item.defaultModel)+" · Default" : "Default model";
    fillChoice(model, [["", fallback], ...models.map(v=>[v,modelLabel(catalog,v,true)])], "", !models.length);
    model.onchange = () => {
      view.$("sessionModelHint").textContent = !item.models ?
        "Check model choices in the composer after connecting." :
        modelHint(catalog,model.value || item.defaultModel,models.length);
    };
    model.onchange();
    message();
    busy(false);
  }
  function add(item) {
    form.items.set(item.key, item);
    const access = item.editable == null ? "" : item.editable ? " · Edit" : " · Read-only";
    workspace.add(new Option(item.name + access, item.key));
  }
  function current() {
    return {key:"current", name:view.data.workspace || "Workspace", editable:view.data.access === "edit",
      ...controller.host.sessionWorkspaces?.current(), models:view.data.execution?.models,
      modelCatalog:view.data.execution?.model_catalog, defaultModel:view.data.execution?.defaults?.model};
  }
  function initTarget() {
    const item = current();
    form.current = item.key;
    form.items = new Map();
    workspace.replaceChildren();
    add(item);
    showTarget();
  }
  view.$("newSession").onclick = async () => {
    const host = controller.host.sessionWorkspaces;
    if (form?.picked) host?.discard(form.picked);
    const state = form = {busy:false};
    name.value = "";
    browse.hidden = !host;
    initTarget();
    dialog.showModal();
    if (!host) return;
    try {
      const entries = await host.list();
      if (form !== state || !dialog.open) return;
      for (const item of entries) if (item.key !== state.current) add(item);
      workspace.disabled = state.busy || state.items.size < 2;
    } catch {
      if (form === state) message("Could not load recent workspaces.");
    }
  };
  workspace.onchange = showTarget;
  browse.onclick = async () => {
    const state = form;
    busy(true);
    try {
      const picked = await controller.host.sessionWorkspaces.pick();
      if (form !== state || !dialog.open) {
        controller.host.sessionWorkspaces.discard(picked.key);
        return;
      }
      if (state.picked) {
        state.items.delete(state.picked);
        Array.from(workspace.options).find(o=>o.value === state.picked)?.remove();
      }
      state.picked = picked.key;
      add(picked);
      workspace.value = picked.key;
      showTarget();
    } catch (error) {
      if (form === state && error !== "dismissed") message(controller.host.sessionWorkspaces.error(error));
    } finally {
      if (form === state) busy(false);
    }
  };
  create.onclick = async () => {
    const state = form, target = selected();
    if (!target || state.busy || create.disabled) return;
    const label = name.value.trim(), choice = model.value;
    message();
    if (target.key !== state.current) {
      busy(true);
      try {
        await controller.host.sessionWorkspaces.connect(target.key, target.key === state.picked);
        if (form !== state || !dialog.open) return;
        initTarget();
        if (runtime.scope.retry || view.data.quarantined || runtime.view.expired || !runtime.view.online) {
          message("This workspace is unavailable. Check the connection before creating a session.");
          return;
        }
      } catch (error) {
        if (form === state) {
          busy(false);
          if (target.key === state.picked) {
            state.items.delete(target.key);
            workspace.selectedOptions[0].disabled = true;
            create.disabled = true;
          }
          message(controller.host.sessionWorkspaces.error(error));
        }
        return;
      }
    }
    if (choice && !view.data.execution?.models?.includes(choice)) {
      message("Model unavailable. Select another model.");
      return;
    }
    const job = controller.openSession(label);
    if (choice) job.args.options = {model:choice};
    busy(true);
    try {
      await controller.execute(job);
    } finally {
      if (form === state && dialog.open) busy(false);
    }
  };
  name.onkeydown = event => {
    if (event.key === "Enter" && !event.isComposing) {
      event.preventDefault();
      create.click();
    }
  };
  view.$("backNew").onclick = () => dialog.close();
  dialog.oncancel = event => { if (form?.busy || runtime.view.locked) event.preventDefault(); };
  dialog.onclose = () => {
    // close events are queued and can arrive after the next dialog opens.
    if (dialog.open) return;
    if (form?.picked) controller.host.sessionWorkspaces.discard(form.picked);
    form = null;
  };
  return () => !!form?.busy || (dialog.open && !selected());
}
