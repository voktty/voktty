# Agent Teams in Voktty

Voktty provides a native multi-agent coordination subsystem that allows teams of specialized AI coding agents to collaborate within a project workspace. Agents run inside authentic interactive Harness sessions, communicate through an asynchronous message bus, respect role and permission boundaries, and can execute locally in isolated Git worktrees or remotely across SSH hosts.

## Core Concepts

An agent team consists of:
- **Roster (`.voktty/team/agents.json`)**: The declared team manifest defining agent names, roles, provider adapters, execution modes, model constraints, and host targets. Conforms to schema `urn:voktty:agent-roster:1`.
- **Roles (`.voktty/team/roles/*.md`)**: Markdown instructions injected into the agent session on launch, defining its domain of expertise, file ownership boundaries, and operational guidelines.
- **Rules (`.voktty/team/rules/*.md`)**: Global project rules shared across all team agents (such as testing standards, code style, and security invariants).
- **Team Board**: A visual management dashboard available per project (under the "Equipo" tab), displaying real-time agent status, active tasks, verdicts, and approval prompts.
- **Control Bridge**: An authenticated JSON-RPC control plane enabling orchestrator agents and the bundled CLI (`voktty agent *`) to inspect, start, message, and monitor subordinate agents.

## Team Configuration

The team roster resides at `.voktty/team/agents.json`.

```json
{
  "$schema": "urn:voktty:agent-roster:1",
  "version": 1,
  "defaults": {
    "runtime": {
      "adapter": "claude-code",
      "model": "claude-3-7-sonnet"
    },
    "host": "local"
  },
  "forbiddenModels": ["gpt-4-turbo-preview"],
  "agents": [
    {
      "name": "orchestrator",
      "role": "roles/orchestrator.md",
      "start": "on-demand",
      "runtime": {
        "adapter": "claude-code",
        "model": "claude-3-7-sonnet"
      },
      "permissions": {
        "canOpenAgents": true,
        "mode": "automatic"
      }
    },
    {
      "name": "developer",
      "role": "roles/developer.md",
      "start": "on-demand",
      "runtime": {
        "adapter": "codex",
        "model": "o3-mini",
        "effort": "high"
      },
      "permissions": {
        "mode": "supervised"
      }
    },
    {
      "name": "gpu-worker",
      "role": "roles/gpu.md",
      "start": "on-demand",
      "host": "ssh:cluster-node",
      "runtime": {
        "adapter": "claude-code",
        "model": "claude-3-7-sonnet"
      }
    }
  ]
}
```

### Supported Provider Adapters

Voktty supports official provider adapters mapped to native interactive harnesses:
- `claude-code`: Anthropic Claude Code CLI.
- `codex`: OpenAI Codex / o-series CLI.
- `antigravity`: Google DeepMind Antigravity CLI.
- `opencode`: OpenCode CLI.
- `cursor`: Cursor agent integration.
- `grok`: xAI Grok coding assistant.
- `pi`: Pi developer agent.
- `hermes`: Hermes agent integration.

Adapters validate reasoning effort against provider capabilities (`low`, `medium`, `high`, `xhigh`, `max`), automatically degrading unsupported levels to available targets or rejecting unsupported effort where appropriate. The `generic` adapter is reserved for arbitrary external CLI programs and requires explicit native approval on each computer before execution.

### Project suggestions and review

Open the conversation memory panel for a local project and prepare its memory. Under **Team suggestions for this project**, choose **Manual** to wait for an explicit request or **Proactive** to suggest independent work when useful. **Follow project instructions** restores the original memory packet. The selection applies to subsequent memory deliveries and leaves existing conversations and repository files intact. Disable conversation memory to stop further deliveries.

A local orchestrator can acknowledge a proposed split for review for up to two minutes. Use **Withdraw acceptance** to cancel it. Editing or dismissing the review also requests withdrawal. Acceptance cannot start agents. Autonomous delegation is unavailable while provider spending and tool limits cannot be enforced.

### Supervised vs. Automatic Execution

- **Supervised (`supervised`)**: Tasks assigned by orchestrators place the subordinate agent into an `awaiting_owner` state with initial instructions pre-filled into the composer (`composerSeed`). The human owner reviews the task and confirms dispatch.
- **Automatic (`automatic`)**: The initial task is delivered directly as a live conversational turn into the agent's interactive PTY session.
- **Safety Rule**: If an agent is declared as `supervised` in the roster, an orchestrator starting it cannot relax this restriction to `automatic`. An orchestrator can only enforce stricter supervision, never bypass it.

## The Team Board

The Team Board provides a high-level operational overview of all configured agents.

Key capabilities:
- **Status Cards**: Displays real-time operational state:
  - `unopened`: Agent has not been launched yet.
  - `working`: In-flight conversation or task execution.
  - `idle`: Ready for instructions.
  - `waiting_approval`: Paused awaiting user permission for an interactive command or tool.
  - `awaiting_owner`: Supervised task queued awaiting human dispatch.
  - `quota_paused`: The initial submission reported `insufficient_quota`. An idle tab alone cannot clear the pause.
  - `host_unconfigured`: Remote SSH host alias requires profile linkage.
  - `error`: Failed startup or communication error.
- **Lifecycle Buttons**:
  - `Start fresh`: Spawns a new interactive Harness tab with clean conversation state and injected role.
  - `Resume`: Reconnects to the active agent session without clobbering history.
  - `Go to tab`: Focuses the agent's visible interactive workspace tab.
  - `Stop`: Gracefully stops the agent session.
- **Editing Tools**: Add agents, edit existing definitions, and adjust global rules.

### Recovering interrupted assignments

After a disconnect, restart or quota interruption, check the existing task, session, latest verdict and pending work before retrying. Keep completed results from other workers. A missing reply leaves delivery uncertain. Opening a quota-paused session from the board lets its owner inspect the existing conversation without sending the task or draining queued messages. Verify provider availability separately. Stopping or closing a tab does not replenish quota.

## CLI Control Plane (`voktty agent *`)

**Availability.** The examples below describe the CLI protocol. Desktop forwards passive memory observations through `agent.wait` with `memoryObservation`. Desktop checks the explicit project and caller for `agent.start` and returns `forbidden` for every launch, including resumes and copies. A split review grants no execution permission. Use the Team Board for manual review. Other ordinary `agent.*` commands lack a native route.

The bundled CLI connects to a running Desktop instance. Team commands require a registered live team session. Starting, stopping and closing agents also require management permission. The Team Board and CLI use the same Harness launcher. An agent's configured adapter and model take precedence over roster defaults. An explicit model override takes precedence at launch. Both roster-level and policy-level model restrictions apply.

### List Agents
```bash
voktty agent list --json
```
The response includes the project and an array of agents with their roles, adapters, status, supervision and models.

### Start or Resume an Agent
```bash
# Start a fresh session with an initial task
voktty agent start developer --new --task "Implement user authentication endpoints"

# Resume an existing session
voktty agent start developer --resume

# Launch a parallel copy with its own Git worktree
voktty agent start developer --copy 2 --task "Write integration tests"
```

### Send a Message or Verdict
```bash
# Send a task
voktty agent send developer --kind task --text "Fix linting errors in auth.ts"

# From the developer session, replace TASK_ID with the incoming Message-ID
voktty agent send orchestrator --kind verdict --reply-to TASK_ID --text "Auth endpoints implemented and verified"

# From the orchestrator session, acknowledge the incoming verdict
voktty agent send developer --reply-to VERDICT_ID --text "Received"
```

Only an orchestrator can initiate a task without a parent message. Other messages require an unused parent addressed to the sender by the intended recipient. A reply without an explicit kind is a status update. It does not assign work or record a verdict.

### Wait for Results
```bash
# Wait until an agent produces a verdict
voktty agent wait developer --until verdict --timeout 300

# Query the final result
voktty agent result developer
```

Use `voktty agent wait developer --until waiting_approval --timeout 300 --json`
to observe a permission request in the registered agent's live Harness session.
Check `matched` because saved status can outlive a session. A supervised task
awaiting dispatch does not satisfy this condition. Other waits report
`needs_input` when a live approval is pending. Polling leaves the request
and queued messages untouched.

On a match, `approvalRevision` identifies the observed set of pending requests
for this reader and worker registration. Repeated polls of the same live
requests return the same opaque value. Replacing either registration or
reconstructing the requests can produce a new value. The field is absent
on a miss and on older versions. It grants no permission and does not
acknowledge a memory event.

From a registered local team session, use an existing private directory
outside any worktree to track observations across CLI invocations.

```bash
voktty memory events reviewer --approval-of developer --state-dir "$state" --json
voktty memory ack reviewer --approval-of developer --state-dir "$state" --batch "$batch" --json
voktty memory events reviewer --approval-of developer --state-dir "$state" --history --json
```

Set `batch` to the non-null batch returned by the first command. If the
request changed or disappeared, poll again. History contains only revisions
actually observed while polling. It remains separate from general worktree
history and requires a live registration under the same reader name.
An acknowledgement only marks the observation as seen.

Use `--verdict-of developer` in place of `--approval-of developer` to watch
verdicts addressed to your registered agent name. Use the same flag for
polling, history and acknowledgement. Each stream has its own batches.
The sender must publish through the local team session with a recorded
task start and remain registered until observation and acknowledgement.
The stream reports an opaque event ID. Read the actual report separately
with `voktty agent result developer`. The history retains previously
observed IDs after the sender leaves.

Use `--messages-from developer` to check for queued messages from that
registered local sender. Each event represents the pending set addressed
to your agent name. A changed set requires a fresh batch. Acknowledging
the event leaves the messages queued for normal delivery. Desktop tracks
up to 64 recent queued messages per sender across recipients. Older
messages remain in the bus. Restarting Desktop clears live evidence,
while previously observed event IDs remain available through `--history`.

Use `--resolved-of developer` to see when a pending approval or question
has been resolved in the current turn. A denial counts as a resolution.
Cancellation and silence do not. Use `--compaction-of developer` to
observe manual context compaction and explicit compaction signals during
Pi, OMP and OpenCode v2 turns. OpenCode requires a matching prompt ID.
If the end signal lacks that ID, the observation may last until the turn
finishes. Polling can miss short operations. History only includes observed
revisions. An expired revision cannot be acknowledged.

### Close an Agent Session
```bash
voktty agent close developer
```

## Recording and reading a local handoff

Run these commands from a local project with an initialized Voktty kit. They work without a running model or an OpenCode configuration. The agent label in a memory document is descriptive. Only an authenticated team message can establish a live verdict.

| Operation | Voktty CLI | Harness |
|---|---|---|
| Read a task | `voktty memory brief T-42 --coordination` | Open Memory and choose Browse to inspect shared documents. Private reservations stay outside the document list. |
| Review and publish | `voktty memory finish --preview --json < verdict.json`, then repeat with `--accept-review <digest>` in place of `--preview` | In Memory, choose Browse and Record handoff. Paste the same JSON, preview the exact Markdown and select Save. |
| Resume | `voktty memory delta T-42 --coordination --since <digest>` using the previous brief's digest | Open the handoff summary and follow references within the displayed snapshot. |

In the CLI, use the preview's `result.review` for publication. Harness uses a single-use receipt valid for two minutes on the current local selection with the default plans directory. Refresh Browse to see the published file in the document list. Reading or publishing a handoff grants no permission to transfer reservations.

Keep the input unchanged for retries. Each field is a nonempty single line. The agent name may contain up to 128 ASCII letters, digits, hyphens or underscores, including the copy suffix. A revision of `unknown` leaves integration unverified.

```json
{
  "task": "T-42",
  "milestone": "H3",
  "agent": "dev_api-2",
  "deliveredAt": "2026-11-01-1320",
  "base": "unknown",
  "revision": "unknown",
  "state": "partial",
  "tested": "Unit tests passed",
  "skipped": "Integration tests",
  "risks": "Concurrent updates remain unverified",
  "next": "Run the integration suite",
  "references": ".voktty/plans/task.md"
}
```

## Parallel Copies and Git Worktrees

When scaling work across multiple instances of an agent role (e.g. `developer-1`, `developer-2`), Voktty prevents workspace file conflicts by isolating each copy in a dedicated Git worktree:
- **Path Isolation**: Worktrees are located outside the main repository at `<parent>/<repo>-worktrees/<repo>-<agent>-<n>`.
- **Integrity Check**: Before opening or resuming an agent copy, Rust verifies that the target path is a registered, non-main Git worktree belonging to the project repository.
- **Clean Environment**: Copies operate with independent Git index and working trees while sharing underlying repository objects.

## Remote SSH Execution

Agents can be configured to run on remote servers using `host: "ssh:<alias>"`.

### Setup Steps
1. In the Team Board, an agent targeted to an unlinked SSH alias displays a `Host unconfigured` badge.
2. Click **Link SSH host**.
3. Select an existing SSH connection profile configured in Voktty.
4. Enter the **Remote project path** (e.g. `/srv/web-backend`). The root directory (`/`) is strictly prohibited for security.
5. Review the confirmation preview displaying the profile name and validated remote path.
6. Click **Save mapping**.

### Communication & Delivery Invariants
- **Turn-based delivery**: Messages to remote agents are delivered as interactive conversational turns into their active Harness PTY sessions (`proc.spawn`).
- **Offline queueing**: When an agent session is closed, pending messages are retained in the project bus (`delivered: false`) and automatically delivered as conversational turns when the session is reopened or resumed.
- **Mailbox format**: For environments running autonomous agents that poll the filesystem, Voktty deposits a message copy conforming to `templates/workspace-kit/dot-voktty/team/MESSAGING.md` at `.voktty/mailbox/<recipient>/inbox/<UTC>-<sender>-<suffix>.json`.
- **Verdict safety**: A disk mailbox file never alters an agent's status or `lastVerdict`. Verdicts enter exclusively via authenticated control plane RPC calls.

## Legacy Project Migration

Voktty includes a built-in Legacy Importer accessible from the Team Board:
- **Discovery**: Scans legacy projects (such as those using Python `arrancar.py`, `sesiones.json`, or shell harnesses) for existing agent configurations and prompt files.
- **Preview & Dry Run**: Displays a structural diff showing discovered agents, mapped roles, and cleaned parameters before making any changes.
- **Marker Sanitization**: Strips legacy session markers (such as Claude Code markers) while preserving session conversation files, allowing seamless resumption in modern Voktty Harness tabs.
- **Workspace Containment**: Writes strictly inside `.voktty/team/` and `.voktty/state/`. Path traversal attempts (`..`, absolute paths, Windows drives) are completely rejected.

## Security Architecture & Invariants

1. **Ephemeral Token Isolation**: Each launched agent session receives a cryptographically random `VOKTTY_AGENT_TOKEN`. The token is held in-memory and validated natively by the control bridge. Tokens are never written to disk, team state, log files, shell arguments, or remote SSH commands.
2. **Native State Separation**:
   - Host linkages (`app_data_dir/team_hosts.json`) and command approvals (`app_data_dir/team_generic_approvals.json`) reside in the desktop application data directory outside workspace and Git boundaries.
   - Forged files inside `.voktty/state/` or workspace roots concede zero authority.
3. **Atomic Operations & Process Mutex**:
   - All native store modifications utilize atomic file replacement (temporary file creation + sync + rename) wrapped in process-wide Mutex locks.
   - Corrupted JSON files immediately halt execution with an explicit error and are never overwritten in silence.
4. **Rate Limits & Hop Budgets**:
   - Inter-agent messaging is subject to per-minute rate limits (maximum 30 messages/min).
   - Messages decrement a hop budget (default 8) to terminate potential infinite autonomous reply loops.
5. **Turn-Based Authenticated Control**:
   - Verifying verdicts and updating agent operational state requires an authenticated control plane token. Filesystem inspection utilities are strictly diagnostic and read-only.
