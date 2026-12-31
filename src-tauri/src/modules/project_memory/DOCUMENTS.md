# Project memory document display

`project_memory_documents` reads a display-only snapshot for an exact current
window, presentation and selection. The request includes the root shown by the
last observation. Rust independently resolves the selected execution directory,
requires a valid unambiguous scope with complete ancestry, and compares its root
before reading document bodies. The supplied root grants no filesystem authority.
Reads use captured native workspace authorization and the shared secret-path and
qualified local-filesystem checks. Remote, WSL and Docker sources remain
unsupported without local fallback.

The reader opens no private store and creates no installation, preferences,
trust, conversation permission, instruction packet or files. Opening the panel
does not request documents; the user explicitly chooses Browse. Refresh replaces
the display snapshot. Rendering uses literal text, without executable HTML or
Markdown links. Reading a document never accepts its instructions.

The catalogue contains the embedded template paths, root `AGENTS.md` and
`CLAUDE.md`, `.voktty/kit.lock.json`, and Markdown documents beneath the shared
plans, domains, architecture, rituals, external, archive, capture, team/roles
and continuity/handoffs directories. It does not enumerate private sessions,
state, tasks, mailbox or locks. The shared Rust/TypeScript path corpus defines
accepted relative document names. Secret paths remain excluded.

The schema-1 reply contains `root`, `complete`, `blockedCount` and `files`.
Each file has a relative `path` and a `fact`: `file` with exact UTF-8 `text`,
`absent`, or `blocked`. A blocked file or unclassifiable catalogue entry makes
the reply incomplete. Traversal, file and serialization limits reject the
snapshot rather than claiming a complete inventory. File-level failures and
text-budget exhaustion can return a partial display. These observations are
neither a write plan nor an export or deletion inventory.

Limits are 128 document paths, 128 visited directories, 20,000 enumerated
entries, 16 path components, 4 KiB per path, 256 bytes per component, 256 KiB per
file, 2 MiB returned text and a 4 MiB encoded reply. The text budget can read at
most one additional bounded file before marking subsequent content blocked.
Wire expansion beyond 4 MiB fails with `limit`. Native jobs use the existing
four-slot worker pool and five-second reader deadline; actual settlement owns
capacity. Frontend document requests retain a shared 256-request budget through
settlement, including retired work.

Root, execution and traversed directories retain no-follow handles, identity
and membership revisions; the kit marker and native scope are checked again
before return. Changed roots or directory membership reject the observation.
Each file read checks its own identity and metadata through the existing reader.
The result represents bounded observations, not an atomic filesystem snapshot.
Selection replacement, close, window retirement and shutdown suppress delivery;
they do not assert interruption of a pending operating-system call.

## Local event history

After Browse, Local event history explicitly requests `project_memory_history`.
The command rechecks the local selection, authorized project root and complete
scope around each read. The native application resolves its local data directory
and checks its ownership. For shared history the webview supplies the presentation
handle, selection, expected root and optional cursor. Jobs share the four worker slots
and a five-second deadline. Remote selections have no local history fallback.

To populate this view, run `voktty memory events reviewer --state-dir <app-local-data> --json`
in the project, using the existing Tauri application local data directory as
the parent of `project-memory`. The panel reads the default plans scope.
Other private directories and explicit CLI plans overrides have separate histories.
An empty history means there are no recorded observations in this scope.

Each schema-1 page shows up to eight observations, newest first, with retained
and discarded totals. The cursor identifies the last observation on the page.
Select Older events to replace the page or Local event history to start again.
Reads neither poll sources nor acknowledge deliveries, create state or start an agent.

### Private team history

Open Browse from a focused local team conversation and expand Private team
history. Select a signal and enter the target agent (a Workbench task ID for
test completion) and the CLI consumer name. The default consumer is `reviewer`.
Search reads only previously observed IDs and metadata for this stream.

The optional `team` object on `project_memory_history` contains `sessionId`,
`agentToken`, `kind`, `target` and `consumer`. Only the main window can request
this mode. Rust derives the reader from a unique live registration, verifies
the exact project and token, and checks the same registration after the read.
The scope uses the CLI's default plans configuration. The response scope is
`team-<kind>`. Losing focus or replacing the reader invalidates the view.
Neither the token nor the registration is part of the stored history.

## Local handoff publication

`project_memory_handoff` is a separate explicit action. Preview accepts a UTF-8
JSON verdict up to 16 KiB using the same fields and planner as `memory finish`.
It checks the current authorized local selection, resolves the expected root,
reads the active default plans scope and observes local Git. It returns the
relative path, exact Markdown and a single-use receipt. Existing matching records
return their original text with `published: true` and no receipt.

Each selection retains one review for confirmation within two minutes of
admission. A subsequent preview retires the previous receipt. Confirmation
accepts only the receipt alongside the selection and expected root. Rust consumes
it before scheduling work, captures native write authority for the reviewed
target and staging files, and checks directory identity, configuration and Git
evidence again. Creation never replaces another record. An expired or failed
confirmation requires a fresh preview.

Each phase shares the four-slot worker pool with a twelve-second cooperative
deadline and two seconds per Git invocation. Closing a selection suppresses
late delivery and cannot undo a completed write. No remote fallback, model
call, live team verdict, reservation transfer or wake request is involved.
