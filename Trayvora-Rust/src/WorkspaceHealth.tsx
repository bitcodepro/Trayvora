import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Activity, AlertTriangle, Database, RefreshCw } from "lucide-react";
import { WorkDialog } from "./WorkflowPlan";
import { agentName } from "./AgentIcon";
import "./WorkspaceHealth.css";

export type Usage = {
  input: number; output: number; cached: number; costUsd?: number | null; lastCallOnly?: boolean;
};
type Summary = Usage & {agent: string; replies: number; measured: number; priced: number; partial: boolean};
type Space = {history:number; attachments:number; recordings:number; cache:number; pending:boolean; incomplete:boolean};
const tokens = new Intl.NumberFormat("en-US");
const dollars = new Intl.NumberFormat("en-US",{style:"currency",currency:"USD", maximumFractionDigits:8});
function size(bytes:number) {
  const unit = bytes < 1024 ? 0 : Math.min(4,Math.floor(Math.log2(bytes)/10));
  return (bytes / 1024**unit).toLocaleString("en",{maximumFractionDigits:1})+" "+["B","KiB","MiB","GiB","TiB"][unit];
}

export function UsageLine({usage:u}:{usage:Usage}) {
  return <small className="usage-line" title={"Input includes "+tokens.format(u.cached)+" cached tokens. Provider-reported figures, not a bill."}>
    {u.lastCallOnly && "Last call · "}{tokens.format(u.input)} in · {tokens.format(u.output)} out
    {u.costUsd != null && " · "+dollars.format(u.costUsd)}
  </small>;
}
export function UsageDialog({id, close}:{id:string;close:()=>void}) {
  const [rows,setRows]=useState<Summary[]>();
  const [error,setError]=useState("");
  useEffect(()=>{
    let live=true;
    invoke<Summary[]>("discussion_usage",{id}).then(r=>{if(live)setRows(r)})
      .catch(e=>{if(live)setError(String(e))});
    return ()=>{live=false};
  },[id]);
  return <WorkDialog title="Discussion usage" close={close}>
    {error && <p role="alert">{error}</p>}
    {!rows&&!error&&<p>Reading usage…</p>}
    {rows?.length===0 && <p>No replies in this discussion yet.</p>}
    {rows?.map(r=><div key={r.agent} className="health-card">
      <b><Activity size={15}/>{agentName(r.agent)}</b>
      <dl>
        <dt>Replies with usage</dt><dd>{r.measured} / {r.replies}</dd>
        {r.measured>0 && <>
          <dt>Input tokens</dt><dd>{tokens.format(r.input)}</dd>
          <dt>Cached input</dt><dd>{tokens.format(r.cached)}</dd>
          <dt>Output tokens</dt><dd>{tokens.format(r.output)}</dd>
        </>}
        <dt>Reported cost</dt><dd>{r.priced ? dollars.format(r.costUsd??0)+" ("+r.priced+"/"+r.replies+")" : "Unavailable"}</dd>
      </dl>
      {r.partial&&<small>Includes last-call counts for App Server replies. Multi-step totals may be higher.</small>}
    </div>)}
    <p>Only figures supplied by each agent are included. Subscription charges may differ.</p>
  </WorkDialog>;
}

export function StorageSettings() {
  const [space,setSpace]=useState<Space>();
  const [busy,setBusy]=useState(false);
  const [error,setError]=useState("");
  const [warnings,setWarnings]=useState<string[]>([]);
  async function refresh(toggle=false) {
    setBusy(true);setError("");
    try {
      if(toggle && space) await invoke("clear_cache",{enable:!space.pending});
      const [stats,issues]=await Promise.all([invoke<Space>("space_report"),invoke<string[]>("history_warnings")]);
      setSpace(stats);setWarnings(issues);
    }catch(e){setError(String(e))}finally{setBusy(false)}
  }
  useEffect(()=>{void refresh()},[]);
  return <section className="storage-settings">
    <div className="health-card"><b><Database size={16}/>Local data</b>
      {space&&<dl>
        <dt>Chats and backups</dt><dd>{size(space.history)}</dd>
        <dt>Attachment copies</dt><dd>{size(space.attachments)}</dd>
        <dt>Audio workspace</dt><dd>{size(space.recordings)}</dd>
        <dt>Rendering cache</dt><dd>{size(space.cache)}</dd>
      </dl>}
      {space?.incomplete&&<small>Some locations could not be measured.</small>}
      <button disabled={busy} onClick={()=>void refresh()}><RefreshCw size={14}/>{busy?"Checking…":"Refresh"}</button>
    </div>
    <h3>Rendering cache</h3>
    <p>Clear temporary WebView2 files before the next launch. Your discussions, attachments, settings and workspaces stay intact.</p>
    <button disabled={busy||!space} onClick={()=>void refresh(true)}>{space?.pending?"Cancel scheduled cleanup":"Clear cache on next launch"}</button>
    {space?.pending&&<p role="status">Scheduled. Quit Trayvora from the tray, then start it again.</p>}
    {warnings.length>0&&<div className="health-card"><b><AlertTriangle size={16}/>History recovery</b>
      {warnings.map((w,i)=><p key={i}>{w}</p>)}</div>}
    {error&&<p role="alert">{error}</p>}
  </section>;
}
