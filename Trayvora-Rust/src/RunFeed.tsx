import { Fragment, useEffect, useLayoutEffect, useRef, useMemo, useState, useSyncExternalStore, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import {
  CheckCheck, ChevronDown, ChevronRight, CircleAlert, CircleCheck, CircleX, FileCode,
  GitPullRequest, LoaderCircle, MessagesSquare, Pause, Play, SlidersHorizontal,
  Square, TriangleAlert,
} from "lucide-react";
import { AgentIcon, agentName } from "./AgentIcon";
import { CompareReplies } from "./DiscussionActions";
import { useRunEvidence } from "./SessionChanges";
import "./run-feed.css";

type Message = {
  id: string; role: string; agent: string; status: string; content: string;
  createdAt?: number; deliveryId?: string | null; activity?: string[];
  error?: string | null; decision?: unknown;
};
type Entry = {
  id: string; recipient: string; text: string; status: string;
  delivery?: {next: string; verifyEntryId?: string | null} | null; attachmentIds?: string[];
  pendingHandoff?: {approved?:boolean} | null; error?: string | null; elapsedMs?: number | null; resumeStartedAt?: number | null;
};
type Session<M extends Message = Message> = {
  id: string; revision?: number; messages: M[]; queue?: Entry[]; queuePaused?: boolean;
};
type TurnKind = "initial" | "review" | "reconsider" | "final" | "verify";
type Route = { steps: string[]; kinds?: TurnKind[] };
type Evidence = NonNullable<ReturnType<typeof useRunEvidence>>;
type Review = (target: { deliveryId: string; path?: string; line?: number }) => void;
type Fixes = (agent: string, text: string) => void;
const phase = {
  initial: ["Implement", "Implementation"], review: ["Review", "Review"],
  reconsider: ["Revise", "Revision"], final: ["Summarize", "Summary"],
  verify: ["Verify", "Verification"],
} as const;

// The Rust planner records the phase in history, even after completed queue entries expire.
function roleOf(message: Message): TurnKind {
  switch (message.activity?.[0]) {
    case "Agent review": return "review";
    case "Discussion round": return "reconsider";
    case "Discussion summary": return "final";
    case "Verify latest patch": return "verify";
    default: return "initial";
  }
}

function useFocusedRun<M extends Message>(session: Session<M>) {
  return useMemo(() => {
    const eligible = session.queue ?? [];
    const live = eligible.filter(item => item.status === "running");
    const entry = live.at(-1) ?? eligible.find(item => item.pendingHandoff && !item.pendingHandoff.approved) ??
      eligible.filter(item => item.status !== "queued").at(-1) ?? eligible[0];
    const turns = entry ? session.messages.filter(m => m.deliveryId === entry.id && m.role === "assistant") : [];
    const final = turns.at(-1);
    // A partial reply or unanswered correction must never look like a completed result.
    const hasSummary = !!(entry && entry.status === "complete" && !entry.error && final &&
      ["final", "verify"].includes(roleOf(final)) && turns.length > 1 &&
      turns.every(m => !m.error && !m.decision && m.status === "complete" && m.content.trim()) &&
      !session.messages.some(m => m.deliveryId === entry.id && m.role === "user" &&
        ["unanswered", "unconfirmed", "failed", "not-sent", "cancelled"].includes(m.status)));
    const source = entry?.delivery?.verifyEntryId;
    const lead = source ? session.messages.find(m => m.deliveryId === source && m.role === "assistant")?.agent : entry?.recipient;
    return { entry, turns, concurrent: live.length > 1, hasSummary, lead };
  }, [session.messages, session.queue]);
}

function usePlannedSteps(entry?: Entry) {
  const [answer, setAnswer] = useState<{ key: string; route: Route }>();
  const key = entry?.id;
  // An entry's route is fixed by Rust at enqueue time. Do not re-infer it on every streamed token.
  useEffect(() => {
    if (!entry || !key || !entry.delivery) return;
    let stale = false;
    void invoke<Route>("preview_route", {
      agent: entry.recipient, delivery: { ...entry.delivery, explicit: true }, text: "",
    }).then(route => {
      if (!stale) setAnswer({key, route});
    }).catch(() => { if (!stale) setAnswer(undefined); });
    return () => { stale = true; };
  }, [key]);
  return answer && key === answer.key ? answer.route : undefined;
}

function duration(ms?: number | null) {
  if (ms == null || !Number.isFinite(ms) || ms < 0) return "";
  const value = Math.floor(ms / 1000);
  return value < 60 ? value + "s" : Math.floor(value / 60) + "m " + String(value % 60).padStart(2, "0") + "s";
}
function Elapsed({ entry, start }: {entry: Entry; start?: number}) {
  const live = entry.status === "running" && !!start;
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    if (!live) return;
    setNow(Date.now());
    const id = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(id);
  }, [live, start]);
  const elapsed = duration(live ? Math.max(0, now - start! * 1000) + (entry.elapsedMs || 0) : entry.elapsedMs);
  return elapsed ? <span className="run-elapsed"> · {elapsed}</span> : null;
}

export function revealMessage(id: string) {
  const target = document.getElementById("message-" + id);
  if (!target) {
    window.dispatchEvent(new CustomEvent("reveal-older-message",{detail:id}));
    return;
  }
  const discussion = target.closest("details");
  if (discussion) discussion.open = true;
  target?.scrollIntoView({ block: "center" });
}

export function RunProgress({session, onPlan, onPause, onStop}: {
  session: Session; onPlan: () => void; onPause: () => void; onStop: () => void;
}) {
  const { entry, turns, concurrent, hasSummary } = useFocusedRun(session);
  const route = usePlannedSteps(entry);
  if (!entry) return null;
  const independent = entry.recipient === "both";
  const running = entry.status === "running";
  const paused = session.queuePaused;
  const planned = route?.steps ?? (turns.length ? turns.map(turn => turn.agent) : [entry.recipient]);
  const completed = entry.status === "complete";
  const current = turns.at(-1);
  if (completed && planned.length === 1 && !paused) return null;
  const count = independent ? turns.filter(turn => turn.status === "complete").length : turns.length;
  const indexes = planned.map((_,index) => index);
  const currentIndex = Math.max(0, Math.min(planned.length - 1, turns.length - 1));
  const first = Math.max(0, Math.min(currentIndex - 1, planned.length - 3));
  const visible = planned.length <= 3 ? indexes : indexes.slice(first, first + 3);
  const pauseLabel = paused ? "Resume queue" : "Pause queue after current task";
  return <section className="run-progress" aria-label="Task progress">
    <div className="run-track">
      {visible.map((index, i) => {
        const agent = planned[index];
        const turn = independent ? turns.find(t => t.agent === agent) : turns[index];
        const kind = route?.kinds?.[index] ?? (turn ? roleOf(turn) : "initial");
        const label = independent || planned.length === 1 ? agentName(agent) : phase[kind]?.[0] || agentName(agent);
        const working = running && (turn ? turn.status === "running" : !turns.length && i === 0);
        const title = agentName(agent) + " · " + label + (turn ? " · " + turn.status : " · Planned");
        return <Fragment key={index}>
          {i > 0 && <span className={independent ? "run-parallel" : "run-bridge"} aria-hidden="true">{independent ? "+" : ""}</span>}
          <button type="button" className={"run-stage" + (working ? " is-live" : "")} title={title}
            aria-label={title} aria-current={working ? "step" : undefined}
            onClick={() => turn ? revealMessage(turn.id) : onPlan()}>
            <AgentIcon agent={agent} size={17}/><span>{label}</span>
            {working ? <LoaderCircle size={14} className="work-log-spinner"/> :
              turn?.status === "complete" ? <CircleCheck size={14} className="run-ok"/> :
                turn && turn.status !== "running" ? <CircleAlert size={14} className="run-warn"/> : null}
          </button>
        </Fragment>;
      })}
      <div className="run-position">
        {entry.pendingHandoff && !entry.pendingHandoff.approved ? "Handoff" : entry.status === "queued" ? "Queued" :
          !running && !completed ? entry.status.replaceAll("-", " ") :
          count + " of " + planned.length}
        <Elapsed entry={entry} start={entry.resumeStartedAt || turns[0]?.createdAt}/>
      </div>
      {hasSummary && current && <button type="button" className="run-summary-link" onClick={() => revealMessage(current.id)}>
        <CheckCheck size={15}/><span>Summary</span>
      </button>}
      {(running || paused || entry.status === "queued") &&
        <button type="button" className={"run-control" + (paused ? " paused" : "")}
          aria-label={pauseLabel} title={pauseLabel} onClick={onPause}>
          {paused ? <Play size={14}/> : <Pause size={14}/>}
        </button>}
      {running && <button type="button" aria-label="Stop session" className="run-control stop"
        title={concurrent ? "Stop all running tasks in this session" : "Stop session"} onClick={onStop}>
        <Square size={11} fill="currentColor"/>
      </button>}
      <button type="button" aria-label="Run plan" title="Run plan" className="run-control" onClick={onPlan}>
        <SlidersHorizontal size={15}/>
      </button>
    </div>
  </section>;
}

type Finding = Evidence["findings"][number];
function Findings({ sessionId, items, deliveryId, lead, onReview, onFixes }: {
  sessionId: string; items: Finding[]; deliveryId: string; lead?: string; onReview: Review; onFixes: Fixes;
}) {
  const [selected, setSelected] = useState<string[]>([]);
  const [marking,setMarking] = useState(false);
  const [problem,setProblem] = useState("");
  async function mark(item:Finding, state:string) {
    if(marking || !item.editable) return;
    setMarking(true);
    setProblem("");
    try {
      await invoke("mark_finding", {id: sessionId,deliveryId,reference:item.reference,revision:item.revision,state});
    } catch(error) {
      setProblem(String(error));
    } finally {
      setMarking(false);
      window.dispatchEvent(new Event("refresh-evidence"));
    }
  }
  function keyOf(item: Finding) {
    return JSON.stringify([item.messageId, item.path, item.line, item.text]);
  }
  const rows = Array.from(new Map(items.map(item => [keyOf(item), item])).entries());
  const chosen = rows.filter(([key]) => selected.includes(key)).map(([, item]) => item);
  const canRequest = lead === "codex" || lead === "claude";
  return <div className={"run-findings" + (canRequest ? "" : " run-references")} aria-label="File references">
    {rows.map(([key, item]) => <div key={key} className="run-finding">
      {canRequest ? <TriangleAlert size={17}/> : <FileCode size={17}/>}
      <button type="button" className="run-finding-link" title={item.path + ":" + item.line}
        onClick={() => onReview({deliveryId, path: item.path, line: item.line})}>
        <span>
          <strong>{item.path.split(/[\\/]/).pop()}:{item.line}</strong>
          <span>{item.text}</span>
        </span>
        <ChevronRight size={15}/>
      </button>
      {canRequest && <select className="finding-state" aria-label={"Review status for "+item.path+":"+item.line}
        disabled={!item.editable||marking} value={item.state}
        title={item.editable?"Your assessment of this exact file revision":"An unchanged, completed task snapshot is required"}
        onChange={e=>void mark(item,e.target.value)}>
        <option value="open">Open</option><option value="updated">Updated</option>
        <option value="verified">Verified</option><option value="disputed">Disputed</option>
        {item.state==="stale"&&<option disabled value="stale">Stale</option>}
      </select>}
      {canRequest && <input type="checkbox" checked={selected.includes(key)}
        aria-label={"Select " + item.path + ":" + item.line}
        onChange={event => setSelected(event.target.checked ? [...selected, key] : selected.filter(other => other !== key))}/>}
    </div>)}
    {problem && <small role="alert">{problem}</small>}
    {canRequest && chosen.length > 0 && <button type="button" className="run-button"
      onClick={() => onFixes(lead, chosen.map(item => item.path + ":" + item.line + " — " + item.text).join("\n\n"))}>
      <AgentIcon agent={lead} size={15}/> Request fixes ({chosen.length})
    </button>}
  </div>;
}

function RunResult({evidence, deliveryId, onReview, onVerify, onPin, verified}: {
  evidence?: Evidence; deliveryId: string; onReview: Review;
  onVerify: () => void; onPin: () => void; verified: boolean;
}) {
  const [showChecks, setShowChecks] = useState(false);
  const files = evidence?.files ?? [];
  const changed = files.some(file => file.stale || file.mixed);
  const canVerify = evidence?.baseline && files.length > 0 && !changed;
  const checks = evidence?.checks ?? [];
  const passed = checks.filter(check => check.status === "completed").length;
  const failed = checks.filter(check => check.status === "failed").length;
  const remaining = checks.length - passed - failed;
  const warnings = evidence?.warnings ?? [];
  return <footer className="run-result-actions">
    <div className="run-outcome">
      <span className={"run-chip " + (verified && !changed ? "" : "attention")}>
        <GitPullRequest size={13}/>
        {changed ? "Workspace has changed" : verified ? "Verification reply received" : "Summary after review"}
      </span>
      {passed > 0 && <span className="run-chip"><CircleCheck size={13}/>
        {passed} {passed === 1 ? "check" : "checks"} passed</span>}
      {failed > 0 && <span className="run-chip failed"><CircleX size={13}/>{failed} failed</span>}
      {remaining > 0 && <span className="run-chip attention">{remaining} pending or unknown</span>}
      {!evidence && <span className="run-no-checks">Loading evidence…</span>}
      {evidence && !checks.length && <span className="run-no-checks">No checks recorded</span>}
    </div>
    {(!verified || changed) && <div className="run-caveat">
      <strong>Still unverified</strong> · {changed ? "Files changed outside the captured patch. Review the current changes first." :
        "The reviewer has not checked the final response."}
    </div>}
    <div className="run-actions">
      <button type="button" className="run-button primary" onClick={() => onReview({deliveryId})}>
        {files.length ? "Review " + files.length + (files.length === 1 ? " file" : " files") : "Review changes"}
      </button>
      <button type="button" className="run-button" aria-expanded={showChecks} onClick={() => setShowChecks(!showChecks)}>
        {showChecks ? "Hide evidence" : "View evidence"}
      </button>
      <button type="button" className="run-button" onClick={onPin}>Pin to brief</button>
      {!verified && canVerify && <button type="button" className="run-button" onClick={onVerify}>Verify latest patch</button>}
    </div>
    {showChecks && <div className="run-evidence">
      {!evidence ? <p>No recorded evidence available for this task.</p> : <>
        <strong>{evidence.baseline ? "Task changes" : "Workspace changes · no task snapshot"}</strong>
        {files.map(file => <button type="button" key={file.path}
          onClick={() => onReview({deliveryId, path: file.path})}>
          <span>{file.path}</span><span className="run-ok">+{file.added}</span><span className="run-bad">−{file.removed}</span>
          {(file.stale || file.mixed) && <span className="run-warn">{file.stale ? "Changed" : "Mixed"}</span>}
        </button>)}
        {!files.length && <p>No file changes recorded.</p>}
        {checks.map((check, index) => <details key={index}>
          <summary>{check.label} · {check.status}</summary>
          <pre>{[check.command, check.output].filter(Boolean).join("\n") || "No command output recorded."}</pre>
        </details>)}
        {warnings.map((warning,index) => <p className="run-warn" key={index}>{warning}</p>)}
      </>}
    </div>}
  </footer>;
}

type Meta = {
  pin: () => void;
  phase?: string; time?: string; result?: ReactNode;
  findings?: ReactNode; comparison?: string;
};
type FeedProps<M extends Message> = {
  session: Session<M>; onReview: Review; onVerify: (id: string) => void;
  onPin: (id: string) => void; onFixes: Fixes;
  children: (message: M, meta: Meta) => ReactNode;
};
const clock = new Intl.DateTimeFormat(undefined, {hour: "2-digit", minute: "2-digit", hourCycle: "h23"});

function subscribeToSelection(onChange: () => void) {
  document.addEventListener("selectionchange", onChange);
  return () => document.removeEventListener("selectionchange", onChange);
}

// Keep the original nodes mounted until the user finishes copying a streamed reply.
// A later selection in an already folded thread must not unfold it again.
function isReadingTurn(turns: Message[]) {
  const selection = window.getSelection();
  if (!selection || selection.isCollapsed) return false;
  return [selection.anchorNode, selection.focusNode].some(node => {
    const article = node?.parentElement?.closest("article.message");
    return !!article && !article.closest(".run-result,.run-discussion") &&
      turns.some(turn => article.id === "message-" + turn.id);
  });
}

export function RunFeed<M extends Message>({session, onReview, onVerify, onPin, onFixes, children}: FeedProps<M>) {
  const {entry, turns, hasSummary, lead} = useFocusedRun(session);
  const evidence = useRunEvidence(entry ? session.id : undefined, entry?.id, session.revision);
  const final = turns.at(-1);
  // Never move a clarification, a decision or a concurrent run into a collapsed thread.
  const end = final ? session.messages.indexOf(final) : -1;
  const reading = useSyncExternalStore(subscribeToSelection, () => isReadingTurn(turns));
  const ready = hasSummary && !reading;
  const fold = ready && turns.every((m,index) => session.messages[end - turns.length + 1 + index] === m);
  const hasFailures = evidence?.checks.some(check => check.status === "failed");
  const collaborative = useMemo(() => {
    const groups = new Set<string>();
    for (const m of session.messages) {
      if (m.role === "assistant" && m.deliveryId && roleOf(m) !== "initial") groups.add(m.deliveryId);
    }
    if (entry?.delivery && entry.delivery.next !== "reply") groups.add(entry.id);
    return groups;
  }, [session.messages, entry]);

  function render(m: M, asResult = false) {
    const joint = !!m.deliveryId && collaborative.has(m.deliveryId);
    const kind = roleOf(m);
    const date = m.createdAt && new Date(m.createdAt * 1000);
    const findings = entry && m.deliveryId === entry.id && m.role === "assistant"
      ? evidence?.findings?.filter(item => item.messageId === m.id) : undefined;
    const comparison = !joint ? "Compare replies" : kind === "review" ? "Compare the proposal and the review" :
      kind === "verify" ? "Compare the summary and verification" : "Compare the review and response";
    return <Fragment key={m.id}>{children(m, {
      pin: () => onPin(m.id),
      phase: joint && m.role === "assistant" ? phase[kind][1] : undefined,
      time: date && !Number.isNaN(date.getTime()) ? clock.format(date) : undefined,
      findings: findings?.length && entry ? <Findings sessionId={session.id} items={findings} deliveryId={entry.id}
        lead={kind === "review" || kind === "verify" ? lead : undefined} onReview={onReview} onFixes={onFixes}/> : null,
      comparison: asResult || (fold && turns[1] === m) ? undefined : comparison,
      result: asResult && entry ? <RunResult key={entry.id} evidence={evidence}
        deliveryId={entry.id} onReview={onReview} verified={kind === "verify"}
        onVerify={() => onVerify(m.id)} onPin={() => onPin(m.id)}/> : undefined,
    })}</Fragment>;
  }
  // Keep older turns in the session for search, navigation and decisions, but
  // only mount the tail until the reader requests another page.
  const messages=session.messages;
  const page=100;
  const [first,setFirst]=useState(()=>Math.max(0,messages.length-page));
  const [through,setThrough]=useState<number|null>(null);
  const jump=useRef<string|null>(null);
  const prepend=useRef<{node:Element;top:number}|null>(null);
  const start=Math.min(first,Math.max(0,messages.length-page));
  const stop=through===null?messages.length:Math.min(through,messages.length);
  useEffect(()=>{
    const navigate=(event:Event)=>{
      const id=(event as CustomEvent<string>).detail;
      const at=messages.findIndex(m=>m.id===id);
      if(at<0)return;
      jump.current=id;
      setFirst(Math.max(0,at-page/2));
      setThrough(at+page/2<messages.length?at+page/2:null);
    };
    window.addEventListener("reveal-older-message",navigate);
    return ()=>window.removeEventListener("reveal-older-message",navigate);
  },[messages]);
  useLayoutEffect(()=>{
    const id=jump.current;
    jump.current=null;
    if(id && document.getElementById("message-"+id))revealMessage(id);
    const before=prepend.current;
    prepend.current=null;
    if(before?.node.isConnected){
      const box=before.node.closest(".conversation");
      if(box)box.scrollTop+=before.node.getBoundingClientRect().top-before.top;
    }
  },[start,stop]);
  function older(){
    const node=document.getElementById("message-"+messages[start].id);
    if(node)prepend.current={node,top:node.getBoundingClientRect().top};
    setFirst(Math.max(0,start-page));
  }
  return <div className="run-feed">
    {start>0&&<button type="button" className="run-button history-more" onClick={older}>Load earlier messages · {start} older</button>}
    {messages.slice(start,stop).map((m, offset) => {
      const index=start+offset;
      if (!ready || !entry || !final || (!fold && m !== final) || index > end || index < end - turns.length + 1) return render(m);
      if (m !== final) return null;
      const elapsed = duration(entry.elapsedMs);
      return <Fragment key={entry.id}>
        <section className={"run-result" + (hasFailures ? " has-failures" : "")} aria-label="Task summary">
          <div className="run-result-heading">
            {hasFailures ? <><TriangleAlert size={17}/>Checks failed</> : <><CircleCheck size={17}/>Ready for review</>}
            <span>{turns.length} turns{elapsed && " · " + elapsed}</span>
          </div>
          {render(final, true)}
        </section>
        {fold && <details className="run-discussion">
          <summary><ChevronDown size={14}/> Discussion · {turns.length} turns <MessagesSquare size={15}/></summary>
          <div>{turns.slice(0,-1).map(turn => render(turn))}</div>
        </details>}
        {fold && turns[0].agent !== turns[1].agent &&
          <CompareReplies first={turns[0]} second={turns[1]} label="Compare the proposal and the review"/>}
      </Fragment>;
    })}
    {stop<messages.length&&<div className="history-more">
      <button type="button" className="run-button" onClick={()=>setThrough(stop+page<messages.length?stop+page:null)}>Load newer messages</button>
      <button type="button" className="run-button" onClick={()=>{
        setFirst(Math.max(0,messages.length-page));setThrough(null);
        jump.current=messages[messages.length-1].id;
      }}>Jump to latest</button>
    </div>}
  </div>;
}
