export type Appearance = Record<
  string,
  {
    colors?: Record<string, string>;
    typography?: Record<
      string,
      { font?: string; size?: number; color?: string }
    >;
  }
>;

const colors = {
  background: "--bg",
  surface: "--bg-elev",
  elevated: "--bg-elev2",
  sidebar: "--appearance-sidebar",
  hover: "--bg-hover-strong",
  text: "--text",
  muted: "--text-dim",
  subtle: "--text-faint",
  accent: "--accent",
  border: "--border",
  selection: "--bg-selected",
  "workspace-rail": "--appearance-rail",
  "rail-text": "--appearance-rail-ink",
  "button-text": "--appearance-button-ink",
  "button-hover-text": "--appearance-button-hover-ink",
  "button-hover-bg": "--appearance-button-hover-bg",
  "button-border": "--appearance-button-border",
  "primary-ink": "--appearance-primary-ink",
  "input-bg": "--bg-input",
  "menu-bg": "--appearance-menu-bg",
  "menu-hover": "--appearance-menu-hover",
  "dropdown-bg": "--appearance-dropdown-bg",
  "dropdown-hover": "--appearance-dropdown-hover",
  danger: "--red",
  success: "--green",
  warning: "--amber",
  "diff-addition": "--diff-add",
  "diff-removal": "--diff-del",
  "code-bg": "--appearance-code-bg",
  "code-text": "--appearance-code-ink",
};
const areas = [
  "interface",
  "agent-replies",
  "user-messages",
  "composer",
  "chat-details",
  "activity",
  "sidebar",
  "workspace",
  "buttons",
  "menus",
  "dropdowns",
  "tabs",
  "input",
  "toggles",
  "code",
  "headings",
  "labels",
  "tooltips",
];

export function applyAppearance(
  theme: "dark" | "light",
  appearance?: Appearance,
) {
  const element = document.documentElement;
  element.dataset.theme = theme;
  const current = appearance?.[theme];
  const style = element.style;
  const set = (key: string, value?: string) => {
    if (value) style.setProperty(key, value);
    else style.removeProperty(key);
    if (key.startsWith("--look-")) {
      element.toggleAttribute("data" + key.slice(1), Boolean(value));
    }
  };
  for (const [key, variable] of Object.entries(colors)) {
    const value = current?.colors?.[key];
    set(variable, value);
    element.toggleAttribute("data-appearance-" + key, Boolean(value));
  }
  for (const area of areas) {
    const spec = current?.typography?.[area];
    set(
      `--look-${area}-font`,
      spec?.font
        ? spec.font.split(",").map((family) => JSON.stringify(family.trim())).join(", ") +
          (area === "code" ? ", var(--font-code)" : ", var(--font-ui)")
        : undefined,
    );
    set(
      `--look-${area}-size`,
      typeof spec?.size === "number" ? `${spec.size}px` : undefined,
    );
    set(`--look-${area}-color`, spec?.color);
  }
}
