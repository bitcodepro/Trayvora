# Trayvora

A Windows tray app for talking to coding agents by voice. Trayvora transcribes speech locally (Whisper) or through OpenAI and sends it to Codex or Claude Code. It shows the replies as they arrive and can read them aloud.

## What it does

- **Voice to agents.** Global shortcuts record the microphone and send the text to Codex, Codex Desktop or Claude Code. You can also send without reviewing first.
- **Sessions.** One chat with both Codex and Claude:
  - send a message to one or both agents;
  - forward a reply to the other agent;
  - let the two agents discuss a task.

  You can attach files and pictures to a message.
- **Questions.** Quick and deep questions to OpenAI. The **computer sound** shortcut records what plays in the speakers, sends the question and reads the answer aloud.
- **Dictate anywhere.** Types the recognized text at the cursor in any app.
- **Tools:**
  - audio to text (files of any length, can also save subtitles);
  - text to audio;
  - history of requests;
  - an activity log of shortcut presses;
  - an error log: every error of the last 7 days with where it happened and which chat or session.
- **Settings.** Open **Settings** from the Discussions sidebar or tray. Use the left navigation to switch between **General**, **Appearance**, **Shortcuts**, **Audio**, **API keys**, **Agents**, and **MCP**. In **Audio → Discussion dictation**, choose the recognizer for chat dictation. **Playback settings** controls the voice and speed used to read replies. Agent sign-in is available through **Get started**.

## Customize appearance

The built-in Dark appearance uses slate surfaces with periwinkle accents. Discussions, settings, history, file preview and dialogs share the same palette. The chat and its Sessions sidebar use solid colors from that palette. In Discussions, **View** switches the theme and folds the agent toolbar. **Context** displays the workspace tree and its changes filter, and **Activity** displays the agent work log. Hiding session folders keeps them available to change navigation in the file preview. Set the shared goal and constraints in **Shared brief** as soon as you open a discussion. Use **Ctrl+K** to find sessions and messages. The **Tools** menu opens Quick questions, Deep questions, audio utilities, history and diagnostics. During agent work, **Reasoning summary** shows any summary provided by the agent. **Tool details** shows the reported command and a short error excerpt. These details stay in memory for the current app run. Drag across paragraphs to select part of a formatted reply and press **Ctrl+C** to copy it. New text continues to appear while the selection stays active. If the reply replaces the selected text, the highlight clears and **Copy** uses the current reply. Hover or focus a session or folder to reveal its delete button. The folder menu lets you remove the folder and keep its contents or confirm deletion of the whole subtree. **Settings → Appearance** edits Dark and Light separately. Choose a palette area, set its color, or use the RGB picker. Primary button text uses **Primary Ink**, inheriting a saved **On Accent** color from older profiles until you set it or choose **Default color**. **Default color** restores the built-in button text color for the selected theme. Typography lets you set each area's font, size and text color. Areas include chat text and work logs, sidebars, workspace panels, buttons, checkboxes, tabs, labels, input, menus, dropdowns, headings, tooltips and code. **Use this theme** switches the active theme. Changes save immediately.

**Settings → MCP → Copy Codex configuration** copies a local stdio server block with the executable and settings paths. Paste it into Codex configuration or give the block to Codex to register. The server provides **get_appearance** and **set_appearance**. Enable **Allow appearance changes from MCP** to let an agent apply a requested design. Trayvora picks up those changes while open. The same server offers **transcribe_audio** and **synthesize_speech**. Choose OpenAI for the corresponding recognition or playback provider and save its API key in Settings. Transcription accepts an absolute audio file path or base64 audio and returns text. Synthesis returns MP3 by default, or WAV, as MCP audio content. Cancelling either audio tool stops Trayvora's HTTP request and leaves the MCP connection open for other commands. The configuration block contains no credentials.

## Install on Windows

Download `trayvora-win-x64-setup.exe` from the [latest release](https://github.com/bitcodepro/Trayvora/releases/latest) and run it. Setup installs for your Windows account without administrator privileges. Open **Trayvora** from the Start menu, or add an optional desktop shortcut during setup.

The installation and its data are in `%LOCALAPPDATA%\Programs\Trayvora`. Quit Trayvora from the tray before uninstalling it from **Settings → Apps → Installed apps**. Uninstall keeps settings, history, the local Whisper model, and Trayvora's own Codex profile in that folder for a later reinstall.

For a portable copy, download `trayvora-win-x64.zip`, extract it to a writable folder, and run `Trayvora.exe`. Each copy keeps its own data beside the executable. Both installed and portable copies update from the latest published GitHub release. Changes in a review branch become available through **Check updates** after a release containing them is published. `SHA256SUMS.txt` lists the checksums for both downloads.

## Interactive controls

- **Discussions** is pinned at the top of the main sidebar. Open **Modes & tools** for the other modes, history, audio, terminal, setup and accounts. **Settings** stays at the bottom of the sidebar while the list scrolls.
- **New folder** creates a folder in the Discussions sidebar. Press **F7** to create a folder, or focus an existing folder and press **F7** for a subfolder. Select a folder and press **F4** to start a discussion in it. The **New discussion** button starts a discussion at the root.
- Use **Ctrl+click** to toggle a discussion or folder and **Shift+click** to select a visible range. Drag one of the selected rows to move the group. **Up/Down** moves the selection, **Shift+Up/Down** extends it, **Ctrl+Up/Down** moves focus, and **Ctrl+Space** toggles a row. **Enter** opens the focused discussion or toggles the folder.
- Drag discussions and folders onto another folder or onto the **Discussions** heading to move them to the root. The context menu also offers **Move to folder**. The portable copy saves the layout in `settings/discussions/folders.json` beside the executable.
- **Remove folder only** moves its discussions and subfolders up one level. **Delete folder and contents** asks for confirmation and removes the full tree, saved discussions, and their attachment copies from Trayvora. Original files, shared copies still in use, and provider sessions are kept.

- **Open Trayvora** in the tray opens Discussions. Use the Codex and Claude chips in the header to choose their chats, and **Session options** for export and other session actions. **Chat** sends messages to the chosen recipient. **Codex CLI** and **Claude CLI** run supported slash commands in the same composer and show their results in the discussion. Switch back to **Chat** to continue the draft. **Send to** selects the recipient and **Then** selects who should respond next. **Dictate** records directly into the draft. **Audio tools** opens file transcription and speech playback.
- **Explorer** shows the bound agent workspaces and any local folders you add. **Show only changes** filters the tree to Git changes in the working tree. Use the arrows to collapse the discussion list and Explorer independently. Each collapsed panel keeps a button on its edge to reopen it. **Collapse header** leaves more vertical space for messages and changes to **Expand header**. Use **Light** and **Dark** to change the saved color scheme.
- Open a file or local image from Explorer or a discussion to preview it over the conversation. Drag the left edge to resize, choose **Maximize** for the full workspace, or press **Esc** to return to the draft. Changed source files support unified and split comparisons with Git `HEAD`. **Prev change** and **Next change** navigate changes. Select text in Source or a diff for the question toolbar. The arrow on **Ask Codex** selects Codex or Claude for that preview. **What is it?** and **How does it work?** send a localized question and the selected text to the chosen agent. **Ask Codex** or **Ask Claude** opens a draft where you can write your own question. The same actions are available below the file.
- **Source** is a read-only code viewer with line numbers and syntax highlighting. Use the gutter to fold blocks, **Collapse all** or **Expand all** to change every block, and **Go to line** to jump within a file. C#, Python, Rust, JavaScript, TypeScript, CSS, HTML, XML, YAML, JSON and SQL have bundled grammars. Files with unrecognized extensions use basic highlighting when opened from Explorer or chosen explicitly.

- The line under a working agent shows its current reported step. Click it to expand the work log. **Open step file** previews a reported file inside the agent’s workspace. Use **Ask about this step** to quote it into the composer. Select an earlier line in **Work log** to ask about that event instead.
- Hover over a reply for **Review**. The other agent receives a snapshot, then sends its findings to the author. Either can ask for a **Needs your decision** choice during a discussion. Your choice is saved and sent to the original participants after Trayvora verifies their chat and profile bindings. A pending Codex Desktop chat can be created by the choice or by a separate message. **Retry unsent decision** resumes delivery only to original recipients who did not receive the choice.
- **Shared brief** holds the goal and constraints for this discussion. Edit it or pin a message from its context menu. The brief is included with the next delivery, and the panel shows which version each agent received.
- Select rows in a unified or split diff and choose **Ask Codex** or **Ask Claude**. The question and its reply keep the quoted text, side and revision. Source and diff quotes show the included range and mark excerpts shortened to the character limit. Large sparse diffs group nearby changes and keep unchanged lines as context. The comparison reports LF/CRLF differences on matching lines in the raw files. Expand the saved selection to check whether it is still current.
- **Ask aside** starts an independent discussion with the quoted message in its draft. **Use in task** brings a chosen answer back to the parent composer for editing. **Since you left** links back to new replies, decisions, reported file changes and failed steps.
- Expand **Work log** under a Codex or Claude reply to follow tool calls, their outcomes and background progress. Codex can also report plans, public commentary and reasoning summaries. Claude reports MCP permission requests. The log stays with the saved reply. Trayvora filters tool arguments, tool output and internal reasoning from this view.

- In **Sessions**, keep sending while the agents work. Each agent has its own queue. **Stop Codex** or **Stop Claude** stops just its current request. **Pause queue** holds waiting messages until you choose **Resume queue**. The message menu lets you edit or remove a queued message. **Stop session** stops both active requests, marks waiting messages **Not sent**, and keeps partial or finished replies. For messages known to be unsent, **Retry unsent message** restores an editable draft and its relay setting.
- Drafts are saved per session. The delivery badge clears when the agent accepts or starts replying. After an interrupted or uncertain Codex Desktop delivery, use **Check reply** to look for the response in the original chat, including its first message. Opening a saved session also checks its pending Desktop deliveries for completed replies. Deleting the session discards replies still being recovered for it. A received reply is saved to a recovery file alongside its session if the main file is locked. If Trayvora cannot save a manually recovered reply, you can use **Check reply** again. While the selected Codex or Claude agent is working, **Enter** or **Send** delivers a short text update to that task. The update appears in the discussion with its delivery status. **Ctrl+Enter** queues a separate message. **Shift+Enter** adds a line break. Attachments, long text sent as a file, messages addressed to both agents, and explicit handoffs use the normal queue. Claude can pick up an update after its current tool calls or continue in the same session if the response has just finished. An open MCP permission prompt pauses the follow-up idle timer. If Claude exits or times out before answering all updates, Trayvora keeps the earlier reply and the follow-up text already shown, marks the reply as partial, and shows a warning.
- Replies come back to you by default. Use the relay toggle, **Discuss with**, or the forward action when you want to share a reply with the other agent. Voice mode sends automatically only while the selected destination and an empty composer are still in effect.

- In **Discussions**, select **Claude CLI** or **Codex CLI** above the composer, type `/`, then click a suggestion or choose it with ↑ and ↓ and press Enter to insert it. Release Enter and press it again or click **Run command** to run it. After a complete command, Trayvora clears the field and closes the suggestions. A command that needs an argument keeps its choices open. Type `/` to start another command. Use `/mcp` to check servers in the selected Claude workspace, `/resume` to pick a saved chat by title, and `/effort` or `/model` to set the next Claude turns in this Trayvora session. `/help` lists the supported commands. Command results are saved in the conversation as **Claude CLI → You** or **Codex CLI → You**. Turn the mode off to return to your message draft, where slash-prefixed text follows the usual recipient and relay settings.
- In **Command Codex**, use /mcp to check the effective MCP configuration of a local Trayvora session or list configured servers in the selected Codex Desktop profile. Local sessions bound to **Previous Revqora chat** use the read-only Revqora MCP route. Other local Sessions disallow MCP servers. Use /status to check sign-in or /version to check the installed CLI. Open **Codex console** for full interactive commands such as /model, /resume, and live /mcp status. Codex starts in the workspace and profile for the room’s selected Codex route, using Trayvora’s own profile for local Codex chats.

- Open **Claude console** in **Command Claude**, or **Manage MCP in console** below an MCP result. The terminal runs interactive Claude Code with the configured profile and workspace. Type `/mcp` in the terminal, select the server and choose **Reconnect** or **Authenticate** when offered. Run the original room’s `/mcp` again to refresh its status or after switching Claude profiles. Switching a running console to another workspace asks for confirmation. Its processes stay active until the replacement window is ready.
- Trayvora checks the Claude Code account at startup and opens sign-in if the CLI reports that the session needs it. Claude uses the selected chat's workspace and CLI profile. When Claude asks permission to call an MCP tool, review its name, arguments and workspace, then choose **Allow once** or **Deny**.
- Enable **Settings → General → Theme → Plain text replies (continuous mouse selection)** to view answers as plain text. The reply's **Copy** action includes link addresses and file paths in plain text. In plain text mode, if streamed formatting makes a selection ambiguous, clearing the selection shows the latest text.

- Choose **Check for updates** in the tray or **Get started**. In the update window choose **Update** to download, verify and restart. **Cancel** closes the window during checking or downloading. A failed checksum leaves the installed copy running.
- Click a source link in either conversation feed to open **File preview**. Paths are resolved in the author's workspace. Select lines and choose **Ask Claude** or **Ask Codex** to prepare a draft. **Changes** shows this file's working-tree diff against Git HEAD. For older messages without a known workspace, choose the file manually.
- The Sessions microphone keeps the original room's draft when you switch rooms before transcription finishes. For a Desktop delivery that is still pending, use **Check reply** or **Open chat** on its message. Checking never resubmits it.
- For IDE routing, use **Export VS Code extension…** in the sidebar, then **Extensions: Install from VSIX** in VS Code. Enable **Follow active IDE session** in Trayvora. Preview and background recording use a recognized chat UUID from the focused editor. For a tab without a session URI, run **Trayvora: Pin Agent Chat to Current Tab**, choose the agent and enter the existing chat UUID. Trayvora recognizes the Claude Code editor and asks only for its chat UUID. Pins last for the lifetime of the tab. Outside VS Code the selected Trayvora route is used. Dedicated dictation and Q&A shortcuts keep their own destinations.

## Build and run

You need the .NET SDK pinned in [global.json](global.json) on Windows.

```powershell
dotnet build
dotnet test
dotnet run --project src/VoiceAgent.Desktop
```

Or start `Trayvora.exe` from a published build. It creates its own data folders and finds Codex and Claude Code by itself.

To build the release ZIP and installer, run `./scripts/ci/build.ps1 -OutputRoot artifacts/windows-package` from a full Git checkout with Inno Setup 6.7.4 available. Use a fresh output directory and pass `-InnoSetupCompiler` if `ISCC.exe` is installed outside its default location. GitHub Actions runs the installer smoke test on a fresh hosted Windows runner before the release job can publish either download.

## Layout

| Folder | Contents |
|---|---|
| `src/VoiceAgent.Desktop` | Avalonia UI, tray, shortcuts, Sessions |
| `src/VoiceAgent.Codex` | Codex App Server client |
| `src/VoiceAgent.Speech` | Whisper and OpenAI speech, audio capture |
| `src/VoiceAgent.Application`, `src/VoiceAgent.Infrastructure` | Core logic and storage |
| `tests/VoiceAgent.UnitTests` | Tests; live tests run only when their environment variables are set |
