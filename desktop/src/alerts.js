// One request at a time. A reply belongs only to the view that requested it.
export function setupReviewAlerts({switcher,workspaceButton,invoke,openConnection,context,controller}){
  const {view,runtime}=controller;
  const alerts=document.createElement("div");
  alerts.id="workspaceApprovals";
  alerts.hidden=true;
  alerts.setAttribute("aria-live","polite");
  switcher.before(alerts);
  const badge=document.createElement("span");
  badge.className="waiting-count";
  badge.hidden=true;
  workspaceButton.append(badge);
  let pending=[], querying=false;
  const decorate=(button,item)=>{
    const count=pending.find(v=>v.key===item.key && (!item.instance || v.instance===item.instance))?.count;
    let marker=button.querySelector(".waiting-count");
    if(!count){marker?.remove();return;}
    if(!marker){marker=document.createElement("span");marker.className="waiting-count";button.append(marker);}
    marker.textContent=count+" pending";
  };

  function display(items) {
    pending=items;
    const count=items.reduce((total,item)=>total+item.count,0);
    badge.textContent=count+" pending";
    badge.hidden=alerts.hidden=count===0;
    alerts.replaceChildren();
    for (const item of items){
      const button=document.createElement("button");
      button.title="Review pending approvals in "+item.name;
      button.innerHTML=view.icon("shield",14)+"<span class='clip'></span><b></b>";
      button.querySelector("span").textContent=item.name;
      button.querySelector("b").textContent=item.count+" pending";
      button.onclick=async()=>{
        if (runtime.view.locked||context.busy()) return;
        await openConnection("recent",item.key);
        if(context.current()?.instance!==item.instance) return;
        const {owner,active}=controller.currentJob();
        if(owner && active?.approval){controller.selectConversation(owner.id);view.render();void controller.refresh(true);}
      };
      alerts.append(button);
    }
    for(const row of view.$("recentList").querySelectorAll("button[data-review-key]"))
      decorate(row,{key:row.dataset.reviewKey});
  }

  async function refreshReviews(){
    const source=context.current();
    if(querying||!source||context.busy()||runtime.view.expired)return;
    querying=true;
    try{
      const items=await invoke("pending_reviews",{id:source.id});
      if(source===context.current() && !context.busy() && !runtime.view.expired && JSON.stringify(items)!==JSON.stringify(pending)) display(items);
    }catch{
      if(source===context.current()) display([]);
    }finally{querying=false;}
  }
  setInterval(refreshReviews,1800);
  document.addEventListener("visibilitychange",()=>{if(!document.hidden)refreshReviews();});
  return {clear:()=>display([]),decorate};
}
