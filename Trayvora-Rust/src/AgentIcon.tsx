import claude from "./assets/claude.svg";
import codex from "./assets/codex.svg";

export function agentName(agent: string) {
  return agent === "claude" ? "Claude" : agent === "both" ? "Both agents" : "Codex";
}

/** The containing control supplies the accessible name. */
export function AgentIcon({ agent, size = 18 }: { agent: string; size?: number }) {
  if (agent === "both") return (
    <span className="paired-agents" aria-hidden="true">
      <AgentIcon agent="codex" size={size - 3}/>
      <AgentIcon agent="claude" size={size - 3}/>
    </span>
  );
  return <img className="agent-icon" src={agent === "claude" ? claude : codex}
    alt="" width={size} height={size} draggable={false} aria-hidden="true"/>;
}
