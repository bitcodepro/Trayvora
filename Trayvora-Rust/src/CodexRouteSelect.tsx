// Routing for a message to Trayvora's own Codex (C# VoiceOverlay "Routing"). The Rust side
// decides the route in request_routing.rs; an explicit MCP request in the text always wins.
export type CodexRoute = "auto" | "local-git" | "app-mcp" | "codex";

export default function CodexRouteSelect({
  value,
  onChange,
}: {
  value: CodexRoute;
  onChange: (route: CodexRoute) => void;
}) {
  return (
    <select
      aria-label="Codex request routing"
      className="delivery-select"
      title="Automatic: Git questions go to Codex with the Revqora MCP tools when Revqora is configured. Direct Git: reads the branch and HEAD of the workspace folder without Codex."
      value={value}
      onChange={(event) => onChange(event.target.value as CodexRoute)}
    >
      <option value="auto">Automatic (Git via Revqora)</option>
      <option value="local-git">Direct Git · branch and HEAD</option>
      <option value="app-mcp">Revqora MCP</option>
      <option value="codex">Codex chat</option>
    </select>
  );
}
