# Trayvora workbench

## Operating principles

The discussion is the unit of work. A local Codex run and a local Claude run use the same resolved project directory, but keep separate histories. A linked external conversation keeps the working directory of its provider. The Files panel can browse extra directories without authorizing those directories as new launch locations.

The Rust store resolves folder ancestry after loading a discussion and before applying a mutation. An explicit workspace wins, then the closest ancestor with a workspace, then the application scratch directory for an unbound local run. A stored inherited path is a stamp for invalidating old local process bindings. It never becomes an override. Folder updates are committed to folders.json before publishing the new layout. Active work and undelivered requests block changes to their effective directory.

## Shipped in the local build

| Workflow | Interaction | Expected result |
| --- | --- | --- |
| Set up a project | Right-click a folder, choose Set workspace, press F4 inside it | Its discussions inherit the folder and show the source on hover |
| Make an exception | Set workspace on a discussion, then move it | Its own choice survives the move. Reset to inherited workspace follows the new parent |
| Compare | Select the paired icons or Compare answers | Two independent replies. Compare replies shows the two completed responses from the same request |
| Ask for review | Select text and choose Review or Forward | The recipient changes, the excerpt is quoted, and the draft waits for Send. Existing drafts are protected |
| Delegate | Select a lead, then Ask or Discuss together | The Rust plan supplies the order and turn count. Stopping or failing interrupts forwarding |
| Select models | Open the agent’s menu, hover over a model and select a reasoning level in its submenu. Use Right and Left to navigate by keyboard. Both shows one menu per agent | Each model and level is saved together for this discussion. Dismissing the menu leaves the previous choice intact |
| Focus | Alt+Shift+Enter, then Escape | Hide both side panels and the header, then return to the prior layout |
| Resize | Drag a divider or focus it and press the arrow keys | Side widths are saved independently. The composer, terminal and preview have separate controls |
| Dictate | Click the microphone, speak, click again | Text goes into the draft. The paperclip and Templates remain available above it |

## Running a team

**Review plan** shows the sequence, model, working folder, access and transfer contents. A discussion defaults to one review round. The lead implements, the other agent reviews and the lead summarizes. **Verify latest patch** requests another review of the specific patch. A reply alone never counts as approval. The task summary links to the changes and checks recorded by the providers.

Choose **Compare answers** to get two independent answers using fresh CLI contexts with restricted tools. To reuse the selected provider conversations instead, open **Compare** under the composer and turn off **Use fresh, restricted contexts**. This restores the access already granted to each provider, including write access if configured. Use separate worktrees for two authors. Existing discussions keep their saved routing preferences.

Use **Pause before each handoff** for manual approval. If the brief, target or patch changes, review again before handing off. The queue also pauses for repeated feedback with no new evidence. Turn and time limits are optional. The app stops transfers that exceed the context limits instead of shortening them silently. **Team profile** saves defaults for new discussions in the selected folder. This never shares a chat ID or credentials.

**Needs you** lists decisions, approval requests and stalled deliveries. **Since you left** links to the relevant messages. While an eligible agent is running, Enter and the **Update** button send the same clarification. Ctrl+Enter adds another request to the queue. If live clarification is unavailable, the composer shows the queued action.

## Inspecting changes

**Changes** compares working files with the task's starting state. **Working tree** covers Git changes when no task snapshot is available. Mixed edits cannot be attributed to one writer. Windows protects stored task snapshots with DPAPI. This is separate from normal chat history.

Expand the discussion below a result to review file references, record an assessment or select findings for **Request fixes**. The author receives them only after you review and send the draft. A changed version invalidates a saved assessment.

In **Files**, use **Independent worktree** to start a clean sibling checkout at the same commit. In that checkout choose **Compare with original**, review a file, then confirm **Apply file to original** to transfer just that file. Local destination edits, stale revisions, file deletions, hidden paths and unsupported files require manual resolution. This action does not stage, commit, push or delete a checkout.

## Implementation notes

Rust validates routes and persists delivery checkpoints. React renders the focused task, provider events, the review panel and other UI. The initial sidebar request omits conversation bodies. Conversations start with up to 100 messages. During long turns the app can send the updated reply and revision across IPC. The UI requests a full session after a revision gap. Terminal events and clarifications keep full snapshots.

## Verification boundaries

An isolated CLI fixture verifies launch arguments, the working directory and the order of handoffs without sending user content to a remote service. Provider availability, account quotas, supported reasoning levels and tool permissions require separate checks with real accounts. The comparison view pairs replies by delivery ID. It does not inspect other discussions or synthesize an answer.

## History and recovery

An idle discussion opens from a compact `.sidebar` index. Trayvora rebuilds missing or stale metadata one discussion at a time, so the first launch after an upgrade can take longer. Full-text indexing starts on the first search. During streaming, Trayvora writes incremental checkpoints to a `.stream` journal and commits them to the session snapshot on save. Keep the journal with the session when recovering files manually.

A message held because of a retired route requires an explicit choice of recipient. If a live correction was delivered but history could not be saved, check the linked chat before sending it again.
