// Only the in-memory draft and retry queue survive a view change. An instance
// is a validated open listener, not a label, path, or session ID.
function workspace() {
  return {drafts:new Map(), choices:new Map(), sent:new Map(), retry:null};
}

export class OperatorState {
  #saved = new Map();
  #serial = 0;
  scope = workspace();
  view = this.#fresh(false);

  #fresh(online) {
    return {online, expired:false, locked:false, polling:false, closing:null,
      reviewedTurn:null, editorId:null, historySession:null, errorMessage:""};
  }
  mount(previous,next,catalog) {
    if(previous && !this.view.expired){
      this.scope.models=catalog?.models;
      this.scope.modelCatalog=catalog?.model_catalog;
      this.scope.defaultModel=catalog?.defaults?.model;
      this.#saved.set(previous.instance,this.scope);
    }
    if(next?.replaced) this.forget(next.replaced);
    this.scope=(next && this.#saved.get(next.instance)) || workspace();
    this.view=this.#fresh(!!next);
    this.invalidate();
  }
  lookup(id){return this.#saved.get(id);}
  forget(id){this.#saved.delete(id);}
  expire() {
    this.invalidate();
    this.scope=workspace();
    this.view=this.#fresh(false);
    this.view.expired=true;
  }
  invalidate(){this.view.polling=false; this.#serial++;}
  beginRead(){this.view.polling=true; return ++this.#serial;}
  accepts(ticket){return ticket===this.#serial && !this.view.expired;}
  endRead(ticket){if(ticket===this.#serial)this.view.polling=false;}
}

// The server only sends a delta for a known turn. A stale cache must trigger
// a complete refresh rather than append a suffix to another conversation.
export function mergeSelection(next, previous, turnId) {
  if(next.format!=="selection")return;
  const focus=next.sessions[0];
  const detail=focus?.turns.find(t=>t.id===turnId)||focus?.turns[0];
  if(detail?.outputUnchanged){
    if(!previous?.output || previous.id!==detail.id || previous.outputDigest!==detail.outputDigest)
      throw Error("state_changed");
    detail.output=previous.output;
  }
  if(detail?.output?.afterSeq){
    if(previous?.id!==detail.id || detail.output.afterSeq!==previous.events || !previous.output)
      throw Error("state_changed");
    detail.output.progress=[...(previous.output.progress||[]),...detail.output.progress].slice(0,128);
  }
}
