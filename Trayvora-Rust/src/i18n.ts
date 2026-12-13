// Interface language. English texts in the code are the keys; locales/uk.json maps them to Ukrainian.
// When Ukrainian is chosen, every text, placeholder, tooltip and label that exactly matches a key is
// replaced as it appears, so dialogs opened later and status messages are covered too. Text typed by the
// user, discussion content and agent replies are never changed.
import { invoke } from "@tauri-apps/api/core";
import ukUrl from "./locales/uk.json?url";

export type UiLanguage = "en" | "uk";
export const languages: { code: UiLanguage; name: string }[] = [
  { code: "en", name: "English" },
  { code: "uk", name: "Українська" },
];

const attributes = ["title", "placeholder", "aria-label", "alt"];
// Content that belongs to the user or an agent.
const skip = [
  ".message-text",
  ".question-history",
  ".question-stream",
  ".readable-reply-text",
  ".tool-details-content",
  ".code-preview",
  ".xterm",
  "pre",
  "code",
  "textarea",
  "[contenteditable]",
  // Names the user or an agent chose: discussion titles, file names, agent step labels.
  ".discussion-tree-name",
  ".workspace-entry-label",
  ".work-log-step-label",
  "[data-i18n-skip]",
].join(",");

let dictionary: Record<string, string> | null = null;
let observer: MutationObserver | null = null;
let current: UiLanguage = "en";

export function currentLanguage(): UiLanguage {
  return current;
}

function lookup(text: string): string | undefined {
  const key = text.replace(/\s+/g, " ").trim();
  if (!key || !dictionary) return undefined;
  const translated = dictionary[key];
  return translated && translated !== key ? translated : undefined;
}

/** The translation of an English text in the current language, or the text itself. */
export function t(text: string): string {
  return lookup(text) ?? text;
}

function translateText(node: Text) {
  const parent = node.parentElement;
  if (!parent || parent.closest(skip)) return;
  const value = node.nodeValue ?? "";
  const translated = lookup(value);
  if (!translated) return;
  const lead = /^\s*/.exec(value)?.[0] ?? "";
  const trail = /\s*$/.exec(value)?.[0] ?? "";
  node.nodeValue = lead + translated + trail;
}

function translateAttributes(element: Element) {
  // The element's own placeholder or tooltip is translated; anything inside user or agent content is not.
  if (element.parentElement?.closest(skip)) return;
  // An element marked as user content keeps its tooltip too (for example a queued message's full text).
  if (element.hasAttribute("data-i18n-skip")) return;
  for (const name of attributes) {
    const value = element.getAttribute(name);
    if (value === null) continue;
    const translated = lookup(value);
    if (translated) element.setAttribute(name, translated);
  }
}

function translateTree(root: Node) {
  if (root.nodeType === Node.TEXT_NODE) {
    translateText(root as Text);
    return;
  }
  if (!(root instanceof Element) && !(root instanceof DocumentFragment)) return;
  if (root instanceof Element) translateAttributes(root);
  const walker = document.createTreeWalker(
    root,
    NodeFilter.SHOW_TEXT | NodeFilter.SHOW_ELEMENT,
  );
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    if (node.nodeType === Node.TEXT_NODE) translateText(node as Text);
    else translateAttributes(node as Element);
  }
}

function translateTitle() {
  const translated = lookup(document.title);
  if (translated) document.title = translated;
}

async function loadDictionary(): Promise<Record<string, string>> {
  const response = await fetch(ukUrl);
  if (!response.ok) throw new Error("The Ukrainian dictionary is unavailable.");
  return (await response.json()) as Record<string, string>;
}

/** Starts translating the page. English needs a reload to restore the original texts. */
export async function applyLanguage(language: UiLanguage) {
  if (language === current) return;
  if (language === "en") {
    window.location.reload();
    return;
  }
  dictionary = await loadDictionary();
  current = language;
  document.documentElement.lang = language;
  translateTree(document.body);
  translateTitle();
  observer?.disconnect();
  observer = new MutationObserver((records) => {
    for (const record of records) {
      if (record.type === "characterData") translateText(record.target as Text);
      else if (record.type === "attributes")
        translateAttributes(record.target as Element);
      else record.addedNodes.forEach(translateTree);
    }
    translateTitle();
  });
  observer.observe(document.body, {
    subtree: true,
    childList: true,
    characterData: true,
    attributes: true,
    attributeFilter: attributes,
  });
}

/** Applies the saved interface language for this window. */
export async function startLanguage() {
  try {
    const saved = await invoke<{ uiLanguage: UiLanguage }>(
      "get_shell_preferences",
    );
    await applyLanguage(saved.uiLanguage);
  } catch {
    // English stays when the preference cannot be read.
  }
}
