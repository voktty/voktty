# Capture: migrate legacy memory

When adopting `.voktty/` in a project that already has historical memory
(for example a `PROMPTS/` folder), inspect and inventory every file before
moving or rewriting anything.

## Preview before moving

Run `voktty memory migrate --from <folder> --preview` first. Never move or
delete files until a human or reviewer has checked the inventory, destinations
and plan digest, and approved applying that exact digest with
`--accept-plan <sha256>`.

Every file in the source folder must receive an explicit classification, target
destination and reason. No file may remain unclassified:

- Tracking boards (`SEGUIMIENTO*.md`, `TRACKING*.md`): merge open items into
  `plans/TRACKING.md` with sequential `[T-n]` IDs and open questions for
  {owner_title} as `[Q-n]`. Archive closed historical boards under
  `archive/YYYY-MM/`.
- Project overview and active context (`iniciar.txt`, `CONTEXTO_ACTUAL.md`,
  `SNAPSHOT_ACTUAL.md`, `PROYECTOS.md`, `proyectotecnico.txt`): consolidate active
  context into `CONTEXT.md` (capturing standing decisions as `[D-n]`) and
  project summary into `PROJECT.md`. Split or archive oversized historical
  logs into `archive/YYYY-MM/`.
- Plans (`planes/`, `plans/`, `encargos/`): map to `plans.dir` from `../kit.json`
  (default `.voktty/plans/`, or an external path such as `PROMPTS/planes`). Link
  every non-closed plan in `plans/INDEX.md`.
- Handoffs (`relevos/`, `handoffs/`, `RELEVO_*.md`): keep recent handoffs in
  `continuity/handoffs/` and move older closed handoffs to `archive/YYYY-MM/`.
- Changelogs and session journals (`CHANGELOG*`, `BITACORA*`, `*.log`): keep
  current impact notes in `continuity/CHANGELOG.md` and move historical logs to
  `archive/YYYY-MM/` (splitting files above 192 KiB so every `.md` stays under
  the 256 KiB reader ceiling).
- Domains, architecture, rituals and external references (`dominios/`,
  `arquitectura/`, `rituales/`, `externa/`): move to `domains/`,
  `architecture/`, `rituals/` and `external/`. Keep executable scripts
  (`.py`, `.ps1`, `.sh`) and binary assets (`.png`, `.jpg`, `.pdf`) in place
  outside `.voktty/` so the memory tree remains pure UTF-8 Markdown.

## Check legacy references and verify

Review the generated `legacyReferences` list across skills, roles, scripts and
hooks and update them or add compatibility links before removing old paths.
Run `voktty memory check` to confirm zero missing IDs, zero duplicate live IDs
and full plan indexing before running `voktty memory activate`.
