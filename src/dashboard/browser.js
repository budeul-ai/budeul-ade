import { startOperator } from "./control.js";

const key="ade.console";
const ticket=location.hash.slice(1);
if(ticket) history.replaceState(null,"","/");
if(/^[a-f0-9]{64}$/.test(ticket)){
  sessionStorage.setItem(key,ticket);
  sessionStorage.removeItem("ade.selected");
}
const credential=sessionStorage.getItem(key);
const app=startOperator({
  remember:id=>sessionStorage.setItem("ade.selected",id),
  clear:()=>sessionStorage.removeItem(key),
  async request(name,args){
    const response=await fetch("/api",{
      method:"POST",
      headers:{"Content-Type":"application/json","X-ADE-Console":credential},
      body:JSON.stringify({name,arguments:args}),
      credentials:"omit",redirect:"error",cache:"no-store",signal:AbortSignal.timeout(12000),
    });
    if([401,403].includes(response.status)){
      app.disableAccess();
      throw Error("lease_changed");
    }
    if(response.status===204)return null;
    const result=await response.json();
    if(!response.ok)throw Error(result.error||"server_error");
    return result;
  }
});
app.view.selectedId=sessionStorage.getItem("ade.selected");
if(credential)app.beginPolling();
else app.disableAccess("비공개 실행 파일 open.html을 열어 연결하세요.");
