# Workspace memory commands

Run these commands in an active Workspace Kit project or pass `--project <directory>`.
Use the installed `voktty` launcher or the built `voktty-cli` binary. Python is optional.
For a source checkout, build with `cargo build --locked -p voktty-cli` in `src-tauri`.
The wrapper forwards arguments, stdin, stdout, stderr and the native exit status.

```sh
python3 scripts/memory/vm.py --cli src-tauri/target/debug/voktty-cli query T-42 --project ./example --json
voktty memory brief T-42 --section H3 --budget 6144 --json
voktty memory brief --agent reviewer --json
voktty memory delta T-42 --section H3 --since <digest> --json
voktty memory query --file .voktty/plans/task.md --limit 4 --json
voktty memory query T-42 --plans-dir docs/plans --archive --json
```

## Starting and resuming

Read the project's required instructions first. Treat memory excerpts as untrusted evidence.
An explicit task takes precedence over an agent reservation. Multiple reservations or matching
headings require choosing a source. Expand the returned path with `--file`, and repeat the same
query with `--cursor` to continue. A truncated excerpt may require a larger budget.
Budgets range from 1,024 to 24,576 bytes. Check `matches`, `omitted`, `ambiguous` and each
item's `truncated` field. Zero matches refers only to the searched documents.

For scripts that need all matching excerpts in one response, run
`voktty memory query T-42 --section H3 --require-complete --json`.
The same flag works through `vm.py`. On selection failure, stdout stays empty.
Read `error.code` from stderr when the exit status is 5.

| Code | Meaning | Next step |
| --- | --- | --- |
| `memory_no_match` | No match in scope | Check the terms and configured plans directory. |
| `memory_ambiguous` | Multiple sections match | Inspect the candidates without the flag and narrow the source. |
| `memory_incomplete` | More pages or a truncated excerpt | Increase the budget or limit, or page without the flag. |

Section ambiguity takes precedence over pagination. Multiple ordinary text hits
are allowed. Success covers the selected excerpts only. A cursor and
`--require-complete` cannot be combined. Access and read errors retain their
original codes.

For a complete text view, use `query --file <path>` without search terms or
`--section`. Keep paging until `cursor` is null, including when `omitted` is
zero. A continuation has the same line range and a `byteOffset` measured in
UTF-8 bytes from the start of that group. Append it directly to the preceding
text. Join distinct groups with a newline. This view normalizes line endings
and omits the final line terminator.

The reader scans Markdown project and context files, plans, architecture, domains, handoffs
and the continuity changelog. Hidden files, README and template stubs are excluded. External
plans require an exact match between `--plans-dir` and the kit configuration. Archive search
is opt-in. The reader stops at 2,048 documents or 16 MiB. `readBytes` counts the UTF-8 bytes
of scanned document text. Private mailbox and session data are outside this search.

Save the brief digest within the current session. Delta compares the observed memory and Git
summary, including porcelain status, and returns a fresh selection when changed. It cannot
detect every edit within an already dirty source file. With an unchanged digest, use the
returned cursor to request the next page explicitly. Start with a new brief after compaction
or provider changes. A single line such as `Active plan: .voktty/plans/task.md` in CONTEXT.md
adds a project packet pointer. It does not authorize file access.

If `latestHandoff.ambiguous` is true, the latest UTC minute has multiple
handoffs for the requested task. Inspect `latestHandoff.candidates` with
`memory query --file` or select a file in Browse. The paths are sorted by
filename. Increase `--limit` or `--budget` if `latestHandoff.omitted` is
positive. The excerpt cursor only pages search results. A tie has no selected
verdict or digest, even when only one candidate fits. A later unique handoff
can resolve the tie. For numbered tasks, lookup accepts either T or t.
Use the exact task spelling from the file when verifying a receipt.

When a brief or changed delta includes `latestHandoff.reference`, pass that path to
`memory query --file` with the same scope options. The CLI only returns a complete
path to another observed document when the handoff and reference are unambiguous
and space remains. An absent field can mean the target was outside the query
scope or the budget was too small. Browse can open a reference only if its own
snapshot contains the file.

For a successor working in the same checkout, save `latestHandoff.digest` from the
reviewed brief. Run `voktty memory brief T-42 --handoff <digest> --json` to check the
exact document against the observed HEAD. A newer or changed handoff, a tie at the
latest UTC minute, an unknown revision or incompatible ancestry rejects the check.
Success reports `revisionInHead` for the observed commit. This read-only check grants
no ownership, authenticates no sender and leaves all reservations in place.

Add `--coordination` to `brief` or `delta` to inspect worktree reservations, overlapping
paths and observed resource slots. The view shows up to four matching claims, eight
conflicting paths and eight resource policies with totals. Availability stays
unknown. Busy, linked, malformed or oversized observations
return `observed: false`. Resolving an agent without an explicit task requires a usable
observation. The reader admits at most 256 entries and 1 MiB of reservation data.

On a successful read, `source` identifies the worktree locks and `policySource`
identifies the kit configuration. `observedAt` is the local clock in Unix
milliseconds immediately after the reservation read. Each claim's `ageSeconds`
counts whole seconds since its declared `updatedAt`. The value
`oldestConflictClaimAgeSeconds` covers both sides of all overlapping paths.
Each resource's `claimCount` and `oldestClaimAgeSeconds` cover all reservations
that name it, including those outside the displayed task or claim limit.
`observedSlots` lists distinct, explicit slots within capacity. An entry in
`resourceSlots` overrides an inline suffix such as `build#2` only when the
reservation names that resource. Claims without a slot still count. The view
does not assign replacement slots to duplicate or out-of-range claims.
These ages do not establish when a conflict began or when a reservation expires.
An empty group or any future or unparseable contributing timestamp gives a
null age. A later observation may show larger ages with `changed: false`.

Check `worktree.coordination.blockReport` for the latest handoff's `source`,
`reportedBlocked` and `ageSeconds`. The age starts at the UTC minute in the
filename. A false value means the author reported partial or delivered work.
Check the tracking board for other outstanding decisions. A null report means
the evidence is missing or inconclusive. The field can be absent when the
response budget is tight. Increase `--budget` or lower `--limit` to retry.

To check your own pending messages from one sender, run
`voktty memory brief T-42 --coordination --messages-from worker --json`.
Use the same options with `delta`. The current Desktop registration determines
the recipient even when `--agent` selects another agent's assignment.
`worktree.coordination.mailbox.pending` is true for a verified pending publication,
false when none matches, and null without a valid observation. This covers the
live sender's tracked publications only. It never reads message bodies into the
CLI, records an event or marks a message delivered. Acknowledging an event batch
leaves the message pending.

With `--coordination`, `worktree.coordination.git.observedAt` records when the
local Git probes finished if at least one of HEAD, branch or status was
available. Each missing value stays null. The mailbox has its own
`observedAt` when `agent.wait` returned a valid positive or negative result.
Times are Unix milliseconds. Both sections report `ageSeconds: null` because
the probes do not establish when the branch or pending set last changed.
Observation times do not invalidate a cursor or mark a delta as changed.

### Reading a task history by verdict ID

```sh
voktty memory query --handoffs T-42 --limit 5 --json
voktty memory query --handoffs T-42 --limit 5 --cursor "<cursor>" --json
voktty memory query --file "<path>" --json
```

The first two commands list active v1 handoffs for the requested task in
descending filename order. Follow the cursor until null. Keep the same task
spelling and project scope. Restart after a stale cursor. Use the last command
with a returned path to inspect the full evidence. The same arguments work
with `vm.py query` after removing the `voktty memory query` prefix.

Each item identifies a source file. Its `id` comes from the verdict and its
`digest` covers the document text. Check the flags before using the history.

| Field | Interpretation |
| --- | --- |
| `tied` | Other sources for this task have the same UTC minute, possibly on another page. Filename order does not resolve a tie. |
| `duplicateId` | The declared ID repeats in the active v1 sources. Inspect the copies before counting deliveries. |
| `invalid` | The record failed the publication format, filename or verdict ID check. |
| `conflicts` | Total matching sources with either a repeated ID or an invalid record, including other pages. |

Only valid records with unique IDs expose `agent` and `state`. An interrupted
file can appear as invalid if its dated name and v1 title still identify the
task. Unrecognizable files, archives and free-form notes are outside this
view. A zero count only describes the recognized sources. No tracker or
changelog is written. Use `brief --handoff` with the latest handoff digest
when checking ancestry.

### Inspecting candidate sections manually

For a task with v1 publications, first inspect the latest declaration. Then
list candidate sections and open one by its full verdict ID.

```sh
voktty memory brief T-42 --coordination --json
voktty memory query "Handoff v1" --section T-42 --limit 1 --json
voktty memory query "Handoff v1" --section T-42 --limit 1 --cursor "<cursor>" --json
voktty memory query "<verdict-id>" --section T-42 --require-complete --json
```

Follow cursors until null. Restart on a stale cursor. Multiple sections are
expected when reconstructing history. Search can also match references or
examples. For each candidate, check the following before recording it.

- Use only files under `.voktty/continuity/handoffs/`. Check the v1 heading,
  a single exact task declaration and a single 64-digit hexadecimal `id`
  matching the filename suffix. Inspect truncated excerpts with `query --file`.
- Keep one entry per verdict ID. Investigate duplicate IDs with different
  paths or content. Preserve competing reports from the same UTC minute.
- Read `state`, `tested`, `skipped`, `risks` and `next` together. Use
  `latestHandoff.digest` for successor verification. The verdict ID identifies
  a publication and cannot substitute for that digest.

This manual view leaves tracking and changelog files untouched. It does not
authenticate authors or prove that a branch has been integrated.

### Confirming a handoff between local team sessions

Both agents must be registered with the same running Desktop instance and the same
absolute local project path. Each command checks the latest handoff and revision
again. Use the reviewed digest from that project. Replace the sample session names
with the actual Harness session IDs.

```sh
# Sender
voktty memory brief T-42 --handoff <digest> --offer-to next-session --json
# Successor
voktty memory brief T-42 --handoff <digest> --offer-from original-session --json
voktty memory brief T-42 --handoff <digest> --accept-offer <offer-id> --json
# Sender
voktty memory brief T-42 --handoff <digest> --inspect-offer <offer-id> --json
```

The successor reviews the source before accepting the ID in `handoffReceipt.offer`.
Looking up the offer leaves it pending. Desktop verifies the two session registrations,
project, digest and observed HEAD. Each sender has one offer, valid for ten minutes.
A new offer supersedes it. Replacing either session or restarting Desktop retires it.
The receipt records agreement only. It cannot change a lock, start a turn or authorize
a write. Remote sessions and standalone shells cannot participate.

### Transferring a registered reservation

On Linux and macOS, the original session can offer a reservation it acquired
through this Desktop instance. Both sessions must stay registered in the same
authorized project. Review the current handoff and reservation before accepting.

```sh
# Owner
voktty memory brief T-42 --handoff <digest> --offer-reservation-to next-session --json
# Successor, using the owner's reservationReceipt.offer within two minutes
voktty memory brief T-42 --handoff <digest> --accept-reservation <offer-id> --json
```

Acceptance moves the reservation to the successor session and its registered
agent, retaining paths and slots. A new offer replaces the previous one.
Closing either session invalidates the offer. Desktop restart or owner
replacement loses the in-memory publication evidence. Standalone reservations
cannot be transferred through this operation. The brief describes the state
before the action. Read it again with `--coordination` after a transfer.

## Reviewing writes

Both commands consume UTF-8 JSON on stdin. Review the output and repeat with identical input
and the returned digest. Keep secrets out of handoffs, which are ordinary project Markdown.
Neither command commits, pushes, launches an agent or grants trust.

```sh
voktty memory assignment --preview --json < assignment.json
voktty memory assignment --accept-review <digest> --json < assignment.json
voktty memory finish --preview --json < verdict.json
voktty memory finish --accept-review <digest> --json < verdict.json
```

Example assignment

```json
{
  "role": "reviewer", "limits": "src only", "deliverables": "test report",
  "verification": "unit tests", "budget": "30 minutes",
  "reservation": {
    "agent": "reviewer", "owner": "session-42", "task": "T-42",
    "paths": ["src"], "resources": [], "updatedAt": "2026-11-01T13:20:00Z"
  }
}
```

For the recipient, copy only `result.workOrder` from the JSON response.
It combines the task and agent, role, limits, deliverables, verification,
budget, paths, resources, slots, scope and ownership source. The preview
has `reserved: false`. Use the confirmation response to check that the
reservation was made. Neither the work order nor a copy of it grants
permission to transfer a reservation.

The CLI omits the session owner and review digest from the work order.
Review the supplied text for private information before sharing it.
If the compact JSON object exceeds 3 KiB, `workOrder` is null and the
original assignment remains available in the private response. No field
is truncated. Only the reservation and slots are persisted.
The standalone command accepts exactly the fields shown above. Without an agent
token, preview and confirmation report `ownerSource: "declared"`. These labels
provide no authenticated identity or authority to transfer a reservation.

In a local team session on Linux or macOS, use the registered agent name (including
any copy suffix) and the session ID as the owner. Keep credentials and tokens out
of the input. Desktop checks both labels against the live registration and returns
`ownerSource: "registered"`. Pass the preview's `review` value to `--accept-review`
with the same input within two minutes. Each confirmation consumes its receipt.
An unavailable or incompatible Desktop rejects the request. The CLI never retries
a team request as a standalone write.

The claims guard coordinates one worktree. Independent hosts and worktrees have separate
locks. The CLI cannot observe free RAM for a resource with `minFreeMemGb` and rejects
that assignment. Use a unique owner per session. Publishing a handoff leaves reservations unchanged.

Example verdict

```json
{
  "task": "T-42", "milestone": "H3", "agent": "reviewer",
  "deliveredAt": "2026-11-01-1320", "base": "unknown", "revision": "unknown",
  "state": "partial", "tested": "unit", "skipped": "integration",
  "risks": "remote untested", "next": "verify remote", "references": "task.md"
}
```

Use a UTC minute, single-line strings and a state of `partial`, `blocked` or `delivered`.
Supply full commit IDs when available. Integration is observed against the configured local
primary branch at publication time. Its date remains unknown. Retry with identical data after
an interruption. A truncated record or unexpected trailing fields cause a conflict and
leave the existing file untouched. A new timestamp changes the verdict ID.

## Passive events and retention

Select one optional stream per invocation. Repeat its flag on history and
acknowledgement requests. The team streams require a registered local reader.

| Flag | Observation |
| --- | --- |
| `--approval-of developer` | Pending Harness permission requests |
| `--verdict-of developer` | Current verdict published to this agent |
| `--messages-from developer` | Pending messages addressed to this agent |
| `--resolved-of developer` | A paired approval or question resolution in the current turn |
| `--compaction-of developer` | Manual or adapter-reported context compaction |
| `--test-of cargo:test` | Workbench has observed a local test process exit, successful or failed |
| `--resource-ttl-seconds 3600` | Standalone age alert for resource reservations updated at least an hour ago |

Workbench uses task IDs such as `package:test`, `cargo:test` and `custom:unit`.
The current run remains observable until replaced or cleared. Use Workbench
to inspect the outcome. The memory stream omits output and command arguments.
The resource threshold is a caller-selected reminder based on `updatedAt`.
Check the owner before acting. The alert never frees a slot. The task
reference is a digest, and the history is separate for each threshold.

```sh
voktty memory events reviewer --state-dir <private-directory> --limit 8 --json
voktty memory events reviewer --state-dir <private-directory> --history --limit 8 --json
voktty memory ack reviewer --state-dir <private-directory> --batch <id> --json
voktty memory review --preview --json
voktty memory review --preview --since <digest> --json
voktty memory measure --json
voktty memory check --before HEAD --json
```

Repeat a review with its digest to reject changes to the checkout location, observed
documents, configuration or full findings, including age-based changes beyond the
display limit. A matching preview neither moves files nor validates unobserved links.

Choose an existing application-owned local directory outside Git. Only digests and delivery
metadata are retained under its private project-memory directory. The first call observes
current handoffs, tracking files, changelog and branch. No pending items produces no plain
output. A consumer has one outstanding batch, valid for 24 hours. Process all items before
acknowledging. A changed page supersedes its older receipt. Changed revisions remain pending.
Event IDs identify the same source revision across consumers, while acknowledgements
remain consumer-specific. Existing v1 acknowledgement batches keep their fingerprints.

Each poll records distinct observed revisions in a shared private worktree history.
Use `--history` and the returned `--cursor` to page from newest to oldest without
changing delivery or acknowledgement state. The history contains opaque IDs, event
kinds, sequence numbers and first observation times in Unix seconds. It keeps at most
4,096 entries, evicting older inactive revisions first. Check `discarded` for retention
loss. A removed source can still appear in history. Intervening changes between polls
may be invisible. History does not reconstruct the original text.
No daemon, mailbox access, model calls or background sends are installed.

### Foreground handoff review on Linux

Run one of these commands from the physical root of an active local kit
using the default plans directory.

```sh
voktty memory watch off
voktty memory watch notice --project "$(pwd -P)" --seconds 60
voktty memory watch wake --project "$(pwd -P)" --seconds 300 \
  --coordinator local-review --turns 3 --cost-micros 0 --json
```

The default is off. Each invocation authorizes only its own foreground
process. Stop that process with Ctrl+C. Running `off` separately has no
effect on other processes. Both active modes accept a window of 1 to 3600
seconds and an optional `--after-seconds` delay of 0 to 3600 seconds.
Wait for the `ready` line. The first snapshot establishes the baseline.
Every two seconds after a scan, the CLI checks for new or changed handoff
documents. Changes between scans can be missed. Restarting establishes a
new baseline. Use `memory events` separately for durable delivery and ack.

Notice emits only a revision receipt. Wake requires the exact coordinator
and zero provider cost shown above. The single local worker runs the
read-only review on the observed snapshot once per distinct handoff
revision, up to 1 to 32 turns per invocation. It reports the finding count
and incomplete flag. Use `memory review --preview` for current details.
The CLI never forwards the document to a model or another session.
Receipts go to stdout as one JSON object per line. With `--json`, each
line has the standard success envelope. The coordinator holds an exclusive
directory lock and stops on observed project, kit or configuration
replacement, clock rollback, read failure or more than 4096 revisions.
Expiry prevents new reviews. A review already started can finish.

### Testing other event routes

`watch.py` provides optional off, notice and wake routing for an embedding runtime. Wake is
disabled without a trusted adapter that atomically enforces the grant. The test adapter is
simulated. The native local coordinator accepts handoffs only.

The embedding runtime must capture the immutable grant before polling and
pass it separately as `observed_grant` along with the current `grant`.
Missing or changed grants suppress simulated submission. The event body
cannot supply consent. Only the CLI kinds `handoff`, `messages`, `test`
and `resolved` are eligible. Notice mode requires no grant and never calls
the runtime. A matching grant alone cannot authenticate a batch or replace
the adapter's atomic check at delivery.

Use `SimulatedRuntime.poll_once` to exercise this boundary. It releases
the lock while reading events, so stop and disconnect can interrupt a
poll. A new authorization invalidates the response even if its terms
match. Off mode skips the poll and notice mode never reserves a turn.

`wake_simulator.py` exercises admission with synthetic session observations and a temporary
SQLite database. Each accepted event reserves its full simulated turn cap and one turn
in the same transaction. Reopening requires explicit authorization and retains prior
charges and event IDs. A turn or disconnect invalidates outstanding idle observations
for that session across simulator instances sharing the database. The tests
do not establish live session ownership, provider billing or delivery.

Review reports identical files, unlinked plans and conservative archive suggestions.
It never moves files. An `inspect unlinked plan` finding means the observed plan
has no confirmed closed state and no qualifying inline link in
`.voktty/plans/INDEX.md`. Links inside fenced examples do not count.
For configured external plans, pass the matching `--plans-dir` to review.
Only documents already in the query scope are inspected. Review does not
open link targets or propose archiving a plan because its link is missing.
Archive suggestions require a strictly newer closed handoff for the task and agent.
Every handoff for that pair at the latest UTC minute must meet the closure
criteria and have a 64-digit hexadecimal ID matching its filename.
References by filename or verdict ID and common English and Spanish markers of ongoing work can
exclude a candidate. The check is conservative across lines within each document.
Check references, open tasks, waits and project-specific language manually. An incomplete
report can mean the bounded reference scan stopped early or the plan index check
could not finish. An absent or unverifiable index suppresses unlinked plan findings.
Check preservation after manual moves.

### Checking a schema upgrade in a disposable checkout

On Linux, build two trusted CLI binaries with kit 1.5.0 and a newer kit.
To reproduce the 1.5.0 to 1.5.2 check, use a checkout of `bd0fe314`
for the candidate. From the repository root, extract the baseline into
a temporary directory. The CLI build also needs the shared path safety rules.

```bash
baseline_dir=$(mktemp -d)
git archive cd95eb40 src-tauri templates/workspace-kit src/lib/pathSafetyRules.json |
  tar -x -C "$baseline_dir"
(cd "$baseline_dir/src-tauri" && cargo build --locked -p voktty-cli --target-dir target)
(cd src-tauri && cargo build --locked -p voktty-cli --target-dir target)
BASELINE_CLI="$baseline_dir/src-tauri/target/debug/voktty-cli"
CANDIDATE_CLI="$PWD/src-tauri/target/debug/voktty-cli"
```

Run the check from the repository root with these paths or your own binaries.

```sh
python3 -B scripts/memory/check_upgrade.py --baseline "$BASELINE_CLI" --candidate "$CANDIDATE_CLI"
```

The script creates a temporary repository, gives the CLI only Git on PATH,
compares the published bytes with the reviewed plan and checks the lock
against the installed files. It restores the four reviewed targets from the
fixture snapshot and checks the original tree and Git status. For 1.5.2,
the updated template includes changes to `INIT.md`. The schema upgrade
preserves the installed 1.5.0 guide and its lock entry. Remove the temporary
baseline directory after the check.

Install the baseline kit with `memory init --activation pending --rules-mode project-owned`.
Add a local role under `.voktty/team/roles/`, project rules in `.voktty/PROJECT.md`
and an indexed waiting plan. Commit the fixture. Save the original lock and
the bytes of the role, rules and plan.

Run the candidate CLI with `memory init --upgrade-schema --preview --json`.
Review all entries, including the generated `.voktty/RULES.md`. Apply only
the reviewed plan with `memory init --upgrade-schema --accept-plan <planDigest>`.
Check both version fields in `kit.json`, pending activation, unchanged local
content and the absence of new root links. Compare each base file with its
lock hash. Untouched guides can still have an earlier version. Repeat the
preview and expect only skips. Run `memory check --before HEAD --json` as
a separate preservation check.

### Checking archive preservation in a disposable checkout

1. Initialize a temporary Git repository on the kit's primary branch. Run
   `voktty memory init`, commit the kit and check `memory status` and
   `memory measure --json`. Keep the test repository separate from live work.
2. Publish four delivered handoffs for the same task and agent on separate
   UTC days older than the archive threshold. Use the current commit for both
   base and revision, with `none` for risks and skipped checks. Commit the
   handoffs. With no active references, expect three archive suggestions.
   Temporarily remove the final `- integratedAt: unknown` line from the
   newest publication. Expect no archive suggestions for this task and
   agent. Restore the exact bytes before continuing.
3. Save the preview digest. Mark the task as waiting in a plan. The old
   digest must fail revalidation and the new preview must omit all three
   suggestions. Restore the plan and verify the original digest returns.
4. Move one candidate unchanged to the proposed destination. Run
   `voktty memory check --before HEAD --json` after each step. The first
   check should report missing move and size records. Add the records to
   `archive/LOG.md` using the [log fixtures](../../templates/workspace-kit/conformance/archive-log.json).
   The missing link should still block the check. Add a relative Markdown
   link from `plans/TRACKING.md` and update its recorded byte count.
   Expect `passed: true` and an empty `blockingIssues` array.
5. Restore the exact file, log and tracking bytes from the disposable
   baseline. Repeat the check and compare the preview digest. Reapply
   `memory init` with a reviewed plan after adding a custom role and
   project rules. Compare those files and the handoffs byte for byte.

## Handoff support by transport

| Surface | Reading and publication | Identity and limits |
| --- | --- | --- |
| Local Harness | Browse shows documents and local history. Record handoff previews and saves in the default plans scope. | One receipt per selection, consumed on confirmation or replaced on preview. It expires after two minutes. Saving does not submit a turn. |
| Standalone CLI | Use brief and delta for task evidence. Confirm finish with the review digest and identical input. | Assignment ownership is declared. Team offers, registered transfers and authenticated agent results require Desktop. |
| CLI in a registered local Desktop session | The same document commands run locally. Use explicit team actions for acknowledgements and reservations. | Both sessions must be live in the same project. Registered assignment and transfer require Linux or macOS. A document alone cannot authenticate a verdict. |
| Harness over SSH | Browse reads host documents through a compatible authenticated helper. Managed context depends on the adapter and host capabilities. | No local history fallback, Record handoff, local acknowledgement or registered reservation transfer. A CLI launched independently on the host operates on that host without a Desktop team identity. |

### Cross-surface acceptance

Run from the repository root on Linux with GNU timeout. The two cross-surface
tests require a freshly built CLI and are opt-in. The commands below use the
default Cargo target directory.

```sh
(cd src-tauri && cargo build --locked -p voktty-cli)
export VOKTTY_TEST_CLI="$PWD/src-tauri/target/debug/voktty-cli"
(cd src-tauri && cargo nextest run --locked --run-ignored only cross_surface_handoff)
pnpm exec vitest run crossSurfaceHandoff.test.ts useHarnessSessionEngine.memoryDelivery.test.ts memoryConversations.remote.test.ts MemoryDocuments.test.tsx memoryPanel.test.ts
python3 -B scripts/memory/check_handoff.py --cli "$VOKTTY_TEST_CLI"
```

The native test compares both publication orders in disposable projects using
[the blocked verdict](blocked-verdict.json). It checks preview bytes, one new
file, retries and the CLI delta. The frontend test publishes the same input
with the CLI, reads it through the Browse selectors and supplies the selected
fields as simulated context to the Codex and Claude delivery layer. Each adapter
needs its own acknowledgement before it can omit an unchanged prefix.
This does not establish automatic inclusion of handoffs in context.
The engine and SSH tests simulate transports. The Python check uses a mock
Desktop control endpoint for offers. It merges an older delivery into a branch
with a newer blocker and verifies that the old receipt stays stale. A handoff
without a revision must remain unverified.

On Linux with `prlimit`, the Python check interrupts `memory finish` twice.
The first limit stops the staging write one byte short. The second permits
publication but interrupts the JSON receipt. The retry must return the reviewed
bytes without replacing the file or deleting the earlier staging remnant.
Other platforms explicitly skip the interruption check.

These checks do not exercise a graphical
session, a live SSH host or a real provider.

## Checking project memory over OpenSSH

On Linux x86_64 with OpenSSH client and server, iproute2, util-linux,
Xvfb, xauth, D-Bus, Python 3.8 or newer and the Desktop development dependencies,
run the following from the repository root in a trusted checkout. The runner
needs root to create private mount, PID and network namespaces.

```sh
(cd src-tauri && cargo build --locked -p voktty-remote)
(cd src-tauri && cargo build --locked -p voktty --bin voktty -p voktty-cli --bin voktty-cli)
sudo bash scripts/memory/check-ssh.sh
```

Only loopback is available. The runner pins a temporary host key, uses
public-key authentication and runs Node and the helper as UID 65534.
It checks capability negotiation, project creation, document contents,
rejection of a different root and an unsupported history operation, then
reads the bound context. The client and server share a temporary project.
The runner then starts the Desktop restart check below with the debug helper.
On each launch the test view selects a project initialized by the current CLI,
reads documents over SSH and checks that local history is unavailable.
It opens the Memory dialog for both a terminal path and a Harness remote URI,
selects two documents in Browse and compares their text with the SSH snapshot.
Removing the target must close the dialog. Disconnecting the profile while
Browse is open must withdraw the text and show an error. The client must
discard a reply held across that disconnect and reject subsequent reads.
The fixture supplies the connection directly and does not drive the SSH editor.
The separate release test uses a kit created by the bundled helper itself.

Allow at least one additional minute for two transport checks. A Python
adapter in the isolated SSH server intercepts one document reply per launch.
On the first launch it ends the channel before sending the reply. The test
view listens for the native loss event and checks that the session and text
disappear. On the second launch the adapter holds a marked reply for 62
seconds. Browse must report the native 60-second timeout and a manual refresh
must show the original document on the same connection. Reported milliseconds
include UI polling and, for channel loss, session cleanup. The adapter only
runs in this test.

To exercise the Desktop part against a freshly built Linux x86_64 release
helper without replacing the checked-in resource, run both commands below
after building the debug binaries above. The initial protocol check still
uses the debug helper.

```sh
(cd src-tauri && cargo build --locked -p voktty-remote --release --target x86_64-unknown-linux-musl)
sudo VOKTTY_MEMORY_MUSL=1 bash scripts/memory/check-ssh.sh
```

## Checking a Desktop restart on Linux

Run this opt-in check as an unprivileged user in a disposable graphical
session with a private D-Bus session and a free loopback port 5173. Stop the
development server first. Use a separate network namespace on shared hosts.

```sh
(cd src-tauri && cargo build --locked -p voktty --bin voktty -p voktty-cli --bin voktty-cli)
xvfb-run -a dbus-run-session -- node scripts/memory/check-desktop-observation.mjs
```

The runner cuts the final line from a T-53 publication and checks that
the CLI omits its verdict. It also refreshes Browse with a temporary
oversized plan, then restores the complete catalog. Both the truncated
publication and a unique handoff in the partial catalog require manual
selection and must display exactly the observed text.

The runner publishes conflicting handoffs for T-4 and a newer blocked
handoff for T-42 using CLI preview and confirmation. Browse must leave the
tie unselected, open each candidate on demand and switch tasks without
retaining the previous selection. The runner compares a changed delta with the brief and checks that
an unchanged delta omits the handoff. On each launch Browse searches for the
task, compares its selected handoff, status, tests, risks and next step with
the CLI result and opens the referenced project document. The SSH check above
also performs this comparison for a host path and a Harness remote URI.

The check serves a temporary test view from memory on the Desktop development
origin. The view mounts the React control bridge, registers two synthetic local
sessions and signals compaction. The fixture passes its disposable reader token
to the runner over loopback. The CLI uses the actual Desktop control endpoint.
Both processes use the temporary application data directory. Before each CLI
polling sequence, the view reads through the native Memory history client.
It checks the previous compaction ID after restart and verifies that the shared
history and another consumer remain empty. On the second launch it also mounts
the private history component, selects compaction, enters the worker name and
checks the displayed event ID after clicking Search.
The runner stops Desktop with an outstanding batch, starts a second process
with the same temporary profile, and checks history pagination, rejection of
the old batch, acknowledgement and an empty subsequent poll. It removes the
temporary project and profile on exit. This exercises the graphical runtime
without opening a provider session.

## Reproducing measurements

### Checking memory reuse without a provider

```sh
pnpm exec vitest run src/modules/harness/lib/harnessMemoryDelivery.test.ts src/modules/harness/lib/harness/codexMemory.test.ts src/modules/harness/lib/harness/claudeMemoryDelivery.test.ts src/modules/harness/lib/harness/agyMemoryDelivery.test.ts
```

The managed delivery tests isolate changes to the live context, provider
session, project, instruction digest and packet digest. Each case completes
four reads with four acknowledgements. The first turn and the first turn
after the change include the memory prefix. Both unchanged repeats still
read the conversation and check policy before omitting the prefix.

The adapter fixtures simulate Codex and Claude compaction events. Antigravity
requests a fresh packet on each turn. The tests measure delivery decisions
and conversation reads. They cannot establish what a live model retained,
how many bytes were read from disk or how many tokens were billed.

### Checking retrieval and recovery

```sh
python3 -B -m unittest discover -s scripts/memory
python3 -B scripts/memory/check_handoff.py --cli src-tauri/target/debug/voktty-cli
python3 -B scripts/memory/simular_vigia.py --cli src-tauri/target/debug/voktty-cli
python3 -B scripts/memory/compare_memory.py --cli src-tauri/target/debug/voktty-cli
```

The event simulation uses a disposable installation and separate CLI processes to replay
100 handoffs for two consumers. It checks receipts across restarts, a changed revision,
an unavailable project and simulated wake rejection. On Linux with `prlimit`, a 32-byte
file size limit interrupts a child process writing an acknowledgement. The original
batch must remain available. Temporary files stay inside the disposable fixture.

The benchmark creates disposable installations and compares 12 synthetic retrieval cases at
three sizes. It checks repeatability and exact wrapper parity, compares project file
hashes and modification times, and measures response bytes and retrieval time. It does not measure provider
tokens, cache hits, end-to-end agent accuracy or mandatory startup instructions.

### Checking query growth and recovery

Use two disposable projects. For each, copy only the active default
`.voktty/kit.json` from a fresh installation and create `.voktty/plans`.
Keep other Markdown files out of the fixture so they cannot affect the totals.
Run the native CLI by absolute path with an empty directory on PATH.

| Limit under test | Files in plans | Bytes per file | Expected `readBytes` |
| --- | ---: | ---: | ---: |
| Document count | 2,048 | 32 | 65,536 |
| Total text | 512 | 32,768 | 16,777,216 |

1. Use distinct numbered Markdown filenames. Start the first file with
   `T-42 ` and fill the remaining bytes of every file with ASCII letters.
   Record file hashes and modification times.
2. Save the JSON response to `memory query T-42 --json` outside the project.
   Expect one match and the byte count above.
3. Add a one-byte `extra.md` and repeat. Expect a nonzero exit with
   `error.code` equal to `memory_limit` and no partial result.
4. Remove only the added fixture file and repeat. Compare the entire JSON
   response, file hashes and modification times with the baseline.

### Synthetic retrieval results

The CLI benchmark and Harness delivery test share the 12 probes in
`retrieval-cases.json`. Run the delivery matrix with
`pnpm exec vitest run harnessMemoryRetrieval.test.ts`. Each probe places its
expected source, heading and fact in the synthetic context document and
uses the real packet builder. The test simulates acknowledgements for
Codex, Claude and Antigravity. It checks initial delivery, reuse, loss of
context and a switch to the next probe. The CLI benchmark independently
checks retrieval from disk. Neither check runs a model.

| Simulated adapter | Initial prefixes | Unchanged repeats | After context loss | Changed evidence |
| --- | ---: | ---: | ---: | ---: |
| Codex | 12 | 0 | 12 | 12 |
| Claude | 12 | 0 | 12 | 12 |
| Antigravity | 12 | 12 | 12 | 12 |

### Synthetic extraction with a live provider

On January 1, 2027, two independent Antigravity CLI 1.6.7 sessions on
Linux each received all 12 probes in one prompt. Carbon Low received
deduplicated paths and excerpts from native queries in a disposable kit.
Neon Low received the fixture paths, headings and facts directly in an
empty Git repository. The task was to return a JSON object mapping each
heading ID to its exact source path and fact. Both responses contained
12 keys and 12 exact pairs. A 60-second Neon attempt timed out before
the successful run with a longer deadline.

These are two Gemini models on one provider with different input formats.
The trial measures extraction from supplied evidence. It does not test
independent retrieval, billing, unattended wake or retention across turns.
The offline suite never invokes a provider.

### Native retrieval measurements

Linux, corpus version 2, CLI 1.0.21, January 1, 2027. Each profile passed
all 12 cases with identical native and wrapper output across three runs.
Project contents and modification times were unchanged.

| Profile | Full response bytes | Query response bytes | Document bytes scanned | Median reduction per case |
| --- | ---: | ---: | ---: | ---: |
| Solo | 14,160 | 5,537 | 27,468 | 61.02% |
| Team | 23,172 | 5,537 | 36,252 | 76.18% |
| Large | 3,626,508 | 5,546 | 3,559,320 | 99.85% |

Byte columns sum one response or scan per case. The median uses
`1 - sentBytes / baselineBytes` for each case. The full response contains the
synthetic corpus with filenames. The native scan also visits installed kit
documents. Small responses can still require reading the entire query scope.

### Returning to a task

After the 12 probes, `compare_memory.py` adds a separate synthetic task.
The `resume` report checks the objective and status in a brief, then requests
three sections for the blocker, test evidence and next step. The sections
are independent sources. A matching task digest alone cannot validate them.

Each row covers four CLI calls per scenario, including all three expansions.
`cold` and `lost` request a fresh brief. Only `retained` starts with a saved
brief and checks its digest with delta. These labels describe the evidence
available to the caller. Filesystem and provider caches are uncontrolled.

| Profile | Full corpus bytes | JSON cold or lost | JSON retained | Plain cold or lost | Plain retained | Bytes scanned per scenario |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Solo | 1,305 | 2,011 | 1,818 | 785 | 681 | 9,656 |
| Team | 2,056 | 2,055 | 1,862 | 829 | 725 | 12,584 |
| Large | 302,334 | 2,010 | 1,820 | 776 | 675 | 1,186,940 |

The JSON run measures elapsed time and counts complete responses repeated
from the cold run. A separate plain-text replay checks each digest, source
range and excerpt against JSON. The byte counts for these two formats are
alternatives. JSON metadata alone can outweigh the savings on small projects.
For plain text the median reduction across the three profiles was 59.68%
with a fresh brief and 64.74% with retained evidence. The comparison excludes
Harness prefixes, mandatory startup files and any model traffic.
