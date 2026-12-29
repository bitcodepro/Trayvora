import { useEffect, useRef, useState, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import {
  ArrowRight, ArrowUpRight, CheckCircle2, ChevronDown, ChevronLeft, ChevronRight,
  Circle, CircleX, FileDiff, Folder, FolderGit2, GitBranch, GitCompareArrows,
  GitFork, Loader2, Maximize2, PanelRightClose, Paperclip, RefreshCw, TriangleAlert, X,
} from "lucide-react";
import { AgentIcon } from "./AgentIcon";
import CodePreview, { type PreviewSnapshot, type PreviewSelection } from "./CodePreview";
import { ChangeContext, FileBadge, type WorkspaceRoot } from "./WorkspaceExplorer";
import "./session-changes.css";

type RunFile = { path:string; added:number; removed:number; mixed:boolean; stale:boolean; stamp:string; deleted:boolean };
type Finding = {reference:string; revision:string; editable:boolean; state:"open"|"verified"|"updated"|"disputed"|"stale"; path:string; line:number; text:string; agent:string; messageId:string};
export interface RunEvidence {
  baseline:boolean;
  branch:string;
  files:RunFile[];
  checks:{ label:string; command?:string; status:string; output?:string | null }[];
  warnings:string[];
  findings:Finding[];
}
type Target = {path?:string; line?:number; deliveryId?:string};
type Active = {
  id:string; title:string; workspace?:string|null; revision?:number;
  providerSessions?:Record<string,string>; claudeBinding?:{title:string}|null;
  queue?:{id:string; text:string; status:string}[];
  draft?:{text:string;attachmentIds:string[]}|null;
  messages:{deliveryId?:string|null;content:string}[]; sharedBrief?:string|null;
};
type Props = {
  children?:ReactNode; active?:Active|null; visible:boolean; roots:WorkspaceRoot[];
  revision?:string|number; onWorkspace:()=>void; onBrief?:()=>void; onPlan?:()=>void;
  onCollapse:()=>void; onAgent?:(agent:"codex"|"claude")=>void;
  onAsk:(draft:string)=>void; onWorkspaceCreated?:(path:string)=>void;
  draft?:string; attachments?:number;
};

const requests = new Map<string,Promise<RunEvidence>>();
function loadEvidence(id:string, deliveryId:string) {
  const key=JSON.stringify([id,deliveryId]);
  const active=requests.get(key);
  if(active) return active;
  const request=invoke<RunEvidence>("session_changes",{id,deliveryId})
    .finally(()=>requests.delete(key));
  requests.set(key,request);
  return request;
}
// The result card and the side panel share one in-flight Git read. Updates are
// throttled (not debounced) so long streams still show live file changes.
export function useRunEvidence(sessionId?:string, deliveryId?:string, revision?:string|number):RunEvidence|undefined {
  const key=JSON.stringify([sessionId,deliveryId]);
  const [value,setValue]=useState<{key:string; data:RunEvidence}>();
  const previous=useRef({key:"",time:0});
  const trigger=useRef<()=>void>(()=>{});
  useEffect(()=>{
    if(!sessionId||!deliveryId)return;
    let closed=false, again=false, pending=false;
    let timer:ReturnType<typeof setTimeout>|undefined;
    function refresh(){
      if(closed||!sessionId||!deliveryId||timer!==undefined)return;
      if(pending){again=true;return}
      const pause=previous.current.key===key ? Math.max(0,1500-(Date.now()-previous.current.time)) : 0;
      timer=setTimeout(()=>{
        if(closed)return;
        timer=undefined;pending=true;
        previous.current={key,time:Date.now()};
        loadEvidence(sessionId,deliveryId).then(data=>{
          if(!closed)setValue({key,data});
        }).catch(error=>{
          if(!closed)setValue({key,data:{baseline:false,branch:"",files:[],findings:[],checks:[],warnings:[String(error)]}});
        }).finally(()=>{
          pending=false;
          if(again){again=false;refresh()}
        });
      },pause);
    }
    trigger.current=refresh;
    refresh();
    window.addEventListener("focus", refresh);
    window.addEventListener("refresh-evidence", refresh);
    return ()=>{closed=true;clearTimeout(timer);trigger.current=()=>{};window.removeEventListener("focus",refresh);window.removeEventListener("refresh-evidence",refresh)};
  },[key,sessionId,deliveryId]);
  useEffect(()=>trigger.current(),[revision]);
  // Re-evaluate manual assessments while the reader remains in this discussion.
  const marked=value?.key===key && value.data.findings.some(f=>f.state==="verified");
  useEffect(()=>{
    if(!marked)return;
    const timer=setInterval(()=>{if(!document.hidden)trigger.current()},6000);
    return ()=>clearInterval(timer);
  },[marked,key]);
  return value?.key===key?value.data:undefined;
}
function Stats({added,removed}:{added:number;removed:number}){
  return <span className="sc-stats"><span>+{added}</span><span>−{removed}</span></span>
}
function leaf(path:string){return path.split(/[\\/]/).at(-1) || path}
function usePatch(id:string|undefined,deliveryId:string|undefined,file:RunFile|undefined,source:boolean){
  const key=JSON.stringify([id,deliveryId,file?.path,file?.stamp,source]);
  const [state,setState]=useState<{key:string;view?:PreviewSnapshot;error?:string}>();
  useEffect(()=>{
    if(!id||!deliveryId||!file)return;
    let cancelled=false;
    void invoke<PreviewSnapshot>("session_patch",{id,deliveryId,path:file.path,revision:file.stamp,source})
      .then(view=>{if(!cancelled)setState({key,view})})
      .catch(error=>{if(!cancelled)setState({key,error:String(error)})});
    return ()=>{cancelled=true}
  },[key]);
  return state?.key===key?state:{};
}
function MiniDiff({view,error,file,onOpen}:{view?:PreviewSnapshot;error?:string;file:RunFile;onOpen:()=>void}){
  const rows=view?.rows.filter(row=>row.kind!=="hunk"&&row.kind!=="meta")??[];
  return <div className="sc-mini">
    <button type="button" title={"Review "+file.path} onClick={onOpen}>
      <FileDiff size={14}/><span>{leaf(file.path)}</span><Maximize2 size={14}/>
    </button>
    {error?<p className="sc-warning">{error}</p>:!view?<p>Reading patch…</p>:
    !rows.length?<p>{file.deleted?"Empty file removed":"Empty file added"}</p>:
      <div className="sc-code" tabIndex={0} aria-label={"Diff preview for "+file.path}>
        {rows.slice(0,120).map((row,i)=>
          <div className={"sc-code-row "+row.kind} key={i}>
            <span>{row.newLine??row.oldLine}</span><b>{row.kind==="added"?"+":row.kind==="removed"?"−":" "}</b>
            <code>{row.tokens.length?row.tokens.map((token,t)=><span className={"sc-"+token.kind} key={t}>{token.text}</span>):row.text}</code>
          </div>)}
        {rows.length>120||view.truncated?<button type="button" onClick={onOpen}>Open full preview</button>:null}
      </div>}
  </div>
}
function Checks({checks}:{checks:RunEvidence["checks"]}){
  const count=checks.filter(check=>check.status==="completed").length;
  return <section className="sc-checks">
    <div className="sc-line"><strong>Checks</strong><span>{count} of {checks.length}</span></div>
    {!checks.length&&<p>No checks reported yet.</p>}
    {checks.map((check,i)=>
      <details key={(check.command??check.label)+i}>
        <summary className={check.status} title={check.command}>
          {check.status==="completed"?<CheckCircle2 size={14}/>:check.status==="failed"?<CircleX size={14}/>:check.status==="running"?<Loader2 className="sc-spinner" size={14}/>:<Circle size={14}/>}
          <span>{check.label}</span><small>{check.status==="completed"?"Passed":check.status}</small>
        </summary>
        <pre>{[check.command,check.output].filter(Boolean).join("\n")}</pre>
      </details>)}
  </section>
}
function FirstDelivery({active,onWorkspace,onPlan,onBrief,onAgent,draft,attachments,root,inherited}:Props&{root?:WorkspaceRoot;inherited:boolean}){
  const n=attachments??active?.draft?.attachmentIds.length??0;
  const message=!!(draft??active?.draft?.text)?.trim();
  return <div className="sc-start">
    <section>
      <h3>Session workspace</h3>
      <button className="sc-solid" title={root?.path} onClick={onWorkspace}><Folder size={15}/><span>{root?.label??"Choose folder"}</span><ChevronDown size={13}/></button>
      <p>{!root?"Choose a Git workspace to track the files changed during a task.":inherited?"Inherited from the discussion folder.":root.source==="workspace"?"This discussion uses its own folder.":"This folder belongs to a connected chat."}</p>
    </section>
    <section>
      <h3>Connected chats</h3>
      {(["codex","claude"] as const).map(agent=>{
        const connected=agent==="codex"?(active?.providerSessions?.["codex-desktop"]??active?.providerSessions?.codex):active?.claudeBinding?.title??active?.providerSessions?.claude;
        return <button className="sc-agent" key={agent} disabled={!onAgent} onClick={()=>onAgent?.(agent)}>
          <AgentIcon agent={agent} size={17}/>{agent==="codex"?"Codex":"Claude"}<small title={connected}>{connected?"Linked":"New thread"}</small>
        </button>
      })}
    </section>
    <section>
      <h3>First delivery</h3>
      <div className="sc-item">{message?<CheckCircle2 size={14}/>:<Circle size={14}/>}Your message</div>
      <button className="sc-item" disabled={!onBrief} onClick={onBrief}>{active?.sharedBrief?<CheckCircle2 size={14}/>:<Circle size={14}/>}Shared brief<span>{active?.sharedBrief?"Edit":"Add"}</span></button>
      <div className="sc-item"><Paperclip size={14}/>{n?n+" attachment"+(n===1?"":"s"):"No attachments"}</div>
      {onPlan&&<button className="sc-solid" onClick={onPlan}>Review plan <ArrowRight size={14}/></button>}
    </section>
    <p>Changes will appear here once work starts. Existing local edits stay separate.</p>
  </div>
}

function Review({
  sessionId,deliveryId,files,file,findings,view,error,mode,setMode,select,onClose,onAsk,line,caption
}:{sessionId:string;deliveryId:string;files:RunFile[];file:RunFile;findings:Finding[];view?:PreviewSnapshot;error?:string;mode:Mode;setMode:(mode:Mode)=>void;
  select:(path:string,line?:number)=>void;onClose:()=>void;onAsk:(draft:string)=>void;line?:number;caption:string}){
  const dialog=useRef<HTMLDialogElement>(null);
  const [selection,setSelection]=useState<PreviewSelection|null>(null);
  const [notice,setNotice]=useState("");
  const index=files.indexOf(file);
  useEffect(()=>{
    const element=dialog.current;
    element?.showModal();
    return ()=>element?.close()
  },[]);
  useEffect(()=>{ setSelection(null);setNotice("") },[file.path,mode,view?.id]);
  const quoteRequest=useRef(0);
  const [pending,setPending]=useState(false);
  useEffect(()=>{
    setPending(false);
    return ()=>{quoteRequest.current++};
  },[view?.id,mode,selection]);
  async function ask(){
    if(!selection||!view||pending)return;
    const token=++quoteRequest.current;
    setPending(true);
    try{
      const text=await invoke<string>("session_patch",{
        id:sessionId,deliveryId,path:file.path,revision:file.stamp,source:mode==="source",selection
      });
      if(quoteRequest.current!==token)return;
      onAsk(caption+"\n"+text);
      onClose();
    }catch(err){
      if(quoteRequest.current===token){setNotice(String(err));setPending(false)}
    }
  }
  const own=findings.filter(item=>item.path===file.path);
  return <dialog ref={dialog} aria-label="Review changes" className="sc-review" onCancel={event=>{event.preventDefault();event.stopPropagation();onClose()}}
    onKeyDown={event=>event.stopPropagation()} onClick={event=>{if(event.target===dialog.current)onClose()}}>
    <div className="sc-modal">
      <div className="sc-modal-heading"><strong>Review changes</strong><button aria-label="Close review" onClick={onClose}><X size={17}/></button></div>
      <div className="sc-content">
        <div className="sc-tabbar">
          <div>{files.map(item=><button key={item.path} title={item.path} aria-pressed={item===file} onClick={()=>select(item.path)}>{leaf(item.path)}</button>)}</div>
          <small>{caption}</small>
        </div>
        <div className="sc-modes">
          <div>{(["source","unified","split"] as const).map(value=><button key={value} disabled={value==="source"&&file.deleted} aria-pressed={mode===value} onClick={()=>setMode(value)}>{value}</button>)}</div>
          <span>{file.stale?"Changed on disk since capture":"Read only"} · +{file.added} −{file.removed}</span>
        </div>
        <div className="sc-review-code">
          <div title={file.path}><FileDiff size={14}/><span>{file.path}</span></div>
          {view?<CodePreview key={view.id+mode} snapshot={view} mode={mode} review initialLine={line} onSelection={setSelection} onAsk={ask}/>:<p>{error||"Loading patch…"}</p>}
        </div>
        {!!own.length&&<div className="sc-findings">{own.map((item,i)=>
          <button key={i} onClick={()=>select(item.path,item.line)}>
            <TriangleAlert size={16}/><div><strong>{item.agent==="claude"?"Claude":"Codex"} · {leaf(file.path)}:{item.line}</strong>
            <span>{item.text}</span></div>
          </button>)}</div>}
        <div className="sc-actions">
          <span role="status">{notice||(!selection?"Select a line or drag across code to ask a question.":"")}</span>
          <button disabled={index<=0} onClick={()=>select(files[index-1].path)}><ChevronLeft size={14}/>Previous</button>
          <button disabled={index>=files.length-1} onClick={()=>select(files[index+1].path)}>Next<ChevronRight size={14}/></button>
          <button disabled={!selection||!view||pending} onMouseDown={e=>e.preventDefault()} onClick={ask}>Ask about selection</button>
        </div>
      </div>
    </div>
  </dialog>
}
type Mode="source"|"unified"|"split";
const WORKTREE="__worktree__";
function AcceptWorktreeFile({sessionId,root,file,refresh}:{sessionId:string;root:WorkspaceRoot;file:RunFile;refresh:()=>void}){
  const [confirm,setConfirm]=useState(false);
  const [busy,setBusy]=useState(false);
  const [error,setError]=useState("");
  async function apply(){
    if(!confirm||busy)return;
    setBusy(true);setError("");
    try {
      await invoke("take_worktree_file",{id:sessionId,workspacePath:root.path,path:file.path,revision:file.stamp});
      setConfirm(false); refresh();
    } catch(reason) {setError(String(reason));}
    finally {setBusy(false);}
  }
  if(file.deleted)return <p className="sc-note">Deletions must be resolved manually in the original folder.</p>;
  return <div className="sc-transfer">
    {confirm?<div role="group" aria-label="Confirm file transfer">
      <p>Apply <strong>{file.path}</strong> to <strong>{root.path.replace(/-trayvora-[a-f0-9]{10}$/i,"")}</strong>?</p>
      <p>The destination must be clean. Nothing will be staged or committed.</p>
      <button className="sc-solid" disabled={busy} onClick={()=>void apply()}>Apply this file</button>
      <button className="sc-solid" disabled={busy} onClick={()=>{setConfirm(false);setError("")}}>Cancel</button>
    </div>:<button className="sc-solid" onClick={()=>setConfirm(true)}>Apply file to original…</button>}
    {error&&<p role="alert" className="sc-warning">{error}</p>}
  </div>
}

function Isolation({id,root,onWorkspaceCreated,onCompare}:{id:string;root:WorkspaceRoot;onWorkspaceCreated?:Props["onWorkspaceCreated"];onCompare:()=>void}){
  const [pending,setPending]=useState(false);
  const [confirm,setConfirm]=useState(false);
  const [message,setMessage]=useState("");
  async function isolate(){
    if(pending||!confirm)return;
    setConfirm(false);
    setPending(true);setMessage("");
    try{
      const path=await invoke<string>("isolate_worktree",{id,workspacePath:root.path});
      setMessage("Worktree created at "+path);
      onWorkspaceCreated?.(path);
    }catch(error){setMessage(String(error))}
    finally{setPending(false)}
  }
  return <details className="sc-isolation">
    <summary><GitFork size={14}/>Independent worktree</summary>
    <p>Give a second author a clean copy of HEAD. Keep edits in separate discussions and compare before merging.</p>
    {confirm?<div role="group" aria-label="Confirm isolated checkout">
      <p>Create a new sibling folder for {root.path}? Local edits will stay in the original. The new discussion will use a detached HEAD.</p>
      <button className="sc-solid" onClick={isolate}>Create worktree</button>
      <button className="sc-solid" onClick={()=>setConfirm(false)}>Cancel</button>
    </div>:<button className="sc-solid" onClick={()=>setConfirm(true)} disabled={pending}>{pending?"Creating...":"Create isolated worktree"}</button>}
    {/-trayvora-[a-f0-9]{10}$/i.test(root.label)&&<button className="sc-solid" onClick={onCompare} disabled={pending}>Compare with original</button>}
    {message&&<p role="status">{message}</p>}
  </details>
}

export function SessionChanges(props:Props){
  const {active,visible,children,roots,revision,onWorkspace,onCollapse,onAsk,onWorkspaceCreated}=props;
  const [tab,setTab]=useState<"changes"|"files">("changes");
  const [mode,setMode]=useState<Mode>("split");
  const [target,setTarget]=useState<Target & {id?:string; open?:boolean}>({});
  const [refresh,setRefresh]=useState(0);
  const id=active?.id;
  const root=roots.find(folder=>folder.source==="workspace")??roots.find(folder=>folder.source!=="additional");
  const inherited=root?.source==="workspace"&&!active?.workspace;
  const queue=active?.queue??[];
  const tasks=queue.filter(entry=>entry.status!=="not-sent"&&(entry.status!=="queued"||active?.messages.some(m=>m.deliveryId===entry.id))).slice().reverse();
  const latest=tasks.find(item=>item.status==="running")?.id??tasks[0]?.id??active?.messages.slice().reverse().find(item=>item.deliveryId)?.deliveryId??undefined;
  const selected=target.id===id&&(!target.deliveryId||target.deliveryId===WORKTREE||tasks.some(t=>t.id===target.deliveryId)||active?.messages.some(m=>m.deliveryId===target.deliveryId))?target:{};
  const deliveryId=selected.deliveryId??latest;
  const comparing=deliveryId===WORKTREE;
  const working=tasks.some(item=>item.id===deliveryId&&item.status==="running");
  const request=useRunEvidence(visible?id:undefined,deliveryId,JSON.stringify([revision,active?.revision,root?.id,refresh,working]));
  const files=request?.files??[];
  const requestedPath=selected.path?.replaceAll("\\","/");
  const full=files.find(f=>f.path===requestedPath);
  const short=requestedPath?files.filter(f=>f.path.endsWith("/"+requestedPath)||requestedPath.endsWith("/"+f.path)):[];
  const file=full??(short.length===1?short[0]:undefined)??(!selected.open||!requestedPath?files[0]:undefined);
  const review=!!selected.open&&!!file&&visible;
  const patch=usePatch(id,deliveryId,file,false);
  const source=usePatch(id,deliveryId,review&&mode==="source"&&!file?.deleted?file:undefined,true);
  const added=files.reduce((n,f)=>n+f.added,0), removed=files.reduce((n,f)=>n+f.removed,0);
  const caption=comparing?"Worktrees":request?.baseline?"Session changes":"Working tree";
  function open(target:Target={}){
    setTab("changes");
    setMode("split");
    setTarget({...target,id,open:true});
  }
  useEffect(()=>{
    const handle=(event:Event)=>open((event as CustomEvent<Target>).detail||{});
    window.addEventListener("trayvora:review",handle);
    return ()=>window.removeEventListener("trayvora:review",handle);
  },[id]);
  useEffect(()=>{
    if(!working||!visible)return;
    const timer=setInterval(()=>setRefresh(n=>n+1),6000);
    return ()=>clearInterval(timer)
  },[visible,working,deliveryId]);
  useEffect(()=>{
    if(!visible)setTarget(t=>({...t,open:false}));
  },[visible]);
  function choose(path?:string,line?:number,open=false){setTarget({path,line,open,id,deliveryId:selected.deliveryId})}
  const mini=file&&<MiniDiff file={file} {...patch} onOpen={()=>open({deliveryId,path:file.path})}/>;
  return <div className="sc">
    <div className="sc-header">
      <button aria-pressed={tab==="changes"} onClick={()=>setTab("changes")}><FileDiff size={15}/>Changes <small>{files.length}</small></button>
      <button aria-pressed={tab==="files"} onClick={()=>setTab("files")}><Folder size={15}/>Files</button>
      <div/>
      <button aria-label="Session workspace" title="Session workspace" onClick={onWorkspace}><FolderGit2 size={15}/></button>
      <button aria-label="Collapse files panel" title="Collapse files panel" onClick={onCollapse}><PanelRightClose size={15}/></button>
    </div>
    {tab==="changes"&&<div className="sc-scroll">
      {!deliveryId?<FirstDelivery {...props} root={root} inherited={inherited}/>:<>
        <div className="sc-line"><strong title="Edits observed during this task. Other applications may also have changed these files.">{caption}</strong><Stats added={added} removed={removed}/></div>
        <div className="sc-line sc-branch">
          <span><GitBranch size={14}/>{request?.branch||root?.label||"Workspace"}</span>
          <span>{files.length} file{files.length===1?"":"s"}</span>
          <button title="Refresh changes" aria-label="Refresh changes" onClick={()=>setRefresh(n=>n+1)}><RefreshCw size={13}/></button>
        </div>
        {comparing?<button className="sc-solid" onClick={()=>setTarget({})}>Back to session changes</button>:tasks.length>1&&<select className="sc-tasks" value={selected.deliveryId??""} aria-label="Review a task" onChange={event=>setTarget({id,deliveryId:event.target.value||undefined})}>
          <option value="">Latest task</option>
          {tasks.map(item=><option key={item.id} value={item.id}>{item.text.slice(0,84)}</option>)}
        </select>}
        <div className="sc-meter" aria-hidden="true">{!!(added+removed)&&<><i style={{flex:added}}/><b style={{flex:removed}}/></>}</div>
        {request?.warnings.map((message,i)=><p role="status" key={i} className="sc-warning">{message}</p>)}
        {!request&&<p>Reading workspace…</p>}
        {request&&!files.length&&!request.warnings.length&&<p>No text changes in this task.</p>}
        {selected.open&&requestedPath&&request&&!file&&<p className="sc-warning">No matching patch for {requestedPath}. Open Files to browse the workspace.</p>}
        <div className="sc-file-list">
          {files.map(item=><button key={item.path} aria-pressed={item===file} title={item.path} onClick={()=>choose(item.path)} onDoubleClick={()=>open({deliveryId,path:item.path})}>
            <FileBadge path={item.path}/><span>{files.some(f=>f!==item&&leaf(f.path)===leaf(item.path))?item.path:leaf(item.path)}</span>
            {item.deleted&&<small>Deleted</small>}
            {item.mixed&&<small title="Local changes predate this task, or work overlapped">Mixed</small>}
            {item.stale&&<small title="The file changed after capture">Stale</small>}
            <Stats added={item.added} removed={item.removed}/>
          </button>)}
        </div>
        {mini}
        {file&&<button className="sc-solid" onClick={()=>open({deliveryId,path:file.path})}><GitCompareArrows size={15}/>Review changes <ArrowUpRight size={14}/></button>}
        {comparing&&file&&id&&root&&<AcceptWorktreeFile key={JSON.stringify([id,file.path,file.stamp])} sessionId={id} root={root} file={file} refresh={()=>setRefresh(n=>n+1)}/>}
        {files.length>0&&request?.baseline&&<p className="sc-note">Compared with task start. Other edits during the task may be included.</p>}
        {!comparing&&request&&<Checks checks={request.checks}/>}
      </>}
    </div>}
    <div className="sc-explorer" hidden={tab!=="files"}>
      <ChangeContext.Provider value={{root:root?.id,inherited,selected:file?.path,files,onSelect:path=>choose(path)}}>
      {children}
      </ChangeContext.Provider>
      {tab==="files"&&mini&&<section><h3>Preview</h3>{mini}</section>}
      {id&&root?.source==="workspace"&&<Isolation key={id+root.id} id={id} root={root} onWorkspaceCreated={onWorkspaceCreated} onCompare={()=>{setTab("changes");setTarget({id,deliveryId:WORKTREE});setRefresh(n=>n+1)}}/>}
    </div>
    <button className="sc-footer" onClick={onWorkspace} title={root?.path??"Choose a workspace"}>
      <FolderGit2 size={14}/><span>{root?.label??"Choose workspace"}</span><b>{inherited?"Inherited":root?.source==="workspace"?"Session":root?"Linked":"Set"}</b><ChevronDown size={12}/>
    </button>
    {review&&file&&request&&id&&deliveryId&&<Review sessionId={id} deliveryId={deliveryId} files={files} file={file} mode={file.deleted&&mode==="source"?"split":mode} setMode={setMode}
      findings={request.findings} line={selected.line} caption={caption} onClose={()=>choose(file.path)}
      select={(path,line)=>choose(path,line,true)} onAsk={onAsk} {...(mode==="source"&&!file.deleted?source:patch)}/>}
  </div>
}
