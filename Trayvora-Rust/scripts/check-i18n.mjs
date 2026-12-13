// Checks that every visible English string in the React UI has a Ukrainian translation.
// Usage: node scripts/check-i18n.mjs            (fails when a string is missing)
//        node scripts/check-i18n.mjs --missing  (prints the missing strings as JSON)
import { readFileSync, readdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { parseAst } from "rolldown/parseAst";

const root = join(dirname(fileURLToPath(import.meta.url)), "..", "src");
const dictionary = JSON.parse(
  readFileSync(join(root, "locales", "uk.json"), "utf8"),
);
const attributes = new Set(["title", "aria-label", "placeholder", "alt"]);
// Status and error texts that the interface shows as they are set.
const statusSetter = /^set\w*(?:Status|Error|Notice)$/;
// Product names, key names and symbols are not translated.
const untranslated =
  /^(?:[^A-Za-z]*|Trayvora|Codex|Claude|OpenAI|MCP|Whisper|Codex Desktop|Claude Code|SRT|WAV|MP3|Git|F[0-9]+|Ctrl|Shift|Alt|Enter|Esc|English|Українська|T)$/;

const normalize = (text) => text.replace(/\s+/g, " ").trim();

function lineOf(code, offset) {
  let line = 1;
  for (let index = 0; index < offset && index < code.length; index++)
    if (code.charCodeAt(index) === 10) line++;
  return line;
}

function collect(file, found) {
  const code = readFileSync(file, "utf8");
  const ast = parseAst(code, { lang: "tsx" });
  const add = (text, node) => {
    const value = normalize(text);
    if (!value || value.length <= 2 || untranslated.test(value) || !/[A-Za-z]/.test(value))
      return;
    if (!found.has(value)) found.set(value, `${file}:${lineOf(code, node.start)}`);
  };
  // String literals that end up on screen, including both branches of a condition.
  const rendered = (node) => {
    if (!node) return;
    if (node.type === "Literal" && typeof node.value === "string")
      add(node.value, node);
    else if (node.type === "TemplateLiteral" && node.expressions.length === 0)
      add(node.quasis[0].value.cooked ?? "", node);
    else if (node.type === "ConditionalExpression") {
      rendered(node.consequent);
      rendered(node.alternate);
    } else if (node.type === "LogicalExpression") {
      rendered(node.right);
      if (node.operator !== "&&") rendered(node.left);
    } else if (node.type === "ParenthesizedExpression") rendered(node.expression);
  };
  const visit = (node, parent) => {
    if (!node || typeof node.type !== "string") return;
    if (node.type === "JSXText") add(node.value, node);
    else if (
      node.type === "JSXExpressionContainer" &&
      parent?.type !== "JSXAttribute"
    )
      rendered(node.expression);
    else if (
      node.type === "JSXAttribute" &&
      node.name.type === "JSXIdentifier" &&
      attributes.has(node.name.name) &&
      node.value
    ) {
      if (node.value.type === "Literal") rendered(node.value);
      else if (node.value.type === "JSXExpressionContainer")
        rendered(node.value.expression);
    } else if (
      node.type === "CallExpression" &&
      node.callee.type === "Identifier" &&
      statusSetter.test(node.callee.name)
    )
      rendered(node.arguments[0]);
    for (const value of Object.values(node)) {
      if (Array.isArray(value)) for (const child of value) visit(child, node);
      else if (value && typeof value === "object") visit(value, node);
    }
  };
  visit(ast, null);
}

export function visibleStrings() {
  const found = new Map();
  for (const name of readdirSync(root).sort())
    if (name.endsWith(".tsx")) collect(join(root, name), found);
  return found;
}

const found = visibleStrings();
const missing = [...found].filter(([text]) => !(text in dictionary));
if (process.argv.includes("--missing")) {
  console.log(JSON.stringify(Object.fromEntries(missing), null, 2));
} else if (missing.length) {
  for (const [text, where] of missing) console.error(`${where}: ${text}`);
  console.error(
    `${missing.length} visible UI strings have no Ukrainian translation in src/locales/uk.json.`,
  );
  process.exit(1);
} else {
  console.log(
    `i18n: ${found.size} visible UI strings are translated (${Object.keys(dictionary).length} dictionary entries).`,
  );
}
