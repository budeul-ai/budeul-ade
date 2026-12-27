// One request at a time. A reply belongs only to the view that requested it.
function setupReviewAlerts() {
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
  window.decorateReview=decorate;
  function display(items) {
    pending=items;
    const count=items.reduce((total,item)=>total+item.count,0);
    badge.textContent=count+" pending";
    badge.hidden=alerts.hidden=count===0;
    alerts.replaceChildren();
    for (const item of items){
      const button=document.createElement("button");
      button.title="Review pending approvals in "+item.name;
      button.innerHTML=icon("shield",14)+"<span class='clip'></span><b></b>";
      button.querySelector("span").textContent=item.name;
      button.querySelector("b").textContent=item.count+" pending";
      button.onclick=async()=>{
        if (locked||connecting) return;
        await openConnection("recent",item.key);
        if(connection?.instance!==item.instance) return;
        const {owner,active}=currentJob();
        if(owner && active?.approval){selectConversation(owner.id);render();void refresh(true);}
      };
      alerts.append(button);
    }
    for(const row of $("recentList").querySelectorAll("button[data-review-key]"))
      decorate(row,{key:row.dataset.reviewKey});
  }
  window.clearReviewAlerts=()=>display([]);
  async function refreshReviews(){
    const view=connection;
    if(querying||!view||connecting||expired)return;
    querying=true;
    try{
      const items=await invoke("pending_reviews",{id:view.id});
      if(view===connection && !connecting && !expired && JSON.stringify(items)!==JSON.stringify(pending)) display(items);
    }catch{
      if(view===connection) display([]);
    }finally{querying=false;}
  }
  setInterval(refreshReviews,1800);
  document.addEventListener("visibilitychange",()=>{if(!document.hidden)refreshReviews();});
}
setupReviewAlerts();
