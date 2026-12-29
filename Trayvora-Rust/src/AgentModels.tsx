import { useEffect, useLayoutEffect, useId, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Check, ChevronDown, ChevronRight, Gauge, SlidersHorizontal, X } from "lucide-react";
import "./AgentModels.css";
import { AgentIcon, agentName } from "./AgentIcon";

type Agent = "codex" | "claude";
type Model = { model: string; displayName?: string; efforts?: string[]; isDefault?: boolean };
type Choices = { codexModel?: string | null; codexEffort?: string | null; claudeModel?: string | null; claudeEffort?: string | null };
type Props = {
  session: Choices | null;
  disabled: boolean;
  onCommand: (agent: Agent, input: string, effort?: string) => Promise<void>;
};
function useCatalog(agent: Agent, open: boolean) {
  const lastRead = useRef(0);
  const [catalog, setCatalog] = useState<Model[]>([]);
  const [loading, setLoading] = useState(true);
  useEffect(() => {
    if (!open) return;
    // Avoid restarting the CLI when reopening the menu.
    if (Date.now() - lastRead.current < 60_000) {
      setLoading(false);
      return;
    }
    let current = true;
    setLoading(true);
    void invoke<Model[]>("agent_models", { agent }).then(
      value => {
        if (!current) return;
        lastRead.current = value.length ? Date.now() : 0;
        setCatalog(value);
      },
      () => { if (current) { lastRead.current = 0; setCatalog([]); } },
    ).finally(() => { if (current) setLoading(false); });
    return () => { current = false; };
  }, [agent, open]);
  return { catalog, loading };
}

function modelLabel(agent: Agent, id: string, catalog: Model[]) {
  if (id === "auto") return "Auto";
  return catalog.find(item => item.model === id)?.displayName
    || (agent === "claude" ? id[0].toUpperCase() + id.slice(1) : id);
}

function effortLabel(value: string) {
  return value === "xhigh" ? "Extra high" : value[0].toUpperCase() + value.slice(1);
}

// Both entry points follow the selected model, including the CLI default.
function effortOptions(agent: Agent, model: string, catalog: Model[]) {
  const selected = catalog.find(item => model === "auto" ? item.isDefault : item.model === model);
  const levels = selected?.efforts?.length ? selected.efforts
    : agent === "codex" ? ["low", "medium", "high", "xhigh"] : ["low", "medium", "high", "xhigh", "max"];
  return [...new Set(levels.filter(value => value !== "auto"))];
}

type PickerProps = Props & {
  agent: Agent;
  paired?: boolean;
  onError: (message: string) => void;
};

export function InlineModelPicker(props: PickerProps) {
  const [open, setOpen] = useState(false);
  const data = useCatalog(props.agent, open);
  return <ModelMenu {...props} {...data} onOpen={setOpen}/>;
}

function ModelMenu({ agent, session, disabled, paired, onCommand, onError, onOpen, catalog, loading }:
  PickerProps & { onOpen?: (open: boolean) => void; catalog: Model[]; loading: boolean }) {
  const button = useRef<HTMLButtonElement>(null);
  const popup = useRef<HTMLDivElement>(null);
  const rows = useRef<HTMLDivElement>(null);
  const submenu = useRef<HTMLDivElement>(null);
  const timer = useRef<number | undefined>(undefined);
  const [open, setOpen] = useState(false);
  const [preview, setPreview] = useState<string | null>(null);
  const id = useId();
  const name = agentName(agent);
  const model = (agent === "codex" ? session?.codexModel : session?.claudeModel) || "auto";
  const effort = (agent === "codex" ? session?.codexEffort : session?.claudeEffort) || "auto";
  const label = modelLabel(agent, model, catalog);
  const models = [...new Set(["auto", ...catalog.map(item => item.model), model])];
  const levels = preview && !(loading && !catalog.length)
    ? ["auto", ...effortOptions(agent, preview, catalog)] : [];
  const activeRow = () => rows.current?.querySelector<HTMLButtonElement>('[aria-expanded="true"]');
  const stopHover = () => window.clearTimeout(timer.current);

  useEffect(() => {
    if (!open) return;
    const close = () => popup.current?.hidePopover();
    if (disabled) close();
    window.addEventListener("resize", close);
    return () => { window.removeEventListener("resize", close); stopHover(); };
  }, [open, disabled]);

  useLayoutEffect(() => {
    const anchor = activeRow();
    const panel = submenu.current;
    if (!anchor || !panel) return;
    const row = anchor.getBoundingClientRect();
    const top = Math.max(8, Math.min(row.top - 5, window.innerHeight - panel.offsetHeight - 8));
    panel.style.top = top + "px";
  }, [preview, levels.length, catalog]);

  function reveal(value: string, focus = false) {
    stopHover();
    setPreview(value);
    if (focus) requestAnimationFrame(() => {
      const list = submenu.current;
      if (!list) return;
      (list.querySelector<HTMLButtonElement>('[aria-checked="true"]') ?? list.querySelector("button") ?? list).focus();
    });
  }

  function choose(value: string, level: string) {
    popup.current?.hidePopover();
    button.current?.focus();
    if (!disabled && (model !== value || effort !== level)) {
      void onCommand(agent, "/model " + value, level).catch(error => onError(String(error)));
    }
  }

  function navigate(event: React.KeyboardEvent<HTMLDivElement>) {
    const key = event.key;
    const inside = submenu.current?.contains(event.target as Node);
    const focused = (event.target as HTMLElement).closest("button");
    if (key === "Tab") { popup.current?.hidePopover(); return; }
    if (key === "Escape" || (key === "ArrowLeft" && preview)) {
      event.preventDefault();
      event.stopPropagation();
      stopHover();
      if (preview) { activeRow()?.focus(); setPreview(null); }
      else { popup.current?.hidePopover(); button.current?.focus(); }
      return;
    }
    if (key === "ArrowRight" && !inside && focused?.dataset.model) {
      event.preventDefault();
      reveal(focused.dataset.model, true);
      return;
    }
    if (!["ArrowDown", "ArrowUp", "Home", "End"].includes(key)) return;
    event.preventDefault();
    stopHover();
    if (!inside) setPreview(null);
    const items = Array.from((inside ? submenu : rows).current?.querySelectorAll("button") ?? []);
    const index = items.indexOf(focused as HTMLButtonElement);
    const next = key === "Home" ? 0 : key === "End" ? items.length - 1
      : (index + (key === "ArrowDown" ? 1 : -1) + items.length) % items.length;
    items[next]?.focus();
  }

  return <>
    <button ref={button} type="button" className="inline-model" disabled={disabled}
      popoverTarget={id} aria-haspopup="menu" aria-expanded={open}
      aria-label={name + " model: " + label + ", reasoning: " + effortLabel(effort)}
      title={name + " · " + (model === "auto" ? "Provider default" : model) + " · " + effortLabel(effort)}>
      {paired && <AgentIcon agent={agent} size={15}/>}
      <span>{label}</span>
      {(model !== "auto" || effort !== "auto") && <small>{effortLabel(effort)}</small>}
      <ChevronDown size={13}/>
    </button>
    <div id={id} ref={popup} popover="auto" className="model-list"
      onBeforeToggle={event => {
        if (event.newState !== "open" || !button.current) return;
        const rect = button.current.getBoundingClientRect();
        const panel = event.currentTarget;
        const above = rect.top >= window.innerHeight - rect.bottom;
        const width = 248;
        const left = Math.max(8, Math.min(rect.left, window.innerWidth - width - 8));
        const flip = left + width + 218 > window.innerWidth;
        panel.style.left = left + "px";
        panel.style.top = above ? "auto" : rect.bottom + 6 + "px";
        panel.style.bottom = above ? window.innerHeight - rect.top + 6 + "px" : "auto";
        panel.style.setProperty("--menu-height", Math.min(370, (above ? rect.top : window.innerHeight - rect.bottom) - 16) + "px");
        panel.style.setProperty("--effort-left", (flip ? left - 210 : left + width - 1) + "px");
        panel.classList.toggle("opens-left", flip);
      }}
      onToggle={event => {
        const visible = event.currentTarget.matches(":popover-open");
        setOpen(visible);
        onOpen?.(visible);
        stopHover();
        setPreview(null);
        if (visible) rows.current?.querySelector<HTMLButtonElement>('[aria-current="true"]')?.focus();
      }}
      onKeyDown={navigate}>
      <div className="model-list-title"><AgentIcon agent={agent} size={16}/>{name} model</div>
      <div className="model-rows" ref={rows} role="menu" aria-label={name + " models"}
        onScroll={() => { stopHover(); setPreview(null); }} onPointerLeave={stopHover}>
        {models.map(value => (
          <button type="button" role="menuitem" key={value} data-model={value}
            aria-haspopup="menu" aria-current={model === value} aria-expanded={preview === value}
            aria-controls={preview === value ? id + "-levels" : undefined}
            onPointerEnter={e => {
              if (e.pointerType === "touch") return;
              stopHover();
              // Allow diagonal movement across the next row into the open submenu.
              if (!preview) reveal(value);
              else if (preview !== value) timer.current = window.setTimeout(() => reveal(value), 160);
            }}
            onClick={() => reveal(value, true)}>
            <span>{modelLabel(agent, value, catalog)}</span>
            {model === value && <small>{effortLabel(effort)}</small>}
            <ChevronRight size={14}/>
          </button>
        ))}
        {loading && <p role="status">Loading models…</p>}
        {!loading && !catalog.length && <p role="status">Models unavailable. Reopen to retry.{agent === "codex" && " Or enter an ID in model settings."}</p>}
      </div>
      {preview && <div className="effort-flyout" ref={submenu} id={id + "-levels"} tabIndex={-1}
        role="menu" aria-label={name + " reasoning effort"} onPointerEnter={stopHover}>
        <div className="model-list-title"><Gauge size={15}/>Reasoning effort</div>
        {levels.length === 0 && <p role="status">Loading levels…</p>}
        {levels.map(level => (
          <button type="button" role="menuitemradio" key={level} data-effort={level}
            aria-checked={preview === model && effort === level} onClick={() => choose(preview, level)}>
            <span>{effortLabel(level)}</span>
            {level === "auto" && <small>Default</small>}
            {preview === model && effort === level && <Check size={15}/>}
          </button>
        ))}
      </div>}
    </div>
  </>;
}

export function AgentModels({ session, disabled, onCommand }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [open, setOpen] = useState(false);
  const { catalog, loading } = useCatalog("codex", open);
  const { catalog: claudeModels, loading: claudeLoading } = useCatalog("claude", open);
  const [message, setMessage] = useState("");
  const [custom, setCustom] = useState("");
  async function change(agent: Agent, input: string, effort?: string) {
    setMessage("");
    try {
      await onCommand(agent, input, effort);
      setMessage("Saved for this discussion.");
    } catch (error) { setMessage(String(error)); }
  }
  function controls(agent: Agent) {
    const codex = agent === "codex";
    return <fieldset disabled={disabled}>
      <legend><AgentIcon agent={agent}/> {agentName(agent)}</legend>
      <ModelMenu agent={agent} session={session} disabled={disabled} onCommand={change}
        catalog={codex ? catalog : claudeModels} loading={codex ? loading : claudeLoading} onError={setMessage} />
      {codex && loading && <small>Reading available models from Codex…</small>}
      {codex && !loading && !catalog.length && <div className="model-fallback">
        <small>Catalog unavailable. Use an installed Codex model ID.</small>
        <input aria-label="Installed Codex model ID" placeholder="Model ID" value={custom} onChange={e => setCustom(e.target.value)} />
        <button disabled={!custom.trim()} onClick={() => void change(agent, "/model " + custom.trim())}>Apply</button>
      </div>}
    </fieldset>;
  }
  return <>
    <button type="button" className="model-trigger" aria-label="Models and reasoning effort" aria-haspopup="dialog" title="Models and reasoning effort"
      onClick={() => { setMessage(""); setOpen(true); dialog.current?.showModal(); }}>
      <SlidersHorizontal size={15}/><span>Models</span>
    </button>
    <dialog ref={dialog} className="agent-models" aria-label="Discussion models" onClose={() => setOpen(false)}>
      <div className="bar"><strong>Models &amp; reasoning</strong><div className="spacer"/>
        <button aria-label="Close model settings" onClick={() => dialog.current?.close()}><X size={16}/></button>
      </div>
      <p>Hover over a model, then choose its reasoning effort. Saved per discussion.</p>
      {controls("codex")}{controls("claude")}
      <small>Available levels depend on the model and CLI version.</small>
      <div role="status">{disabled ? "Wait for pending work to finish." : message}</div>
    </dialog>
  </>;
}
