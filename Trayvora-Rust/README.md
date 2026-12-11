# Trayvora (Rust)

A Windows desktop workbench for Codex and Claude Code. This is the separate Tauri migration of Trayvora.

## Run on Windows

Open `Trayvora.exe` in this folder after building. Microsoft Edge WebView2 Runtime is required. Trayvora detects installed provider CLIs, or you can set their executable paths in Settings. Authentication and CLI-side session files use the selected CLI's existing profile. Choose a Git workspace for Codex where its CLI requires one.

Build from this folder with PowerShell 7, the Rust MSVC toolchain, Visual Studio C++ Build Tools, and Node.js 22.12 or newer:

```powershell
.\scripts\build.ps1
```

The script installs locked npm dependencies, builds the UI, runs Rust tests and produces the executable. The development build and PR checks do not download Whisper.

Run `.\scripts\package.ps1` from this folder to build an unsigned, per-user Windows x64 NSIS installer from a clean checkout. The script installs the locked npm dependencies and downloads the pinned whisper.cpp runtime and Whisper Base model when missing or invalid. It checks byte counts and SHA-256 before packaging and reuses verified files on later runs. The installer and `package-verification.json` are written under `.runtime/package-target/release/bundle/nsis`. On a disposable Windows account, run `.\scripts\test-installer.ps1 -ReportPath .runtime/package-target/release/bundle/nsis/package-verification.json` to install, verify the bundled files, check the MCP and Whisper executables, and uninstall. The Windows Rust workflow runs this installer check on `trayvora-rust-v*` tags and manual release runs.

For a release, run `.\scripts\release.ps1 -Tag trayvora-rust-vX.Y.Z`. It stamps the executable and installer with that version, builds the installer, assembles a portable folder with `START.txt`, `VERSION.txt` and the bundled Whisper files, runs `Trayvora-Rust.exe --verify-package <report.json>` on it, and writes the zip, installer and `SHA256SUMS` to `.runtime/release/X.Y.Z`. Nothing is published. The workflow runs it for `trayvora-rust-v*` tags and keeps the files as build artifacts.

The installer uses the separate product name **Trayvora Rust** and application identifier `dev.trayvora.rust.preview`. Build caches are confined to `.runtime`. The app stores sessions, settings and its WebView2 profile in `trayvora-data` next to the executable. Set `TRAYVORA_RUST_DATA_DIR` to an absolute path to use an alternate profile.

## Available in this migration

- Create, rename, search, delete and reopen discussions. Import a legacy Trayvora discussion JSON into a new session.
- Organize discussions in nested folders with **F7** to create a folder, **F4** to create a discussion in the focused folder, and **F2** to rename. Use Ctrl or Shift to select multiple rows and drag them together. Drag to **Move outside folders** to return them to the root. Folder menus let you keep the contents or delete the whole subtree and its stored attachments.
- Send to Codex, Claude, or both in parallel. A single recipient can hand its response to the other agent for review or run a bounded discussion and return a final recommendation. The Rust controller stops handoffs on failure or cancellation. A shared brief is saved per discussion and included in each delivery. Subsequent turns for a provider resume its session.
- Bind a working folder to a discussion and add more folders in **Files**. With no explicit working folder, **Files** can show the original folders of linked Codex and Claude chats. **Show only changes** includes changes in nested Git repositories. Open read-only source or syntax-highlighted **Unified diff** and **Split diff** in the resizable file panel. Use **Previous** and **Next** to review changed files.
- Select code or click a line. **Ask** adds the exact excerpt to the draft. **What is it?** and **How does it work?** immediately send a question with the excerpt to the selected agent. Large previews and excerpts identify when content was shortened.
- Use dark and light palettes with Inter and JetBrains Mono typography. Rust saves the theme and the independently adjustable side panel widths.
- Record the default microphone or the default Windows output through WASAPI loopback. Transcribe the recording or a selected audio file with local Whisper or OpenAI Audio. Read text aloud with Windows speech or an OpenAI voice. Optional global shortcuts start or stop microphone and system recording and stop playback. Dictation puts the transcript in the composer.
- Use Quick questions for six recent exchanges and Deep questions for longer conversations with a rolling summary. Both have separate local histories and support streaming and cancellation. OpenAI features use an API key saved as current-user Windows DPAPI ciphertext in the selected Trayvora data folder.
- Choose a chat from the local Codex App Server, link it to a Trayvora discussion and send to its existing thread. Linked Codex turns can receive a live update or be interrupted. Command and file-change requests for the active thread and turn show separate confirmation prompts. Choices apply to the individual request. The App Server connection uses the local Codex profile.
- Use **Command Codex** or **Command Claude** in the chat composer. Type `/`, select with the arrow keys, press Enter to insert, and press Enter again to run. Results are saved as CLI entries in the discussion. `/resume` opens the relevant chat picker. Claude `/model` and `/effort` apply to later requests in that discussion. Codex `/mcp` queries the linked Desktop thread or displays the local profile configuration for an unlinked discussion.
- Copy files into a discussion and attach them to a message. Image thumbnails stay with the sent messages. Open PNG, JPEG, GIF or static WebP in the viewer and zoom or pan with the mouse or keyboard. Local links and images in an agent response resolve against the discussion workspace. Small readable attachments are included as text; other attachments are referenced by their stored paths. Deleting a discussion removes its stored attachments.
- Open HTML files or **Preview HTML** in a fenced code block. The preview renders supported static markup and styles in an isolated frame. Previewable local workspace images and stylesheets are loaded through Rust. Use **Open in browser** to open a workspace HTML file in the default browser.
- Copy the local stdio MCP configuration from Settings. The MCP server reads and patches appearance and typography. With audio access enabled and the corresponding OpenAI backend selected, it transcribes absolute audio paths or inline base64 and synthesizes MP3 by default or WAV on request. Audio access and editing appearance have independent permissions.
- Use **Audio tools** to drag in files or select a batch, export text and SRT, and save Windows or OpenAI speech as WAV or MP3. Long recordings are processed in short clips. Local Whisper and OpenAI whisper-1 supply timestamps. Other cloud models use approximate subtitle timing. **Diagnostics** shows seven days of local lifecycle events without prompts, tool payloads or keys.

- Closing the main window keeps Trayvora in the tray. Click the tray icon to open it. The tray menu also has **Record / Stop**, **Accounts…**, **Start with Windows** and **Stop everything**, which is available while agent work, audio or a question runs. With a signed update channel configured, Trayvora checks it every 12 hours and shows **Update available** in the tray.
- **Error log** lists errors from the last seven days with where they happened, the discussion and the details, with **Copy**, **Copy all** and **Clear**. It is stored in `trayvora-data/logs/errors.jsonl` without message text or keys and is capped at 8 MB. A crash is recorded there too. **Activity** shows the last 30 shortcut presses and their recording, recognition and OpenAI steps.
- **Settings → API & questions** sets the interface language (English or Українська) and the default number of discussion rounds (1–10). When this installation starts with Windows and Trayvora Classic does too, the same page offers to remove the Classic startup entry.
- **Import legacy settings…** also imports Classic templates, routing phrases, discussion rounds and panel widths, the interface language, MCP appearance access, IDE following and the deep question memory into an empty history. It lists Classic files that have no equivalent here, such as the global explorer folders and the request history database.

Legacy import preserves message dates, selected provider IDs and the shared brief. Files referenced in the legacy discussion’s message attachments are copied into the new discussion if they are present in its original attachment folder. The source discussion and its copies are left intact.

Codex and Claude have independent delivery queues in each discussion. Pause holds waiting messages while active replies continue. Waiting messages can be edited, removed or restored as drafts with their original routing. After a restart, pending queues reopen paused. Interrupted deliveries stay unconfirmed and are never automatically resent. For linked Codex Desktop replies with a confirmed turn ID, **Check reply** fetches that exact reply.

While Claude or linked Codex Desktop is working, press **Enter** to send a text-only update to that agent. Use **Ctrl+Enter** for a separate queued message or **Shift+Enter** for a new line. Claude MCP permission requests include a one-time approval or denial in Trayvora. If Claude exits, stops or times out before answering an update, the conversation preserves the preceding result and any partial answer and marks the update as unanswered.

Open **Find Desktop chats → New Desktop chat** to prepare a conversation in the current discussion. Trayvora uses the selected workspace, or, when none is set, the dated `new-chat` folder in the Codex workspaces folder that Codex Desktop uses for its own new chats. On the first message, it creates the Codex Desktop chat and records its thread and delivery IDs before sending through the same connection. When you open a discussion, Trayvora checks its unconfirmed Desktop replies in the background. **Check reply** remains available for a manual check. Neither check resends the original request. If Windows locks the main history file, Trayvora saves the reply in a recovery file beside it, uses that copy when reopening the discussion, and moves the updated history back on a later successful write.

Use **Claude chats** to find an existing Claude Code chat by title, workspace or session ID. **Settings → Claude profile directory** chooses the catalog for future selections. A linked discussion keeps the selected chat’s profile and working directory. **Use new Claude chat** clears the link for the next request.

When an agent needs your input, a **Needs your decision** card shows the choices and its original recipients. The choice is saved before dispatch. Trayvora checks each original chat again before sending and can retry a known-unsent recipient independently.

In **Settings → Audio & voice → Routing phrases**, you can enable phrase-based forwarding and discussion for messages sent from the composer. Explicit recipient and delivery choices take precedence. Set separate global voice shortcuts in **Settings → Shortcuts**. Press a recording shortcut again to finish. Background send queues the transcript to the selected discussion and agent without opening a window. Review opens an editable transcript with a separate send shortcut. Quick and Deep voice questions use their own histories and speak the answer with the configured playback provider. System audio uses its own capture shortcut. **Settings → Audio & voice** has microphone, language, hints and recognition options. Trayvora can stay active through **Hide to tray**.

Use **Show floating microphone** in the tray or Audio & voice settings. In the portable folder, Trayvora detects `whisper/whisper-cli.exe` and `models/ggml-base.bin` automatically. Choose other models explicitly with the model manager. A manual executable or model path in Settings takes precedence.

**Settings → Updates** checks an explicitly provisioned signed Rust channel. Place `update-channel.json` beside the EXE with `manifestUrl`, `approvedOrigin`, and the base64 Ed25519 `publicKey`. Use a direct HTTPS origin that serves the signed manifest and native portable EXE. The manifest signing format is documented in `src-tauri/src/portable_update.rs`. This project does not ship a production channel configuration.

## Structure

- `src-tauri/src/` implements provider processes, authorization through the existing CLI profiles, storage, selected-workspace access, audio and IPC.
- `src/` contains React presentation and view state. It calls Rust through Tauri commands and subscribes to session updates.
- `THIRD_PARTY_NOTICES.md` includes the third-party license notices.
