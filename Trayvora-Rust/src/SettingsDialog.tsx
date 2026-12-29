import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import {
  AudioLines,
  CircleArrowDown,
  Database,
  Bot,
  Keyboard,
  Palette,
  Plug,
  Settings2,
  X,
} from "lucide-react";
import "./settings-dialog.css";

export type SettingsSection =
  | "general"
  | "appearance"
  | "shortcuts"
  | "agentAccounts"
  | "audio"
  | "storage"
  | "updates"
  | "mcp";
export interface SettingsDialogProps {
  appearance: ReactNode;
  shortcuts: ReactNode;
  agentAccounts: ReactNode;
  audio: ReactNode;
  mcp: ReactNode;
  general?: ReactNode;
  storage?: ReactNode;
  updates?: ReactNode;
  initialSection?: SettingsSection;
  onClose: () => void;
}
const definitions = [
  {
    id: "general",
    label: "API & questions",
    icon: Settings2,
    description: "Manage the OpenAI key shared by voice and questions.",
  },
  {
    id: "appearance",
    label: "Appearance",
    icon: Palette,
    description: "Themes, colors and typography for your workspace.",
  },
  {
    id: "shortcuts",
    label: "Shortcuts",
    icon: Keyboard,
    description: "Customize keyboard shortcuts for your workflow.",
  },
  {
    id: "agentAccounts",
    label: "Agents & accounts",
    icon: Bot,
    description: "Agent connections, profiles and account access.",
  },
  {
    id: "audio",
    label: "Audio & voice",
    icon: AudioLines,
    description: "Dictation, speech playback and audio providers.",
  },
  {
    id: "storage",
    label: "Storage",
    icon: Database,
    description: "Local files, history recovery and cache cleanup.",
  },
  {
    id: "updates",
    label: "Updates",
    icon: CircleArrowDown,
    description: "Check for signed Trayvora updates.",
  },
  {
    id: "mcp",
    label: "MCP",
    icon: Plug,
    description: "Connect tools and manage access to Trayvora.",
  },
] as const;
/** A slot-based shell. Settings persistence and provider actions remain with the caller. */
export default function SettingsDialog(props: SettingsDialogProps) {
  const order:SettingsSection[]=['appearance','agentAccounts','general','audio','shortcuts','mcp','storage','updates'];
  const sections = [...definitions].sort((a,b)=>order.indexOf(a.id)-order.indexOf(b.id)).filter(
    (section) =>
      (section.id !== "general" && section.id !== "updates") ||
      props[section.id] !== undefined,
  );
  const [selected, setSelected] = useState<SettingsSection>(() =>
    sections.some((section) => section.id === props.initialSection)
      ? props.initialSection!
      : "appearance",
  );
  const section = sections.find((item) => item.id === selected) ?? sections[0];
  const dialog = useRef<HTMLDivElement>(null);
  const close = useRef<HTMLButtonElement>(null);
  const buttons = useRef<
    Partial<Record<SettingsSection, HTMLButtonElement | null>>
  >({});
  const uid = useId();
  const previousFocus = useRef<HTMLElement | null>(null);
  useEffect(() => {
    previousFocus.current =
      document.activeElement instanceof HTMLElement
        ? document.activeElement
        : null;
    (buttons.current[section.id] ?? close.current)?.focus();
    return () => {
      if (previousFocus.current?.isConnected) previousFocus.current.focus();
    };
  }, []);
  function change(next: SettingsSection) {
    setSelected(next);
    buttons.current[next]?.focus();
  }
  function tabKey(
    event: React.KeyboardEvent<HTMLButtonElement>,
    index: number,
  ) {
    let next: number | undefined;
    if (event.key === "ArrowDown") next = (index + 1) % sections.length;
    if (event.key === "ArrowUp")
      next = (index - 1 + sections.length) % sections.length;
    if (event.key === "Home") next = 0;
    if (event.key === "End") next = sections.length - 1;
    if (next !== undefined) {
      event.preventDefault();
      event.stopPropagation();
      change(sections[next].id);
    }
  }
  function dialogKey(event: React.KeyboardEvent<HTMLDivElement>) {
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      props.onClose();
      return;
    }
    if (event.key !== "Tab") return;
    const focusable = Array.from(
      dialog.current?.querySelectorAll<HTMLElement>(
        'button:not([disabled]),a[href],input:not([disabled]),select:not([disabled]),textarea:not([disabled]),[tabindex]:not([tabindex="-1"])',
      ) ?? [],
    ).filter(
      (element) =>
        element.tabIndex >= 0 &&
        !element.closest("[hidden]") &&
        element.getClientRects().length > 0,
    );
    const first = focusable[0],
      last = focusable[focusable.length - 1];
    if (!first) {
      event.preventDefault();
      return;
    }
    if (
      event.shiftKey &&
      (document.activeElement === first ||
        !dialog.current?.contains(document.activeElement))
    ) {
      event.preventDefault();
      last.focus();
    } else if (
      !event.shiftKey &&
      (document.activeElement === last ||
        !dialog.current?.contains(document.activeElement))
    ) {
      event.preventDefault();
      first.focus();
    }
  }
  return (
    <div className="settings-dialog-backdrop" onKeyDown={dialogKey}>
      <div
        className="settings-dialog"
        ref={dialog}
        role="dialog"
        aria-modal="true"
        aria-labelledby={uid + "-title"}
      >
        <header className="settings-dialog-header">
          <div>
            <Settings2 size={18} aria-hidden="true" />
            <h2 id={uid + "-title"}>Settings</h2>
          </div>
          <button
            ref={close}
            type="button"
            aria-label="Close settings"
            title="Close (Escape)"
            onClick={props.onClose}
          >
            <X size={18} />
          </button>
        </header>
        <div className="settings-dialog-body">
          <nav
            className="settings-dialog-nav"
            role="tablist"
            aria-label="Settings categories"
            aria-orientation="vertical"
          >
            {sections.map((item, index) => (
              <button
                type="button"
                key={item.id}
                ref={(element) => {
                  buttons.current[item.id] = element;
                }}
                role="tab"
                id={uid + "-tab-" + item.id}
                aria-controls={uid + "-panel-" + item.id}
                aria-selected={section.id === item.id}
                tabIndex={section.id === item.id ? 0 : -1}
                onClick={() => change(item.id)}
                onKeyDown={(event) => tabKey(event, index)}
              >
                <item.icon size={17} aria-hidden="true" />
                <span>{item.label}</span>
              </button>
            ))}
          </nav>
          <div className="settings-dialog-panels">
            {sections.map((item) => (
              <section
                key={item.id}
                className="settings-dialog-panel"
                role="tabpanel"
                id={uid + "-panel-" + item.id}
                aria-labelledby={uid + "-tab-" + item.id}
                hidden={section.id !== item.id}
                tabIndex={0}
              >
                <div className="settings-dialog-section-heading">
                  <h3>{item.label}</h3>
                  <p>{item.description}</p>
                </div>
                <div className="settings-dialog-fields">{props[item.id]}</div>
              </section>
            ))}
          </div>
        </div>
      </div>
    </div>
  );
}
export { SettingsDialog };
