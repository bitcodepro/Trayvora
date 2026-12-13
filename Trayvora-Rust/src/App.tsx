import {
  Children,
  isValidElement,
  lazy,
  memo,
  Suspense,
  type ReactNode,
  type RefObject,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import { applyAppearance, type Appearance } from "./appearance";
import {
  DiscussionTree,
  type DiscussionRow,
  type FolderLayout,
  type TreeItem,
} from "./DiscussionTree";
import { WorkspaceExplorer, type WorkspaceRoot } from "./WorkspaceExplorer";
import CodePreview, {
  type PreviewSelection,
  type PreviewSnapshot,
} from "./CodePreview";
import ImageViewer from "./ImageViewer";
import DiagnosticsDialog from "./DiagnosticsDialog";
import RequestHistoryDialog from "./RequestHistoryDialog";
import type { InteractiveTerminalRoute } from "./InteractiveTerminal";
import AccountReadiness, {
  AgentReadiness,
  type AccountAgent,
  type AccountRow,
} from "./AccountReadiness";
import MediaThumbnail from "./MediaThumbnail";
import SettingsDialog, { type SettingsSection } from "./SettingsDialog";
import LegacyOrganizerImport from "./LegacyOrganizerImport";
import LegacyPreferencesImport from "./LegacyPreferencesImport";
import ShellLogButtons from "./ShellLogs";
import ShellPreferences, { LegacyStartupNotice } from "./ShellPreferences";
import WorkLog, { type AgentActivity } from "./WorkLog";
import VoiceCaptureSettings from "./VoiceCaptureSettings";
import RoutingPhraseSettings from "./RoutingPhraseSettings";
import PlaybackSettings from "./PlaybackSettings";
import PortableUpdateDialog from "./PortableUpdateDialog";
import AppearanceSettings, {
  type AppearanceSchema,
} from "./AppearanceSettings";
import {
  readImage,
  type MediaTarget as ImageTarget,
  type PreviewImage as ImagePreview,
} from "./media";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { open, save as saveFile } from "@tauri-apps/plugin-dialog";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import {
  Plus,
  Settings,
  FolderOpen,
  Send,
  Square,
  MessageSquare,
  PanelLeftClose,
  PanelRightClose,
  Sun,
  Moon,
  X,
  Terminal,
  Bot,
  FolderPlus,
  Download,
  Volume2,
  Mic,
  SlidersHorizontal,
  ChevronDown,
  ChevronUp,
} from "lucide-react";
import "@fontsource-variable/inter";
import "@fontsource-variable/jetbrains-mono";
import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";
import RecordingLevel from "./RecordingLevel";
import ReadableReply from "./ReadableReply";
import { t } from "./i18n";
import "./theme.css";
import "./app.css";
import "./appearance.css";

const InteractiveTerminal = lazy(() => import("./InteractiveTerminal"));

type Message = {
  id: string;
  role: string;
  agent: string;
  content: string;
  status: string;
  activity?: string[];
  deliveryId?: string;
  activityDetails?: AgentActivity[];
  attachmentIds?: string[];
  error?: string;
  remoteTurnId?: string;
  remoteThreadId?: string;
  desktopDeliveryMarker?: string;
  decision?: {
    question: string;
    options: string[];
    audience: { routes: { agent: string }[] };
    resolutionPostId?: string | null;
  } | null;
  resolvesDecision?: string | null;
};
type SavedDraft = {
  text: string;
  recipient: string;
  delivery: { next: "reply" | "relay" | "discuss"; rounds?: number };
  attachmentIds: string[];
};
type QueueEntry = {
  id: string;
  recipient: string;
  text: string;
  status: string;
  decisionRoute?: { agent: string } | null;
};
type Session = {
  revision?: number;
  queuePaused?: boolean;
  queue?: QueueEntry[];
  draft?: SavedDraft | null;
  id: string;
  title: string;
  workspace: string | null;
  /** The workspace comes from the discussion's sidebar folder. */
  workspaceFromFolder?: boolean;
  explorerFolders?: string[];
  messages: Message[];
  missingLegacyAttachments?: string[];
  updatedAt: number;
  providerSessions?: Record<string, string>;
  desktopDraft?: boolean;
  routeBindings?: Record<string, string>;
  parentRoom?: string;
  claudeRunProfile?: string | null;
  claudePermissionMode?: "default" | "acceptEdits" | "bypassPermissions" | null;
  claudeModel?: string | null;
  claudeEffort?: string | null;
  codexModel?: string | null;
  codexEffort?: string | null;
  claudeBinding?: {
    profile: string;
    workspace: string;
    title: string;
    threadId: string;
  } | null;
};
type AgentOptions = {
  claudeModel?: string | null;
  claudeEffort?: string | null;
  codexModel?: string | null;
  codexEffort?: string | null;
};
type CodexModel = {
  id: string;
  label: string;
  efforts: string[];
  defaultEffort?: string | null;
  isDefault: boolean;
};
const CODEX_EFFORTS = ["none", "minimal", "low", "medium", "high", "xhigh"];
const EFFORT_LABELS: Record<string, string> = {
  none: "Effort: None",
  minimal: "Effort: Minimal",
  low: "Effort: Low",
  medium: "Effort: Medium",
  high: "Effort: High",
  xhigh: "Effort: Extra high",
};
type Preferences = {
  theme: "system" | "dark" | "light";
  transcriptionBackend?: "whisper" | "openai";
  speechBackend?: "windows" | "openai";
  followActiveIde?: boolean;
  notifyReplies?: boolean;
  plainReplies?: boolean;
  openaiTranscriptionModel?: string;
  openaiVoice?: string;
  openaiSpeed?: number;
  speechRate?: number;
  openaiQuestionModel?: string;
  allowAudioMcp?: boolean;
  codexPath?: string;
  claudePath?: string;
  claudeProfile?: string | null;
  whisperPath?: string;
  whisperModelPath?: string;
  sessionsWidth?: number;
  filesWidth?: number;
  composerHeight?: number;
  allowAppearanceMcp?: boolean;
  appearance?: Appearance;
};
type ExplorerRoots = { roots: WorkspaceRoot[]; warnings: string[] };
type FilePreview = {
  rootId: string | null;
  path: string;
  mode: "source" | "unified" | "split" | "html";
  content?: string;
  html?: string;
  htmlAvailable?: boolean;
  line?: number;
  snapshot?: PreviewSnapshot;
  error?: string;
  /** A file chosen anywhere on a local drive: read-only, without agent questions. */
  local?: boolean;
};

// A settings save: the discussion it was for, and whether the backend kept it.
type SaveResult = { id: string; ok: boolean } | undefined;
const SETTINGS_NOT_SAVED =
  "A settings change was not saved, so the message was not sent. Save it again, or send with the previous settings.";

type ReplyActions = {
  previewHtml: (sessionId: string, source: string) => void | Promise<void>;
  openLink: (sessionId: string, href: string, messageId?: string) => void | Promise<void>;
  openImage: (sessionId: string, target: ImageTarget) => void | Promise<void>;
};

// A reply's Markdown, parsed again only when its own text changes, so a streaming reply in a
// long discussion does not re-render every earlier reply. Actions come through a ref that the
// discussion keeps current.
const ReplyMarkdown = memo(function ReplyMarkdown({
  content,
  sessionId,
  messageId,
  agent,
  media,
  actions,
}: {
  content: string;
  sessionId: string;
  messageId: string;
  agent: string;
  media: boolean;
  actions: RefObject<ReplyActions>;
}) {
  return (
    <ReactMarkdown
      skipHtml
      remarkPlugins={[remarkGfm]}
      urlTransform={(value) => value}
      components={{
        pre: ({ children }) => {
          const [element] = Children.toArray(children);
          const code = isValidElement<{
            className?: string;
            children?: ReactNode;
          }>(element)
            ? element.props
            : null;
          const source =
            code?.className === "language-html" &&
            typeof code.children === "string"
              ? code.children
              : null;
          return source ? (
            <div className="message-html-card">
              <button
                type="button"
                onClick={() =>
                  void actions.current.previewHtml(sessionId, source)
                }
              >
                Preview HTML
              </button>
              <pre>{children}</pre>
            </div>
          ) : (
            <pre>{children}</pre>
          );
        },
        img: ({ alt, src }) =>
          src && /^https?:\/\//i.test(src) ? (
            <button
              type="button"
              className="markdown-link"
              onClick={() =>
                void actions.current.openLink(sessionId, src)
              }
            >
              {alt
                ? "Open image: " + alt
                : "Open image in browser"}
            </button>
          ) : src && media ? (
            <MediaThumbnail
              sessionId={sessionId}
              target={{
                kind: "link",
                reference: src,
                messageId,
              }}
              label={alt || "Image from " + agent}
              onOpen={() =>
                void actions.current.openImage(sessionId, {
                  kind: "link",
                  reference: src,
                  messageId,
                })
              }
            />
          ) : (
            <span className="subtle">{alt || "Image"}</span>
          ),
        a: ({ children, href }) =>
          href ? (
            <button
              type="button"
              className="markdown-link"
              title={href}
              onClick={() =>
                void actions.current.openLink(sessionId, href, messageId)
              }
            >
              {children}
            </button>
          ) : (
            <span>{children}</span>
          ),
      }}
    >
      {content}
    </ReactMarkdown>
  );
});
const PlainReply = memo(ReadableReply);

export default function App() {
  const [attachments, setAttachments] = useState<
    { id: string; name: string; mime: string }[]
  >([]);
  const [selectedAttachments, setSelectedAttachments] = useState<string[]>([]);
  const attachmentSelection = useRef<string[]>([]);
  const [shortcuts, setShortcuts] = useState<{
    dictate?: string;
    anywhere?: string;
    desktopDictation?: string;
    stopAudio?: string;
    systemAudio?: string;
    autoSend?: string;
    review?: string;
    sendReview?: string;
    quick?: string;
    deep?: string;
  }>({});
  const [mcpConfig, setMcpConfig] = useState("");
  const [desktopThreads, setDesktopThreads] = useState<
    { id: string; title: string }[] | null
  >(null);
  const [desktopCursor, setDesktopCursor] = useState<string | null>(null);
  const [claudePicker, setClaudePicker] = useState<{
    id: string;
    profile: string;
    chats: {
      id: string;
      title: string;
      workspace: string;
      updatedAt: number;
    }[];
  } | null>(null);
  const [claudeSearch, setClaudeSearch] = useState("");
  const [claudeChoosing, setClaudeChoosing] = useState(false);
  const claudePickerVersion = useRef(0);
  const claudeChoiceLock = useRef(false);
  const [creatingDesktop, setCreatingDesktop] = useState(false);
  const desktopCreateLock = useRef(false);
  const [imagePreview, setImagePreview] = useState<ImagePreview | null>(null);
  const [sessions, setSessions] = useState<Session[]>([]);
  const [active, setActive] = useState<Session | null>(null);
  const [draft, setDraft] = useState("");
  const [composerMode, setComposerMode] = useState<"chat" | "codex" | "claude">(
    "chat",
  );
  const [commandDrafts, setCommandDrafts] = useState({ codex: "", claude: "" });
  const [commandChoices, setCommandChoices] = useState<
    { command: string; description: string }[]
  >([]);
  const [commandIndex, setCommandIndex] = useState(0);
  const [commandBusy, setCommandBusy] = useState(false);
  const commandLocked = useRef(false);
  const commandVersion = useRef(0);
  const suggestionVersion = useRef(0);
  const [commandContext, setCommandContext] = useState("");
  const [mcpReceipts, setMcpReceipts] = useState<Record<string, string>>({});
  const [consoles, setConsoles] = useState<InteractiveTerminalRoute[]>([]);
  const [consoleId, setConsoleId] = useState("");
  const [consoleVisible, setConsoleVisible] = useState(false);
  const [consoleClosing, setConsoleClosing] =
    useState<InteractiveTerminalRoute | null>(null);
  const [consoleStarting, setConsoleStarting] = useState(false);
  const consoleLock = useRef(false);
  const displayedConsole =
    consoles.find((entry) => entry.id === consoleId) ?? consoles[0];
  useEffect(() => {
    let mounted = true;
    void invoke<InteractiveTerminalRoute[]>("list_terminals")
      .then((entries) => {
        if (mounted)
          setConsoles((previous) => (previous.length ? previous : entries));
      })
      .catch(() => {});
    return () => {
      mounted = false;
    };
  }, []);
  const [commandDismissed, setCommandDismissed] = useState(true);
  const [decisionSending, setDecisionSending] = useState<string | null>(null);
  const decisionLock = useRef(false);
  const draftSave = useRef<ReturnType<typeof setTimeout> | null>(null);
  const pendingDraft = useRef<{ id: string; draft: SavedDraft } | null>(null);
  const draftWrites = useRef(Promise.resolve());
  const revisions = useRef(new Map<string, number>());
  const [agent, setAgent] = useState("codex");
  const voiceDraft = useRef<(text: string) => void>(() => {});
  const [nextRecipient, setNextRecipient] = useState<
    "reply" | "relay" | "discuss"
  >("reply");
  const [discussionRounds, setDiscussionRounds] = useState(5);
  // Models the Codex profile of the open discussion offers; null until Codex answers (or when
  // it is unavailable). Reloaded per discussion, since a linked Desktop chat may use its own.
  const [codexModels, setCodexModels] = useState<CodexModel[] | null>(null);
  const codexModelsKey = useRef<string | null>(null);
  const [catchUpOpen, setCatchUpOpen] = useState(false);
  const [highlights, setHighlights] = useState<
    { messageId: string; label: string }[]
  >([]);
  const lastVisit = useRef<string | null>(null);
  const [templates, setTemplates] = useState<string[] | null>(null);
  const [historyOpen, setHistoryOpen] = useState(false);
  const [showDiagnostics, setShowDiagnostics] = useState(false);
  const [approvals, setApprovals] = useState<
    {
      id: string;
      sessionId: string;
      agent?: string;
      title: string;
      method: string;
      details: unknown;
    }[]
  >([]);
  const [settings, setSettings] = useState<Preferences>({ theme: "dark" });
  function loadCodexModels() {
    const id = activeId.current;
    // The list depends on the Codex route this discussion's next request takes, so relinking
    // its Codex Desktop chat (or making a new one) asks Codex again.
    const key = [
      id ?? "",
      settings.codexPath ?? "",
      active?.desktopDraft ? "draft" : "",
      active?.providerSessions?.["codex-desktop"] ?? "",
      active?.routeBindings?.codex ?? "",
    ].join("|");
    if (codexModelsKey.current === key) return;
    codexModelsKey.current = key;
    setCodexModels(null);
    // Quietly: without Codex the picker keeps only the default model.
    void invoke<CodexModel[]>("codex_models", { id })
      .then((models) => {
        if (codexModelsKey.current === key) setCodexModels(models);
      })
      .catch(() => {
        if (codexModelsKey.current === key) codexModelsKey.current = null;
      });
  }
  // A stopped send belongs to its discussion; Send there shows it again while it still applies.
  useEffect(() => setBlockedSend(null), [active?.id]);
  useEffect(() => {
    if (agent !== "claude" || nextRecipient !== "reply") loadCodexModels();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [
    agent,
    nextRecipient,
    settings.codexPath,
    active?.id,
    active?.desktopDraft,
    active?.providerSessions?.["codex-desktop"],
    active?.routeBindings?.codex,
  ]);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [settingsSection, setSettingsSection] = useState<SettingsSection>();
  const [legacyPreferencesRevision, setLegacyPreferencesRevision] = useState(0);
  useEffect(() => {
    const off = listen("legacy-preferences-imported", () => {
      void Promise.all([
        invoke<Preferences>("get_settings"),
        invoke<typeof shortcuts>("get_shortcuts"),
      ]).then(([preferences, keys]) => {
        setSettings(preferences);
        setShortcuts(keys);
        setLegacyPreferencesRevision((revision) => revision + 1);
      }).catch((error) => setError(String(error)));
    });
    return () => void off.then((unlisten) => unlisten());
  }, []);
  const [startup, setStartup] = useState<{
    enabled: boolean;
    otherInstallation: boolean;
    legacyEntry?: boolean;
  } | null>(null);
  const [startupBusy, setStartupBusy] = useState(false);
  useEffect(() => {
    if (!settingsOpen) return;
    void invoke<NonNullable<typeof startup>>("get_startup")
      .then(setStartup)
      .catch(() => setStartup(null));
  }, [settingsOpen]);
  const [appearanceSchema, setAppearanceSchema] =
    useState<AppearanceSchema | null>(null);
  const [appearanceSchemaError, setAppearanceSchemaError] = useState("");
  useEffect(() => {
    if (!settingsOpen || appearanceSchema) return;
    let current = true;
    void invoke<AppearanceSchema>("get_appearance_schema")
      .then((schema) => {
        if (current) setAppearanceSchema(schema);
      })
      .catch((error) => {
        if (current) setAppearanceSchemaError(String(error));
      });
    return () => {
      current = false;
    };
  }, [settingsOpen, appearanceSchema]);
  const [error, setError] = useState("");
  const [explorer, setExplorer] = useState<{
    scope: string;
    value: ExplorerRoots;
  } | null>(null);
  const [preview, setPreview] = useState<FilePreview | null>(null);
  const [previewAgent, setPreviewAgent] = useState<"codex" | "claude">("codex");
  const [askingPreview, setAskingPreview] = useState(false);
  const [previewWidth, setPreviewWidth] = useState<number | null>(null);
  const [previewMaximized, setPreviewMaximized] = useState(false);
  const previewDrag = useRef<{
    pointer: number;
    x: number;
    width: number;
  } | null>(null);
  const previewAskLock = useRef(false);
  const composerInput = useRef<HTMLTextAreaElement>(null);
  const [left, setLeft] = useState(true);
  const [right, setRight] = useState(true);
  const [search, setSearch] = useState("");
  const [folderLayout, setFolderLayout] = useState<FolderLayout>({
    revision: 0,
    folders: {},
    rooms: {},
  });
  const [visibleRows, setVisibleRows] = useState<{
    query: string;
    rows: DiscussionRow[];
  }>();
  const treeQuery = search.trim();
  const treeRevision = JSON.stringify(sessions.map((session) => [
    session.id,
    session.title,
    session.updatedAt,
    session.messages.length,
    session.messages.at(-1)?.status,
  ]));
  useEffect(() => {
    let cancelled = false;
    const timer = setTimeout(() => {
      void invoke<DiscussionRow[]>("discussion_rows", { query: treeQuery })
        .then((rows) => {
          if (!cancelled) setVisibleRows({ query: treeQuery, rows });
        })
        .catch((error) => {
          if (!cancelled) {
            setVisibleRows({ query: treeQuery, rows: [] });
            setError(String(error));
          }
        });
    }, treeQuery ? 180 : 40);
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [treeQuery, treeRevision, folderLayout.revision]);
  const [folderEditor, setFolderEditor] = useState<{
    id?: string;
    parent: string | null;
  } | null>(null);
  const [sending, setSending] = useState(false);
  const [steering, setSteering] = useState(false);
  const [steerStatus, setSteerStatus] = useState("");
  const draftText = useRef("");
  draftText.current = draft;
  const [captureSource, setCaptureSource] = useState<"microphone" | "system">(
    "microphone",
  );
  const [keyPresent, setKeyPresent] = useState(false);
  const [newKey, setNewKey] = useState("");
  const [questionMode, setQuestionMode] = useState<"short" | "long" | null>(
    null,
  );
  const shownQuestionMode = useRef(questionMode);
  shownQuestionMode.current = questionMode;
  const [questionText, setQuestionText] = useState("");
  const [questionBusy, setQuestionBusy] = useState(false);
  const [questionAnswer, setQuestionAnswer] = useState("");
  const [history, setHistory] = useState<{
    summary?: string | null;
    exchanges: { question: string; answer: string }[];
  }>({ exchanges: [] });
  const [audioOpen, setAudioOpen] = useState(false);
  const [batchTimestamps, setBatchTimestamps] = useState(false);
  const [batchRows, setBatchRows] = useState<
    { name: string; text?: string; subtitles?: string; error?: string }[]
  >([]);
  const [batchIndex, setBatchIndex] = useState<number | null>(null);
  const batchProcessing = useRef(false);
  const [voiceMode, setVoiceMode] = useState(false);
  // The composer's Options panel: other agent's model and tools.
  const [optionsOpen, setOptionsOpen] = useState(
    () => localStorage.getItem("trayvora.composerOptions") === "open",
  );
  useEffect(() => {
    localStorage.setItem("trayvora.composerOptions", optionsOpen ? "open" : "closed");
  }, [optionsOpen]);
  // The panel under the toolbar that picks the Codex and Claude chats (C# "header").
  const [headerCollapsed, setHeaderCollapsed] = useState(
    () => localStorage.getItem("trayvora.headerCollapsed") === "true",
  );
  useEffect(() => {
    localStorage.setItem("trayvora.headerCollapsed", String(headerCollapsed));
  }, [headerCollapsed]);
  const [headerEditor, setHeaderEditor] = useState<"codex" | "claude" | null>(null);
  const [discussionMic, setDiscussionMic] = useState(false);
  const [discussionMicBusy, setDiscussionMicBusy] = useState(false);
  const [audioText, setAudioText] = useState("");
  const [audioBusy, setAudioBusy] = useState(false);
  const [audioStatus, setAudioStatus] = useState("");
  const [recording, setRecording] = useState(false);
  const [paneWidths, setPaneWidths] = useState<{
    sessions?: number;
    files?: number;
  }>({});
  // Message box height while its divider is dragged; saved as composerHeight when released.
  const [composerHeight, setComposerHeight] = useState<number>();
  // The window height: a message box sized in pixels shrinks with it, so the buttons under the
  // box stay on screen when the window gets shorter.
  const [viewportHeight, setViewportHeight] = useState(() => window.innerHeight);
  useEffect(() => {
    const resized = () => setViewportHeight(window.innerHeight);
    window.addEventListener("resize", resized);
    return () => window.removeEventListener("resize", resized);
  }, []);
  // Model and effort picked before the first message; applied to the discussion it creates.
  const [pendingOptions, setPendingOptions] = useState<AgentOptions>({});
  const audioVersion = useRef(0);
  const [renaming, setRenaming] = useState<Session | null>(null);
  const [newTitle, setNewTitle] = useState("");
  const activeId = useRef<string | null>(null);
  const recoveryActivation = useRef(Promise.resolve());
  const recoveryGeneration = useRef(0);
  const selectVersion = useRef(0);
  const rootsVersion = useRef(0);
  const explorerScopeRef = useRef("");
  const previewVersion = useRef(0);
  const eventVersions = useRef(new Map<string, number>());
  const deleted = useRef(new Set<string>());
  const scroll = useRef<HTMLDivElement>(null);
  const following = useRef(true);
  const creating = useRef<Promise<{ session: Session; applied: boolean } | null> | null>(null);
  const savingSettings = useRef(new Set<Promise<unknown>>());
  const unsavedSettings = useRef(new Map<string, Set<string>>());
  // A send stopped by a refused settings change: shown until that setting is saved, or the user
  // chooses to send with the previous settings.
  const [blockedSend, setBlockedSend] = useState<{
    targets: string[];
    intent: "automatic" | "queue";
  } | null>(null);
  const replyActions = useRef<ReplyActions>({
    previewHtml: () => undefined,
    openLink: () => undefined,
    openImage: () => undefined,
  });

  async function run<T>(
    name: string,
    args?: Record<string, unknown>,
  ): Promise<T | undefined> {
    try {
      return await invoke<T>(name, args);
    } catch (reason) {
      setError(String(reason));
      return undefined;
    }
  }

  function upsert(session: Session) {
    if (
      deleted.current.has(session.id) ||
      (session.revision !== undefined &&
        session.revision < (revisions.current.get(session.id) ?? -1))
    )
      return;
    if (session.revision !== undefined)
      revisions.current.set(session.id, session.revision);
    setSessions((old) => [
      session,
      ...old.filter((item) => item.id !== session.id),
    ]);
  }

  function activate(session: Session) {
    if (activeId.current !== session.id) {
      claudePickerVersion.current++;
      setClaudePicker(null);
      setAttachments([]);
    }
    setSteerStatus("");
    activeId.current = session.id;
    following.current = true;
    setActive(session);
    setDraft(session.draft?.text ?? "");
    setAttachmentSelection(session.draft?.attachmentIds ?? []);
    setAgent(session.draft?.recipient ?? "codex");
    setNextRecipient(session.draft?.delivery.next ?? "reply");
    setDiscussionRounds(session.draft?.delivery.rounds ?? 5);
    setPreview(null);
    setImagePreview(null);
    previewVersion.current++;
  }

  useEffect(() => {
    const incoming = listen<{
      id: string;
      sessionId: string;
      agent?: string;
      title: string;
      method: string;
      details: unknown;
    }>("provider-approval", ({ payload }) =>
      setApprovals((old) =>
        old.some((item) => item.id === payload.id) ? old : [...old, payload],
      ),
    );
    const resolved = listen<{ id: string }>(
      "provider-approval-resolved",
      ({ payload }) =>
        setApprovals((old) => old.filter((item) => item.id !== payload.id)),
    );
    return () => {
      void incoming.then((off) => off());
      void resolved.then((off) => off());
    };
  }, []);
  async function answerApproval(id: string, approved: boolean) {
    const result = await run<null>("answer_approval", { id, approved });
    if (result !== undefined)
      setApprovals((old) => old.filter((item) => item.id !== id));
  }
  async function resolveDecision(messageId: string, optionIndex: number) {
    const id = activeId.current;
    if (!id || decisionLock.current) return;
    decisionLock.current = true;
    setDecisionSending(messageId);
    try {
      const session = await run<Session>("resolve_decision", {
        id,
        messageId,
        optionIndex,
      });
      if (!session || deleted.current.has(id)) return;
      if (
        session.revision !== undefined &&
        session.revision < (revisions.current.get(id) ?? -1)
      )
        return;
      upsert(session);
      if (activeId.current === id) setActive(session);
    } finally {
      decisionLock.current = false;
      setDecisionSending(null);
    }
  }
  async function queueAction(command: string, args: Record<string, unknown>) {
    const id = activeId.current;
    if (!id) return;
    const result = await run<Session>(command, { id, ...args });
    if (result && (result.revision ?? 0) >= (revisions.current.get(id) ?? 0)) {
      upsert(result);
      if (activeId.current === id) {
        const retried = result.queue?.find(
          (entry) => entry.id === args.entryId,
        );
        if (command === "retry_unsent" && !retried?.decisionRoute)
          activate(result);
        else setActive(result);
      }
    }
  }

  function flushDraft() {
    if (draftSave.current) clearTimeout(draftSave.current);
    const pending = pendingDraft.current;
    pendingDraft.current = null;
    if (pending) {
      draftWrites.current = draftWrites.current.then(async () => {
        await run<Session>("set_draft", pending);
      });
    }
    return draftWrites.current;
  }

  function saveDraft(text: string, change: Partial<SavedDraft> = {}) {
    setDraft(text);
    if (draftSave.current) clearTimeout(draftSave.current);
    const id = active?.id;
    if (!id || id !== activeId.current) return;
    const snapshot: SavedDraft = {
      text,
      recipient: agent,
      delivery: { next: nextRecipient, rounds: discussionRounds },
      attachmentIds: attachmentSelection.current,
      ...change,
    };
    if (snapshot.recipient === "both")
      snapshot.delivery = { ...snapshot.delivery, next: "reply" };
    pendingDraft.current = { id, draft: snapshot };
    draftSave.current = setTimeout(() => void flushDraft(), 250);
  }
  const latestSaveDraft = useRef(saveDraft);
  latestSaveDraft.current = saveDraft;
  function setAttachmentSelection(ids: string[]) {
    attachmentSelection.current = ids;
    setSelectedAttachments(ids);
  }
  function saveAttachmentSelection(ids: string[], text = draftText.current) {
    setAttachmentSelection(ids);
    latestSaveDraft.current(text, { attachmentIds: ids });
  }
  voiceDraft.current = (text) =>
    saveDraft([draftText.current.trimEnd(), text].filter(Boolean).join("\n\n"));
  useEffect(() => {
    void invoke("set_voice_target", {
      id: active?.id ?? null,
      recipient: agent,
      voiceMode,
    }).catch((error) => setError(String(error)));
  }, [active?.id, agent, voiceMode]);
  async function refresh() {
    const value = await run<Session[]>("list_sessions");
    if (value)
      setSessions(value.filter((session) => !deleted.current.has(session.id)));
  }

  useEffect(() => {
    void invoke("confirm_update_boot").catch((error) =>
      setError(String(error)),
    );
    void refresh();
    void refreshFolders();
    void run<Preferences>("get_settings").then(
      (value) => value && setSettings(value),
    );
    const off = listen<Session>("session-updated", ({ payload }) => {
      if (
        deleted.current.has(payload.id) ||
        (payload.revision !== undefined &&
          payload.revision < (revisions.current.get(payload.id) ?? -1))
      )
        return;
      eventVersions.current.set(
        payload.id,
        (eventVersions.current.get(payload.id) ?? 0) + 1,
      );
      upsert(payload);
      if (activeId.current === payload.id) setActive(payload);
    });
    return () => {
      void off.then((unlisten) => unlisten());
    };
  }, []);

  useEffect(() => {
    const media = matchMedia("(prefers-color-scheme: dark)");
    const apply = () => {
      const theme =
        settings.theme === "system"
          ? media.matches
            ? "dark"
            : "light"
          : settings.theme;
      applyAppearance(theme, settings.appearance);
    };
    apply();
    media.addEventListener("change", apply);
    return () => media.removeEventListener("change", apply);
  }, [settings.theme, settings.appearance]);

  useLayoutEffect(() => {
    if (following.current && scroll.current)
      scroll.current.scrollTop = scroll.current.scrollHeight;
  }, [active]);

  const readinessScope = JSON.stringify([
    active?.id ?? null,
    active?.workspace,
    active?.providerSessions,
    active?.desktopDraft,
    active?.claudeBinding,
    active?.claudeRunProfile,
    settings.codexPath,
    settings.claudePath,
    settings.claudeProfile,
  ]);
  const readinessScopeRef = useRef(readinessScope);
  readinessScopeRef.current = readinessScope;
  const [readiness, setReadiness] = useState<{
    scope: string;
    rows: AccountRow[];
  } | null>(null);
  const [readinessError, setReadinessError] = useState("");
  const [accountLogin, setAccountLogin] = useState<
    { scope: string; agent: AccountAgent; routeId: string }[]
  >([]);
  const [signingOut, setSigningOut] = useState<
    Partial<Record<AccountAgent, boolean>>
  >({});
  const readinessVersion = useRef(0);
  const accountLoginLocks = useRef(new Set<string>());
  const pendingAccounts: AccountRow[] = (
    ["codex", "claude"] as AccountAgent[]
  ).map((agent) => ({
    agent,
    routeId: "",
    profileLabel: "Checking active account route…",
    status: {
      state: "checking",
      summary: "Checking the account for this discussion.",
    },
  }));
  const accounts = pendingAccounts.map(
    (row) =>
      (readiness?.scope === readinessScope &&
        readiness.rows.find((next) => next.agent === row.agent)) ||
      row,
  );
  async function checkAccounts(
    agent?: AccountAgent,
    refresh = false,
    keepError = false,
  ) {
    const scope = readinessScopeRef.current;
    const version = ++readinessVersion.current;
    try {
      const rows = await invoke<AccountRow[]>("agent_readiness", {
        id: activeId.current,
        agent: agent ?? null,
        refresh,
      });
      if (
        scope !== readinessScopeRef.current ||
        version !== readinessVersion.current
      )
        return;
      setReadiness((previous) => ({
        scope,
        rows: agent
          ? (previous?.scope === scope ? previous.rows : pendingAccounts).map(
              (row) => rows.find((next) => next.agent === row.agent) ?? row,
            )
          : rows,
      }));
      if (!keepError) setReadinessError("");
    } catch (error) {
      if (
        scope !== readinessScopeRef.current ||
        version !== readinessVersion.current
      )
        return;
      setReadinessError(String(error));
      setReadiness((previous) =>
        previous?.scope === scope
          ? previous
          : {
              scope,
              rows: (["codex", "claude"] as AccountAgent[]).map((agent) => ({
                agent,
                routeId: "",
                profileLabel: "Account route unavailable",
                status: {
                  state: "unknown",
                  summary:
                    "Account status could not be checked. Refresh to try again.",
                },
              })),
            },
      );
    }
  }
  useEffect(() => {
    setReadinessError("");
    void checkAccounts();
    const onVisible = () => {
      if (document.visibilityState === "visible") void checkAccounts();
    };
    const timer = setInterval(onVisible, 30_000);
    document.addEventListener("visibilitychange", onVisible);
    return () => {
      clearInterval(timer);
      document.removeEventListener("visibilitychange", onVisible);
    };
  }, [readinessScope]);
  async function signInAccount(agent: AccountAgent) {
    const scope = readinessScopeRef.current;
    const row = accounts.find((row) => row.agent === agent);
    const lockKey = scope + agent;
    if (!row?.routeId || accountLoginLocks.current.has(lockKey)) return;
    accountLoginLocks.current.add(lockKey);
    const login = { scope, agent, routeId: row.routeId };
    setAccountLogin((previous) => [...previous, login]);
    setReadinessError("");
    try {
      const result = await invoke<AccountRow>("begin_account_login", {
        id: activeId.current,
        agent,
        routeId: row.routeId,
      });
      if (scope === readinessScopeRef.current) {
        setReadiness((previous) =>
          previous?.scope === scope
            ? {
                scope,
                rows: previous.rows.map((item) =>
                  item.agent === agent ? result : item,
                ),
              }
            : previous,
        );
      }
    } catch (error) {
      if (scope === readinessScopeRef.current) setReadinessError(String(error));
    } finally {
      accountLoginLocks.current.delete(lockKey);
      setAccountLogin((previous) => previous.filter((item) => item !== login));
      if (scope === readinessScopeRef.current)
        void checkAccounts(agent, true, true);
    }
  }
  async function signOutAccount(agent: AccountAgent) {
    const scope = readinessScopeRef.current;
    const row = accounts.find((row) => row.agent === agent);
    const lockKey = scope + agent;
    if (!row?.routeId || accountLoginLocks.current.has(lockKey)) return;
    accountLoginLocks.current.add(lockKey);
    setSigningOut((previous) => ({ ...previous, [agent]: true }));
    setReadinessError("");
    try {
      const result = await invoke<AccountRow>("account_sign_out", {
        id: activeId.current,
        agent,
        routeId: row.routeId,
      });
      if (scope === readinessScopeRef.current)
        setReadiness((previous) =>
          previous?.scope === scope
            ? {
                scope,
                rows: previous.rows.map((item) =>
                  item.agent === agent ? result : item,
                ),
              }
            : previous,
        );
    } catch (error) {
      if (scope === readinessScopeRef.current) setReadinessError(String(error));
    } finally {
      accountLoginLocks.current.delete(lockKey);
      setSigningOut((previous) => ({ ...previous, [agent]: false }));
      if (scope === readinessScopeRef.current)
        void checkAccounts(agent, true, true);
    }
  }
  async function cancelAccountLogin(agent: AccountAgent) {
    const scope = readinessScopeRef.current;
    const login = accountLogin.find(
      (item) => item.scope === scope && item.agent === agent,
    );
    if (!login) return;
    try {
      await invoke("cancel_account_login", { agent, routeId: login.routeId });
    } catch (error) {
      if (scope === readinessScopeRef.current) setReadinessError(String(error));
    }
  }

  const explorerScope = JSON.stringify([
    active?.id,
    active?.workspace,
    active?.explorerFolders ?? [],
    active?.providerSessions?.["codex-desktop"],
    active?.claudeBinding?.workspace,
    settings.codexPath,
  ]);
  explorerScopeRef.current = explorerScope;
  const explorerData =
    explorer?.scope === explorerScope ? explorer.value : null;
  const workspaceRoots = explorerData?.roots ?? [];
  const explorerRevision = active?.messages
    .filter(
      (message) => message.role === "assistant" && message.status !== "running",
    )
    .at(-1)?.id;

  async function loadExplorerRoots(refresh = false) {
    const id = activeId.current;
    if (!id) return;
    const scope = explorerScopeRef.current;
    const version = ++rootsVersion.current;
    try {
      const value = await invoke<ExplorerRoots>("explorer_roots", {
        id,
        refresh,
      });
      if (
        activeId.current === id &&
        scope === explorerScopeRef.current &&
        version === rootsVersion.current
      )
        setExplorer({ scope, value });
    } catch (error) {
      if (
        activeId.current === id &&
        scope === explorerScopeRef.current &&
        version === rootsVersion.current
      )
        setExplorer((previous) => ({
          scope,
          value: {
            roots: previous?.scope === scope ? previous.value.roots : [],
            warnings: [String(error)],
          },
        }));
    }
  }

  async function chooseExplorerFolder() {
    const version = selectVersion.current;
    let id = activeId.current;
    const path = await open({ directory: true, multiple: false });
    if (typeof path !== "string" || version !== selectVersion.current) return;
    if (!id) {
      await create();
      id = activeId.current;
      if (!id || selectVersion.current !== version + 1) return;
    }
    const session = await run<Session>("add_explorer_folder", { id, path });
    if (session) {
      upsert(session);
      if (activeId.current === id) setActive(session);
    }
  }

  async function removeExplorerFolder(rootId: string) {
    const id = activeId.current;
    if (!id) return;
    const session = await run<Session>("remove_explorer_folder", {
      id,
      rootId,
    });
    if (session) {
      upsert(session);
      if (activeId.current === id) setActive(session);
      // A shared Explorer folder leaves every discussion without changing this one.
      if (activeId.current === id) void loadExplorerRoots();
    }
  }

  useEffect(() => {
    const generation = ++recoveryGeneration.current;
    const id = active?.id ?? null;
    recoveryActivation.current = recoveryActivation.current
      .then(async () => {
        if (generation !== recoveryGeneration.current) return;
        await invoke("set_recovery_session", { id });
      })
      .catch(() => {});
    return () => {
      const closingGeneration = ++recoveryGeneration.current;
      recoveryActivation.current = recoveryActivation.current
        .then(async () => {
          if (closingGeneration !== recoveryGeneration.current) return;
          await invoke("set_recovery_session", { id: null });
        })
        .catch(() => {});
    };
  }, [active?.id]);

  useEffect(() => {
    rootsVersion.current++;
    previewVersion.current++;
    setPreview(null);
    if (active?.id) void loadExplorerRoots();
  }, [explorerScope]);

  const commandInput =
    composerMode === "chat" ? "" : commandDrafts[composerMode];

  function changeComposerMode(mode: "chat" | "codex" | "claude") {
    commandVersion.current++;
    suggestionVersion.current++;
    setCommandContext("");
    setComposerMode(mode);
    setCommandChoices([]);
    setCommandIndex(0);
    setCommandDismissed(true);
  }

  function editCommand(value: string) {
    if (composerMode === "chat") return;
    commandVersion.current++;
    suggestionVersion.current++;
    setCommandContext("");
    setCommandChoices([]);
    setCommandDrafts((previous) => ({ ...previous, [composerMode]: value }));
    setCommandDismissed(false);
  }

  useEffect(() => {
    if (!commandLocked.current) commandVersion.current++;
    suggestionVersion.current++;
    setCommandContext("");
    setCommandChoices([]);
    setCommandDismissed(true);
  }, [active?.id]);

  useEffect(() => {
    const version = ++suggestionVersion.current;
    if (commandLocked.current) return;
    if (
      composerMode === "chat" ||
      commandDismissed ||
      !commandInput.startsWith("/")
    ) {
      setCommandChoices([]);
      return;
    }
    const delay = setTimeout(() => {
      void run<{ command: string; description: string }[]>(
        "command_suggestions",
        { agent: composerMode, input: commandInput },
      ).then((value) => {
        if (value && version === suggestionVersion.current) {
          setCommandChoices(value);
          setCommandIndex(0);
        }
      });
    }, 90);
    return () => clearTimeout(delay);
  }, [composerMode, commandInput, commandDismissed]);

  function insertCommand(command: string) {
    if (composerMode === "chat") return;
    commandVersion.current++;
    suggestionVersion.current++;
    setCommandContext("");
    setCommandDrafts((previous) => ({ ...previous, [composerMode]: command }));
    setCommandChoices([]);
    setCommandDismissed(true);
  }

  async function startConsole(
    provider: AccountAgent | "powershell",
    receipt?: string,
  ) {
    if (consoleLock.current) return;
    consoleLock.current = true;
    setConsoleStarting(true);
    const selection = selectVersion.current;
    try {
      let id = activeId.current;
      if (!id) {
        if (receipt) return;
        const room = await run<Session>("create_session");
        if (!room) return;
        upsert(room);
        if (selection !== selectVersion.current) return;
        activate(room);
        id = room.id;
      }
      const opened = await run<InteractiveTerminalRoute>("open_terminal", {
        id,
        agent: provider,
        receipt: receipt ?? null,
        cols: 96,
        rows: 24,
      });
      if (opened) {
        setConsoles((previous) => [...previous, opened]);
        setConsoleId(opened.id);
        setConsoleVisible(true);
        setConsoleClosing(null);
      }
    } finally {
      consoleLock.current = false;
      setConsoleStarting(false);
    }
  }

  async function closeConsole(terminal: InteractiveTerminalRoute) {
    try {
      await invoke("close_terminal", {
        terminalId: terminal.id,
        scope: terminal.scope,
      });
      setConsoles((previous) =>
        previous.filter((entry) => entry.id !== terminal.id),
      );
      setConsoleClosing(null);
    } catch (error) {
      setError(String(error));
    }
  }

  async function runCommand() {
    if (
      composerMode === "chat" ||
      commandLocked.current ||
      !commandInput.trim()
    )
      return;
    const provider = composerMode;
    const input = commandInput.trim();
    const selected = selectVersion.current;
    const version = ++commandVersion.current;
    suggestionVersion.current++;
    setCommandContext("");
    let id = activeId.current;
    commandLocked.current = true;
    setCommandBusy(true);
    setCommandChoices([]);
    setCommandDismissed(true);
    try {
      await flushDraft();
      if (!id) {
        const created = await run<Session>("create_session");
        if (!created) return;
        upsert(created);
        if (selected !== selectVersion.current) return;
        id = created.id;
        activeId.current = id;
        setActive(created);
      }
      const result = await run<{
        action: "output" | "choices" | "resume";
        text?: string;
        session?: Session;
        mcpReceipt?: string;
      }>("run_provider_command", { id, agent: provider, input });
      if (!result) return;
      const mcpMessage = result.session?.messages.at(-1);
      if (mcpMessage && result.mcpReceipt) {
        const receipt = result.mcpReceipt;
        setMcpReceipts((previous) => ({
          ...Object.fromEntries(Object.entries(previous).slice(-31)),
          [mcpMessage.id]: receipt,
        }));
      }
      if (result.session && !deleted.current.has(id)) {
        const fresh =
          result.session.revision === undefined ||
          result.session.revision >= (revisions.current.get(id) ?? -1);
        if (fresh) {
          upsert(result.session);
          if (activeId.current === id) setActive(result.session);
        }
      }
      if (
        activeId.current !== id ||
        selected !== selectVersion.current ||
        version !== commandVersion.current
      )
        return;
      if (result.action === "choices") {
        setCommandContext(result.text ?? "");
        const value = await run<{ command: string; description: string }[]>(
          "command_suggestions",
          { agent: provider, input: input + " " },
        );
        if (value && version === commandVersion.current) {
          setCommandChoices(value);
          setCommandIndex(0);
        }
      } else {
        setCommandDrafts((previous) => ({ ...previous, [provider]: "" }));
        if (result.action === "resume") {
          if (provider === "codex") await findDesktop();
          else await findClaude();
        }
      }
    } finally {
      commandLocked.current = false;
      setCommandBusy(false);
    }
  }
  async function create(parent: string | null = null) {
    const version = ++selectVersion.current;
    await flushDraft();
    const session = await run<Session>("create_session", { parent });
    if (session) {
      upsert(session);
      if (parent) await refreshFolders();
      if (version === selectVersion.current) activate(session);
    }
  }

  async function select(id: string) {
    const version = ++selectVersion.current;
    await flushDraft();
    if (version !== selectVersion.current) return;
    const session = await run<Session>("get_session", { id });
    if (session && version === selectVersion.current) activate(session);
  }

  async function prepareReview(messageId: string) {
    const id = activeId.current;
    if (!id) return;
    const version = selectVersion.current;
    await flushDraft();
    if (activeId.current !== id || selectVersion.current !== version) return;
    const session = await run<Session>("draft_peer_review", { id, messageId });
    if (
      session &&
      activeId.current === id &&
      selectVersion.current === version
    ) {
      upsert(session);
      activate(session);
      setComposerMode("chat");
      requestAnimationFrame(() => composerInput.current?.focus());
    }
  }

  async function switchAside(
    command: "open_aside" | "return_from_aside",
    messageId?: string,
  ) {
    const id = activeId.current;
    if (!id) return;
    const version = ++selectVersion.current;
    await flushDraft();
    if (activeId.current !== id || selectVersion.current !== version) return;
    const session = await run<Session>(command, { id, messageId });
    if (session) {
      upsert(session);
      if (activeId.current === id && selectVersion.current === version) {
        activate(session);
        requestAnimationFrame(() => composerInput.current?.focus());
      }
    }
  }

  function openRequestHistory() {
    setHistoryOpen(true);
  }

  async function exportMarkdown(id: string) {
    try {
      const path = await saveFile({
        defaultPath: "trayvora-discussion.md",
        filters: [{ name: "Markdown", extensions: ["md"] }],
      });
      if (path) await invoke("export_discussion_markdown", { id, path });
    } catch (error) {
      setError(String(error));
    }
  }

  async function importSession() {
    const path = await open({
      multiple: false,
      filters: [{ name: "Discussion JSON", extensions: ["json"] }],
    });
    if (typeof path !== "string") return;
    const version = ++selectVersion.current;
    const session = await run<Session>("import_session", { path });
    if (session) {
      upsert(session);
      if (version === selectVersion.current) activate(session);
    }
  }

  useEffect(() => {
    const id = active?.id ?? null;
    if (id === lastVisit.current) return;
    lastVisit.current = id;
    setCatchUpOpen(false);
    setHighlights([]);
    if (id)
      void run<typeof highlights>("visit_discussion", { id }).then((value) => {
        if (value && activeId.current === id) setHighlights(value);
      });
  }, [active?.id]);

  useEffect(() => {
    setAttachments([]);
    const id = active?.id;
    const version = selectVersion.current;
    if (id)
      void run<typeof attachments>("list_attachments", { id }).then((value) => {
        if (
          value &&
          activeId.current === id &&
          selectVersion.current === version
        )
          setAttachments((old) => mergeAttachments(value, old));
      });
  }, [active?.id]);
  useEffect(() => {
    void run<typeof shortcuts>("get_shortcuts").then(
      (value) => value && setShortcuts(value),
    );
    const changed = listen<Preferences>(
      "appearance-settings-changed",
      ({ payload }) => setSettings(payload),
    );
    const voice = listen<{ phase: string; text?: string }>(
      "voice-shortcut",
      ({ payload }) => {
        setDiscussionMic(payload.phase === "recording");
        setDiscussionMicBusy(payload.phase === "transcribing");
        const labels: Record<string, string> = {
          recording: "Recording from global shortcut…",
          transcribing: "Transcribing…",
          finished: "Transcript ready.",
          nospeech: "No speech detected.",
          draft: "The destination changed. Your transcript was kept as a draft.",
          error: "Shortcut action failed.",
        };
        setAudioStatus(labels[payload.phase] ?? "");
        if (
          (payload.phase === "finished" || payload.phase === "draft") &&
          payload.text
        )
          voiceDraft.current(payload.text);
        if (payload.phase === "error" && payload.text) setError(payload.text);
      },
    );
    const notificationsError = listen<string>(
      "windows-notification-error",
      ({ payload }) => setError(payload),
    );
    const powerState = listen<boolean>(
      "power-audio-state",
      ({ payload: suspended }) => {
        setRecording(false);
        setDiscussionMic(false);
        setDiscussionMicBusy(false);
        if (!batchProcessing.current) setAudioBusy(false);
        setAudioStatus(
          suspended
            ? "Audio cancelled for Windows sleep."
            : "Audio is ready after Windows resume.",
        );
      },
    );
    const trayOpen = listen<string>("tray-open", ({ payload }) => {
      if (payload === "quick" || payload === "deep")
        void openQuestions(payload === "quick" ? "short" : "long");
      if (payload === "settings" || payload === "updates") {
        setSettingsSection(payload === "updates" ? "updates" : undefined);
        setSettingsOpen(true);
      }
      if (payload === "accounts") {
        setSettingsSection("agentAccounts");
        setSettingsOpen(true);
      }
      if (payload === "history") setHistoryOpen(true);
    });
    const batchProgress = listen<{
      index: number;
      total: number;
      name: string;
    }>("audio-batch-progress", ({ payload }) => {
      if (batchProcessing.current)
        setAudioStatus(
          `Transcribing ${payload.index} of ${payload.total} · ${payload.name}`,
        );
    });
    const speechError = listen<{ id: string; error: string }>(
      "discussion-speech-error",
      ({ payload }) => {
        if (payload.id === activeId.current) setError(payload.error);
      },
    );
    return () => {
      void changed.then((off) => off());
      void voice.then((off) => off());
      void speechError.then((off) => off());
      void batchProgress.then((off) => off());
      void trayOpen.then((off) => off());
      void powerState.then((off) => off());
      void notificationsError.then((off) => off());
    };
  }, []);
  useEffect(
    () => () => {
      if (imagePreview) URL.revokeObjectURL(imagePreview.src);
    },
    [imagePreview],
  );
  useEffect(() => {
    if (!preview?.line || !preview.snapshot || preview.mode !== "source")
      return;
    const number = preview.line - (preview.snapshot.firstLine ?? 1);
    if (!Number.isSafeInteger(number) || number < 0) return;
    const frame = requestAnimationFrame(() => {
      document
        .querySelector(
          `[data-preview-code][data-side="source"][data-row="${number}"]`,
        )
        ?.scrollIntoView({ block: "center" });
    });
    return () => cancelAnimationFrame(frame);
  }, [preview?.line, preview?.snapshot, preview?.mode]);

  async function findClaude() {
    const id = activeId.current;
    if (!id) return;
    const version = ++claudePickerVersion.current;
    const value = await run<{
      chats: {
        id: string;
        title: string;
        workspace: string;
        updatedAt: number;
      }[];
      profile: string;
    }>("list_claude_chats");
    if (
      value &&
      version === claudePickerVersion.current &&
      activeId.current === id &&
      !deleted.current.has(id)
    ) {
      setClaudeSearch("");
      setClaudePicker({ id, ...value });
    }
  }

  function linkClaude(chatId: string | null) {
    return trackSave("claude-chat", linkClaudeNow(chatId));
  }
  async function linkClaudeNow(chatId: string | null): Promise<SaveResult> {
    const picker = claudePicker;
    if (!picker || claudeChoiceLock.current || activeId.current !== picker.id)
      return;
    claudeChoiceLock.current = true;
    setClaudeChoosing(true);
    try {
      const result = await run<Session>("link_claude_chat", {
        id: picker.id,
        chatId,
        profile: picker.profile,
      });
      if (!result) return { id: picker.id, ok: false };
      if (deleted.current.has(picker.id)) return;
      if (
        result.revision !== undefined &&
        result.revision < (revisions.current.get(result.id) ?? -1)
      )
        return { id: picker.id, ok: true };
      upsert(result);
      if (activeId.current === picker.id) setActive(result);
      setClaudePicker((open) => (open?.id === picker.id ? null : open));
      return { id: picker.id, ok: true };
    } finally {
      claudeChoiceLock.current = false;
      setClaudeChoosing(false);
    }
  }

  async function findDesktop(cursor: string | null = null) {
    const value = await run<{
      threads: { id: string; title: string }[];
      nextCursor?: string | null;
    }>("list_desktop_threads", { cursor });
    if (value) {
      setDesktopThreads((old) =>
        cursor ? [...(old ?? []), ...value.threads] : value.threads,
      );
      setDesktopCursor(value.nextCursor ?? null);
    }
  }
  function createDesktop() {
    return trackSave("codex-chat", createDesktopNow());
  }
  async function createDesktopNow(): Promise<SaveResult> {
    const id = activeId.current;
    if (!id || desktopCreateLock.current) return;
    const selectedVersion = selectVersion.current;
    desktopCreateLock.current = true;
    setCreatingDesktop(true);
    try {
      await flushDraft();
      const value = await run<Session>("create_desktop_thread", { id });
      if (!value) return { id, ok: false };
      if (deleted.current.has(id)) return;
      if (
        value.revision !== undefined &&
        value.revision < (revisions.current.get(id) ?? -1)
      )
        return { id, ok: true };
      upsert(value);
      if (
        activeId.current === id &&
        selectedVersion === selectVersion.current
      ) {
        setActive(value);
        setDesktopThreads(null);
      }
      return { id, ok: true };
    } finally {
      desktopCreateLock.current = false;
      setCreatingDesktop(false);
    }
  }
  function linkDesktop(threadId: string | null) {
    return trackSave("codex-chat", linkDesktopNow(threadId));
  }
  async function linkDesktopNow(threadId: string | null): Promise<SaveResult> {
    if (!active) return;
    const id = active.id;
    const value = await run<Session>("link_desktop_thread", { id, threadId });
    if (value) {
      upsert(value);
      if (activeId.current === id) setActive(value);
      setDesktopThreads(null);
    }
    return { id, ok: Boolean(value) };
  }
  async function addAttachments() {
    const id = activeId.current;
    const paths = await open({ multiple: true });
    if (!id || !paths || activeId.current !== id) return;
    await attachFiles(id, Array.isArray(paths) ? paths : [paths]);
  }

  async function attachFiles(id: string, paths: string[]) {
    const value = await run<typeof attachments>("add_attachments", {
      id,
      paths,
    });
    updateAddedAttachments(id, value);
  }

  function mergeAttachments(
    current: typeof attachments,
    added: typeof attachments,
  ) {
    const known = new Set(current.map((file) => file.id));
    return [...current, ...added.filter((file) => !known.has(file.id))];
  }

  function updateAddedAttachments(
    id: string,
    value: typeof attachments | undefined,
  ) {
    if (!value?.length || activeId.current !== id) return;
    setAttachments((old) => mergeAttachments(old, value));
    const ids = [
      ...new Set([...attachmentSelection.current, ...value.map((file) => file.id)]),
    ];
    if (ids.length > 20)
      setError("Files were copied. You can select up to 20 attachments for one message.");
    saveAttachmentSelection(ids.slice(0, 20));
  }

  const dropFiles = useRef(attachFiles);
  const dropAudio = useRef(transcribeFiles);
  dropFiles.current = attachFiles;
  dropAudio.current = transcribeFiles;
  useEffect(() => {
    if (!audioOpen && (composerMode !== "chat" || !active?.id)) return;
    const id = active?.id;
    let disposed = false;
    const off = getCurrentWebview().onDragDropEvent(({ payload }) => {
      if (disposed || payload.type !== "drop") return;
      const x = payload.position.x / window.devicePixelRatio;
      const y = payload.position.y / window.devicePixelRatio;
      const surface = document.elementFromPoint(x, y);
      if (audioOpen) {
        if (surface?.closest("[data-audio-tools]")) void dropAudio.current(payload.paths);
        return;
      }
      if (id && activeId.current === id && surface?.closest(".composer")) {
        void dropFiles.current(id, payload.paths);
      }
    });
    return () => {
      disposed = true;
      void off.then((unlisten) => unlisten());
    };
  }, [active?.id, audioOpen, composerMode]);

  async function pasteImage(id: string, image: File) {
    if (image.size > 8 * 1024 * 1024) {
      setError("Paste an image up to 8 MB or attach it as a file.");
      return;
    }
    const data = Array.from(new Uint8Array(await image.arrayBuffer()));
    if (activeId.current !== id) return;
    const value = await run<typeof attachments>("attach_clipboard_image", {
      id,
      bytes: data,
    });
    updateAddedAttachments(id, value);
  }

  async function openImage(
    id: string,
    target: ImageTarget,
    version = ++previewVersion.current,
  ) {
    try {
      const image = await readImage(id, target, false);
      if (activeId.current !== id || version !== previewVersion.current) {
        URL.revokeObjectURL(image.src);
        return;
      }
      setPreview(null);
      setImagePreview(image);
    } catch (error) {
      if (activeId.current === id && version === previewVersion.current) {
        setPreview(null);
        setError(String(error));
      }
    }
  }

  async function previewAttachment(attachmentId: string) {
    const id = activeId.current;
    if (!id) return;
    const file = attachments.find(
      (attachment) => attachment.id === attachmentId,
    );
    if (file?.mime.startsWith("image/")) {
      await openImage(id, { kind: "attachment", attachmentId });
      return;
    }
    const version = ++previewVersion.current;
    const title = file?.name ?? "Attachment";
    try {
      if (file?.mime === "text/html" || /\.html?$/i.test(title)) {
        const html = await invoke<string>("open_attachment_html", {
          id,
          attachmentId,
        });
        if (activeId.current === id && previewVersion.current === version)
          setPreview({ rootId: null, path: title, mode: "html", html });
        return;
      }
      const result = await invoke<{ mime: string; text?: string }>(
        "preview_attachment",
        { id, attachmentId },
      );
      if (
        activeId.current === id &&
        previewVersion.current === version &&
        result.text !== undefined
      )
        setPreview({
          rootId: null,
          path: title,
          mode: "source",
          content: result.text,
        });
    } catch (error) {
      if (activeId.current === id && previewVersion.current === version)
        setError(String(error));
    }
  }

  async function openMessageLink(
    id: string,
    reference: string,
    messageId?: string,
  ) {
    if (activeId.current !== id) return;
    if (/^https?:\/\//i.test(reference)) {
      await run("open_external_web_link", { reference });
      return;
    }
    const version = ++previewVersion.current;
    try {
      const file = await invoke<{
        rootId: string;
        relative: string;
        line?: number;
      }>("resolve_preview_link", { id, reference, messageId });
      if (activeId.current === id && version === previewVersion.current)
        void openFile(file.rootId, file.relative, undefined, file.line);
    } catch (error) {
      if (activeId.current === id && version === previewVersion.current)
        setError(String(error));
    }
  }

  async function previewHtmlSnippet(id: string, source: string) {
    if (activeId.current !== id) return;
    const version = ++previewVersion.current;
    const draft: FilePreview = {
      rootId: null,
      path: "HTML from chat",
      mode: "html",
    };
    setPreview(draft);
    try {
      const html = await invoke<string>("render_html_snippet", { id, source });
      if (activeId.current === id && previewVersion.current === version)
        setPreview({ ...draft, html });
    } catch (error) {
      if (activeId.current === id && previewVersion.current === version)
        setPreview({ ...draft, error: String(error) });
    }
  }

  async function openHtmlBrowser() {
    const id = activeId.current;
    if (id && preview?.rootId && preview.mode === "html")
      await run("open_html_in_browser", {
        id,
        rootId: preview.rootId,
        relative: preview.path,
      });
  }
  const savedAttachmentIds = new Set(
    attachments.length
      ? active?.messages.flatMap((message) => message.attachmentIds ?? [])
      : [],
  );
  const draftFiles = attachments.filter(
    (file) => selectedAttachments.includes(file.id) || !savedAttachmentIds.has(file.id),
  );
  async function removeAttachment(attachmentId: string) {
    if (!active) return;
    const id = active.id;
    if (savedAttachmentIds.has(attachmentId)) {
      saveAttachmentSelection(
        attachmentSelection.current.filter((item) => item !== attachmentId),
      );
      return;
    }
    const result = await run<typeof attachments>("remove_attachment", {
      id,
      attachmentId,
    });
    if (result && activeId.current === id) {
      setAttachments((old) => old.filter((file) => file.id !== attachmentId));
      saveAttachmentSelection(
        attachmentSelection.current.filter((item) => item !== attachmentId),
      );
    }
  }
  const activeLane = active?.messages.find(
    (message) =>
      message.role === "assistant" &&
      message.agent === agent &&
      ["running", "streaming", "pending"].includes(message.status),
  );
  const canSteer = Boolean(
    activeLane &&
      nextRecipient === "reply" &&
      selectedAttachments.length === 0 &&
      (agent === "claude" ||
        (agent === "codex" && active?.providerSessions?.["codex-desktop"])),
  );

  // A new discussion carrying the model and effort picked before it existed.
  // One creation at a time: the chat pickers, Claude's permissions and the first send all wait
  // for the same new discussion instead of each making their own.
  function createDiscussion(): Promise<{ session: Session; applied: boolean } | null> {
    creating.current ??= makeDiscussion().finally(() => {
      creating.current = null;
    });
    return creating.current;
  }
  // Settings saves still running (permissions, models, linked chats); a send waits for them so
  // its request uses what the user picked just before.
  // Each save reports its discussion and whether the backend kept it; a refused save is
  // remembered until the same setting is saved, and stops the next send there. `kind` names each
  // setting the save carries, so saving one setting never clears another one's refusal.
  function trackSave(
    kind: string | string[],
    save: Promise<SaveResult>,
  ): Promise<SaveResult> {
    const settingKinds = typeof kind === "string" ? [kind] : kind;
    const tracked = save
      .catch((reason) => {
        setError(String(reason));
        return { id: activeId.current ?? "", ok: false };
      })
      .then((result) => {
        if (result) {
          const kinds = unsavedSettings.current.get(result.id) ?? new Set<string>();
          for (const settingKind of settingKinds)
            if (result.ok) kinds.delete(settingKind);
            else kinds.add(settingKind);
          if (kinds.size) unsavedSettings.current.set(result.id, kinds);
          else unsavedSettings.current.delete(result.id);
          setBlockedSend((blocked) =>
            blocked?.targets.some((target) => unsavedSettings.current.has(target))
              ? blocked
              : null,
          );
        }
        return result;
      });
    savingSettings.current.add(tracked);
    void tracked.finally(() => savingSettings.current.delete(tracked));
    return tracked;
  }
  async function settingsSaved() {
    while (creating.current || savingSettings.current.size) {
      await Promise.allSettled([creating.current, ...savingSettings.current]);
    }
  }
  async function makeDiscussion(): Promise<{ session: Session; applied: boolean } | null> {
    const created = await run<Session>("create_session", { parent: null });
    if (!created) return null;
    const options = pendingOptions;
    let session = created;
    let applied = true;
    if (options.codexModel || options.codexEffort) {
      const updated = await run<Session>("set_codex_options", {
        id: created.id,
        model: options.codexModel ?? "auto",
        effort: options.codexEffort ?? "auto",
      });
      if (updated) session = updated;
      else applied = false;
    }
    if (applied && (options.claudeModel || options.claudeEffort)) {
      const updated = await run<Session>("set_claude_options", {
        id: created.id,
        model: options.claudeModel ?? "auto",
        effort: options.claudeEffort ?? "auto",
      });
      if (updated) session = updated;
      else applied = false;
    }
    if (applied) setPendingOptions({});
    return { session, applied };
  }
  // Chat pickers need a discussion; make one without clearing the composer.
  async function ensureDiscussion(): Promise<string | null> {
    if (activeId.current) return activeId.current;
    // Joining a creation already under way (a send) must not cancel that send's view update.
    const version = creating.current ? selectVersion.current : ++selectVersion.current;
    const made = await createDiscussion();
    if (!made) return null;
    upsert(made.session);
    if (version !== selectVersion.current) return null;
    if (activeId.current !== made.session.id) {
      activeId.current = made.session.id;
      setActive(made.session);
    }
    return made.applied ? made.session.id : null;
  }
  function setClaudePermissions(mode: string) {
    return trackSave(
      "claude-permissions",
      (async () => {
        const id = await ensureDiscussion();
        // No discussion to save them in: a send that has to create one stops too.
        if (!id) return { id: "", ok: false };
        const updated = await run<Session>("set_claude_permissions", { id, mode });
        if (updated) {
          upsert(updated);
          if (activeId.current === updated.id) setActive(updated);
        }
        return { id, ok: Boolean(updated) };
      })(),
    );
  }

  function sendWithPreviousSettings() {
    const blocked = blockedSend;
    if (!blocked) return;
    for (const target of blocked.targets) unsavedSettings.current.delete(target);
    setBlockedSend(null);
    void submit(blocked.intent);
  }

  async function submit(intent: "automatic" | "queue" | "update") {
    const text = draft.trim();
    if (!text || sending || steering) return;
    const room = active;
    const attachmentIds = attachmentSelection.current;
    const selectedVersion = selectVersion.current;
    const delivery = {
      next: nextRecipient,
      rounds: discussionRounds,
    };
    const expectedDelivery = activeLane?.deliveryId;
    const eventVersion = room ? (eventVersions.current.get(room.id) ?? 0) : 0;
    if (intent === "update") setSteering(true);
    else setSending(true);
    setSteerStatus("");
    try {
      await flushDraft();
      // A discussion being created or settings being saved (Claude's permissions picked just
      // before Send, for example) finish first, so the message goes where they were saved.
      await settingsSaved();
      if (selectVersion.current !== selectedVersion) return;
      let roomId = room?.id ?? activeId.current ?? undefined;
      if (intent !== "update") {
        // A refused settings change (Claude's permissions, a linked chat, a model) would
        // otherwise send with the old setting; stop once, keep the draft and say why.
        const targets = [roomId ?? "", ...(room ? [] : [""])];
        // The block stays until the setting is saved or the user sends with the previous ones.
        if (targets.some((target) => unsavedSettings.current.has(target))) {
          setBlockedSend({ targets, intent });
          return;
        }
      }
      if (!roomId && intent !== "update") {
        // Create the discussion first (through the shared creation) so its first request
        // already uses the picked model.
        const made = await createDiscussion();
        if (!made) return;
        roomId = made.session.id;
        // Open it before sending: if saving the picks or the message is refused, the
        // discussion keeps the picked model and the message can be resent there.
        upsert(made.session);
        if (selectVersion.current !== selectedVersion) return;
        activeId.current = made.session.id;
        setActive(made.session);
        if (!made.applied) return;
      }
      const result = await run<
        { kind: "queued"; session: Session } | { kind: "updated"; agent: string }
      >("submit_message", {
        id: roomId,
        agent,
        text,
        attachmentIds,
        delivery,
        intent,
        expectedDelivery,
      });
      if (!result) return;
      if (result.kind === "updated") {
        if (selectVersion.current === selectedVersion && activeId.current === room?.id) {
          setSteerStatus("Update sent to " + (result.agent === "claude" ? "Claude" : "Codex") + ".");
          setDraft((current) => (current.trim() === text ? "" : current));
        }
        return;
      }
      const session = result.session;
      const unchanged = (eventVersions.current.get(session.id) ?? 0) === eventVersion;
      if (unchanged) upsert(session);
      if (selectVersion.current !== selectedVersion) return;
      if (room && activeId.current !== room.id) return;
      if (!room) {
        // The session-updated event may have delivered a newer snapshot first.
        const current = unchanged ? session : await run<Session>("get_session", { id: session.id });
        if (!current || selectVersion.current !== selectedVersion) return;
        activeId.current = current.id;
        setActive(current);
      } else if (unchanged) {
        setActive(session);
      }
      if (attachmentIds.length) {
        const remaining = attachmentSelection.current.filter((file) => !attachmentIds.includes(file));
        const current = draftText.current;
        saveAttachmentSelection(remaining, current.trim() === text ? "" : current);
      } else {
        setDraft((current) => (current.trim() === text ? "" : current));
      }
    } finally {
      if (intent === "update") setSteering(false);
      else setSending(false);
    }
  }

  // The workspace a discussion in the sidebar folder `folder` inherits: the nearest folder on
  // the way up that has one.
  function folderWorkspace(folder: string | undefined): string | null {
    const seen = new Set<string>();
    while (folder && !seen.has(folder)) {
      seen.add(folder);
      const entry = folderLayout.folders[folder];
      if (!entry) return null;
      if (entry.workspace) return entry.workspace;
      folder = entry.parent ?? undefined;
    }
    return null;
  }

  // Changing a folder's workspace (or moving discussions between folders) moves the discussions
  // that use it, so the open one and the list are read again.
  async function reloadAfterFolderChange() {
    await refresh();
    const id = activeId.current;
    if (!id) return;
    const session = await run<Session>("get_session", { id });
    if (session && activeId.current === id) {
      upsert(session);
      setActive(session);
    }
  }

  async function setFolderWorkspace(id: string, clear: boolean) {
    let path: string | null = null;
    if (!clear) {
      const picked = await open({ directory: true, multiple: false });
      if (typeof picked !== "string") return;
      path = picked;
    }
    const layout = await changeFolder("set_discussion_folder_workspace", {
      id,
      workspace: path,
    });
    if (layout) await reloadAfterFolderChange();
  }

  // Drops the discussion's own workspace, so it uses its folder's again.
  async function useFolderWorkspace() {
    const id = activeId.current;
    if (!id) return;
    const session = await run<Session>("set_workspace", { id, workspace: null });
    if (session) {
      upsert(session);
      if (activeId.current === id) setActive(session);
    }
  }

  async function workspace() {
    const version = selectVersion.current;
    let id = activeId.current;
    const path = await open({ directory: true, multiple: false });
    if (typeof path !== "string" || version !== selectVersion.current) return;
    if (!id) {
      await create();
      id = activeId.current;
      if (!id) return;
    }
    const session = await run<Session>("set_workspace", {
      id,
      workspace: path,
    });
    if (session) {
      upsert(session);
      if (activeId.current === id) setActive(session);
    }
  }

  type DiscussionDeletion = {
    layout: FolderLayout;
    deleted: string[];
    warning?: string | null;
  };
  function showLayout(layout: FolderLayout) {
    setFolderLayout((previous) =>
      layout.revision >= previous.revision ? layout : previous,
    );
  }

  async function refreshFolders() {
    const layout = await run<FolderLayout>("get_discussion_folders");
    if (layout) showLayout(layout);
  }

  function editFolder(parent: string | null, id?: string) {
    setNewTitle(id ? (folderLayout.folders[id]?.name ?? "") : "");
    setFolderEditor({ parent, id });
  }

  async function changeFolder(command: string, args: Record<string, unknown>) {
    const layout = await run<FolderLayout>(command, args);
    if (layout) showLayout(layout);
    return layout;
  }

  function beginRenameSession(id: string) {
    const session = sessions.find((item) => item.id === id);
    if (!session) return;
    setRenaming(session);
    setNewTitle(session.title);
  }

  async function moveTreeItems(items: TreeItem[], parent: string | null) {
    const layout = await changeFolder("move_discussion_items", {
      items,
      parent,
      revision: folderLayout.revision,
    });
    if (layout) await reloadAfterFolderChange();
  }

  async function removeFolder(id: string, recursive: boolean) {
    if (!recursive) {
      if (
        confirm(
          "Remove this folder and move its contents to the parent folder?",
        )
      )
        (await changeFolder("remove_discussion_folder", {
          id,
          revision: folderLayout.revision,
        })) && (await reloadAfterFolderChange());
      return;
    }
    const plan = await run<{
      revision: number;
      folders: string[];
      rooms: string[];
    }>("plan_discussion_deletion", { id });
    if (
      !plan ||
      !confirm(
        `Delete ${plan.folders.length} folder(s), ${plan.rooms.length} discussion(s), and their attachments?`,
      )
    )
      return;
    const result = await run<DiscussionDeletion>("delete_discussion_subtree", {
      id,
      revision: plan.revision,
    });
    if (result) applyDiscussionDeletion(result);
  }

  async function removeSession(id: string) {
    if (!confirm("Delete this discussion and its attachments?")) return;
    const result = await run<DiscussionDeletion>("delete_session", { id });
    if (result) applyDiscussionDeletion(result);
  }

  function applyDiscussionDeletion(result: DiscussionDeletion) {
    showLayout(result.layout);
    if (result.warning) setError(result.warning);
    const removed = new Set(result.deleted);
    for (const id of removed) deleted.current.add(id);
    if (pendingDraft.current && removed.has(pendingDraft.current.id)) {
      if (draftSave.current) clearTimeout(draftSave.current);
      pendingDraft.current = null;
    }
    setSessions((old) => old.filter((item) => !removed.has(item.id)));
    if (activeId.current && removed.has(activeId.current)) {
      selectVersion.current++;
      claudePickerVersion.current++;
      setClaudePicker(null);
      activeId.current = null;
      setActive(null);
      setPreview(null);
      setDraft("");
      setAttachmentSelection([]);
    }
  }

  async function rename() {
    if (!newTitle.trim()) return;
    if (folderEditor) {
      const name = newTitle.trim();
      const changed = folderEditor.id
        ? await changeFolder("rename_discussion_folder", {
            id: folderEditor.id,
            name,
          })
        : await changeFolder("add_discussion_folder", {
            parent: folderEditor.parent,
            name,
          });
      if (changed) setFolderEditor(null);
      return;
    }
    if (!renaming) return;
    const session = await run<Session>("rename_session", {
      id: renaming.id,
      title: newTitle.trim(),
    });
    if (!session) return;
    upsert(session);
    if (activeId.current === session.id) setActive(session);
    setRenaming(null);
  }

  async function openFile(
    rootId: string | null,
    path: string,
    requestedMode?: FilePreview["mode"],
    line?: number,
  ) {
    const id = activeId.current;
    if (!id || !rootId) return;
    const scope = explorerScopeRef.current;
    const version = ++previewVersion.current;
    if (
      preview?.rootId === rootId &&
      preview.path === path &&
      preview.snapshot &&
      (preview.mode === "unified" || preview.mode === "split") &&
      (requestedMode === "unified" || requestedMode === "split")
    ) {
      setPreview({ ...preview, mode: requestedMode });
      return;
    }
    if (preview?.rootId !== rootId || preview.path !== path)
      setPreviewAgent(agent === "claude" ? "claude" : "codex");
    const draft: FilePreview = {
      rootId,
      path,
      mode: requestedMode ?? "source",
      line,
      htmlAvailable:
        preview?.rootId === rootId && preview.path === path
          ? preview.htmlAvailable
          : false,
    };
    setPreview(draft);
    const current = () =>
      activeId.current === id &&
      scope === explorerScopeRef.current &&
      version === previewVersion.current;
    try {
      const type =
        requestedMode ??
        (await invoke<"source" | "image" | "html">("workspace_preview_kind", {
          id,
          rootId,
          relative: path,
        }));
      if (!current()) return;
      if (type === "image") {
        await openImage(
          id,
          { kind: "workspace", rootId, relative: path },
          version,
        );
        return;
      }
      const view = {
        ...draft,
        mode: type,
        htmlAvailable: draft.htmlAvailable || type === "html",
      };
      if (type === "html") {
        setPreview(view);
        const html = await invoke<string>("open_html_preview", {
          id,
          rootId,
          relative: path,
        });
        if (current()) setPreview({ ...view, html });
        return;
      }
      const snapshot = await invoke<PreviewSnapshot>("open_code_preview", {
        id,
        rootId,
        relative: path,
        diff: type !== "source",
        line: type === "source" && line ? line : null,
      });
      if (current()) setPreview({ ...view, snapshot });
    } catch (error) {
      if (current()) setPreview({ ...draft, error: String(error) });
    }
  }

  async function openLocalFile(chosen?: string, line?: number) {
    const path =
      chosen ??
      (await open({ multiple: false, directory: false, title: "Choose file" }));
    if (typeof path !== "string") return;
    const version = ++previewVersion.current;
    const draft: FilePreview = {
      rootId: null,
      path,
      mode: "source",
      line,
      local: true,
    };
    if (!chosen) setPreview(draft);
    try {
      const snapshot = await invoke<PreviewSnapshot>("open_local_preview", {
        path,
        line: line ?? null,
      });
      if (version === previewVersion.current)
        setPreview({ ...draft, path: snapshot.path, snapshot });
    } catch (error) {
      if (version === previewVersion.current)
        setPreview({ ...draft, error: String(error) });
    }
  }

  async function askFromPreview(
    selection: PreviewSelection,
    action: "draft" | "what" | "how",
  ) {
    const id = activeId.current;
    const snapshot = preview?.snapshot;
    const version = previewVersion.current;
    if (!id || !snapshot || previewAskLock.current) return;
    previewAskLock.current = true;
    setAskingPreview(true);
    try {
      if (action === "draft") await flushDraft();
      if (id !== activeId.current || version !== previewVersion.current) return;
      const result = await invoke<{ session: Session; truncated: boolean }>(
        "ask_about_preview",
        {
          id,
          previewId: snapshot.id,
          selection,
          action,
          agent: previewAgent,
        },
      );
      upsert(result.session);
      if (id !== activeId.current) return;
      if ((result.session.revision ?? 0) >= (revisions.current.get(id) ?? 0))
        setActive(result.session);
      if (version !== previewVersion.current) return;
      setPreview(null);
      previewVersion.current++;
      if (action === "draft" && result.session.draft) {
        setDraft(result.session.draft.text);
        setAgent(result.session.draft.recipient);
        setNextRecipient(result.session.draft.delivery.next);
        setAttachmentSelection(result.session.draft.attachmentIds);
        changeComposerMode("chat");
        requestAnimationFrame(() => {
          const input = composerInput.current;
          input?.focus();
          input?.setSelectionRange(0, 0);
        });
      }
      if (result.truncated)
        setSteerStatus(
          "Selected code was shortened. The message shows the included range.",
        );
    } catch (error) {
      if (id === activeId.current && version === previewVersion.current)
        setError(String(error));
    } finally {
      previewAskLock.current = false;
      setAskingPreview(false);
    }
  }

  async function askFromActivity(
    messageId: string,
    stepId: string,
    selection?: string,
  ) {
    const id = activeId.current;
    const version = selectVersion.current;
    if (!id || previewAskLock.current) return;
    previewAskLock.current = true;
    setAskingPreview(true);
    try {
      await flushDraft();
      if (activeId.current !== id || selectVersion.current !== version) return;
      const result = await invoke<Session>("draft_activity_question", {
        id,
        messageId,
        stepId,
        selection: selection ?? null,
      });
      upsert(result);
      if (
        activeId.current !== id ||
        selectVersion.current !== version ||
        !result.draft
      )
        return;
      if ((result.revision ?? 0) >= (revisions.current.get(id) ?? 0))
        setActive(result);
      setDraft(result.draft.text);
      setAgent(result.draft.recipient);
      setNextRecipient(result.draft.delivery.next);
      setAttachmentSelection(result.draft.attachmentIds);
      changeComposerMode("chat");
      requestAnimationFrame(() => composerInput.current?.focus());
    } catch (error) {
      if (activeId.current === id && selectVersion.current === version)
        setError(String(error));
    } finally {
      previewAskLock.current = false;
      setAskingPreview(false);
    }
  }

  async function adjacentChange(direction: "previous" | "next") {
    const id = activeId.current;
    if (!id || !preview?.rootId) return;
    const version = previewVersion.current;
    const result = await run<string | null>("explorer_adjacent_change", {
      id,
      rootId: preview.rootId,
      relative: preview.path,
      direction,
    });
    if (result && version === previewVersion.current && activeId.current === id)
      void openFile(preview.rootId, result, preview.mode);
  }

  async function save(next: Preferences) {
    if (next.claudeProfile !== settings.claudeProfile) {
      claudePickerVersion.current++;
      setClaudePicker(null);
    }
    const value = await run<Preferences>("save_settings", { settings: next });
    if (value) setSettings(value);
  }

  function resizePane(
    side: "sessions" | "files",
    element: HTMLElement,
    startX: number,
  ) {
    const initial = element.getBoundingClientRect().width;
    let width = initial;
    const move = (event: PointerEvent) => {
      width = Math.max(
        180,
        Math.min(
          600,
          Math.round(
            initial + (event.clientX - startX) * (side === "sessions" ? 1 : -1),
          ),
        ),
      );
      setPaneWidths((old) => ({ ...old, [side]: width }));
    };
    const finish = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", finish);
      void save({
        ...settings,
        [side === "sessions" ? "sessionsWidth" : "filesWidth"]: width,
      });
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", finish, { once: true });
  }

  /** Limits the message box so the conversation keeps at least a few lines on screen. In a
   * short window the box also shrinks in the layout, so the buttons under it stay visible. */
  function composerLimit(height: number) {
    const most = Math.max(120, Math.round(viewportHeight * 0.6));
    return Math.max(60, Math.min(most, Math.round(height)));
  }

  function resizeComposer(startY: number) {
    const input = composerInput.current;
    if (!input) return;
    const initial = input.getBoundingClientRect().height;
    let height = composerLimit(initial);
    const move = (event: PointerEvent) => {
      height = composerLimit(initial + (startY - event.clientY));
      setComposerHeight(height);
    };
    const finish = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", finish);
      void save({ ...settings, composerHeight: height });
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", finish, { once: true });
  }

  function composerKey(key: string) {
    const input = composerInput.current;
    if (!input || (key !== "ArrowUp" && key !== "ArrowDown")) return;
    const height = composerLimit(
      input.getBoundingClientRect().height + (key === "ArrowUp" ? 16 : -16),
    );
    setComposerHeight(height);
    void save({ ...settings, composerHeight: height });
  }

  function paneKey(
    side: "sessions" | "files",
    key: string,
    element: HTMLElement,
  ) {
    if (key !== "ArrowLeft" && key !== "ArrowRight") return;
    const width = Math.max(
      180,
      Math.min(
        600,
        Math.round(element.getBoundingClientRect().width) +
          (key === "ArrowRight" ? 16 : -16) * (side === "sessions" ? 1 : -1),
      ),
    );
    setPaneWidths((old) => ({ ...old, [side]: width }));
    void save({
      ...settings,
      [side === "sessions" ? "sessionsWidth" : "filesWidth"]: width,
    });
  }

  useEffect(() => {
    void run<boolean>("openai_key_configured").then(
      (value) => value !== undefined && setKeyPresent(value),
    );
    const off = listen<{ mode: string; text: string }>(
      "question-delta",
      ({ payload }) => {
        if (shownQuestionMode.current === payload.mode)
          setQuestionAnswer((old) => old + payload.text);
      },
    );
    const finished = listen<{ mode: string; history: typeof history }>(
      "voice-question-finished",
      ({ payload }) => {
        if (shownQuestionMode.current === payload.mode) {
          setHistory(payload.history);
          setQuestionAnswer("");
        }
      },
    );
    return () => {
      void off.then((dispose) => dispose());
      void finished.then((dispose) => dispose());
    };
  }, []);
  async function openQuestions(mode: "short" | "long") {
    setQuestionMode(mode);
    setQuestionAnswer("");
    const value = await run<typeof history>("question_history", { mode });
    if (value) setHistory(value);
  }
  async function askQuestion() {
    if (!questionMode || questionBusy || !questionText.trim()) return;
    setQuestionBusy(true);
    setQuestionAnswer("");
    try {
      const value = await run<typeof history>("ask_openai", {
        mode: questionMode,
        question: questionText,
      });
      if (value) {
        setHistory(value);
        setQuestionText("");
        setQuestionAnswer("");
      }
    } finally {
      setQuestionBusy(false);
    }
  }
  async function storeKey(key: string | null) {
    const value = await run<boolean>("save_openai_key", { key });
    if (value !== undefined) {
      setKeyPresent(value);
      setNewKey("");
    }
  }
  async function toggleDiscussionMic() {
    setDiscussionMicBusy(true);
    try {
      let id = activeId.current;
      if (!id && voiceMode) {
        const session = await invoke<Session>("create_session");
        activate(session);
        id = session.id;
      }
      await invoke("set_voice_target", { id, recipient: agent, voiceMode });
      setDiscussionMic(await invoke<boolean>("toggle_discussion_mic"));
    } catch (error) {
      setDiscussionMic(false);
      setError(String(error));
    } finally {
      setDiscussionMicBusy(false);
    }
  }

  async function toggleRecording() {
    if (audioBusy) return;
    setAudioBusy(true);
    try {
      if (!recording) {
        const result = await run<null>("start_recording", {
          source: captureSource,
        });
        if (result !== undefined) {
          setRecording(true);
          setAudioStatus(
            captureSource === "system"
              ? "Recording system audio…"
              : "Recording microphone…",
          );
        }
      } else {
        const selected = selectVersion.current;
        setAudioStatus("Transcribing microphone recording…");
        setRecording(false);
        const text = await run<string>("stop_recording");
        if (text === "") setAudioStatus("No speech detected.");
        else if (text !== undefined) {
          setAudioText(text);
          if (selected === selectVersion.current) setDraft(text);
          setAudioStatus("Transcript ready.");
        }
      }
    } finally {
      setAudioBusy(false);
    }
  }

  async function transcribeFiles(dropped?: string[]) {
    if (audioBusy || recording || batchProcessing.current) return;
    let ownsBatch = false;
    try {
      const selection = dropped ?? await open({
        multiple: true,
        filters: [
          {
            name: "Audio",
            extensions: ["wav", "mp3", "m4a", "flac", "ogg", "webm", "mp4", "aac", "wma"],
          },
        ],
      });
      const files = Array.isArray(selection) ? selection : selection ? [selection] : [];
      if (!files.length || batchProcessing.current) return;
      if (files.length > 32) {
        setAudioStatus("Choose up to 32 audio files at a time.");
        return;
      }
      ownsBatch = true;
      batchProcessing.current = true;
      setAudioBusy(true);
      setAudioStatus("Preparing audio files…");
      const rows = await invoke<typeof batchRows>("transcribe_audio_batch", {
        paths: files,
        subtitles: batchTimestamps,
      });
      setBatchRows(rows);
      const first = rows.findIndex((row) => row.text);
      setBatchIndex(first < 0 ? null : first);
      if (first >= 0) setAudioText(rows[first].text ?? "");
      setAudioStatus(
        `${rows.filter((row) => row.text).length} of ${rows.length} files transcribed.`,
      );
    } catch (error) {
      setAudioStatus(String(error));
    } finally {
      if (ownsBatch) {
        batchProcessing.current = false;
        setAudioBusy(false);
      }
    }
  }

  async function saveBatchTranscript(kind: "txt" | "srt") {
    const row = batchIndex === null ? undefined : batchRows[batchIndex];
    const text = kind === "srt" ? row?.subtitles : audioText;
    if (!text?.trim()) return;
    try {
      const filename = (row?.name ?? "transcript").replace(/\.[^.]+$/, "");
      const path = await saveFile({
        defaultPath: filename + "." + kind,
        filters: [{ name: kind.toUpperCase(), extensions: [kind] }],
      });
      if (path) await invoke("export_transcript", { path, text });
    } catch (error) {
      setAudioStatus(String(error));
    }
  }

  async function transcribe() {
    if (audioBusy) return;
    const path = await open({
      multiple: false,
      filters: [
        { name: "Audio", extensions: ["wav", "mp3", "m4a", "flac", "ogg", "webm", "mp4", "aac", "wma"] },
      ],
    });
    if (typeof path !== "string") return;
    const version = ++audioVersion.current;
    const selectedVersion = selectVersion.current;
    setAudioBusy(true);
    setAudioStatus("Transcribing audio…");
    try {
      const text = await run<string>("transcribe_audio", { audio: path });
      if (version !== audioVersion.current) return;
      if (text !== undefined) {
        setAudioText(text);
        if (selectedVersion === selectVersion.current) setDraft(text);
        setAudioStatus(
          selectedVersion === selectVersion.current
            ? "Transcript added to the message composer."
            : "Transcript ready. Copy it from the field below.",
        );
      } else setAudioStatus("Transcription failed. See the error message.");
    } finally {
      if (version === audioVersion.current) setAudioBusy(false);
    }
  }

  async function speak() {
    if (audioBusy || !audioText.trim()) return;
    const version = ++audioVersion.current;
    setAudioBusy(true);
    setAudioStatus("Reading text…");
    try {
      const result = await run<null>("speak_text", { text: audioText });
      if (result !== undefined && version === audioVersion.current)
        setAudioStatus("Playback finished.");
    } finally {
      if (version === audioVersion.current) setAudioBusy(false);
    }
  }

  async function stopAudio() {
    if (batchProcessing.current) {
      await run<null>("stop_audio");
      setAudioStatus("Stopping batch transcription…");
      return;
    }
    audioVersion.current++;
    await run<null>("stop_audio");
    setAudioBusy(false);
    setAudioStatus("Playback stopped.");
  }

  const busy = active?.messages.some((message) =>
    ["running", "streaming", "pending", "queued"].includes(message.status),
  );
  // Each picker sends only its own value, so quick model and effort changes cannot overwrite
  // each other; the backend keeps whatever is not sent.
  function saveAgentOptions(
    command: "set_claude_options" | "set_codex_options",
    values: { model?: string; effort?: string },
  ) {
    // The model and the reasoning effort are separate settings: a saved effort must not release
    // a send that a refused model save stopped.
    const fields = (["model", "effort"] as const).filter(
      (field) => values[field] !== undefined,
    );
    return trackSave(
      fields.map((field) => `${command}:${field}`),
      saveAgentOptionsNow(command, values),
    );
  }
  async function saveAgentOptionsNow(
    command: "set_claude_options" | "set_codex_options",
    values: { model?: string; effort?: string },
  ): Promise<SaveResult> {
    const codex = command === "set_codex_options";
    const picked = (value: string) => (value === "auto" ? null : value);
    const change: AgentOptions = {};
    if (values.model !== undefined)
      change[codex ? "codexModel" : "claudeModel"] = picked(values.model);
    if (values.effort !== undefined)
      change[codex ? "codexEffort" : "claudeEffort"] = picked(values.effort);
    if (!active) {
      setPendingOptions((old) => ({ ...old, ...change }));
      return;
    }
    const id = active.id;
    // Show the pick at once; the saved session replaces it when the backend answers.
    setActive((old) => (old && old.id === id ? { ...old, ...change } : old));
    const updated = await run<Session>(command, { id, ...values });
    const current = updated ?? (await run<Session>("get_session", { id }));
    if (current) {
      upsert(current);
      if (activeId.current === current.id) setActive(current);
    }
    return { id, ok: Boolean(updated) };
  }
  replyActions.current = {
    previewHtml: previewHtmlSnippet,
    openLink: openMessageLink,
    openImage: (id, target) => openImage(id, target),
  };
  const chosen: AgentOptions = active ?? pendingOptions;
  // Claude also answers after a relay or a shared discussion, so its settings matter then too.
  const usesCodex = agent !== "claude" || nextRecipient !== "reply";
  const usesClaude = agent !== "codex" || nextRecipient !== "reply";
  const optionsChanged = [voiceMode].filter(Boolean).length;
  const codexModelSelect = (
    <select
      aria-label="Codex model"
      title={
        "Codex model for this discussion's next request.\n" +
        "With the default, a linked Codex Desktop chat keeps its own model."
      }
      value={chosen.codexModel ?? "auto"}
      onFocus={() => loadCodexModels()}
      onChange={(event) => {
        const model = event.target.value;
        const offered = codexModels?.find((item) => item.id === model);
        // An effort the new model does not offer goes back to the model's default.
        const unsupported =
          !!chosen.codexEffort &&
          !!offered?.efforts.length &&
          !offered.efforts.includes(chosen.codexEffort);
        void saveAgentOptions(
          "set_codex_options",
          unsupported ? { model, effort: "auto" } : { model },
        );
      }}
    >
      <option value="auto">Codex: default</option>
      {(codexModels ?? []).map((model) => (
        <option key={model.id} value={model.id}>
          {"Codex: " + model.label}
        </option>
      ))}
      {chosen.codexModel &&
        !codexModels?.some((model) => model.id === chosen.codexModel) && (
          <option value={chosen.codexModel}>{"Codex: " + chosen.codexModel}</option>
        )}
    </select>
  );
  const codexEfforts = (() => {
    const offered = codexModels?.find(
      (model) =>
        model.id === chosen.codexModel || (!chosen.codexModel && model.isDefault),
    );
    const efforts = offered?.efforts.length ? offered.efforts : CODEX_EFFORTS;
    return chosen.codexEffort && !efforts.includes(chosen.codexEffort)
      ? [...efforts, chosen.codexEffort]
      : efforts;
  })();
  const codexEffortSelect = (
    <select
      aria-label="Codex reasoning effort"
      title="Codex reasoning effort for this discussion's next request"
      value={chosen.codexEffort ?? "auto"}
      onChange={(event) =>
        void saveAgentOptions("set_codex_options", { effort: event.target.value })
      }
    >
      <option value="auto">Effort: default</option>
      {codexEfforts.map((effort) => (
        <option key={effort} value={effort}>
          {EFFORT_LABELS[effort] ?? effort}
        </option>
      ))}
    </select>
  );
  const claudeModelSelect = (
    <select
      aria-label="Claude model"
      title="Claude model for this discussion's next request"
      value={chosen.claudeModel ?? "auto"}
      onChange={(event) =>
        void saveAgentOptions("set_claude_options", { model: event.target.value })
      }
    >
      <option value="auto">Claude: default</option>
      <option value="opus">Claude: Opus</option>
      <option value="sonnet">Claude: Sonnet</option>
      <option value="haiku">Claude: Haiku</option>
    </select>
  );
  const claudeEffortSelect = (
    <select
      aria-label="Claude reasoning effort"
      title="Claude reasoning effort for this discussion's next request"
      value={chosen.claudeEffort ?? "auto"}
      onChange={(event) =>
        void saveAgentOptions("set_claude_options", { effort: event.target.value })
      }
    >
      <option value="auto">Effort: default</option>
      <option value="low">Effort: Low</option>
      <option value="medium">Effort: Medium</option>
      <option value="high">Effort: High</option>
      <option value="xhigh">Effort: Extra high</option>
      <option value="max">Effort: Max</option>
    </select>
  );

  return (
    <div className="app">
      <header className="top">
        <span className="brand">
          <span className="brand-icon">T</span>Trayvora
        </span>
        <span className="subtle">Agent workspace</span>
        <button onClick={() => void openQuestions("short")}>
          Quick questions
        </button>
        <button onClick={() => void openQuestions("long")}>
          Deep questions
        </button>
        <button type="button" onClick={() => void openRequestHistory()}>
          History
        </button>
        <button type="button" onClick={() => setShowDiagnostics(true)}>
          Diagnostics
        </button>
        <ShellLogButtons />
        <div className="spacer" />
        <button
          title="Toggle theme"
          onClick={() =>
            void save({
              ...settings,
              theme: settings.theme === "dark" ? "light" : "dark",
            })
          }
        >
          {settings.theme === "dark" ? <Sun size={16} /> : <Moon size={16} />}
        </button>
        <button title="Settings" onClick={() => setSettingsOpen(true)}>
          <Settings size={16} />
        </button>
      </header>
      <div className="workbench">
        {left && (
          <aside
            className="sidebar"
            style={{ width: paneWidths.sessions ?? settings.sessionsWidth }}
          >
            <div className="bar">
              <strong>Sessions</strong>
              <div className="spacer" />
              <button
                title="New folder (F7)"
                aria-label="New folder"
                onClick={() => editFolder(null)}
              >
                <FolderPlus size={16} />
              </button>
              <button title="Collapse sessions" onClick={() => setLeft(false)}>
                <PanelLeftClose size={16} />
              </button>
            </div>
            <button className="primary new" onClick={() => void create()}>
              <Plus size={16} />
              New discussion
            </button>
            <input
              placeholder="Search sessions…"
              value={search}
              onChange={(e) => setSearch(e.target.value)}
            />
            <button className="new" onClick={() => void importSession()}>
              <Download size={15} />
              Import discussion
            </button>
            <LegacyOrganizerImport
              className="new"
              onImported={async (result) => {
                const ids = new Set([
                  ...result.imported,
                  ...result.alreadyImported,
                ]);
                const imported = (
                  await invoke<Session[]>("list_sessions")
                ).filter((session) => ids.has(session.id));
                for (const session of imported) upsert(session);
                await refreshFolders();
              }}
            />
            <DiscussionTree
              rows={visibleRows?.query === treeQuery ? visibleRows.rows : undefined}
              activeId={active?.id}
              searching={Boolean(treeQuery)}
              select={(id) => void select(id)}
              create={(parent) => void create(parent)}
              renameSession={beginRenameSession}
              exportSession={(id) => void exportMarkdown(id)}
              deleteSession={(id) => void removeSession(id)}
              addFolder={editFolder}
              renameFolder={(id) => editFolder(null, id)}
              collapse={(id, collapsed) =>
                void changeFolder("collapse_discussion_folder", {
                  id,
                  collapsed,
                })
              }
              removeFolder={(id, recursive) => void removeFolder(id, recursive)}
              folderWorkspace={(id, clear) => void setFolderWorkspace(id, clear)}
              move={moveTreeItems}
              validateMove={async (items, parent) =>
                (await run<boolean>("validate_discussion_move", {
                  items,
                  parent,
                  revision: folderLayout.revision,
                })) === true
              }
            />
            <button
              className="settings-link"
              onClick={() => setSettingsOpen(true)}
            >
              <Settings size={16} />
              Settings
            </button>
          </aside>
        )}
        {left && (
          <div
            className="pane-divider"
            role="separator"
            aria-label="Resize sessions"
            aria-orientation="vertical"
            tabIndex={0}
            onPointerDown={(event) => {
              event.preventDefault();
              resizePane(
                "sessions",
                event.currentTarget.previousElementSibling as HTMLElement,
                event.clientX,
              );
            }}
            onKeyDown={(event) => {
              if (event.key.startsWith("Arrow")) event.preventDefault();
              paneKey(
                "sessions",
                event.key,
                event.currentTarget.previousElementSibling as HTMLElement,
              );
            }}
          />
        )}
        <main>
          <div className="toolbar">
            {active && (
              <button type="button" onClick={() => setCatchUpOpen(true)}>
                Since you left
                {highlights.length ? ` (${highlights.length})` : ""}
              </button>
            )}
            {active?.parentRoom && (
              <button
                type="button"
                onClick={() => void switchAside("return_from_aside")}
              >
                Back to task
              </button>
            )}
            {!left && (
              <button title="Show sessions" onClick={() => setLeft(true)}>
                <PanelLeftClose size={16} />
              </button>
            )}
            <MessageSquare size={16} />
            <div className="account-readiness-badges">
              {accounts.map((row) => (
                <AgentReadiness
                  key={row.agent}
                  agent={row.agent}
                  status={row.status}
                  onOpen={() => {
                    setSettingsSection("agentAccounts");
                    setSettingsOpen(true);
                  }}
                />
              ))}
            </div>
            <strong className="truncate">
              {active?.title ?? "New discussion"}
            </strong>
            <div className="spacer" />
            <button
              className="icon-only"
              aria-expanded={!headerCollapsed}
              title={headerCollapsed ? "Show chat settings" : "Hide chat settings"}
              aria-label={headerCollapsed ? "Show chat settings" : "Hide chat settings"}
              onClick={() => setHeaderCollapsed(!headerCollapsed)}
            >
              {headerCollapsed ? <ChevronDown size={16} /> : <ChevronUp size={16} />}
            </button>
            <button
              title={
                active?.workspace
                  ? `${t(
                      active.workspaceFromFolder
                        ? "Workspace from the discussion's folder:"
                        : "This discussion's own workspace:",
                    )} ${active.workspace}. ${t("Click to choose another folder for this discussion only.")}`
                  : "Choose a workspace folder for this discussion"
              }
              onClick={() => void workspace()}
            >
              <FolderOpen size={15} />
              {active?.workspace
                ? active.workspaceFromFolder
                  ? "Folder workspace"
                  : "Workspace"
                : "Add folder"}
            </button>
            {active?.workspace &&
              !active.workspaceFromFolder &&
              folderWorkspace(folderLayout.rooms[active.id]) && (
                <button
                  title={`${t("Use the folder's workspace instead:")} ${folderWorkspace(
                    folderLayout.rooms[active.id],
                  )}`}
                  onClick={() => void useFolderWorkspace()}
                >
                  Use folder's
                </button>
              )}
            <button title="Toggle Files" onClick={() => setRight(!right)}>
              <PanelRightClose size={16} />
            </button>
          </div>
          {!headerCollapsed && (
            <div className="agent-header" role="group" aria-label="Chat settings">
              <div className="agent-header-chips">
                <button
                  className={"agent-chip" + (headerEditor === "codex" ? " selected" : "")}
                  aria-expanded={headerEditor === "codex"}
                  title="Where Codex answers: Trayvora's own Codex or a Codex Desktop chat"
                  onClick={() => setHeaderEditor(headerEditor === "codex" ? null : "codex")}
                >
                  <span className="agent-chip-name">Codex</span>
                  <span className="agent-chip-value">
                    {active?.desktopDraft
                      ? "New Desktop chat"
                      : active?.providerSessions?.["codex-desktop"]
                        ? "Desktop chat"
                        : "Trayvora's own"}
                  </span>
                  <ChevronDown size={13} />
                </button>
                <button
                  className={"agent-chip" + (headerEditor === "claude" ? " selected" : "")}
                  aria-expanded={headerEditor === "claude"}
                  title={
                    active?.claudeBinding
                      ? active.claudeBinding.title +
                        "\n" +
                        active.claudeBinding.workspace +
                        "\nProfile: " +
                        active.claudeBinding.profile
                      : "Which Claude Code chat Claude continues, and what it may do"
                  }
                  onClick={() => setHeaderEditor(headerEditor === "claude" ? null : "claude")}
                >
                  <span className="agent-chip-name">Claude</span>
                  <span className="agent-chip-value" data-i18n-skip={active?.claudeBinding ? true : undefined}>
                    {active?.claudeBinding ? active.claudeBinding.title : "New chat"}
                  </span>
                  <ChevronDown size={13} />
                </button>
                <button
                  className="agent-header-hide"
                  title="Hide chat settings; the arrow in the toolbar shows them again"
                  aria-label="Hide chat settings"
                  onClick={() => {
                    setHeaderEditor(null);
                    setHeaderCollapsed(true);
                  }}
                >
                  <ChevronUp size={13} />
                  Hide
                </button>
              </div>
              {headerEditor === "codex" && (
                <div className="agent-header-editor">
                  <button
                    className="field-button"
                    onClick={async () => {
                      if (await ensureDiscussion()) void findDesktop();
                    }}
                  >
                    Choose Codex Desktop chat…
                  </button>
                  {(active?.desktopDraft || active?.providerSessions?.["codex-desktop"]) && (
                    <button className="field-button" onClick={() => void linkDesktop(null)}>
                      Use Trayvora's own Codex
                    </button>
                  )}
                  {active?.providerSessions?.["codex-desktop"] && (
                    <button
                      className="field-button"
                      onClick={() => void run("open_original_codex_chat", { id: active.id })}
                    >
                      Open in Codex
                    </button>
                  )}
                  {(active?.desktopDraft || active?.providerSessions?.["codex-desktop"]) && (
                    <span className="subtle">
                      {active?.desktopDraft
                        ? "Your first message creates the Codex Desktop chat in the selected workspace."
                        : "Codex answers in the linked Codex Desktop chat."}
                    </span>
                  )}
                </div>
              )}
              {headerEditor === "claude" && (
                <div className="agent-header-editor">
                  <button
                    className="field-button"
                    onClick={async () => {
                      if (await ensureDiscussion()) void findClaude();
                    }}
                  >
                    Choose Claude chat…
                  </button>
                  <select
                    aria-label="Claude permissions"
                    title={
                      "Ask: tools that need approval ask in Trayvora or are declined.\n" +
                      "Allow file edits: Claude creates and changes files; commands still ask.\n" +
                      "Allow everything: any command without asking. Use only for trusted tasks."
                    }
                    // A discussion made from here starts with Allow everything.
                    value={active ? (active.claudePermissionMode ?? "default") : "bypassPermissions"}
                    onChange={(event) => void setClaudePermissions(event.target.value)}
                  >
                    <option value="default">Claude: Ask</option>
                    <option value="acceptEdits">Claude: Allow file edits</option>
                    <option value="bypassPermissions">Claude: Allow everything</option>
                  </select>
                  <span className="subtle">
                    {active?.claudeBinding
                      ? "Claude continues the chosen Claude Code chat."
                      : "The first message to Claude starts a new Claude Code chat."}
                  </span>
                </div>
              )}
            </div>
          )}
          {!!active?.missingLegacyAttachments?.length && (
            <details className="notice">
              <summary>
                {active.missingLegacyAttachments.length === 1
                  ? "One attachment was missing from Trayvora Classic"
                  : `${active.missingLegacyAttachments.length} attachments were missing from Trayvora Classic`}
              </summary>
              <ul>
                {active.missingLegacyAttachments.map((name) => (
                  <li key={name}>{name}</li>
                ))}
              </ul>
            </details>
          )}
          <div
            className="conversation"
            ref={scroll}
            onScroll={() => {
              const box = scroll.current;
              if (box)
                following.current =
                  box.scrollHeight - box.scrollTop - box.clientHeight < 60;
            }}
          >
            {!active?.messages.length ? (
              <div className="welcome">
                <div className="welcome-icon">
                  <Terminal size={30} />
                </div>
                <h1>Build together.</h1>
                <p>
                  One workspace for your conversations with Codex and Claude.
                </p>
                <div className="cards">
                  <div>
                    <Bot />
                    <h3>Your agents</h3>
                    <p>Choose an agent and start a discussion.</p>
                  </div>
                  <div>
                    <FolderOpen />
                    <h3>Your workspace</h3>
                    <p>Connect a project folder to give your task context.</p>
                  </div>
                </div>
              </div>
            ) : (
              active.messages.map((m) => (
                <article
                  key={m.id}
                  id={"message-" + m.id}
                  className={"message " + m.role}
                >
                  <div className="message-header">
                    <span className="avatar">
                      {m.role === "user"
                        ? "Y"
                        : m.agent === "claude"
                          ? "Cl"
                          : "Cx"}
                    </span>
                    <strong>
                      {m.role === "user"
                        ? "You"
                        : m.role === "command"
                          ? m.agent === "claude"
                            ? "Claude CLI"
                            : "Codex CLI"
                          : m.agent === "claude"
                            ? "Claude"
                            : "Codex"}
                    </strong>
                    {m.role === "user" &&
                      ["unconfirmed", "unanswered"].includes(m.status) && (
                        <span className="subtle">
                          {m.status === "unconfirmed"
                            ? "Delivery unconfirmed"
                            : "Update unanswered"}
                        </span>
                      )}
                    {m.role === "assistant" && m.status !== "complete" && (
                      <span className="subtle">
                        {m.status === "running"
                          ? "Working…"
                          : m.status === "cancelled"
                            ? "Stopped"
                            : m.status === "failed"
                              ? "Failed"
                              : m.status}
                      </span>
                    )}
                  </div>
                  {m.role === "command" &&
                    mcpReceipts[m.id] &&
                    (m.agent === "codex" || m.agent === "claude") && (
                      <button
                        type="button"
                        disabled={consoleStarting}
                        onClick={() =>
                          void startConsole(
                            m.agent as AccountAgent,
                            mcpReceipts[m.id],
                          )
                        }
                      >
                        Manage MCP in console
                      </button>
                    )}
                  {m.role === "assistant" &&
                    m.agent === "codex" &&
                    m.remoteThreadId && (
                      <button
                        type="button"
                        onClick={() =>
                          void run("open_original_codex_chat", {
                            id: active.id,
                            messageId: m.id,
                          })
                        }
                      >
                        Open in Codex Desktop
                      </button>
                    )}
                  {m.role === "assistant" &&
                    m.remoteThreadId &&
                    (m.remoteTurnId || m.desktopDeliveryMarker) &&
                    ["unconfirmed", "failed", "cancelled"].includes(
                      m.status,
                    ) && (
                      <button
                        onClick={() =>
                          void queueAction("check_reply", { messageId: m.id })
                        }
                      >
                        Check reply
                      </button>
                    )}
                  {m.role === "assistant" &&
                    m.status === "complete" &&
                    m.content.trim() && (
                      <button
                        type="button"
                        title="Read aloud"
                        aria-label="Read aloud"
                        onClick={() =>
                          void run("speak_text", { text: m.content })
                        }
                      >
                        <Volume2 size={15} />
                      </button>
                    )}
                  {m.role === "assistant" &&
                    m.status === "complete" &&
                    m.content.trim() && (
                      <button
                        type="button"
                        onClick={() =>
                          void switchAside(
                            active.parentRoom
                              ? "return_from_aside"
                              : "open_aside",
                            m.id,
                          )
                        }
                      >
                        {active.parentRoom ? "Use in task" : "Ask aside"}
                      </button>
                    )}
                  {m.role === "assistant" &&
                    m.status === "complete" &&
                    m.content.trim() &&
                    (m.agent === "codex" || m.agent === "claude") && (
                      <button
                        type="button"
                        title="Prepare a local draft and review the text before you send it"
                        onClick={() => void prepareReview(m.id)}
                      >
                        Draft review with{" "}
                        {m.agent === "codex" ? "Claude" : "Codex"}
                      </button>
                    )}
                  {m.content.trim() && (
                    <button
                      type="button"
                      title="Copy original Markdown"
                      onClick={() =>
                        void navigator.clipboard
                          .writeText(m.content)
                          .catch((error) => setError(String(error)))
                      }
                    >
                      Copy Markdown
                    </button>
                  )}
                  {m.role === "assistant" && (
                    <WorkLog
                      agent={m.agent === "claude" ? "Claude" : "Codex"}
                      steps={m.activityDetails}
                      legacy={m.activity}
                      working={m.status === "running"}
                      askDisabled={askingPreview}
                      onAsk={(step, selectedText) =>
                        void askFromActivity(m.id, step.id, selectedText)
                      }
                    />
                  )}
                  {m.decision && (
                    <section
                      className="decision-card"
                      aria-label="Needs your decision"
                    >
                      <strong>Needs your decision</strong>
                      <p>{m.decision.question}</p>
                      <p className="subtle">
                        Reply to{" "}
                        {m.decision.audience.routes
                          .map((route) =>
                            route.agent === "claude"
                              ? "Claude"
                              : route.agent === "codex"
                                ? "Codex"
                                : route.agent,
                          )
                          .join(" and ")}
                      </p>
                      {m.decision.resolutionPostId ||
                      active.messages.some(
                        (message) => message.resolvesDecision === m.id,
                      ) ? (
                        <span role="status" className="subtle">
                          Choice recorded
                        </span>
                      ) : (
                        <div className="decision-options">
                          {m.decision.options.map((option, index) => (
                            <button
                              key={index}
                              disabled={decisionSending !== null}
                              onClick={() => void resolveDecision(m.id, index)}
                            >
                              {option}
                            </button>
                          ))}
                        </div>
                      )}
                      {decisionSending === m.id && (
                        <span role="status" className="subtle">
                          Recording your choice…
                        </span>
                      )}
                    </section>
                  )}{" "}
                  {!m.decision && (
                    <div className="message-text">
                      {m.role === "assistant" && settings.plainReplies ? (
                        <PlainReply content={m.content} />
                      ) : m.role === "assistant" ? (
                        <ReplyMarkdown
                          content={m.content}
                          sessionId={active.id}
                          messageId={m.id}
                          agent={m.agent}
                          media={!!explorerData}
                          actions={replyActions}
                        />
                      ) : (
                        m.content
                      )}
                      {Boolean(m.attachmentIds?.length) && (
                        <div className="message-attachments">
                          {m.attachmentIds?.map((attachmentId) => {
                            const file = attachments.find(
                              (attachment) => attachment.id === attachmentId,
                            );
                            if (!file) return null;
                            return file.mime.startsWith("image/") ? (
                              <MediaThumbnail
                                key={attachmentId}
                                sessionId={active.id}
                                target={{ kind: "attachment", attachmentId }}
                                label={file.name}
                                onOpen={() =>
                                  void previewAttachment(attachmentId)
                                }
                              />
                            ) : (
                              <button
                                key={attachmentId}
                                onClick={() =>
                                  void previewAttachment(attachmentId)
                                }
                              >
                                {file.name}
                              </button>
                            );
                          })}
                        </div>
                      )}
                    </div>
                  )}
                  {m.role === "assistant" &&
                    !m.decision &&
                    m.content &&
                    !["running", "streaming", "queued", "pending"].includes(
                      m.status,
                    ) && (
                      <button
                        className="forward-reply"
                        onClick={() => {
                          setAgent(m.agent === "codex" ? "claude" : "codex");
                          setDraft(
                            "Please review this response from " +
                              m.agent +
                              ":\n\n" +
                              m.content +
                              "\n\n",
                          );
                        }}
                      >
                        Ask {m.agent === "codex" ? "Claude" : "Codex"} about
                        this reply
                      </button>
                    )}
                  {m.error && <div className="error">{m.error}</div>}
                </article>
              ))
            )}
          </div>
          {error && (
            <div className="error notice">
              {error}
              <button onClick={() => setError("")}>
                <X size={14} />
              </button>
            </div>
          )}
          {displayedConsole && (
            <div className="discussion-consoles" hidden={!consoleVisible}>
              {consoles.length > 1 && (
                <nav
                  className="discussion-console-tabs"
                  aria-label="Open interactive consoles"
                >
                  {consoles.map((entry, index) => (
                    <button
                      type="button"
                      key={entry.id}
                      aria-pressed={entry.id === displayedConsole.id}
                      onClick={() => {
                        setConsoleId(entry.id);
                        setConsoleClosing(null);
                      }}
                    >
                      {entry.title} · {index + 1}
                    </button>
                  ))}
                </nav>
              )}
              <Suspense fallback={<p role="status">Loading console…</p>}>
                {consoles.map((entry) => (
                  <InteractiveTerminal
                    key={entry.id}
                    terminal={entry}
                    visible={consoleVisible && entry.id === displayedConsole.id}
                    onStop={() => setConsoleClosing(entry)}
                    onClose={() => {
                      setConsoleVisible(false);
                      setConsoleClosing(null);
                    }}
                  />
                ))}
              </Suspense>
              {consoleClosing && (
                <div className="discussion-console-confirm" role="alert">
                  <span>
                    Close this console and end any processes it is running?
                  </span>
                  <button type="button" onClick={() => setConsoleClosing(null)}>
                    Keep console
                  </button>
                  <button
                    type="button"
                    onClick={() => void closeConsole(consoleClosing)}
                  >
                    Close console
                  </button>
                </div>
              )}
            </div>
          )}
          <div
            className="composer-divider"
            role="separator"
            aria-label="Resize message box"
            aria-orientation="horizontal"
            title="Drag to change the message box height. Double-click restores it."
            tabIndex={0}
            onPointerDown={(event) => {
              event.preventDefault();
              resizeComposer(event.clientY);
            }}
            onDoubleClick={() => {
              setComposerHeight(undefined);
              void save({ ...settings, composerHeight: undefined });
            }}
            onKeyDown={(event) => {
              if (event.key === "ArrowUp" || event.key === "ArrowDown") {
                event.preventDefault();
                composerKey(event.key);
              }
            }}
          />
          <div className="composer">
            <div className="composer-tabs">
              {(["chat", "codex", "claude"] as const).map((mode) => (
                <button
                  key={mode}
                  className={"tab " + (composerMode === mode ? "active" : "")}
                  onClick={() => changeComposerMode(mode)}
                >
                  {mode === "chat"
                    ? "Chat"
                    : mode === "codex"
                      ? "Command Codex"
                      : "Command Claude"}
                </button>
              ))}
              {composerMode !== "chat" && (
                <button
                  type="button"
                  onClick={() => void startConsole(composerMode)}
                  disabled={consoleStarting}
                >
                  <Terminal size={16} />{" "}
                  {consoleStarting ? "Opening…" : "Open interactive console"}
                </button>
              )}
              {composerMode !== "chat" && (
                <button
                  type="button"
                  title="Plain PowerShell in this discussion's workspace"
                  onClick={() => void startConsole("powershell")}
                  disabled={consoleStarting}
                >
                  <Terminal size={16} /> PowerShell
                </button>
              )}
              {displayedConsole && !consoleVisible && (
                <button type="button" onClick={() => setConsoleVisible(true)}>
                  Show consoles
                </button>
              )}
              {composerMode === "chat" && (
                <span
                  className="subtle composer-shortcuts"
                  title="Enter sends or updates · Ctrl + Enter queues · Shift + Enter adds a line"
                >
                  Enter sends or updates · Ctrl + Enter queues · Shift + Enter
                  adds a line
                </span>
              )}
            </div>
            <textarea
              ref={composerInput}
              style={
                (composerHeight ?? settings.composerHeight)
                  ? {
                      height: composerLimit(
                        composerHeight ?? settings.composerHeight ?? 87,
                      ),
                      maxHeight: "none",
                    }
                  : undefined
              }
              placeholder={
                composerMode !== "chat"
                  ? "Type / for " +
                    (composerMode === "codex" ? "Codex" : "Claude") +
                    " commands…"
                  : "Message " +
                    (agent === "codex"
                      ? "Codex"
                      : agent === "claude"
                        ? "Claude"
                        : "both agents") +
                    "…"
              }
              value={composerMode === "chat" ? draft : commandInput}
              onPaste={(event) => {
                if (composerMode !== "chat" || !active?.id) return;
                const image = Array.from(event.clipboardData.files).find(
                  (file) => file.type.startsWith("image/"),
                );
                if (!image) return;
                event.preventDefault();
                void pasteImage(active.id, image).catch((error) =>
                  setError(String(error)),
                );
              }}
              onChange={(e) =>
                composerMode === "chat"
                  ? saveDraft(e.target.value)
                  : editCommand(e.target.value)
              }
              onKeyDown={(e) => {
                if (composerMode !== "chat") {
                  if (e.nativeEvent.isComposing) return;
                  if (e.key === "Escape") {
                    e.preventDefault();
                    commandVersion.current++;
                    suggestionVersion.current++;
                    setCommandContext("");
                    setCommandDismissed(true);
                    setCommandChoices([]);
                    return;
                  }
                  if (e.key === "ArrowDown" || e.key === "ArrowUp") {
                    if (commandChoices.length) {
                      e.preventDefault();
                      setCommandIndex(
                        (index) =>
                          (index +
                            (e.key === "ArrowDown" ? 1 : -1) +
                            commandChoices.length) %
                          commandChoices.length,
                      );
                    }
                    return;
                  }
                  if (e.key === "Enter" && !e.shiftKey) {
                    e.preventDefault();
                    if (e.repeat) return;
                    if (commandChoices.length)
                      insertCommand(commandChoices[commandIndex].command);
                    else void runCommand();
                  }
                  return;
                }
                if (
                  e.key === "Enter" &&
                  !e.shiftKey &&
                  !e.nativeEvent.isComposing
                ) {
                  e.preventDefault();
                  if (!e.repeat) void submit(e.ctrlKey || e.metaKey ? "queue" : "automatic");
                }
              }}
            />
            {composerMode !== "chat" && commandContext && (
              <p role="status" className="subtle command-context">
                {commandContext}
              </p>
            )}
            {composerMode !== "chat" && commandChoices.length > 0 && (
              <div
                className="command-suggestions"
                role="listbox"
                aria-label="Command suggestions"
              >
                {commandChoices.map((choice, index) => (
                  <button
                    type="button"
                    role="option"
                    aria-selected={index === commandIndex}
                    className={index === commandIndex ? "selected" : ""}
                    key={choice.command}
                    onMouseDown={(event) => event.preventDefault()}
                    onClick={() => insertCommand(choice.command)}
                  >
                    <code>{choice.command}</code>
                    <span className="subtle">{choice.description}</span>
                  </button>
                ))}
              </div>
            )}
            {commandBusy && (
              <p role="status" className="subtle">
                Running command…
              </p>
            )}
            {steerStatus && (
              <p role="status" className="subtle steer-status">
                {steerStatus}
              </p>
            )}
            {blockedSend && (
              <div role="alert" className="settings-blocked">
                <span>{SETTINGS_NOT_SAVED}</span>
                <button type="button" onClick={() => sendWithPreviousSettings()}>
                  Send with the previous settings
                </button>
              </div>
            )}
            {active && (
              <div className="queue-controls">
                <button
                  onClick={() =>
                    void queueAction("set_queue_paused", {
                      paused: !active.queuePaused,
                    })
                  }
                >
                  {active.queuePaused ? "Resume queue" : "Pause queue"}
                </button>
                {busy &&
                  ["codex", "claude"].map((provider) => (
                    <button
                      key={provider}
                      onClick={() =>
                        void run("stop_agent", {
                          id: active.id,
                          agent: provider,
                        })
                      }
                    >
                      Stop {provider === "codex" ? "Codex" : "Claude"}
                    </button>
                  ))}
                {(active.queue ?? [])
                  .filter((entry) => entry.status !== "complete")
                  .map((entry) => (
                    <div className="queue-entry" key={entry.id}>
                      <span>
                        {entry.recipient} · {entry.status}
                      </span>
                      <span>
                        {entry.decisionRoute ? "Decision · " : ""}
                        <span title={entry.text} data-i18n-skip>
                          {entry.text}
                        </span>
                      </span>
                      {entry.status === "queued" && (
                        <>
                          {!entry.decisionRoute && (
                            <button
                              onClick={() => {
                                const text = prompt(
                                  "Edit queued message",
                                  entry.text,
                                );
                                if (text !== null)
                                  void queueAction("edit_queued", {
                                    entryId: entry.id,
                                    text,
                                  });
                              }}
                            >
                              Edit
                            </button>
                          )}
                          <button
                            onClick={() =>
                              void queueAction("remove_queued", {
                                entryId: entry.id,
                              })
                            }
                          >
                            Remove
                          </button>
                        </>
                      )}
                      {entry.status === "not-sent" && (
                        <button
                          onClick={() =>
                            void queueAction("retry_unsent", {
                              entryId: entry.id,
                            })
                          }
                        >
                          Retry unsent
                        </button>
                      )}
                      {entry.status === "unconfirmed" && (
                        <button
                          onClick={() => {
                            if (
                              confirm(
                                "Release this queue hold? This lets later messages continue and does not resend this message.",
                              )
                            )
                              void queueAction("resolve_unconfirmed", {
                                entryId: entry.id,
                              });
                          }}
                        >
                          Release queue hold
                        </button>
                      )}
                    </div>
                  ))}
              </div>
            )}{" "}
            {draftFiles.length > 0 && (
              <div className="attachment-list">
                {draftFiles.map((file) => (
                  <div key={file.id}>
                    <input
                      type="checkbox"
                      checked={selectedAttachments.includes(file.id)}
                      aria-label={`Attach ${file.name}`}
                      onChange={(event) => {
                        const selected = attachmentSelection.current;
                        if (event.target.checked && selected.length >= 20) {
                          setError("Choose up to 20 attachments per message.");
                          return;
                        }
                        saveAttachmentSelection(
                          event.target.checked
                            ? [...selected, file.id]
                            : selected.filter((id) => id !== file.id),
                        );
                      }}
                    />
                    {active && file.mime.startsWith("image/") ? (
                      <MediaThumbnail
                        sessionId={active.id}
                        target={{ kind: "attachment", attachmentId: file.id }}
                        label={file.name}
                        onOpen={() => void previewAttachment(file.id)}
                      />
                    ) : (
                      <button onClick={() => void previewAttachment(file.id)}>
                        {file.name}
                      </button>
                    )}
                    <button
                      title={savedAttachmentIds.has(file.id) ? "Remove from draft" : "Remove attachment"}
                      onClick={() => void removeAttachment(file.id)}
                    >
                      <X size={13} />
                    </button>
                  </div>
                ))}
              </div>
            )}
            {optionsOpen && (
              <div className="composer-options" role="group" aria-label="Message options">
                {usesCodex && agent !== "codex" && (
                  <div className="composer-field">
                    <span>{agent === "both" ? "Codex effort" : "Codex model"}</span>
                    <div className="composer-field-row">
                      {agent === "claude" && codexModelSelect}
                      {codexEffortSelect}
                    </div>
                  </div>
                )}
                {usesClaude && agent !== "claude" && (
                  <div className="composer-field">
                    <span>{agent === "both" ? "Claude effort" : "Claude model"}</span>
                    <div className="composer-field-row">
                      {agent === "codex" && claudeModelSelect}
                      {claudeEffortSelect}
                    </div>
                  </div>
                )}
                <div className="composer-field">
                  <span>Tools</span>
                  <div className="composer-field-row">
                    {composerMode === "chat" && (
                      <button
                        type="button"
                        className="field-button"
                        onClick={async () => {
                          const value = await run<string[]>("get_prompt_templates");
                          if (value) setTemplates(value);
                        }}
                      >
                        Templates
                      </button>
                    )}
                    {composerMode === "chat" && (
                      <button
                        type="button"
                        title="Send dictated messages and read completed replies aloud"
                        className={"field-button" + (voiceMode ? " selected" : "")}
                        aria-pressed={voiceMode}
                        disabled={discussionMic || discussionMicBusy}
                        onClick={() => setVoiceMode(!voiceMode)}
                      >
                        Voice mode
                      </button>
                    )}
                    <button
                      className="field-button"
                      onClick={() => {
                        setAudioText(
                          draft ||
                            active?.messages
                              .filter((message) => message.role === "assistant")
                              .at(-1)?.content ||
                            "",
                        );
                        setAudioOpen(true);
                      }}
                    >
                      <Volume2 size={15} />
                      Audio tools
                    </button>
                  </div>
                </div>
              </div>
            )}
            <div className="composer-bottom">
              <div className="composer-main">
                <button
                  className="icon-only"
                  disabled={!active}
                  title="Attach files"
                  aria-label="Attach files"
                  onClick={() => void addAttachments()}
                >
                  <Plus size={16} />
                </button>
                <div className="segmented" role="group" aria-label="Send to">
                  {["codex", "claude", "both"].map((a) => (
                    <button
                      key={a}
                      className={agent === a ? "selected" : ""}
                      aria-pressed={agent === a}
                      onClick={() => {
                        setAgent(a);
                        saveDraft(draft, { recipient: a });
                      }}
                    >
                      {a === "codex" ? "Codex" : a === "claude" ? "Claude" : "Both"}
                    </button>
                  ))}
                </div>
                {agent !== "claude" && codexModelSelect}
                {agent === "codex" && codexEffortSelect}
                {agent !== "codex" && claudeModelSelect}
                {agent === "claude" && claudeEffortSelect}
                {agent !== "both" && (
                  <select
                    aria-label="Response routing"
                    title="Who answers after this reply"
                    value={nextRecipient}
                    onChange={(event) => {
                      const next = event.target.value as typeof nextRecipient;
                      setNextRecipient(next);
                      saveDraft(draft, {
                        delivery: { next, rounds: discussionRounds },
                      });
                    }}
                  >
                    <option value="reply">Reply to me</option>
                    <option value="relay">
                      {agent === "codex" ? "Then Claude answers" : "Then Codex answers"}
                    </option>
                    <option value="discuss">Discuss together</option>
                  </select>
                )}
                {agent !== "both" && nextRecipient === "discuss" && (
                  <input
                    aria-label="Discussion rounds"
                    title="Discussion rounds"
                    className="rounds-input"
                    type="number"
                    min={1}
                    max={10}
                    value={discussionRounds}
                    onChange={(event) => {
                      const value = event.currentTarget.valueAsNumber;
                      if (Number.isInteger(value) && value >= 1 && value <= 10) {
                        setDiscussionRounds(value);
                        saveDraft(draft, {
                          delivery: { next: nextRecipient, rounds: value },
                        });
                      }
                    }}
                  />
                )}
                <button
                  className={"options-toggle" + (optionsOpen ? " selected" : "")}
                  aria-expanded={optionsOpen}
                  title="Models and tools"
                  onClick={() => setOptionsOpen(!optionsOpen)}
                >
                  <SlidersHorizontal size={15} />
                  Options
                  {optionsChanged > 0 && (
                    <span className="options-badge">{optionsChanged}</span>
                  )}
                </button>
              </div>
              <div className="composer-actions">
                {composerMode === "chat" && (
                  <>
                    {discussionMic && <RecordingLevel active />}
                    <button
                      type="button"
                      className={"icon-only" + (discussionMic ? " selected" : "")}
                      title={discussionMic ? "Stop recording" : "Dictate a message"}
                      aria-label={discussionMic ? "Stop recording" : "Dictate a message"}
                      disabled={discussionMicBusy}
                      onClick={() => void toggleDiscussionMic()}
                    >
                      {discussionMic ? <Square size={15} /> : <Mic size={16} />}
                    </button>
                  </>
                )}
                {canSteer && (
                  <button
                    disabled={!draft.trim() || steering || sending}
                    onClick={() => void submit("update")}
                  >
                    {steering ? "Sending update…" : "Update current task"}
                  </button>
                )}
                {busy && (
                  <button
                    onClick={() =>
                      active && void run("stop_message", { id: active.id })
                    }
                  >
                    <Square size={14} />
                    Stop session
                  </button>
                )}
                <button
                  className="primary"
                  disabled={
                    composerMode === "chat"
                      ? !draft.trim() || sending || steering
                      : !commandInput.trim() || commandBusy
                  }
                  onClick={() =>
                    composerMode === "chat" ? void submit("queue") : void runCommand()
                  }
                >
                  <Send size={16} />
                  {composerMode !== "chat"
                    ? "Run command"
                    : busy
                      ? "Queue message"
                      : "Send"}
                </button>
              </div>
            </div>
          </div>
        </main>
        {right && (
          <div
            className="pane-divider pane-divider-files"
            role="separator"
            aria-label="Resize Files"
            aria-orientation="vertical"
            tabIndex={0}
            onPointerDown={(event) => {
              event.preventDefault();
              resizePane(
                "files",
                event.currentTarget.nextElementSibling as HTMLElement,
                event.clientX,
              );
            }}
            onKeyDown={(event) => {
              if (event.key.startsWith("Arrow")) event.preventDefault();
              paneKey(
                "files",
                event.key,
                event.currentTarget.nextElementSibling as HTMLElement,
              );
            }}
          />
        )}
        <aside
          className="files"
          style={{
            display: right ? undefined : "none",
            width: paneWidths.files ?? settings.filesWidth,
          }}
        >
          <div className="bar">
            <strong>Files</strong>
            <div className="spacer" />
            <button title="Collapse Files" onClick={() => setRight(false)}>
              <PanelRightClose size={16} />
            </button>
          </div>
          {explorerData?.warnings.map((warning) => (
            <p key={warning} className="subtle workspace-warning" role="status">
              {warning}
            </p>
          ))}
          <WorkspaceExplorer
            sessionId={active?.id ?? null}
            roots={workspaceRoots}
            visible={right}
            revision={explorerRevision}
            pending={Boolean(active && !explorerData)}
            chooseFolder={() => void chooseExplorerFolder()}
            removeFolder={(rootId) => void removeExplorerFolder(rootId)}
            refreshRoots={() => void loadExplorerRoots(true)}
            chooseFile={() => void openLocalFile()}
            onOpen={(rootId, path, showDiff) =>
              void openFile(rootId, path, showDiff ? "unified" : undefined)
            }
          />
        </aside>
      </div>
      {preview && (
        <div
          className={preview.rootId ? "file-preview-surface" : "modal-backdrop"}
          style={
            preview.rootId
              ? {
                  width: previewMaximized
                    ? "100%"
                    : (previewWidth ?? "min(1040px, 78vw)"),
                }
              : undefined
          }
        >
          {preview.rootId && !previewMaximized && (
            <div
              className="preview-resize"
              role="separator"
              aria-label="Resize file preview"
              aria-orientation="vertical"
              tabIndex={0}
              onPointerDown={(event) => {
                event.preventDefault();
                event.currentTarget.setPointerCapture(event.pointerId);
                previewDrag.current = {
                  pointer: event.pointerId,
                  x: event.clientX,
                  width:
                    event.currentTarget.parentElement?.getBoundingClientRect()
                      .width ?? window.innerWidth,
                };
              }}
              onPointerMove={(event) => {
                const drag = previewDrag.current;
                if (!drag || drag.pointer !== event.pointerId) return;
                setPreviewWidth(
                  Math.min(
                    window.innerWidth,
                    Math.max(
                      Math.min(420, window.innerWidth),
                      drag.width + drag.x - event.clientX,
                    ),
                  ),
                );
              }}
              onLostPointerCapture={() => {
                previewDrag.current = null;
              }}
              onKeyDown={(event) => {
                if (event.key !== "ArrowLeft" && event.key !== "ArrowRight")
                  return;
                event.preventDefault();
                const width =
                  event.currentTarget.parentElement?.getBoundingClientRect()
                    .width ?? window.innerWidth;
                setPreviewWidth(
                  Math.min(
                    window.innerWidth,
                    Math.max(
                      Math.min(420, window.innerWidth),
                      width + (event.key === "ArrowLeft" ? 32 : -32),
                    ),
                  ),
                );
              }}
            />
          )}
          <div
            className={
              preview.rootId
                ? "preview modal file-preview-panel"
                : "preview modal"
            }
          >
            <div className="bar">
              <strong className="truncate" title={preview.path}>
                {preview.path}
              </strong>
              {preview.rootId && (
                <>
                  <button
                    className={preview.mode === "source" ? "selected" : ""}
                    onClick={() =>
                      void openFile(preview.rootId, preview.path, "source")
                    }
                  >
                    Source
                  </button>
                  {preview.htmlAvailable && (
                    <button
                      className={preview.mode === "html" ? "selected" : ""}
                      onClick={() =>
                        void openFile(preview.rootId, preview.path, "html")
                      }
                    >
                      HTML preview
                    </button>
                  )}
                  <button
                    className={preview.mode === "unified" ? "selected" : ""}
                    onClick={() =>
                      void openFile(preview.rootId, preview.path, "unified")
                    }
                  >
                    Unified diff
                  </button>
                  <button
                    className={preview.mode === "split" ? "selected" : ""}
                    onClick={() =>
                      void openFile(preview.rootId, preview.path, "split")
                    }
                  >
                    Split diff
                  </button>
                </>
              )}
              {preview.mode === "html" && preview.rootId && (
                <button onClick={() => void openHtmlBrowser()}>
                  Open in browser
                </button>
              )}
              {(preview.mode === "unified" || preview.mode === "split") && (
                <>
                  <button
                    title="Previous changed file"
                    onClick={() => void adjacentChange("previous")}
                  >
                    Previous
                  </button>
                  <button
                    title="Next changed file"
                    onClick={() => void adjacentChange("next")}
                  >
                    Next
                  </button>
                </>
              )}
              <button
                title="Open any local text file read-only"
                onClick={() => void openLocalFile()}
              >
                Choose file…
              </button>
              <div className="spacer" />
              {preview.snapshot && !preview.local && (
                <select
                  aria-label="Ask agent"
                  value={previewAgent}
                  onChange={(event) =>
                    setPreviewAgent(
                      event.target.value === "claude" ? "claude" : "codex",
                    )
                  }
                >
                  <option value="codex">Codex</option>
                  <option value="claude">Claude</option>
                </select>
              )}
              {preview.rootId && (
                <button onClick={() => setPreviewMaximized(!previewMaximized)}>
                  {previewMaximized ? "Restore preview" : "Maximize preview"}
                </button>
              )}
              <button
                aria-label="Close preview"
                onClick={() => {
                  previewVersion.current++;
                  setPreview(null);
                }}
              >
                <X size={18} />
              </button>
            </div>
            {preview.error ? (
              <p className="error" role="alert">
                {preview.error}
              </p>
            ) : preview.mode === "html" && preview.html !== undefined ? (
              <iframe
                className="document-html-preview"
                title={"HTML preview of " + preview.path}
                sandbox=""
                referrerPolicy="no-referrer"
                srcDoc={preview.html}
              />
            ) : preview.mode !== "html" && preview.snapshot ? (
              <CodePreview
                snapshot={preview.snapshot}
                mode={preview.mode}
                askDisabled={askingPreview || Boolean(preview.local)}
                onLoadLine={(line) =>
                  void (preview.local
                    ? openLocalFile(preview.path, line)
                    : openFile(preview.rootId, preview.path, "source", line))
                }
                onAsk={(selection, action) =>
                  void askFromPreview(selection, action)
                }
              />
            ) : (
              <pre>{preview.content ?? "Loading…"}</pre>
            )}
          </div>
        </div>
      )}
      {(renaming || folderEditor) && (
        <div className="modal-backdrop">
          <form
            className="modal"
            onSubmit={(event) => {
              event.preventDefault();
              void rename();
            }}
          >
            <div className="bar">
              <h2>
                {folderEditor
                  ? folderEditor.id
                    ? "Rename folder"
                    : "New folder"
                  : "Rename discussion"}
              </h2>
              <div className="spacer" />
              <button
                type="button"
                onClick={() => {
                  setRenaming(null);
                  setFolderEditor(null);
                }}
              >
                <X size={18} />
              </button>
            </div>
            <input
              autoFocus
              value={newTitle}
              onChange={(event) => setNewTitle(event.target.value)}
            />
            <button className="primary" disabled={!newTitle.trim()}>
              {folderEditor && !folderEditor.id ? "Create folder" : "Rename"}
            </button>
          </form>
        </div>
      )}
      {questionMode && (
        <div className="modal-backdrop">
          <div className="modal questions-modal">
            <div className="bar">
              <h2>
                {questionMode === "short"
                  ? "Quick questions"
                  : "Deep questions"}
              </h2>
              <div className="spacer" />
              <button
                disabled={questionBusy}
                onClick={() => setQuestionMode(null)}
              >
                Close
              </button>
            </div>
            <div className="question-history">
              {history.exchanges.map((exchange, index) => (
                <article key={index}>
                  <strong>{exchange.question}</strong>
                  <ReactMarkdown
                    skipHtml
                    remarkPlugins={[remarkGfm]}
                    disallowedElements={["a", "img"]}
                    unwrapDisallowed
                  >
                    {exchange.answer}
                  </ReactMarkdown>
                </article>
              ))}
            </div>
            {questionAnswer && (
              <div className="question-stream">
                <ReactMarkdown
                  skipHtml
                  remarkPlugins={[remarkGfm]}
                  disallowedElements={["a", "img"]}
                  unwrapDisallowed
                >
                  {questionAnswer}
                </ReactMarkdown>
              </div>
            )}
            <textarea
              value={questionText}
              onChange={(event) => setQuestionText(event.target.value)}
              placeholder="Ask a question…"
            />
            <div className="bar">
              <button
                disabled={questionBusy}
                onClick={async () => {
                  const mode = questionMode;
                  if (
                    !window.confirm(
                      "Start a new conversation and clear this mode’s history?",
                    )
                  )
                    return;
                  const history = await run("reset_question_history", { mode });
                  if (history && shownQuestionMode.current === mode) {
                    setQuestionAnswer("");
                    setQuestionText("");
                  }
                }}
              >
                New conversation
              </button>
              <button
                className="primary"
                disabled={questionBusy || !questionText.trim()}
                onClick={() => void askQuestion()}
              >
                Ask
              </button>
              <button
                disabled={!questionBusy}
                onClick={() => void run("stop_question")}
              >
                Stop
              </button>
            </div>
          </div>
        </div>
      )}
      {audioOpen && (
        <div className="modal-backdrop">
          <div className="modal" role="dialog" aria-label="Audio tools" data-audio-tools>
            <div className="bar">
              <h2>Audio tools</h2>
              <div className="spacer" />
              <button
                title="Close audio tools"
                disabled={recording}
                onClick={() => setAudioOpen(false)}
              >
                <X size={18} />
              </button>
            </div>
            <p className="subtle">
              Drop audio files here to transcribe them, or enter text to read aloud.
            </p>
            {settings.transcriptionBackend === "openai" && (
              <p className="subtle">
                Selected files and recordings are sent to OpenAI for
                transcription.
              </p>
            )}
            {settings.speechBackend === "openai" && (
              <p className="subtle">OpenAI generates the speech you hear.</p>
            )}
            <button
              className="new"
              disabled={audioBusy || recording}
              onClick={() => void transcribe()}
            >
              <Mic size={16} />
              Transcribe audio file
            </button>
            <button
              type="button"
              disabled={audioBusy || recording}
              onClick={() => void transcribeFiles()}
            >
              Transcribe multiple files…
            </button>
            <label>
              <input
                type="checkbox"
                checked={batchTimestamps}
                disabled={audioBusy}
                onChange={(event) => setBatchTimestamps(event.target.checked)}
              />
              Include SRT subtitles
              <span className="subtle"> · timing is approximate for cloud models without timestamps</span>
            </label>
            {batchRows.length > 0 && (
              <div className="bar" aria-label="Audio transcription results">
                <select
                  aria-label="Transcribed file"
                  value={batchIndex ?? ""}
                  onChange={(event) => {
                    const index = Number(event.target.value);
                    setBatchIndex(index);
                    setAudioText(batchRows[index].text ?? "");
                    setAudioStatus(
                      batchRows[index].error ?? "Transcript ready.",
                    );
                  }}
                >
                  <option value="" disabled>
                    Select a result
                  </option>
                  {batchRows.map((row, index) => (
                    <option key={index} value={index}>
                      {row.name}
                      {row.error ? " · failed" : ""}
                    </option>
                  ))}
                </select>
                <button
                  type="button"
                  disabled={!audioText.trim()}
                  onClick={() => void saveBatchTranscript("txt")}
                >
                  Export TXT…
                </button>
                <button
                  type="button"
                  disabled={
                    batchIndex === null || !batchRows[batchIndex]?.subtitles
                  }
                  onClick={() => void saveBatchTranscript("srt")}
                >
                  Export SRT…
                </button>
                <button
                  type="button"
                  disabled={!batchRows.some((row) => row.text?.trim())}
                  onClick={async () => {
                    try {
                      const directory = await open({
                        directory: true,
                        multiple: false,
                      });
                      if (typeof directory === "string") {
                        const count = await invoke<number>(
                          "export_audio_batch",
                          { directory, rows: batchRows },
                        );
                        setAudioStatus(`${count} transcript file(s) saved.`);
                      }
                    } catch (error) {
                      setAudioStatus(String(error));
                    }
                  }}
                >
                  Export all…
                </button>
              </div>
            )}
            <button
              className={recording ? "primary new" : "new"}
              disabled={audioBusy}
              onClick={() => void toggleRecording()}
            >
              <Mic size={16} />
              {recording
                ? "Stop recording and transcribe"
                : captureSource === "system"
                  ? "Record system audio"
                  : "Record microphone"}
            </button>
            <label>
              Record from
              <select
                disabled={recording || audioBusy}
                value={captureSource}
                onChange={(event) =>
                  setCaptureSource(
                    event.target.value as "microphone" | "system",
                  )
                }
              >
                <option value="microphone">Microphone</option>
                <option value="system">System audio (WASAPI)</option>
              </select>
            </label>
            <label>
              Text to read
              <textarea
                value={audioText}
                onChange={(event) => {
                  const text = event.target.value;
                  setAudioText(text);
                  if (batchIndex !== null)
                    setBatchRows((rows) =>
                      rows.map((row, index) =>
                        index === batchIndex ? { ...row, text } : row,
                      ),
                    );
                }}
                placeholder="Paste text or use the latest agent response…"
              />
            </label>
            <div className="bar">
              <button
                className="primary"
                disabled={audioBusy || recording || !audioText.trim()}
                onClick={() => void speak()}
              >
                <Volume2 size={16} />
                Read text
              </button>
              <button
                disabled={audioBusy || recording || !audioText.trim()}
                onClick={async () => {
                  const path = await saveFile({
                    defaultPath: "trayvora-speech.wav",
                    filters: [
                      { name: "WAV audio", extensions: ["wav"] },
                      { name: "MP3 audio", extensions: ["mp3"] },
                    ],
                  });
                  if (!path) return;
                  setAudioBusy(true);
                  try {
                    await invoke("export_speech_file", {
                      text: audioText,
                      path,
                    });
                    setAudioStatus("Audio file saved.");
                  } catch (error) {
                    setAudioStatus(String(error));
                  } finally {
                    setAudioBusy(false);
                  }
                }}
              >
                Export audio…
              </button>
              <button onClick={() => void stopAudio()}>
                <Square size={15} />
                Stop audio
              </button>
            </div>
            <p role="status" className="subtle">
              {audioStatus}
            </p>
            <RecordingLevel active={recording} />
          </div>
        </div>
      )}
      {imagePreview && (
        <ImageViewer
          {...imagePreview}
          onClose={() => {
            previewVersion.current++;
            setImagePreview(null);
          }}
        />
      )}

      {claudePicker && (
        <div className="modal-backdrop">
          <div className="modal claude-chat-picker">
            <div className="bar">
              <h2>Choose Claude chat</h2>
              <div className="spacer" />
              <button
                onClick={() => {
                  claudePickerVersion.current++;
                  setClaudePicker(null);
                }}
              >
                Close
              </button>
            </div>
            <p className="subtle">Profile: {claudePicker.profile}</p>
            <input
              aria-label="Search Claude chats"
              placeholder="Search title, workspace or chat ID…"
              value={claudeSearch}
              onChange={(event) => setClaudeSearch(event.target.value)}
            />
            <button
              className="primary new"
              disabled={claudeChoosing}
              onClick={() => void linkClaude(null)}
            >
              Use new Claude chat
            </button>
            {claudeChoosing && <p role="status">Selecting Claude chat…</p>}
            <div className="claude-chat-results">
              {claudePicker.chats
                .filter((chat) =>
                  [chat.title, chat.workspace, chat.id].some((value) =>
                    value.toLowerCase().includes(claudeSearch.toLowerCase()),
                  ),
                )
                .map((chat) => (
                  <button
                    key={chat.id}
                    className="new claude-chat-row"
                    disabled={claudeChoosing}
                    title={chat.id}
                    onClick={() => void linkClaude(chat.id)}
                  >
                    <strong>{chat.title || chat.id}</strong>
                    <span className="subtle">{chat.workspace}</span>
                  </button>
                ))}
            </div>
          </div>
        </div>
      )}
      {desktopThreads && (
        <div className="modal-backdrop">
          <div className="modal">
            <div className="bar">
              <h2>Choose Codex chat</h2>
              <div className="spacer" />
              <button onClick={() => setDesktopThreads(null)}>Close</button>
            </div>
            <button
              className="primary new"
              title="Prepare a new Codex Desktop chat. Your first message creates it."
              disabled={!active || creatingDesktop}
              onClick={() => void createDesktop()}
            >
              {creatingDesktop ? "Preparing Desktop chat…" : "New Desktop chat"}
            </button>
            <p role="status" className="subtle">
              {creatingDesktop
                ? "Preparing a new Codex Desktop chat…"
                : "Your first message creates the Desktop chat in the selected workspace."}
            </p>
            {desktopThreads.map((thread) => (
              <button
                className="new"
                key={thread.id}
                title={thread.id}
                disabled={creatingDesktop}
                onClick={() => void linkDesktop(thread.id)}
              >
                {thread.title || thread.id}
              </button>
            ))}
            {desktopCursor && (
              <button onClick={() => void findDesktop(desktopCursor)}>
                Load more
              </button>
            )}
          </div>
        </div>
      )}
      {approvals[0] && (
        <div className="modal-backdrop">
          <div
            className="modal"
            role="alertdialog"
            aria-modal="true"
            aria-label="Agent approval"
          >
            <h2>{approvals[0].title}</h2>
            <p>
              {sessions.find((session) => session.id === approvals[0].sessionId)
                ?.title ?? approvals[0].sessionId}
            </p>
            <p className="subtle">
              {approvals[0].agent === "claude" ? "Claude" : "Codex"} ·{" "}
              {approvals[0].method}
            </p>
            <pre className="approval-details">
              {JSON.stringify(approvals[0].details, null, 2)}
            </pre>
            <div className="bar">
              <button
                onClick={() => void answerApproval(approvals[0].id, false)}
              >
                Deny
              </button>
              <button
                className="primary"
                onClick={() => void answerApproval(approvals[0].id, true)}
              >
                Approve
              </button>
              <button
                onClick={() => {
                  const request = approvals[0];
                  void run("stop_agent", {
                    id: request.sessionId,
                    agent: request.agent ?? "codex",
                  });
                }}
              >
                Stop {approvals[0].agent === "claude" ? "Claude" : "Codex"}
              </button>
            </div>
            <p className="subtle">
              {approvals.length > 1
                ? String(approvals.length - 1) + " more requests waiting"
                : ""}
            </p>
          </div>
        </div>
      )}
      {showDiagnostics && <DiagnosticsDialog close={() => setShowDiagnostics(false)} />}
      {historyOpen && (
        <RequestHistoryDialog
          currentChat={active?.id ?? null}
          currentTitle={active?.title ?? null}
          discussionIds={new Set(sessions.map((session) => session.id))}
          close={() => setHistoryOpen(false)}
          openRequest={async (sessionId, messageId) => {
            setHistoryOpen(false);
            await select(sessionId);
            if (activeId.current === sessionId)
              requestAnimationFrame(() =>
                document
                  .getElementById("message-" + messageId)
                  ?.scrollIntoView({ block: "center" }),
              );
          }}
        />
      )}
      {catchUpOpen && (
        <div className="modal-backdrop">
          <section className="modal" role="dialog" aria-label="Since you left">
            <div className="bar">
              <h2>Since you left</h2>
              <div className="spacer" />
              <button onClick={() => setCatchUpOpen(false)} aria-label="Close">
                <X size={16} />
              </button>
            </div>
            {highlights.length === 0 && (
              <p className="subtle">No new activity since your last visit.</p>
            )}
            {highlights.map((item) => (
              <button
                key={item.messageId}
                type="button"
                onClick={() => {
                  setCatchUpOpen(false);
                  requestAnimationFrame(() =>
                    document
                      .getElementById("message-" + item.messageId)
                      ?.scrollIntoView({ block: "center" }),
                  );
                }}
              >
                {item.label}
              </button>
            ))}
          </section>
        </div>
      )}
      {templates && (
        <div className="modal-backdrop">
          <section
            className="modal"
            role="dialog"
            aria-label="Prompt templates"
          >
            <div className="bar">
              <h2>Prompt templates</h2>
              <div className="spacer" />
              <button onClick={() => setTemplates(null)} aria-label="Close">
                <X size={16} />
              </button>
            </div>
            <button
              type="button"
              disabled={!draft.trim()}
              onClick={async () => {
                const value = await run<string[]>("edit_prompt_template", {
                  text: draft,
                  remove: false,
                });
                if (value) setTemplates(value);
              }}
            >
              Save current text as template
            </button>
            {templates.map((text) => (
              <div className="bar" key={text}>
                <button
                  type="button"
                  title={text}
                  onClick={() => {
                    saveDraft(
                      [draft.trimEnd(), text].filter(Boolean).join("\n"),
                    );
                    setTemplates(null);
                  }}
                >
                  {text.replace(/\s+/g, " ").slice(0, 70)}
                  {text.length > 70 ? "…" : ""}
                </button>
                <button
                  type="button"
                  aria-label="Delete template"
                  onClick={async () => {
                    const value = await run<string[]>("edit_prompt_template", {
                      text,
                      remove: true,
                    });
                    if (value) setTemplates(value);
                  }}
                >
                  <X size={14} />
                </button>
              </div>
            ))}
          </section>
        </div>
      )}
      {settingsOpen && (
        <SettingsDialog
          key={settingsSection ?? "default"}
          initialSection={settingsSection}
          onClose={() => {
            setSettingsOpen(false);
            setSettingsSection(undefined);
          }}
          general={
            <>
              <label>
                <input
                  type="checkbox"
                  checked={settings.notifyReplies ?? false}
                  onChange={(event) =>
                    void save({
                      ...settings,
                      notifyReplies: event.target.checked,
                    })
                  }
                />
                Show Windows notifications for completed requests while Trayvora
                is in the background
              </label>
              {startup && (
                <label>
                  <input
                    type="checkbox"
                    checked={startup.enabled}
                    disabled={startupBusy}
                    onChange={async (event) => {
                      const enabled = event.target.checked;
                      setStartupBusy(true);
                      try {
                        setStartup(
                          await invoke<NonNullable<typeof startup>>(
                            "set_startup",
                            { enabled },
                          ),
                        );
                      } catch (error) {
                        setError(String(error));
                      } finally {
                        setStartupBusy(false);
                      }
                    }}
                  />
                  Start this Trayvora installation with Windows
                  {startup.otherInstallation && (
                    <span className="subtle">
                      {" "}
                      Another installation currently owns the startup entry.
                    </span>
                  )}
                </label>
              )}
              {startup && (
                <LegacyStartupNotice status={startup} onChange={setStartup} />
              )}
              <ShellPreferences />
              <LegacyPreferencesImport />
              <h3>OpenAI</h3>
              <p className="subtle">
                {keyPresent
                  ? "A saved API key is available for audio and questions."
                  : "Add an OpenAI API key for audio and questions."}
              </p>
              <label>
                New API key
                <input
                  type="password"
                  autoComplete="new-password"
                  value={newKey}
                  onChange={(event) => setNewKey(event.target.value)}
                />
              </label>
              <div className="bar">
                <button
                  disabled={!newKey.trim()}
                  onClick={() => void storeKey(newKey)}
                >
                  Save API key
                </button>
                <button
                  disabled={!keyPresent}
                  onClick={() => void storeKey(null)}
                >
                  Remove saved key
                </button>
              </div>
              <label>
                Question model
                <input
                  defaultValue={settings.openaiQuestionModel ?? "gpt-6-luna"}
                  onBlur={(event) =>
                    void save({
                      ...settings,
                      openaiQuestionModel: event.target.value,
                    })
                  }
                />
              </label>
            </>
          }
          appearance={
            <>
              <label>
                <input type="checkbox" checked={settings.plainReplies ?? false}
                  onChange={(event) => void save({ ...settings, plainReplies: event.target.checked })} />
                Plain text replies
              </label>
              <label>
                Theme
                <select
                  value={settings.theme}
                  onChange={(e) =>
                    void save({
                      ...settings,
                      theme: e.target.value as Preferences["theme"],
                    })
                  }
                >
                  <option value="dark">Dark</option>
                  <option value="light">Light</option>
                  <option value="system">System</option>
                </select>
              </label>
              {appearanceSchema ? (
                <AppearanceSettings
                  schema={appearanceSchema}
                  appearance={settings.appearance ?? {}}
                  currentTheme={
                    settings.theme === "system"
                      ? matchMedia("(prefers-color-scheme: dark)").matches
                        ? "dark"
                        : "light"
                      : settings.theme
                  }
                  onPatch={async (patch) =>
                    setSettings(
                      await invoke<Preferences>("patch_appearance", { patch }),
                    )
                  }
                />
              ) : appearanceSchemaError ? (
                <p role="alert">{appearanceSchemaError}</p>
              ) : (
                <p role="status">Loading appearance settings…</p>
              )}
            </>
          }
          shortcuts={
            <>
              <p className="subtle">
                Press the same recording shortcut again to stop. Leave a field
                empty to disable it. Use Ctrl, Alt or Win with a letter, digit,
                Space or F-key; F1–F24 may be used alone. A shortcut that
                Windows or another app already uses is not saved.
              </p>
              {(
                [
                  ["dictate", "Dictate to composer", "Ctrl+Alt+Shift+D"],
                  ["anywhere", "Dictate anywhere", "Ctrl+Alt+Shift+A"],
                  [
                    "desktopDictation",
                    "Dictate into Codex Desktop",
                    "Ctrl+Alt+Shift+C",
                  ],
                  [
                    "autoSend",
                    "Record and send in background",
                    "Ctrl+Alt+Shift+X",
                  ],
                  ["review", "Record and review", "Ctrl+Shift+Z"],
                  [
                    "sendReview",
                    "Send reviewed transcript",
                    "Ctrl+Alt+Shift+V",
                  ],
                  ["quick", "Quick question by voice", "Ctrl+Alt+Shift+Q"],
                  ["deep", "Deep question by voice", "Ctrl+Alt+Shift+L"],
                  ["systemAudio", "Ask about system audio", "Ctrl+Alt+Shift+W"],
                  ["stopAudio", "Stop audio", "Ctrl+Alt+Shift+S"],
                ] as const
              ).map(([key, label, example]) => (
                <label key={key} className="settings-row">
                  {label}
                  <input
                    key={shortcuts[key] ?? ""}
                    defaultValue={shortcuts[key] ?? ""}
                    placeholder={example}
                    onBlur={(event) => {
                      const value = event.currentTarget.value.trim();
                      if (value === (shortcuts[key] ?? "")) return;
                      void run<typeof shortcuts>("save_shortcuts", {
                        shortcuts: { ...shortcuts, [key]: value || null },
                      }).then((saved) => saved && setShortcuts(saved));
                    }}
                  />
                </label>
              ))}
            </>
          }
          agentAccounts={
            <>
              <AccountReadiness
                accounts={accounts}
                onRefresh={(agent) => void checkAccounts(agent, true)}
                onSignIn={(agent) => void signInAccount(agent)}
                onCancel={(agent) => void cancelAccountLogin(agent)}
                onSignOut={(agent) => void signOutAccount(agent)}
                signingOut={signingOut}
                signingIn={Object.fromEntries(
                  accountLogin
                    .filter((item) => item.scope === readinessScope)
                    .map((item) => [item.agent, true]),
                )}
                error={readinessError}
              />
              <h3>Agent executables</h3>
              <p className="subtle">
                Leave a path empty to discover the installed CLI.
              </p>
              <label>
                Codex
                <input
                  placeholder="Found automatically"
                  defaultValue={settings.codexPath ?? ""}
                  onBlur={(e) =>
                    void save({ ...settings, codexPath: e.target.value })
                  }
                />
              </label>
              <label>
                Claude Code
                <input
                  placeholder="Found automatically"
                  defaultValue={settings.claudePath ?? ""}
                  onBlur={(e) =>
                    void save({ ...settings, claudePath: e.target.value })
                  }
                />
              </label>
              <label>
                Claude profile directory
                <input
                  key={settings.claudeProfile ?? ""}
                  defaultValue={settings.claudeProfile ?? ""}
                  placeholder="Use the installed Claude profile"
                  onBlur={(event) =>
                    void save({
                      ...settings,
                      claudeProfile: event.currentTarget.value.trim() || null,
                    })
                  }
                />
              </label>
              <h3>VS Code</h3>
              <label>
                <input
                  type="checkbox"
                  checked={settings.followActiveIde ?? false}
                  onChange={(event) =>
                    void save({
                      ...settings,
                      followActiveIde: event.target.checked,
                    })
                  }
                />
                Follow active IDE session for background voice
              </label>
              <button
                type="button"
                onClick={async () => {
                  try {
                    const path = await saveFile({
                      defaultPath: "trayvora-session.vsix",
                      filters: [
                        { name: "VS Code extension", extensions: ["vsix"] },
                      ],
                    });
                    if (path) await invoke("export_ide_extension", { path });
                  } catch (error) {
                    setError(String(error));
                  }
                }}
              >
                Export VS Code extension…
              </button>
            </>
          }
          audio={
            <>
              <label>
                Transcription
                <select
                  value={settings.transcriptionBackend ?? "whisper"}
                  onChange={(event) =>
                    void save({
                      ...settings,
                      transcriptionBackend: event.target.value as
                        | "whisper"
                        | "openai",
                    })
                  }
                >
                  <option value="whisper">Local Whisper</option>
                  <option value="openai">OpenAI Audio API</option>
                </select>
              </label>
              <label>
                OpenAI transcription model
                <select
                  value={
                    settings.openaiTranscriptionModel ??
                    "gpt-4o-mini-transcribe"
                  }
                  onChange={(event) =>
                    void save({
                      ...settings,
                      openaiTranscriptionModel: event.target.value,
                    })
                  }
                >
                  {[
                    "gpt-transcribe",
                    "gpt-4o-mini-transcribe",
                    "gpt-4o-transcribe",
                    "whisper-1",
                  ].map((model) => (
                    <option key={model}>{model}</option>
                  ))}
                </select>
              </label>
              <label>
                Playback
                <select
                  value={settings.speechBackend ?? "windows"}
                  onChange={(event) =>
                    void save({
                      ...settings,
                      speechBackend: event.target.value as "windows" | "openai",
                    })
                  }
                >
                  <option value="windows">Windows voice</option>
                  <option value="openai">OpenAI Audio API</option>
                </select>
              </label>
              <label>
                OpenAI voice
                <select
                  value={settings.openaiVoice ?? "marin"}
                  onChange={(event) =>
                    void save({ ...settings, openaiVoice: event.target.value })
                  }
                >
                  {[
                    "alloy",
                    "ash",
                    "coral",
                    "echo",
                    "fable",
                    "nova",
                    "onyx",
                    "sage",
                    "shimmer",
                    "verse",
                    "ballad",
                    "marin",
                    "cedar",
                  ].map((voice) => (
                    <option key={voice}>{voice}</option>
                  ))}
                </select>
              </label>
              <label>
                OpenAI speed
                <input
                  key={"openai-speed-" + legacyPreferencesRevision}
                  type="number"
                  min={0.25}
                  max={4}
                  step={0.05}
                  defaultValue={settings.openaiSpeed ?? 1.15}
                  onBlur={(event) => {
                    const speed = event.currentTarget.valueAsNumber;
                    if (speed >= 0.25 && speed <= 4)
                      void save({
                        ...settings,
                        openaiSpeed: Math.round(speed * 100) / 100,
                      });
                  }}
                />
              </label>
              <label>
                Windows speech rate
                <input
                  key={legacyPreferencesRevision}
                  type="number"
                  min={-10}
                  max={10}
                  defaultValue={settings.speechRate ?? 0}
                  onBlur={(event) => {
                    const rate = event.currentTarget.valueAsNumber;
                    if (Number.isInteger(rate))
                      void save({ ...settings, speechRate: rate });
                  }}
                />
              </label>
              <PlaybackSettings key={"playback-" + legacyPreferencesRevision} />
              <VoiceCaptureSettings key={"capture-" + legacyPreferencesRevision} />
              <RoutingPhraseSettings />
              <button
                type="button"
                onClick={() => void run("show_floating_voice")}
              >
                Show floating microphone
              </button>
              <h3>Local transcription</h3>
              <label>
                Whisper executable
                <input
                  defaultValue={settings.whisperPath ?? ""}
                  onBlur={(e) =>
                    void save({ ...settings, whisperPath: e.target.value })
                  }
                />
              </label>
              <label>
                Whisper model file
                <input
                  defaultValue={settings.whisperModelPath ?? ""}
                  onBlur={(e) =>
                    void save({ ...settings, whisperModelPath: e.target.value })
                  }
                />
              </label>
            </>
          }
          updates={<PortableUpdateDialog />}
          mcp={
            <>
              <label>
                <input
                  type="checkbox"
                  checked={settings.allowAppearanceMcp ?? false}
                  onChange={(event) =>
                    void save({
                      ...settings,
                      allowAppearanceMcp: event.target.checked,
                    })
                  }
                />
                Allow appearance changes from MCP
              </label>
              <label>
                <input
                  type="checkbox"
                  checked={settings.allowAudioMcp ?? false}
                  onChange={(event) =>
                    void save({
                      ...settings,
                      allowAudioMcp: event.target.checked,
                    })
                  }
                />
                Allow audio requests from MCP
              </label>
              <h3>Configuration</h3>
              <p className="subtle">
                Add this server to an MCP client to let it reach Trayvora.
              </p>
              <div className="bar">
                <button
                  onClick={() =>
                    void run<string>("get_mcp_config").then(
                      (value) => value && setMcpConfig(value),
                    )
                  }
                >
                  Show MCP configuration
                </button>
                {mcpConfig && (
                  <button
                    onClick={() =>
                      void navigator.clipboard.writeText(mcpConfig)
                    }
                  >
                    Copy configuration
                  </button>
                )}
              </div>
              {mcpConfig && <pre className="mcp-config">{mcpConfig}</pre>}
            </>
          }
        />
      )}
    </div>
  );
}
