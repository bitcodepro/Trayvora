import { useLayoutEffect, useRef, type ReactNode } from "react";
import type { Root, RootContent } from "hast";
import ReactMarkdown from "react-markdown";

function plain(node: Root | RootContent): string {
  if (node.type === "text") return node.value;
  if (node.type === "root") return node.children.map(plain).join("");
  if (node.type !== "element") return "";

  const contents = () => node.children.map(plain).join("");
  switch (node.tagName) {
    case "a": {
      const title = contents();
      const address = typeof node.properties.href === "string" ? node.properties.href : "";
      return address && address !== title ? (title ? title + " (" + address + ")" : address) : title;
    }
    case "img": {
      const title = String(node.properties.alt ?? "");
      const address = String(node.properties.src ?? "");
      return address && address !== title ? (title ? title + " (" + address + ")" : address) : title;
    }
    case "br":
      return "\n";
    case "ul":
    case "ol": {
      const ordered = node.tagName === "ol";
      const start = typeof node.properties.start === "number" ? node.properties.start : 1;
      const list = node.children.filter((child) => child.type === "element" && child.tagName === "li");
      return list.map((child, index) => {
        const prefix = ordered ? (start + index) + ". " : "• ";
        return prefix + plain(child).trim().replaceAll("\n", "\n" + " ".repeat(prefix.length));
      }).join("\n") + "\n\n";
    }
    case "pre":
    case "p":
    case "blockquote":
    case "h1":
    case "h2":
    case "h3":
    case "h4":
    case "h5":
    case "h6":
      return contents().trimEnd() + "\n\n";
    default:
      return contents();
  }
}

function flattenReply() {
  return (tree: Root) => {
    const value = plain(tree).trim();
    tree.children = [
      { type: "element", tagName: "span", properties: {}, children: [{ type: "text", value }] },
    ];
  };
}

function SelectableReply({ children }: { children?: ReactNode }) {
  const container = useRef<HTMLSpanElement>(null);
  const text = typeof children === "string" ? children : "";
  useLayoutEffect(() => {
    const host = container.current;
    if (!host) return;
    const node = host.firstChild;
    if (!(node instanceof Text)) {
      host.replaceChildren(document.createTextNode(text));
      return;
    }
    if (node.data === text) return;

    const selection = window.getSelection();
    const anchor = selection?.anchorNode;
    const focus = selection?.focusNode;
    if (!selection || !anchor || !focus || (anchor !== node && focus !== node)) {
      node.data = text;
      return;
    }
    const anchorOffset = selection.anchorOffset;
    const focusOffset = selection.focusOffset;
    const end = Math.max(anchor === node ? anchorOffset : 0, focus === node ? focusOffset : 0);
    const preserve = node.data.slice(0, end) === text.slice(0, end);
    node.data = text;
    if (preserve && anchor.isConnected && focus.isConnected) {
      selection.setBaseAndExtent(anchor, anchorOffset, focus, focusOffset);
    } else {
      selection.removeAllRanges();
    }
  }, [text]);
  return <span className="readable-reply-text" ref={container} />;
}

export default function ReadableReply({ content }: { content: string }) {
  return (
    <ReactMarkdown skipHtml rehypePlugins={[flattenReply]} components={{ span: SelectableReply }}>
      {content}
    </ReactMarkdown>
  );
}
