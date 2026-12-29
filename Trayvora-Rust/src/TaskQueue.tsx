import {WorkDialog} from "./WorkflowPlan";
import type {Session, QueueEntry} from "./discussionTypes";

export function TaskQueue({active,queue,queueAction,close,review,error}:{active:Session;queue:QueueEntry[];queueAction:(command:string,args:Record<string,unknown>)=>Promise<void>;close:()=>void;review:()=>void;error:string}){
  return (
      <WorkDialog title="Task queue" close={close}>
        <p>Queued messages keep the original workspace, agents, models and brief. A held task needs confirmation before it continues.</p>
        <div className="queue-controls">
        <button onClick={()=>void queueAction("set_queue_paused",{paused:!active.queuePaused})}>{active.queuePaused?"Resume queue":"Pause queue"}</button>
        {!queue.length&&<p>There are no pending messages.</p>}
        {queue.map(entry=>(
                              <div className="queue-entry" key={entry.id}>
                      <span>
                        {entry.recipient} · {entry.status}
                      </span>
                      <span title={entry.text}>
                        {entry.decisionRoute ? "Decision · " : ""}
                        {entry.text}
                      </span>
                      {entry.pendingHandoff?.approved?<span>Approved · waiting for queue</span>:entry.pendingHandoff?<button onClick={review}>Review handoff</button>:entry.status === "queued" && (
                        <>
                          {!entry.decisionRoute && (
                            <button
                              onClick={() => {
                                const text = prompt(
                                  "Edit queued message",
                                  entry.text,
                                );
                                if (text !== null)
                                  void queueAction("edit_queued", {
                                    entryId: entry.id,
                                    text,
                                  });
                              }}
                            >
                              Edit
                            </button>
                          )}
                          <button
                            onClick={() =>
                              void queueAction("remove_queued", {
                                entryId: entry.id,
                              })
                            }
                          >
                            Remove
                          </button>
                        </>
                      )}
                      {entry.status === "not-sent" && (
                        <button
                          onClick={() =>
                            void queueAction("retry_unsent", {
                              entryId: entry.id,
                            })
                          }
                        >
                          Retry unsent
                        </button>
                      )}
                      {entry.status === "unconfirmed" && (
                        <button
                          onClick={() => {
                            if (
                              confirm(
                                "Release this queue hold? This lets later messages continue and does not resend this message.",
                              )
                            )
                              void queueAction("resolve_unconfirmed", {
                                entryId: entry.id,
                              });
                          }}
                        >
                          Release queue hold
                        </button>
                      )}
                    </div>
                  ))}
        </div>
        {error&&<div role="alert">{error}</div>}
      </WorkDialog>
  );
}
