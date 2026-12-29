import { useEffect, useRef, useState, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import { ArrowRight, Check, ChevronDown, FolderGit2, GitPullRequest, MessageSquare, Minus, NotebookText, Plus, SlidersHorizontal, SquareSplitHorizontal, Workflow, X } from "lucide-react";
import { AgentIcon, agentName } from "./AgentIcon";

export type Delivery = {
  next: "reply" | "relay" | "discuss";
  rounds?: number; compareFresh?:boolean; pauseBeforeHandoff?: boolean; maxMinutes?: number; maxTurns?: number;
  reviewMode?: "standard" | "readOnly" | "independent"; verifyLatest?: boolean;
  verifyEntryId?: string; explicit?: boolean; includePatch?: boolean; allowDifferentWorkspaces?: boolean; planId?: string;
};
export type Transfer = { approved?:boolean; from:string; to:string; step:number; answer:string; reason:string; task:string; brief?:string; kind:string; patch?:string; participant?:Participant };
type Participant = {agent:string;workspace:string;chat?:string;profile?:string;model?:string;effort?:string;permissions:string;linked:boolean};
export type Route = {steps:string[]; kinds:string[]; sharesAnswer:boolean[];includesPatch:boolean[];isolated:boolean[];turns?:Participant[]; parallel:boolean; inferred:boolean; participants:Participant[];
  brief?:string; task?:string; taskChars:number; taskLimit:number; answerLimit:number; warnings:string[]; planId?:string; workspaceConflict:boolean };
export type Team = {recipient:string;delivery:Delivery;brief:string;codexModel?:string|null;codexEffort?:string|null;claudeModel?:string|null;claudeEffort?:string|null};
export function useRoute(id:string|undefined, agent:string, delivery:Delivery, text:string, attachmentIds:string[], scope:string, open:boolean) {
  const query = JSON.stringify({id,agent,delivery,text:text.trim(),attachmentIds});
  const key = JSON.stringify([query,scope,open]);
  const [preview,setPreview] = useState<{key:string;route?:Route;error?:string}>();
  useEffect(()=>{
    let ignore=false;
    const timer=setTimeout(()=>void invoke<Route>("preview_route",JSON.parse(query)).then(route=>{
      if(!ignore)setPreview({key,route});
    }).catch(e=>{ if(!ignore)setPreview({key,error:String(e)}) }),open?20:160);
    return ()=>{ignore=true;clearTimeout(timer)};
  },[key,query,open]);
  return preview?.key===key ? preview : undefined;
}

export function WorkDialog({title,close,children,wide=false}:{title:string;close:()=>void;children:ReactNode;wide?:boolean}){
 const ref=useRef<HTMLDialogElement>(null);
 useEffect(()=>{const d=ref.current!; d.showModal(); return ()=>d.close()},[]);
 return <dialog ref={ref} aria-label={title} className={"work-dialog"+(wide?" wide":"")} onCancel={e=>{e.preventDefault();close()}}
   onClick={e=>{if(e.target===e.currentTarget) close()}}>
   <section><header><h2>{title}</h2><button aria-label="Close" onClick={close}><X size={17}/></button></header>
   <div className="work-dialog-body">{children}</div></section>
 </dialog>
}

export function WorkStart({agent,delivery,choose,workspace,origin,onFolder,brief,plan}:{
 agent:string; delivery:Delivery; choose:(agent:string,next:Delivery["next"])=>void; workspace:string;origin?:string;
 onFolder:()=>void;brief:()=>void;plan:()=>void;
}){
 const lead=agent==="both"?"codex":agent;
 return <section className="work-start">
  <h1>How should the agents work?</h1>
  <p>Choose a workflow or start typing. You can change the team before sending.</p>
  <div>{([
   [MessageSquare,"Direct reply","One agent answers you.",lead,"reply"],
   [SquareSplitHorizontal,"Compare answers","Get two independent proposals.","both","reply"],
   [GitPullRequest,"Request a review","One agent works. The other reviews.",lead,"relay"],
   [Workflow,"Discuss together","Build, review, then return one result.",lead,"discuss"]
  ] as const).map(([Icon,title,desc,to,next])=>
    <button key={title} aria-pressed={to===agent&&delivery.next===next} onClick={()=>choose(to,next)}>
      <Icon size={21}/><strong>{title}</strong><span>{desc}</span>
    </button>)}</div>
  <footer>
    <button title={workspace} onClick={onFolder}><FolderGit2 size={15}/><span className="truncate">{workspace}{origin==="folder"?" · Inherited":""}</span><ChevronDown size={12}/></button>
    <button onClick={brief}><NotebookText size={15}/>Shared brief</button>
    <button onClick={plan}><SlidersHorizontal size={15}/>Review plan</button>
  </footer>
 </section>;
}
export function RunPlan({route,error,delivery,agent,set,close,profiles,workspace,attachmentCount,models}:{
 route?:Route;error?:string;delivery:Delivery;agent:string;set:(d:Delivery)=>void;close:()=>void;profiles?:()=>void;
 workspace:string;attachmentCount:number;models:ReactNode;
}) {
 const [details,setDetails]=useState(false);
 const update=(patch:Partial<Delivery>)=>set({...delivery,...patch});
 const rounds=delivery.rounds||1;
 const review=delivery.next!=="reply"||delivery.verifyLatest;
 const discuss=delivery.next==="discuss";
 return <WorkDialog title="Workflow plan" close={close}>
  <p>See who receives each message and where the work happens.</p>
  {error&&<p role="alert">{error}</p>}
  {!route&&!error&&<p role="status">Checking the route…</p>}
  {route?.steps.map((step,i)=>{
   const p=route.turns?.[i]??route.participants?.find(p=>p.agent===step);
   const kind=route.kinds?.[i];

   const label=kind==="verify"?"Verify latest patch":kind==="final"?"Revise and summarize":kind==="review"?"Review":kind==="reconsider"?"Revise":route.parallel?"Independent answer":route.steps.length>1?"Implement":"Reply";
   return <div className="plan-turn" key={i}>
    <AgentIcon agent={step} size={26}/><div>
      <strong>{agentName(step)} · {label}{route.isolated[i]?" · Restricted review":""}</strong>
      <small>{i===0||route.parallel?"Original task":"Task"}{route.brief?" + shared brief":""}{route.sharesAnswer[i]?" + previous answer":""}{route.includesPatch[i]?" + session patch":""}</small>
      {p&&<small title={p.permissions+" · "+p.workspace}>{details||route.workspaceConflict?p.permissions+" · "+p.workspace:route.isolated[i]?"Tools disabled":""}</small>}{details&&p&&<small>{[p.model||"Auto",p.effort,p.profile,p.chat].filter(Boolean).join(" · ")}</small>}
    </div>
   </div>
  })}
  {route?.inferred&&<p>Routing phrase detected. <button onClick={()=>update({explicit:true})}>Use selected route</button></p>}
  {route?.warnings?.map(w=><p key={w} className={w.startsWith("Transfers stop")?"plan-info":"plan-warn"}>{w}</p>)}
  {route?.workspaceConflict&&<label className="plan-warn"><input type="checkbox" checked={!!delivery.allowDifferentWorkspaces} onChange={e=>update({allowDifferentWorkspaces:e.target.checked})}/>Allow transfers across these workspaces</label>}
  {agent==="both"&&<>
    <label className="compare-mode"><input type="checkbox" checked={!!delivery.compareFresh} onChange={e=>update({compareFresh:e.target.checked,allowDifferentWorkspaces:false})}/>Use fresh, restricted contexts</label>
    {delivery.compareFresh?<p>Only the task and brief go to two fresh CLI contexts. Linked chats are unchanged.</p>:
      <p className="plan-warn">Both selected chats use their current tools and permissions. They may edit the same files. For two authors, create a separate worktree under Files.</p>}
  </>}
  {discuss&&<div className="round-select">Review rounds <button aria-label="Fewer rounds" disabled={rounds<=1} onClick={()=>update({rounds:rounds-1})}><Minus size={15}/></button>{rounds}<button aria-label="More rounds" disabled={rounds>=10} onClick={()=>update({rounds:rounds+1})}><Plus size={15}/></button><b>{route?.steps.length??"…"} turns</b></div>}
  <div className="plan-tools"><FolderGit2 size={16}/><span className="truncate" title={workspace}>{workspace}</span>{models}</div>
  <details open={details} onToggle={e=>setDetails(e.currentTarget.open)}>
    <summary>Permissions, limits &amp; handoff</summary>
    <div className="plan-fields">
    {review&&!delivery.verifyEntryId&&<>
     <label>Review access<select value={delivery.reviewMode||"standard"} onChange={e=>update({reviewMode:e.target.value as Delivery["reviewMode"]})}>
      <option value="standard">Provider permissions</option><option value="readOnly">Read only · fresh context</option><option value="independent">Independent · hide author's answer</option>
     </select></label>
     <label><input type="checkbox" checked={!!delivery.includePatch} onChange={e=>update({includePatch:e.target.checked})}/>Share the task patch with the reviewer</label>
     <label><input type="checkbox" checked={!!delivery.pauseBeforeHandoff} onChange={e=>update({pauseBeforeHandoff:e.target.checked})}/>Pause before each handoff</label>
     {discuss&&<label><input type="checkbox" checked={!!delivery.verifyLatest} onChange={e=>update({verifyLatest:e.target.checked})}/>Verify latest patch in a final read-only turn</label>}
    </>}
    {delivery.verifyEntryId&&<p>Read-only verification includes this task's patch. <button onClick={()=>set({next:"reply",explicit:true})}>Cancel verification</button></p>}
    {agent==="both"&&<p>Compare two answers. Use separate worktrees for independent code changes.</p>}
    <label>Turn limit <input type="number" min={0} max={32} value={delivery.maxTurns||0} onChange={e=>update({maxTurns:Number(e.target.value)})}/></label>
    <label>Time limit in minutes <input type="number" min={0} value={delivery.maxMinutes||0} onChange={e=>update({maxMinutes:Number(e.target.value)})}/></label>
    <small>0 uses the planned turn count and no additional timer. Provider charges are unknown.</small>
    <p>{attachmentCount} attachments · {route?.taskChars??0} task characters</p>
    {route?.brief&&<pre>{route.brief}</pre>}{route?.task&&<pre>{route.task}</pre>}
    </div>
  </details>
  <footer>{profiles&&<button onClick={profiles}>Team profile</button>}
  <button onClick={()=>setDetails(!details)}>{details?"Hide preview":"Preview handoff"} <ArrowRight size={14}/></button>
  <button className="primary" onClick={close}>Done</button></footer>
 </WorkDialog>
}
export function HandoffDialog({transfer,resolve,close}:{transfer:Transfer;resolve:(approved:boolean)=>void;close:()=>void}) {
 const [waiting,setWaiting]=useState(false);
 function decide(ok:boolean){setWaiting(true);resolve(ok)}
 return <WorkDialog title="Review handoff" close={close}>
  <div className="handoff-who"><AgentIcon agent={transfer.from}/>{agentName(transfer.from)} <ArrowRight size={16}/><AgentIcon agent={transfer.to}/>{agentName(transfer.to)}</div>
  <p>{transfer.reason}</p>{transfer.participant&&<small>{[transfer.participant.workspace,transfer.participant.profile,transfer.participant.chat,transfer.participant.permissions].filter(Boolean).join(" · ")}</small>}{!transfer.answer&&<p>No previous answer will be shared.</p>}
  <strong>Task</strong><pre>{transfer.task}</pre>{transfer.brief&&<><strong>Shared brief</strong><pre>{transfer.brief}</pre></>}
  {transfer.answer&&<><strong>Previous answer</strong><pre>{transfer.answer}</pre></>}{transfer.patch&&<><strong>Patch</strong><pre>{transfer.patch}</pre></>}
  <footer><button disabled={waiting} onClick={()=>decide(false)}>Stop here</button>
   <button disabled={waiting} className="primary" onClick={()=>decide(true)}><Check size={15}/>Continue to {agentName(transfer.to)}</button></footer>
 </WorkDialog>
}
