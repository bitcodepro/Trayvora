import { useEffect, useId, useRef, useState } from "react";
import { RotateCcw } from "lucide-react";
import type { Appearance } from "./appearance";
import "./appearance-settings.css";

export interface AppearanceSchema {
  typographyAreas: string[];
  colorRoles: string[];
  minFontSize: number;
  maxFontSize: number;
}
export interface AppearancePatch {
  theme: "dark" | "light";
  colors?: Record<string, string | null>;
  typography?: Record<
    string,
    { font?: string | null; size?: number | null; color?: string | null }
  >;
}
export interface AppearanceSettingsProps {
  appearance: Appearance;
  schema: AppearanceSchema;
  currentTheme?: "dark" | "light";
  onPatch: (patch: AppearancePatch) => Promise<void>;
}
const areaLabels: Record<string, string> = {
  "agent-replies": "Chat · Agent replies",
  "user-messages": "Chat · Your messages",
  composer: "Message composer",
  "chat-details": "Chat · Headers and status",
  activity: "Activity & work log",
  sidebar: "Sessions sidebar",
  workspace: "Workspace & files",
  buttons: "Buttons",
  menus: "Menus",
  dropdowns: "Drop-down lists",
  tabs: "Tabs",
  input: "Other text fields",
  toggles: "Checkboxes and radio buttons",
  code: "Code & previews",
  headings: "Headings",
  labels: "Labels",
  tooltips: "Tooltips",
  interface: "Interface · Base style",
};
const roleLabels: Record<string, string> = {
  background: "Application background",
  surface: "Panels & surfaces",
  elevated: "Elevated surfaces",
  text: "Primary text",
  muted: "Secondary text",
  accent: "Accent",
  border: "Borders",
  selection: "Selection",
  sidebar: "Sessions sidebar background",
  "workspace-rail": "Workspace panel background",
  "rail-text": "Panel text",
  "primary-ink": "Primary button text",
  "button-text": "Button text",
  "code-bg": "Code background",
  "code-text": "Code text",
};
function readable(key: string) {
  return key
    .replace(/[-_]/g, " ")
    .replace(/^./, (letter) => letter.toUpperCase());
}
interface FieldProps {
  label: string;
  value?: string | number;
  type: "font" | "size" | "color";
  min?: number;
  max?: number;
  onCommit: (value: string | number | null) => Promise<void>;
}
function AppearanceField({
  label,
  value,
  type,
  min,
  max,
  onCommit,
}: FieldProps) {
  const [draft, setDraft] = useState(value === undefined ? "" : String(value));
  const [error, setError] = useState("");
  const [saving, setSaving] = useState(false);
  const dirty = useRef(false);
  const locked = useRef(false);
  const id = useId();
  useEffect(() => {
    if (!dirty.current) setDraft(value === undefined ? "" : String(value));
  }, [value]);
  async function commit(reset = false) {
    if (locked.current || (!dirty.current && !reset)) return;
    locked.current = true;
    setSaving(true);
    setError("");
    try {
      const next =
        reset || draft === "" ? null : type === "size" ? Number(draft) : draft;
      await onCommit(next);
      dirty.current = false;
      if (reset) setDraft("");
    } catch (reason) {
      dirty.current = true;
      setError(String(reason));
    } finally {
      locked.current = false;
      setSaving(false);
    }
  }
  return (
    <div className="appearance-field">
      <label htmlFor={id}>{label}</label>
      <div className="appearance-field-input">
        {type === "color" && (
          <span
            className="appearance-color-swatch"
            aria-hidden="true"
            style={draft ? { backgroundColor: draft } : undefined}
          />
        )}
        <input
          id={id}
          type={type === "size" ? "number" : "text"}
          inputMode={type === "size" ? "decimal" : undefined}
          min={min}
          max={max}
          step={type === "size" ? 0.5 : undefined}
          value={draft}
          disabled={saving}
          placeholder={
            type === "font"
              ? "Inherit font"
              : type === "size"
                ? "Inherit size"
                : "Inherit color"
          }
          aria-invalid={!!error}
          aria-describedby={error ? id + "-error" : undefined}
          spellCheck={false}
          onChange={(event) => {
            dirty.current = true;
            setDraft(event.target.value);
            setError("");
          }}
          onBlur={() => void commit()}
          onKeyDown={(event) => {
            if (event.key === "Enter") {
              event.preventDefault();
              event.stopPropagation();
              void commit();
            }
          }}
        />
        <button
          type="button"
          aria-label={"Reset " + label + " to inherited value"}
          title="Reset to inherit"
          disabled={saving || (value === undefined && !dirty.current)}
          onMouseDown={(event) => event.preventDefault()}
          onClick={() => void commit(true)}
        >
          <RotateCcw size={14} />
        </button>
      </div>
      {saving && (
        <span className="appearance-field-status" role="status">
          Saving…
        </span>
      )}
      {error && (
        <span
          id={id + "-error"}
          className="appearance-field-error"
          role="alert"
        >
          {error}
        </span>
      )}
    </div>
  );
}
export default function AppearanceSettings({
  appearance,
  schema,
  currentTheme = "dark",
  onPatch,
}: AppearanceSettingsProps) {
  const [theme, setTheme] = useState<"dark" | "light">(currentTheme);
  const current = appearance[theme];
  useEffect(()=>setTheme(currentTheme),[currentTheme]);
  const [pending,setPending]=useState(false);
  const [failure,setFailure]=useState("");
  const groups=[
    {name:"Conversation",areas:["agent-replies","user-messages"],size:15},
    {name:"Sidebars",areas:["sidebar","workspace"],size:13},
    {name:"Controls",areas:["buttons","menus","dropdowns","tabs"],size:13},
    {name:"Code & diff",areas:["code"],size:12},
  ];
  async function update(areas:string[],value:string){
    setPending(true);setFailure("");
    try{await onPatch({theme:currentTheme,typography:Object.fromEntries(areas.map(a=>[a,{size:value?Number(value):null}]))})}
    catch(e){setFailure(String(e))}finally{setPending(false)}
  }
  const specs=appearance[currentTheme]?.typography??{};
  return (
    <div className="appearance-settings">
      <strong>Typography</strong>
      <div className="work-type">
        {groups.map(({name,areas,size})=>{
          const spec=specs[areas[0]];
          const fallback=specs.interface?.size||size;
          const value=spec?.size??fallback;
          const mixed=areas.some(a=>(specs[a]?.size??fallback)!==value);
          const choices=[...new Set([value,10,11,12,13,14,15,16,17,18,19,20,21,22,24,26,28,32,36,40])].filter(n=>n>=schema.minFontSize&&n<=schema.maxFontSize).sort((a,b)=>a-b);
          return <label key={name}>{name}
            <small>{spec?.font|| (areas[0]==="code"?"JetBrains Mono":specs.interface?.font||"Inter")}</small>
            <select aria-label={name+" size"} disabled={pending} value={mixed?"mixed":value} onChange={e=>void update(areas,e.target.value)}>
              {mixed&&<option disabled value="mixed">Mixed</option>}
              {choices.map(n=><option value={n} key={n}>{n} px</option>)}
              <option value="">Reset</option>
            </select>
          </label>
        })}
      </div>
      {failure&&<p role="alert">{failure}</p>}
      <p className="work-type-preview">This is how an agent reply will look in the discussion.</p>
      <details><summary>Customize individual fonts, sizes and colors</summary>
      <div className="appearance-edit-theme">
        <span>Customize theme</span>
        <div role="group" aria-label="Theme to customize">
          <button
            type="button"
            aria-pressed={theme === "dark"}
            onClick={() => setTheme("dark")}
          >
            Dark
          </button>
          <button
            type="button"
            aria-pressed={theme === "light"}
            onClick={() => setTheme("light")}
          >
            Light
          </button>
        </div>
      </div>
      <p className="appearance-settings-note">
        Edit each theme separately. Empty fields inherit the base style. Changes
        save when you leave a field or press Enter.
      </p>
      <section aria-labelledby="appearance-type-title">
        <h4 id="appearance-type-title">Typography by area</h4>
        <p className="appearance-settings-note">
          Set the font family, size and text color independently for each part
          of the application.
        </p>
        <div className="appearance-areas">
          {schema.typographyAreas.map((area) => (
            <div
              className="appearance-area"
              key={theme + area}
              role="group"
              aria-label={areaLabels[area] ?? readable(area)}
            >
              <h5>{areaLabels[area] ?? readable(area)}</h5>
              <div className="appearance-area-fields">
                <AppearanceField
                  label="Font family"
                  type="font"
                  value={current?.typography?.[area]?.font}
                  onCommit={(value) =>
                    onPatch({
                      theme,
                      typography: { [area]: { font: value as string | null } },
                    })
                  }
                />
                <AppearanceField
                  label="Size (px)"
                  type="size"
                  min={schema.minFontSize}
                  max={schema.maxFontSize}
                  value={current?.typography?.[area]?.size}
                  onCommit={(value) =>
                    onPatch({
                      theme,
                      typography: { [area]: { size: value as number | null } },
                    })
                  }
                />
                <AppearanceField
                  label="Text color (hex)"
                  type="color"
                  value={current?.typography?.[area]?.color}
                  onCommit={(value) =>
                    onPatch({
                      theme,
                      typography: { [area]: { color: value as string | null } },
                    })
                  }
                />
              </div>
            </div>
          ))}
        </div>
      </section>
      <section aria-labelledby="appearance-palette-title">
        <h4 id="appearance-palette-title">Theme colors</h4>
        <p className="appearance-settings-note">
          Use RGB hex colors such as #8B7CFF. Reset restores the theme default
          for that color only.
        </p>
        <div className="appearance-palette">
          {schema.colorRoles.map((role) => (
            <AppearanceField
              key={theme + role}
              label={roleLabels[role] ?? readable(role)}
              type="color"
              value={current?.colors?.[role]}
              onCommit={(value) =>
                onPatch({ theme, colors: { [role]: value as string | null } })
              }
            />
          ))}
        </div>
      </section>
      </details>
    </div>
  );
}
export { AppearanceSettings };
