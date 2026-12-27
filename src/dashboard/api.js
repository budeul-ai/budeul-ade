// HTTP and Tauri differ only in admission and connection management. Callers
// supply typed commands. No launcher URL or operator ticket enters a job.
export function operatorClient(host, state) {
  return async (name,args={}) => {
    const initiatingView=state.view;
    const value=await host.request(name,args);
    if(initiatingView!==state.view)throw Error("stale_connection");
    return value;
  };
}

export async function dispatchJob(api,job) {
  if(job.uncertain){
    const {session_id,request_id,turn_id}=job.args;
    try{
      if(job.name==="turn_start")return await api("turn_read",{session_id,request_id,view:"status"});
      if(job.name==="turn_followup")return await api("turn_followup",{session_id,request_id,turn_id,action:"status"});
    }catch(error){
      if(!["turn_not_found","followup_not_found"].includes(error.message))throw error;
    }
  }
  return api(job.name,job.args);
}
