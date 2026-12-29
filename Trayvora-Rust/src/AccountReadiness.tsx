import {
  CircleCheck,
  CircleHelp,
  LogIn,
  RefreshCw,
  ShieldAlert,
  Unplug,
} from "lucide-react";
import "./account-readiness.css";
import { AgentIcon } from "./AgentIcon";

export type AccountAgent = "codex" | "claude";
export interface AccountStatus {
  state: "checking" | "signedIn" | "signInRequired" | "unavailable" | "unknown";
  summary: string;
}
export interface AccountRow {
  agent: AccountAgent;
  status: AccountStatus;
  routeId: string;
  profileLabel: string;
}
const labels: Record<AccountStatus["state"], string> = {
  checking: "Checking",
  signedIn: "Signed in",
  signInRequired: "Sign in required",
  unavailable: "Unavailable",
  unknown: "Status unknown",
};
const names: Record<AccountAgent, string> = {
  codex: "Codex",
  claude: "Claude",
};

export interface AgentReadinessProps {
  agent: AccountAgent;
  status: AccountStatus;
}
export function AgentReadiness({ agent, status }: AgentReadinessProps) {
  return (
    <span
      className={"agent-readiness agent-readiness-" + status.state}
      title={names[agent] + " · " + status.summary}
      role="status"
      aria-label={
        names[agent] + ": " + labels[status.state] + ". " + status.summary
      }
    >
      <span className="agent-readiness-dot" aria-hidden="true" />
      <span>
        <AgentIcon agent={agent} size={15}/>
        <span className="agent-readiness-state">{labels[status.state]}</span>
      </span>
    </span>
  );
}
export interface AccountReadinessProps {
  accounts: AccountRow[];
  onRefresh: (agent: AccountAgent) => void;
  onSignIn?: (agent: AccountAgent) => void;
  onCancel?: (agent: AccountAgent) => void;
  signingIn?: Partial<Record<AccountAgent, boolean>>;
  error?: string;
}
function StatusIcon({ state }: { state: AccountStatus["state"] }) {
  if (state === "signedIn") return <CircleCheck size={18} />;
  if (state === "signInRequired") return <ShieldAlert size={18} />;
  if (state === "unavailable") return <Unplug size={18} />;
  if (state === "checking")
    return <RefreshCw size={18} className="account-readiness-spinning" />;
  return <CircleHelp size={18} />;
}
/** Presentation only: the parent owns account checks and sign-in actions. */
export function AccountReadiness({
  accounts,
  onRefresh,
  onSignIn,
  onCancel,
  signingIn = {},
  error,
}: AccountReadinessProps) {
  return (
    <section
      className="account-readiness"
      aria-labelledby="account-readiness-heading"
    >
      <div className="account-readiness-heading">
        <h2 id="account-readiness-heading">Agent accounts</h2>
        <p>
          Check the account used by each agent before starting a conversation.
        </p>
      </div>
      <div className="account-readiness-list">
        {accounts.map(({ agent, status, profileLabel }) => (
          <article
            className={
              "account-readiness-card account-readiness-" + status.state
            }
            key={agent}
            aria-label={names[agent] + " account"}
          >
            <div className="account-readiness-card-main">
              <span className="account-readiness-icon" aria-hidden="true">
                <StatusIcon state={status.state} />
              </span>
              <div className="account-readiness-copy">
                <h3><AgentIcon agent={agent}/> {names[agent]}</h3>
                <div className="account-readiness-label" role="status">
                  {labels[status.state]}
                </div>
                <p>{status.summary}</p>
                <p className="account-readiness-route">{profileLabel}</p>
              </div>
            </div>
            <div className="account-readiness-actions">
              <button
                type="button"
                onClick={() => onRefresh(agent)}
                disabled={status.state === "checking" || signingIn[agent]}
                aria-label={"Refresh " + names[agent] + " account status"}
              >
                <RefreshCw size={15} />
                {status.state === "checking" ? "Checking…" : "Refresh"}
              </button>
              {onSignIn &&
                !signingIn[agent] &&
                status.state === "signInRequired" && (
                  <button
                    type="button"
                    className="account-readiness-signin"
                    onClick={() => onSignIn(agent)}
                    aria-label={"Sign in to " + names[agent]}
                  >
                    <LogIn size={15} />
                    Sign in
                  </button>
                )}
              {signingIn[agent] && (
                <>
                  <span role="status" className="account-readiness-waiting">
                    Waiting for sign in…
                  </span>
                  {onCancel && (
                    <button
                      type="button"
                      onClick={() => onCancel(agent)}
                      aria-label={"Cancel " + names[agent] + " sign in"}
                    >
                      Cancel sign in
                    </button>
                  )}
                </>
              )}
            </div>
          </article>
        ))}
      </div>
      {error && (
        <p role="alert" className="account-readiness-error">
          {error}
        </p>
      )}
      {accounts.length === 0 && (
        <p className="account-readiness-empty">
          No agent accounts are available.
        </p>
      )}
    </section>
  );
}
export default AccountReadiness;
