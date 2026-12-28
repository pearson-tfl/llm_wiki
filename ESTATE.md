# Estate fork of LLM Wiki

John's own build of LLM Wiki. Fork: `pearson-tfl/llm_wiki`. Upstream:
`nashsu/llm_wiki`. Ticket: pearson-tfl/Agent-Harness-Reconfig#1879.

## Layout

- Clone: `/Users/johnp/Code/llm_wiki`. Remote `origin` is the fork; remote
  `upstream` is nashsu.
- `main` – exact mirror of upstream. Never commit to it.
- `estate` – upstream release plus John's changes. The installed app is built
  from this branch.
- `/Applications/LLM Wiki.app` – the installed estate build.

## John's changes on `estate`

Keep this list current. Merge conflicts can only come from these files.

- `vite.config.ts` – version stamp. Settings > About shows
  `v<release>+estate.<commit>`, e.g. `v0.6.11+estate.e808211`, naming the
  exact commit the app was built from. No manual bump needed. `-dirty` on the
  end means the build had uncommitted edits; no commit at all means it was
  built outside a git checkout. Finder's Get Info still shows the plain
  release: the bundle version comes from `src-tauri/tauri.conf.json`, which
  changes every upstream release, so stamping it would conflict every merge.
- `src/lib/update-check.test.ts` – one test: the stamp does not confuse the
  update check.
- `src-tauri/src/commands/claude_cli.rs` – the Claude Code provider starts
  `claude` with `CLAUDE_CONFIG_DIR=~/.claude` unless the app's environment
  already names one, so it reads `~/.claude/.claude.json`, not
  `~/.claude.json`: the account it signs in with, and also the user-level MCP
  servers it loads. Tests in the same file. Opening the app from a terminal
  that exports another `CLAUDE_CONFIG_DIR` puts it on that account, with no
  error; open it from the Dock.
- `src/lib/claude-cli-transport.ts`,
  `src/components/settings/sections/llm-provider-section.tsx` – the app's
  sign-in hints say `CLAUDE_CONFIG_DIR=~/.claude claude`, not bare `claude`,
  which would sign in the other account.
- `src/lib/__tests__/claude-cli-transport.test.ts` – the two hint tests
  expect that command.
- `src-tauri/src/agent/runtime.rs`, `src-tauri/src/agent/context.rs` – with
  the Claude Code or Codex CLI provider, pages attached with @ reach the
  model: the chat turn's retrieval answer carries their text, in the same
  form the HTTP providers get. Upstream sends it only to HTTP providers.
  `context.rs` moves that formatting into its own function,
  `render_explicit_files`, unchanged. Tests in `runtime.rs`. HTTP API / MCP
  callers on a CLI provider that pass attached files get their text in the
  reply too, when the search finds a page; with no hits they get upstream's
  "not configured" error.

  History: until v0.6.12, `runtime.rs` also carried upstream PR
  nashsu/llm_wiki#727, so that a CLI chat question matching no wiki page did
  not fail before `claude` started. v0.6.12 fixes that itself (upstream
  commit ba39c7c: the chat panel sets a preflight flag), #727 was closed
  unmerged, and the estate runs upstream's fix.
- `src/components/layout/activity-panel.tsx`, `src/i18n/{en,it,ru,zh}.json` –
  a "Clear finished from queue" link at the bottom of the activity panel,
  under "Clear completed". It removes done, failed and cancelled items from
  the ingest queue; upstream has the function (`clearCompletedTasks`) but no
  button for it, so a cancelled item could not be removed. Test in
  `src/lib/ingest-queue.test.ts`.
- `src/main.tsx`, `src/lib/external-links.ts` – web links (http, https,
  mailto) open in the system browser instead of taking over the app window,
  which has no back button (pearson-tfl/llm_wiki#1). One click listener on
  the whole document, so it covers the page reader, the file preview, the
  research panel and any link added later; wiki links, in-page anchors and
  relative paths are left to the app. Upstream routes only some links
  (frontmatter, About) through the opener. A protocol-relative link
  (`//host/x`) is a web link too, opened as https. A path link
  (`../x.md`) that no component handled is stopped, so the window stays
  (pearson-tfl/llm_wiki#8). Not covered: links inside an HTML file's
  preview frame, and middle-clicks, are not seen by the listener. Tests in
  `src/lib/external-links.test.ts`.
- `src/components/editor/wiki-reader.tsx`, `src/lib/relative-links.ts`,
  `src/i18n/{en,it,ru,zh}.json` – a path link in the page reader
  (`../x.md`, `./x.md`) opens the project file it names in the app's
  preview, resolved against the linking page's own folder, as the app
  already does for images; a path starting with `/` is read from the
  disk's root. When the project has no such file, an in-app notice names
  the link (pearson-tfl/llm_wiki#8). Not covered: in the file preview and
  the research panel, a path link is stopped with no notice. Tests in
  `src/lib/relative-links.test.ts`.
- `src/lib/ingest.ts` – ingest grows existing pages (pearson-tfl/llm_wiki#17,
  fix 1 of #16). The analysis ends with a topics list, and each long-source
  digest begins with one, so trimming a long digest keeps it. Before
  generation, ingest adds any page whose file name matches a topic's title,
  then searches the wiki once per topic with the app's hybrid search, by
  keyword and by meaning, with graph neighbours off (#70). Each search
  fetches 50 hits and keeps the best 3 that are pages ingest may offer and
  that exist with text, so the index, the log, other sources' summaries and
  hits with no page behind them do not use up a topic's places (#22). When
  the hybrid search fails, the remaining topics use the search by meaning
  alone, which fetches 10 hits; when only its meaning half fails, the
  keyword hits are kept. It gives generation up to 12 of
  those pages, with their exact paths and text, inside a block capped at 15%
  of the context. The cap is counted with the schema, purpose, index and
  overview in the room set aside before the source budget is worked out, so
  a source that would not fit beside them goes to the chunked path. Upstream
  limits that room to a quarter of the context, so the whole cap is reserved
  only while those four files take a tenth of the context or less. Their
  size does not shrink with the context, so the smaller the context, the
  more likely only part of the cap is reserved. The prompt tells the model to
  update a listed page by its exact path. The index is labelled a partial,
  read-only list of recent pages and the overview read-only. Each ingest's
  `wiki/log.md` entry ends with pages offered, updated and created, and why
  the search or the exact-path check was skipped or fell back when one was,
  including a failed embedding fetch or vector store search. `ingest.ts` is
  a large upstream file that changes in most releases: re-check these
  changes at the next upstream merge. Tests in
  `src/lib/ingest-candidates.test.ts` and `src/lib/ingest.prompt.test.ts`.
  `src/lib/ingest-source-path-collision.test.ts` had its merge fake matched to
  the real merge prompt.
- `src/lib/ingest.ts`, `src/lib/page-merge.ts`, `src/lib/ingest-cache.ts`,
  `src/lib/llm-task-routing.ts` – each ingest attempt appends one JSON line to
  `.llm-wiki/ingest-runs.jsonl` (pearson-tfl/llm_wiki#68), whether it was
  done, skipped as a cache hit, or failed, with the reason or error. The line
  carries start and finish times, the source as `wiki/log.md` names it, the
  ingest cache's SHA-256 of the source text, the ingest preset id and model,
  the analysis's topics, each existing page offered and whether an exact
  file-name match, the hybrid search or the embedding search found it
  (`exact-slug`, `hybrid-search`, `vector-search`; #70), why a check was
  skipped,
  the pages updated and created (the same counts as the log entry), and each
  merge that fell back because its model reply was rejected or the call
  failed, with why. A run that fails early has only the fields it reached.
  Writes go one at a time, and a write that fails is logged, never failing
  the ingest. `page-merge.ts` gains an optional fall-back callback,
  `ingest-cache.ts` exports its hash and `llm-task-routing.ts` gains
  `getIngestLlmPresetId`. No screen shows the file yet. Tests in
  `src/lib/ingest-run-record.test.ts` and `src/lib/llm-task-routing.test.ts`.
- `src/lib/ingest.ts`, `src/lib/dedup-runner.ts`, with the new
  `src/lib/new-page-check.ts` – after an ingest's writes, each concept or
  entity page it created is compared with the existing concept and entity
  pages (pearson-tfl/llm_wiki#69), and with the other concept and entity
  pages the same ingest created, which are not yet in the embedding store
  (pearson-tfl/llm_wiki#75). The score is the cosine of the two pages'
  summary embeddings, the text the duplicate scan embeds (`dedup-runner.ts`
  now exports `summaryToEmbeddingPage` for it); candidates come from the
  embedding search, and a hit stored under a bare slug is mapped to the
  concept or entity file of that name. A page scoring 0.89 or more is
  flagged, never refused: a line in `wiki/log.md` names both pages and the
  score, the run record's `newPageCheck` lists it, and a duplicate review
  item opens either page. Every ingest's log entry says how many new pages
  were checked and flagged. Embeddings off, a failed embedding call or a
  vector-store error skips the check with a log line; the ingest carries on.
  A cancelled ingest skips the check and makes no embedding call for it
  (pearson-tfl/llm_wiki#75).
  Tests in `src/lib/ingest-new-page-check.test.ts`; opt-in runs on a real
  endpoint in `src/lib/ingest-new-page-check.real-llm.test.ts` and
  `src/lib/new-page-check.calibration.real-llm.test.ts`.

  The threshold was calibrated on 6 Oct 2026 with the calibration run on 35
  page pairs from the Agent Harness Wiki, labelled by reading both pages,
  with Ollama `qwen3-embedding:0.6b`. Twins (10): pages on one subject, such
  as `claude-3-7-sonnet` and `claude-sonnet-3-7`, plural pairs such as
  `openclaw-secretref` and `openclaw-secretrefs`, and the three slugs that
  are both a concept and an entity. Distinct (25): pages whose names share
  words, such as `gpt-4-1` and `gpt-4-1-mini`, including four the
  near-duplicate scan listed as twins that name different things
  (`todo-write` is DeepSeek harness's tool, `todowrite` Claude Code's;
  `openclaw agent` and `openclaw agents`; the `agent.wait` RPC and the
  `agents_wait` tool; `openclaw node` and `openclaw nodes`). No past scan
  merge was on disk to add.

  | Threshold | Twins flagged | Distinct flagged | Precision | Recall |
  |---|---|---|---|---|
  | 0.68 (the scan's prefilter) | 10/10 | 25/25 | 0.29 | 1.00 |
  | 0.82 (AHR #1918's figure) | 9/10 | 8/25 | 0.53 | 0.90 |
  | **0.89 (chosen)** | 9/10 | 3/25 | 0.75 | 0.90 |
  | 0.91 | 8/10 | 1/25 | 0.89 | 0.80 |
  | 0.92 | 5/10 | 0/25 | 1.00 | 0.50 |

  A flag loses nothing, so recall is preferred to precision. Twins scored
  0.818 to 0.952 and distinct pairs 0.685 to 0.910, so the two ranges
  overlap and no value separates them: re-run the calibration if the
  embedding model changes.
- `src/lib/scheduled-maintenance.ts`, `src/lib/project-store.ts`,
  `src/lib/dedup-queue.ts`, `src/lib/dedup-storage.ts`, `src/lib/dedup.ts`,
  `src/lib/dedup-runner.ts`, `src/lib/page-merge.ts`,
  `src/lib/ingest-queue.ts`, `src/App.tsx`, `src/lib/auto-save.ts`,
  `src/components/settings/sections/maintenance-section.tsx`,
  `src/components/review/review-view.tsx`,
  `src/i18n/{en,it,ru,zh}.json` – a scheduled
  maintenance job per wiki project runs the duplicate scan with no click
  (pearson-tfl/llm_wiki#18, from #16). On by default, every 24 hours,
  switchable and adjustable in Settings > Maintenance; the setting sits in
  `app-state.json` beside the scheduled import one. A timer checks every
  10 minutes for the open project only, and an overdue run starts when the
  wiki is opened. A run waits, and records why, while the ingest queue is
  busy, a previous run is still going, or no model is set. High-confidence
  groups, since #145 each confirmed first by a judge, go onto the
  existing merge queue, into the page with the most
  sources, then the earliest created date, then the first listed; a group
  holding a pair marked "not duplicates" is never merged, and a
  not-duplicates list that cannot be read merges nothing. Before each
  merge the run re-reads the ingest queue and the switch, and stops
  merging if either changed during the scan; that run stays due. The
  queue runs those merges with no resume click, after a restart too;
  hand-queued merges restored from disk still wait for it. Every group not
  queued for a merge is saved to `.llm-wiki/dedup-pending-groups.json`,
  which the Maintenance screen shows on open. After merges the review
  sweep closes stale duplicate items. Each run appends a line to
  `.llm-wiki/maintenance-runs.jsonl`.
  Ingest and a duplicate merge never write at once (#24): the merge queue
  starts no merge while ingest is active – a source processing, or pending
  in a queue that is neither paused nor waiting on model settings
  (`isIngestActive`, the only change #24 made to `ingest-queue.ts`) – and checks
  again every 5 seconds, so it carries on with no click; a running merge
  holds the project write lock every ingest write takes, from its first
  read to its last write. A merge reply that is empty, has no readable
  frontmatter, keeps under 70% of the longest page's body (the
  threshold `page-merge.ts` uses, shared from there), or that the model
  client reports cut off at its output limit (#29, in `dedup-runner.ts`;
  which routes report it: the Claude Code CLI entry below, #32) is
  rejected before any write, by hand-queued and
  scheduled merges alike: no page changes, none is deleted, the task
  stays failed with the reason, a duplicate item goes to the review
  queue, and the run record counts it in `mergesRejected` with the group
  and reason in `rejectedMerges`. A rejected merge is not retried within
  the run, but the next scheduled scan (daily by default) queues the
  group again if it still finds it with high confidence, which resets the
  failed task. A merge cancelled or cut short by a project switch while
  the model replies writes nothing (#29): the client ends a cancelled
  request as done with the text so far, so the merge checks its cancel
  signal before the reply. A cancel starts the next merge at once; the
  cancelled merge's run, when it ends, leaves the queue alone and files
  no review item, so the next merge can still be cancelled and no third
  starts beside it (#33). A merge starts only if, once the queue has
  looked its project up in the registry, it is still queued and pending
  and no other merge has started; a project switch stops the old
  project's queue before saving it, so no merge starts on the old
  project during the switch (#35). Project switches can overlap, so the
  dedup queue runs its pauses and restores one at a time, mostly in the
  order they were called (a call arriving between two steps can go
  first): a restore reads a project's queue file only once the save
  before it has landed, and a pause's clean-up never empties the next
  project's queue (#39). A pause or restore still running after 30
  seconds fails alone with a logged `SwitchStepTimeoutError`, leaves no
  project's merge queue open, and lets the steps behind it run; its read
  or write settling later changes nothing in memory. A restore first
  stops the open project's merge and saves its queue, and `App.tsx`
  skips the restore, before it is called and again once its turn comes,
  when another project has been opened since (#43). A queue save that
  lands after a newer save to the same file is overwritten again with
  the newer one, so a finished merge does not come back as pending. A
  restore cut off at 30 seconds while its project is still the one
  opening files a review item whose Retry, on the Review screen, opens
  the project's merge queue again. A merge run whose last save lands
  after a project switch leaves the "a merge is running" flag and the
  ingest wait to the project now open (#48). A restore cut off after the
  user has opened another project files no review item, so a Retry on the
  screen always belongs to the project open. A Retry that waits behind
  another restore does nothing if that restore opened the queue; if that
  restore was cut off too, the notice it filed stays, and its own Retry
  runs it. A Retry dismisses the notice only once no restore is left cut
  off (#52). A restore that opens a project's merge queue dismisses it
  too, and so does project open when the review items it loads hold a
  notice saved before that queue opened (#59). Project open turns
  auto-save back on before it reads the project's saved review items, so
  the review auto-save writes nothing for a project until they have
  loaded, and the load keeps a notice filed meanwhile beside them (#62).
  An item that arrives during that load and matches a saved one is merged
  with it, so a resolved item stays resolved, except a time-out notice,
  which a restore files open on purpose; arrivals reach an empty saved
  file at once; and the review auto-save opens for the project even if
  the merge-queue module fails to import, since project open's review
  load (now in `auto-save.ts`) imports it first, in its own catch (#65).
  Upstream edits to the dedup queue, the dedup merge, the ingest queue,
  the Maintenance screen, the Review screen, the auto-save or project
  open in `App.tsx` need re-checking against this.
  Tests in `src/lib/scheduled-maintenance.test.ts`,
  `src/lib/auto-save.test.ts`, `src/lib/auto-save.review-load.test.ts`,
  `src/lib/auto-save.review-load-import.test.ts`,
  `src/lib/dedup-queue.test.ts`, `src/lib/merge-ingest-safety.test.ts`,
  `src/lib/dedup-runner.test.ts`, `src/lib/dedup.test.ts` and
  `src/lib/ingest-queue.test.ts`.
- `src/lib/dedup-runner.ts`, `src/lib/dedup.ts`,
  `src/lib/scheduled-maintenance.ts`,
  `src/components/settings/sections/maintenance-section.tsx`,
  `src/i18n/{en,it,ru,zh}.json` – the duplicate scan bounds every detector
  call (pearson-tfl/llm_wiki#108). Candidate pairs chain into clusters,
  and upstream sent a cluster bigger than the 80-summary cap to the model
  whole: on John's vault one cluster held 1,643 pages and its known twins
  were missed. Such a cluster is now split so every candidate pair shares
  at least one call: each page's pairs are walked in turn, and a batch
  closes when the next pair would take it past 80. A detector reply that
  cannot be read, or that the client reports cut off, no longer counts as
  no duplicates: the scan result lists it as a failed batch, with its
  page count and reason, the scheduled run records it in
  `failedDetectorBatches`, and the Maintenance screen says how many pages
  went unchecked instead of calling the wiki clean. Pages sharing a slug
  are the next entry's.
  Upstream edits to the detector's batching or reply parsing need
  re-checking against this.
  Tests in `src/lib/dedup-runner.test.ts`, `src/lib/dedup.test.ts` and
  `src/lib/scheduled-maintenance.test.ts`; a live scan of a vault copy
  through the Claude Code CLI in `src/lib/dedup-scan.real-llm.test.ts`.
- `src/lib/dedup.ts`, `src/lib/dedup-runner.ts`,
  `src/lib/scheduled-maintenance.ts` – the duplicate scan and
  merge handle pages that share a slug, such as a concept and an entity
  page of one name (pearson-tfl/llm_wiki#109). Upstream's detector names
  pages by slug, so it could not tell such pages apart, and its merge
  looked pages up by slug, taking whichever was read last. The scan now
  reports every slug held by more than one entity or concept page, from
  the file names alone with no model call, as one group naming each page
  by its page id (`concepts/agent-skills`, `entities/agent-skills`), at
  medium confidence. Since #135 the scan's judge settles each such group
  before scheduled maintenance or the Maintenance screen sees it; only a
  group whose judge call failed reaches them as found, and then scheduled
  maintenance never merges it unasked and the Maintenance screen offers
  those ids as the page to keep. A merge finds
  each page by its page id, or by a slug that names exactly one entity or
  concept page, and refuses a slug that names more. A slug the detector
  names twice in one group counts once, and a group left with one page is
  dropped, from the scan and from a merge. Bare `[[slug]]` links still name
  the kept page and are left as they are.
  Upstream edits to group parsing or the merge's page lookup need
  re-checking against this.
  Tests in `src/lib/dedup.test.ts`, `src/lib/dedup-runner.test.ts` and
  `src/lib/dedup-runner.twins.test.ts`; a live scan and merge of a vault
  copy in `src/lib/dedup-scan.real-llm.test.ts`.
- `src/lib/dedup-runner.ts`, `src/lib/scheduled-maintenance.ts`,
  `src/components/settings/sections/maintenance-section.tsx`, the new
  `src/components/settings/sections/dedup-scan-notices.tsx`,
  `src/i18n/{en,it,ru,zh}.json` – a duplicate scan the model did not do is
  reported as not done, not clean (pearson-tfl/llm_wiki#112). On a wiki of
  more than 250 pages, upstream calls no model when the embedding
  prefilter could not embed enough pages or found no candidate pairs, and
  returned no groups, so the Maintenance screen called the wiki clean
  although nothing was checked. The scan result now carries `notDone`, with
  the reason (`embedding-coverage-low` or `no-candidate-pairs`) and the page
  count, beside any same-slug groups; the scheduled run records it in
  `duplicateScanNotDone`; and the Maintenance screen says the scan was not
  done and why, in each locale, instead of calling the wiki clean. The
  screen's scan notices moved into `dedup-scan-notices.tsx`.
  Upstream edits to the prefilter's large-wiki skip or the scan's notices
  need re-checking against this.
  Tests in `src/lib/dedup-runner.test.ts`,
  `src/lib/scheduled-maintenance.test.ts` and
  `src/components/settings/sections/dedup-scan-notices.test.tsx`; a live
  scan of a vault copy in `src/lib/dedup-scan-not-done.real-llm.test.ts`.
- `src/lib/dedup.ts`, `src/lib/dedup-runner.ts`,
  `src/lib/scheduled-maintenance.ts`,
  `src/components/settings/sections/dedup-scan-notices.tsx`,
  `src/i18n/{en,it,ru,zh}.json` – a detector call that fails no longer
  restarts the duplicate scan unprefiltered (pearson-tfl/llm_wiki#118).
  Upstream caught a network or HTTP error from any detector call, a 429, a
  5xx or a dropped connection, as if the embedding prefilter had failed:
  it logged an embedding failure, dropped every group the prefiltered
  batches had found, and scanned every page again in file order: about 80
  calls on John's vault, which seldom put real twins in one call. The call
  now fails with `DetectorCallFailedError`, named "Duplicate detector call
  failed".
  The scan reports its batch as a failed batch with that reason, as an
  unreadable reply has been since #108. The other batches' groups stand,
  and the scheduled run records the batch in `failedDetectorBatches`. A
  cancelled call still cancels the scan. This holds on every detection
  path, the unprefiltered scan of a small wiki included, so a scan whose
  every call fails, as with a wrong key, ends as failed batches rather than
  as an error in the run record or a toast. A scheduled run whose scan has
  failed batches did not check every page, so, as a not-done scan does
  (#117), it adds its groups to the ones saved for the Maintenance screen
  rather than replacing them: an outage during the run keeps every saved
  group. Only the prefilter's own failure reaches the full-scan fallback
  and its log line. The Maintenance
  screen's failed-batch notice says the batches failed, not that they
  could not be read, in each locale; the reason after it says which.
  Upstream edits to the detector's model call or the prefilter's fallback
  need re-checking against this.
  Tests in `src/lib/dedup-runner.test.ts`,
  `src/lib/scheduled-maintenance.test.ts` and
  `src/components/settings/sections/dedup-scan-notices.test.tsx`; a live
  scan and scheduled run of a vault copy, with real embeddings and an
  endpoint that fails two calls, in
  `src/lib/dedup-scan-model-error.real-llm.test.ts`.
- `src/lib/dedup-runner.ts` – the duplicate scan stops calling the model
  after two detector calls in a row fail (pearson-tfl/llm_wiki#124). Since
  #118 a failed call is its batch's failure and the scan carries on, so a
  hung endpoint waited out the client's 30-minute timeout on every batch
  left, and a rate-limited one (429) was fired at again at once. The
  batches left are now reported as failed batches without a call, with
  the reason "Not checked: the scan stopped after 2 detector calls in a
  row failed", and the log says how many were left. A reply that arrives
  but cannot be read (#108) is not a call failure and resets the count,
  as an answered call does. A cancelled scan still cancels. The scheduled
  run records the batches in `failedDetectorBatches` and keeps the saved
  groups, as for any failed batch (#118).
  Upstream edits to the detector's batch loop need re-checking against
  this.
  Tests in `src/lib/dedup-runner.test.ts`; a live scan and scheduled run
  of a vault copy, with real embeddings and an endpoint that answers 429
  from the second call on, in
  `src/lib/dedup-scan-model-error.real-llm.test.ts`.
- `src/lib/reasoning-capabilities.ts`, `src/lib/llm-providers.ts` – reasoning
  "off" turns thinking off on a custom route in Anthropic-messages mode
  (pearson-tfl/llm_wiki#134), the scheduled run's z.ai GLM route. Upstream
  offers such a route Auto only, so ingest's "off" became "auto" and the
  body carried no `thinking` field; GLM then thought by default, its
  thinking spent the reply's `max_tokens`, and a quarter of a duplicate
  scan's detector calls were cut off (#111). The route now offers Auto and
  Off, and Off sends `thinking: {type: "disabled"}`. Auto, and every other
  level, which still falls back to Auto, send no field, as before. Every
  custom Anthropic-messages endpoint gets the field on ingest's structured
  calls, ingest's default being Off; one that rejects it can be set back to
  Auto in Settings. The `anthropic` and `minimax` providers are unchanged.
  Upstream edits to custom-route reasoning need re-checking against this.
  Tests in `src/lib/reasoning-capabilities.test.ts` and
  `src/lib/llm-providers.test.ts`; a live call on the route, read from
  app-state or a route file, with Off and with Auto as the control, in
  `src/lib/glm-thinking-off.real-llm.test.ts`.
- `src/lib/scheduled-maintenance.ts`, `src/lib/dedup-storage.ts` – a
  scheduled run whose duplicate scan is not done keeps the groups an
  earlier run saved for the Maintenance screen (pearson-tfl/llm_wiki#117).
  Before, it replaced them with the same-slug groups it found, so a night
  with the embedding server down lost every group the model had found for
  a decision by hand. It now adds its groups to the saved ones, a saved
  group with the same pages giving way to the fresh copy; a scan that is
  done, with no failed batch (#118), still replaces the list. The run's
  save, an addition or since #120 a replacement, and the Maintenance
  screen's drop of a group it acted on run one at a time, so neither undoes
  the other's write.
  Upstream edits to how the scheduled run saves its groups need
  re-checking against this.
  Tests in `src/lib/scheduled-maintenance.test.ts` and
  `src/lib/dedup-storage.test.ts`; a live run of a vault
  copy with the embedding server unreachable in
  `src/lib/dedup-scan-not-done.real-llm.test.ts`.
- `src/lib/scheduled-maintenance.ts`, `src/lib/dedup-storage.ts` – the
  groups saved for the Maintenance screen stay current
  (pearson-tfl/llm_wiki#120). A scan that checked every page replaced the
  saved list with a plain write outside the one-at-a-time edits of #117,
  so a Maintenance-screen drop that had read the old list could write it
  back over the fresh one; the replacement now waits its turn like the
  other edits. A run that adds to the list, its scan not done or with a
  failed batch, drops each saved group naming a page no longer on disk,
  found as a merge finds pages; before, such a group stayed on the screen
  until a scan was done, and its merge was refused. A slug naming two
  pages (#114) is on disk and stays. The scheduled run's choice of the page
  to keep lists the wiki's pages through the same function.
  Upstream edits to how the scheduled run saves its groups need
  re-checking against this.
  Tests in `src/lib/dedup-storage.test.ts` and
  `src/lib/scheduled-maintenance.test.ts`; a live run of a vault copy with
  a saved group's page deleted and the embedding server unreachable in
  `src/lib/dedup-scan-not-done.real-llm.test.ts`.
- `src/lib/dedup_embedding.ts`, `src/lib/dedup-runner.ts` – the duplicate
  scan's embedding prefilter takes every page
  (pearson-tfl/llm_wiki#116). Upstream cut it to the first 5,000 entity
  and concept pages, with only a console warning, so a larger wiki's later
  pages were never checked and the scan could still call it clean. The
  `maxPages` option and the runner's cap are gone. The pairwise compare
  grows with the square of the page count: for 5,000 pages it took about
  42 seconds on the Dell before #122. Upstream edits that bound the
  prefilter again need re-checking against this.
  Test in `src/lib/__tests__/dedup_embedding.test.ts`; a live scan of a
  vault copy in `src/lib/dedup-prefilter-coverage.real-llm.test.ts`.
- `src/lib/dedup_embedding.ts`, `src/lib/dedup-runner.ts`,
  `src/components/settings/sections/maintenance-section.tsx` – the
  duplicate scan's pairwise compare keeps the app responsive and can be
  cancelled (pearson-tfl/llm_wiki#122). It ran in one go on the app's
  main thread, so the app froze for the whole compare, and nothing could
  stop it. It now hands the thread back every 25 ms and checks for a
  cancel each time. Each page's vector length is worked out once and each
  pair scored once, where every pair was scored from both sides; the pairs
  found are the same, in the same order. On a copy of John's vault (2,406
  pages) on the Dell the compare took 5.1 seconds, the app never waiting
  more than 34 ms, where before it froze the app for 12.8 seconds.
  The Maintenance screen's scan has a Cancel button: a cancelled scan
  shows no result and no error. The scheduled run's scan still cannot be
  cancelled. Upstream edits to the compare or the scan button need
  re-checking against this.
  Tests in `src/lib/__tests__/dedup_embedding.test.ts` and
  `src/lib/dedup-runner.test.ts`, with the compare before #122 kept in
  `src/test-helpers/dedup-pairs-before-122.ts`; a live scan of a vault
  copy in `src/lib/dedup-compare-responsive.real-llm.test.ts`.
- `src/lib/dedup.ts`, `src/lib/dedup-runner.ts`,
  `src/lib/scheduled-maintenance.ts` – a high-confidence group whose slug
  names both a concept and an entity page, which since #135 is only one
  whose judge call failed, is saved for the Maintenance screen, not queued
  for a scheduled merge (pearson-tfl/llm_wiki#114).
  The merge refuses such a slug (#109), so the queued merge failed every
  retry and the group never reached the screen. The scheduled run's choice
  of the page to keep now finds pages as a merge does, by page id or by a
  slug among the entity and concept pages only, through one shared
  function (`pagesNamed`); before, it matched a file of that name anywhere
  under `wiki/` and kept whichever it read last. A slug that names more
  than one page leaves its group unqueued; a name with no page still ranks
  last.
  Upstream edits to the merge's page lookup or the scheduled run's choice
  of the page to keep need re-checking against this.
  Tests in `src/lib/scheduled-maintenance.test.ts`; its live run in
  `src/lib/dedup-ambiguous-slug.real-llm.test.ts` was replaced by #135's.
- `src/lib/dedup.ts`, `src/lib/dedup-runner.ts`, `src/lib/dedup-queue.ts`,
  `src/lib/dedup-storage.ts`, `src/lib/scheduled-maintenance.ts`,
  `src/components/settings/sections/maintenance-section.tsx` – a
  Maintenance-screen merge whose slug names more than one page is refused
  on the card before any task is queued (pearson-tfl/llm_wiki#126).
  Before, the merge was queued, refused the slug at every retry and failed.
  The card now says which pages the slug names, in the merge's own words,
  from one shared check (`ambiguousSlugRefusal`), and the group stays
  saved. The scheduled run's page list now uses the merge's own path
  conversion (`toWikiRelative`, moved to `dedup.ts`). For a project path
  ending in a slash both give absolute paths, so such a project still
  cannot merge, as before. A run whose save of the kept groups fails
  still records the merges it queued.
  Upstream edits to the card's Merge button or the merge's page lookup
  need re-checking against this.
  Tests in `src/lib/dedup-queue.card-merge.test.ts`,
  `src/components/settings/sections/maintenance-section.test.tsx`,
  `src/lib/dedup-storage.test.ts` and
  `src/lib/scheduled-maintenance.test.ts`; a live card merge and page list
  on a vault copy in `src/lib/dedup-ambiguous-card.real-llm.test.ts`.
- `src/lib/dedup.ts`, `src/lib/dedup-runner.ts`, `src/lib/dedup-storage.ts`,
  `src/lib/scheduled-maintenance.ts` (a comment only) – a duplicate group
  whose pages include two that share a slug is
  settled by a model judgement at the end of the scan, never left pending
  for John (pearson-tfl/llm_wiki#135). That is a same-slug group (#109) or
  a detector group naming such a slug bare. The judge runs on the chat
  route (`getTaskLlmConfig("chat")`), which on John's install is the
  Claude Code CLI on `claude-opus-5-5`; the scan and the merge keep their
  own routes. It is given every page the group's names name, by its path
  under `wiki/`, with its title and content (each cut at 12,000
  characters), and answers which pages are one topic. Those come back as
  one high-confidence group naming its pages by path, which the scheduled
  run merges. Each other pair is recorded in the not-duplicates list by
  path, so no later scan raises it or asks again; a group all of whose
  pairs are recorded is dropped with no call. A judge call that fails, or a
  reply it cannot read, holding a group with no list of pages, naming a
  page it was not given or placing a page in two groups, is a failed batch,
  records nothing and leaves the group as it was.
  The not-duplicates list's writers now run one at a time, and the judge's
  writer refuses a list it cannot read rather than writing over it. A
  partial run's saved groups now drop a group whose slug names two pages,
  which the next scan that finds it settles. Upstream edits to the scan's
  result or the not-duplicates list need re-checking against this.
  Tests in `src/lib/dedup-runner.test.ts`, `src/lib/dedup-storage.test.ts`
  and `src/lib/scheduled-maintenance.test.ts`; a live Maintenance-screen
  scan and scheduled run of the vault's `agent-skills` and
  `openclaw-code-mode` pairs and a built distinct pair in
  `src/lib/dedup-ambiguous-slug.real-llm.test.ts`.
- `src/lib/dedup.ts`, `src/lib/dedup-runner.ts` – two follow-ups to #135
  (pearson-tfl/llm_wiki#139). A merge of pages named by page id that
  carry different slugs, as the judge can find one topic across a shared
  slug and another, now also sends bare `[[slug]]` links and `related`
  entries naming a merged-away page's slug to the kept page, and drops
  that slug's index entries, wherever no page left after the merge carries
  the slug; before, only links by page id were rewritten, and bare links
  to the merged-away slug pointed at nothing. A slug the kept page or
  another page still carries is left alone, so the same-slug merge (#109)
  is unchanged. The index rewrite's bare `slug.md` match no longer takes
  the line of a page whose slug only ends in that slug, as `swarm` would
  have taken `openai-swarm.md`. The judge also stops calling after two
  judge calls in a row fail, as the detector does (#124): each group left
  stays as it was and is reported as a failed batch with the reason "Not
  checked: the shared-slug judge stopped after 2 calls in a row failed",
  and the log names its pages; an answer, or a reply it cannot read,
  resets the count. Upstream edits to the merge's
  cross-reference rewrite or index rewrite need re-checking against this.
  Tests in `src/lib/dedup.test.ts`, `src/lib/dedup-runner.test.ts` and
  `src/lib/dedup-runner.twins.test.ts`; a live scheduled run on a
  vault-copy project, where the built `swarm` entity page and a built page
  of another slug on the same library, `openai-swarm`, are judged one
  topic and merged, with the app's structural lint before and after, and
  a live scan of three same-slug pairs whose judge calls all fail, in
  `src/lib/dedup-ambiguous-slug.real-llm.test.ts`.
- `src/lib/dedup.ts` – a merge now also sends path-style links to a
  merged-away page, `[[folder/slug]]` as the vault writes most of its
  links, to the kept page's own path, keeping any `|alias` or `#anchor`
  (pearson-tfl/llm_wiki#141). `related` entries naming the page by path go
  the same way, and the index line that names it by path is dropped, as
  its bare one is (#139). The kept page's own links and `related` entries
  naming a page it absorbed, by path or bare, are rewritten to name it.
  Before, only bare links were rewritten, and a
  merge on the vault left about 16 path-style links pointing at deleted
  pages. A bare `[[slug#anchor]]` link is now rewritten too. Upstream
  edits to the merge's cross-reference rewrite or index rewrite need
  re-checking against this.
  Tests in `src/lib/dedup.test.ts` and
  `src/lib/dedup-runner.twins.test.ts`; a live scheduled run on a
  vault-copy project, merging pages the vault links to by path, with the
  app's structural lint before and after, in
  `src/lib/dedup-ambiguous-slug.real-llm.test.ts`.
- `src/lib/dedup.ts` (a field and a comment), `src/lib/dedup-runner.ts`,
  `src/lib/scheduled-maintenance.ts` – the scheduled run asks a judge
  before it merges a high-confidence group with no click
  (pearson-tfl/llm_wiki#145). The judge is #135's, on the chat route, given
  the group's pages by path under `wiki/` with their title and content;
  a group naming a page no longer on disk is not judged, and the merge
  refuses it as before. When the judge puts every page in one group the
  merge goes ahead as before. Otherwise nothing is merged,
  the group is saved for the Maintenance screen at medium, and each pair
  it did not put together is recorded in the not-duplicates list under the
  group's own names, so no later scan raises it. A failed call or a reply
  it cannot read leaves the group as found and is a failed batch with the
  reason "High-group judge: …"; after two failed calls in a row each
  group left is reported as "Not checked: the high-group judge stopped
  after 2 calls in a row failed", with no call. A group #135's judge
  confirmed carries `judged` and is not judged again. The run's merge
  gate (switched off, ingest busy) is read again after the judge's call.
  The Maintenance screen's own Merge button is unchanged. Upstream edits
  to the scheduled run's merge loop or the duplicate group's fields need
  re-checking against this.
  Tests in `src/lib/dedup-runner.test.ts` and
  `src/lib/scheduled-maintenance.test.ts`; a live scheduled run on #111's
  groups 46, 43 and 44 and two pairs of twins, copied from #111's vault
  snapshot, and a live Maintenance-screen Merge of group 46, in
  `src/lib/dedup-high-group-judge.real-llm.test.ts`. #135's live
  scheduled run counts only the judge calls made during its scan.
- `src/lib/dedup-queue.ts` – duplicate groups of one scan that share pages
  all merge (pearson-tfl/llm_wiki#149). Before, the later group's merge
  refused the page the earlier merge had removed, at every retry, and
  failed, leaving its other pages unmerged. Once a merge is done, every
  task still on the queue that names a page it removed by its page id names
  the kept page instead, its own kept page included, and is saved so; a
  task left naming the kept page alone is done with no model call. When a
  task's merge starts, a name with no page on disk that a merge since the
  queue opened removed becomes the page it now lives in, which covers a
  task queued after that merge and a bare name that could name another
  page; a task left naming one page is done with no model call.
  A page missing for any other reason is left named, and the
  merge still refuses it (#109). A merge cancelled while it writes rewrites
  no other task, and the record of removed pages is forgotten when the
  project is switched or the app restarts.
  Upstream edits to the queue's handling of a finished merge, or to what
  it does before a merge starts, need re-checking against this.
  Tests in `src/lib/dedup-queue.test.ts`; a live scheduled run on the
  agent-skills pages of John's vault as they stood before 2026-10-08's
  merges, and a live queue run of the same two groups with the second
  queued only after the first merged, in
  `src/lib/dedup-overlap-groups.real-llm.test.ts`.
- `src/lib/claude-cli-transport.ts`, `src/lib/dedup.ts`,
  `src/lib/dedup-runner.ts`, `src/lib/hub-rebuild.ts`, `src/lib/ingest.ts`
  – a reply cut off at the model's output limit is caught on the Claude
  Code CLI route (pearson-tfl/llm_wiki#32). The CLI asks for its own
  output cap (128,000 tokens on `claude-opus-5-5`) and ignores the one the
  app asks for. At that
  limit it does not end the reply: it adds a user turn of its own ("Output
  token limit hit. Resume directly …") and resumes, up to three times. The
  transport matches that wording as Claude Code 2.1.289 writes it. With
  local CLI isolation on, the CLI has no tools and takes a second turn only
  to resume, so the transport also flags a user turn the CLI marks
  synthetic, or a `result` event counting more than one turn, whatever the
  wording (#37). Isolation is off by default; with it off the wording is
  the only signal, so re-check it when the CLI updates, since a reworded
  turn would go unflagged there. The transport flags a reply during which
  the CLI hit its limit and resumed as cut off, even when a resume
  finished it, since the join between the turns is
  unchecked, and passes on the CLI's stop reason (`stop_reason` on the
  `result` event, `end_turn` on a normal reply). A reply whose resumes
  ran out ends in a CLI error, as before. Which routes catch a cut-off
  reply: the HTTP providers, from the finish reason; the Claude Code CLI,
  as above; not the Codex CLI. Codex's output carries no finish reason,
  and it ignores an output cap set from the app's side; the Codex binary
  turns a reply the model cut short into a stream error, so such a reply
  would reach the app as an error, not as a reply. That is read from the
  binary; no live run has shown it. Every caller that reads the flag sees
  it on the Claude Code route too: the duplicate merge and the hub
  rebuild reject the reply, the duplicate scan counts it as a failed batch
  (#108), and ingest and deep research treat it as they
  do on HTTP; the merge, hub and ingest messages name no cap, since the CLI
  routes never receive one. A reply with no finish reason is still taken
  as complete, because the Codex route never sends one. Tests in
  `src/lib/__tests__/claude-cli-transport.test.ts`, replaying stdout
  recorded from the live CLI in `src/lib/__tests__/fixtures/claude-cli/`,
  and in `src/lib/scheduled-maintenance.test.ts`.
- `src-tauri/src/commands/claude_cli.rs`, `src/lib/claude-cli-transport.ts`
  – on the Claude Code CLI route, a call with chat history gets one reply
  that reads the history (pearson-tfl/llm_wiki#46). Claude Code 2.1.289
  answers every piped user message as a query of its own and ignores piped
  assistant turns, so the chat panel, editor selection follow-ups and the
  interactive ingest write-out got every earlier question answered again,
  joined in front of the reply. The app now sends the CLI one user turn:
  the system text, then the earlier turns as a transcript tagged `<user>`
  and `<assistant>`, then the latest message; an image in an earlier turn
  keeps its place. Upstream pipes each turn separately. The stream parser
  also starts afresh on each new query, result or message, so a reply that
  begins with the previous reply's text is no longer clipped. Tests in
  `claude_cli.rs` and `src/lib/__tests__/claude-cli-transport.test.ts`; the
  fixture `piped-history.jsonl` is the live CLI's reply to
  `piped-history.stdin.jsonl`, which a Rust test pins as the app's own
  stdin for that chat. A turn tag inside an earlier turn has its `<`
  written as `&lt;`, so message text cannot pass as another turn; two text
  blocks in one message are joined with a newline; a conversation ending
  on an assistant turn is refused with an error (#50). The escape also
  catches a spaced or attributed tag such as `</user >` or
  `<assistant id=1>`, and covers the system text, which can carry wiki or
  source text; an empty text block adds no newline (#54). Like the #32
  wording, re-check this when the CLI updates: run
  `scripts/estate/live-cli.sh` on `piped-history.stdin.jsonl`,
  `piped-history-forged-tags.stdin.jsonl` and
  `piped-history-spaced-tags.stdin.jsonl`, and confirm each gives one
  `success` result. A version whose prompt-injection guard refuses a
  transcript with `<assistant>` sections would turn every chat with history
  into an error.
- `src-tauri/src/commands/claude_cli.rs`, `scripts/estate/live-cli.sh`,
  `scripts/estate/live-cli.test.sh` – with local CLI isolation on, the
  Claude Code provider tells the model it has no tools, and runs `claude`
  in an empty folder of its own, not the wiki's (pearson-tfl/llm_wiki#148).
  The model had no tools and was not told so: asked a broad chat question,
  it wrote a tool call as text and promised results that never came. It
  also ran in the wiki's folder, so a wiki inside a repository loaded that
  repository's `CLAUDE.md` files as project memory, which urged it to run
  shell commands. Now `--append-system-prompt` carries a notice that it has
  no tools, must answer from the message alone and has only this turn; the
  working folder is `llm-wiki-claude-cli` under the OS temp folder, the
  same each call. The other isolation flags are unchanged. With isolation
  off, nothing changes: no notice, and the wiki is the working folder.
  Upstream runs `claude` in the wiki's folder with no notice. `live-cli.sh`
  passes the new flag. Tests in `claude_cli.rs`; a live test there, ignored
  unless asked for, runs the real CLI as the app does for a wiki inside a
  repository whose `CLAUDE.md` names a canary word, with a chat history
  holding an earlier reply that printed a tool call:
  `cargo test --lib live_isolated_chat -- --ignored --nocapture`.
- `src/lib/embedding.ts` – `searchByEmbedding` takes an option to throw when
  the vector store search fails, which ingest's candidate search uses when
  it falls back from the hybrid search, so the failure reaches its log (#22,
  #70), and the hub rebuild's search uses so the
  failure is that hub's reason (#27). Without the option it returns no hits,
  as upstream does.
- `src-tauri/src/commands/search.rs`, `src/lib/search.ts`,
  `src-tauri/src/agent/tools.rs`, `src-tauri/src/api_server.rs` – the
  hybrid search (`search_project`) takes `includeGraph`, which leaves out
  the graph-neighbour slots when false, and its response carries
  `vectorError` when the query embedding or the vector store search failed
  and only keyword hits came back (#70). Upstream only printed that to the
  console. Chat, the UI, the API and MCP keep the graph slots; the API and
  the agent's search tool do not pass `vectorError` on. `searchWikiMatches`
  in `search.ts` is ingest's caller. Tests in `search.rs` and
  `src/lib/ingest-candidates.test.ts`.
- `src-tauri/src/agent/tools.rs`, `src-tauri/src/commands/search.rs` – the
  agent's raw source search, `source.search`, which a Deep chat turn runs,
  scores every file in `raw/sources/` with the wiki keyword search's own
  scorer and returns the highest scores, ties in path order (#152).
  Upstream kept the first files in folder order holding any word of the
  question of two or more letters, "what" and "the" included, so every
  question got the same files. Its words now leave out the keyword search's
  stop words and punctuation; a question with no other words is searched
  whole. The words naming the raw sources are still left out, but a Chinese
  one, such as `原始资料`, now leaves its pieces in, two-character and
  single-character, as the keyword search splits it. Tests in `tools.rs`.
- `src-tauri/src/agent/runtime.rs`, `src-tauri/src/agent/router.rs` – a Deep
  chat turn searches the wiki's own pages, `wiki.search`, as well as the raw
  sources, when skills are loaded too and no tool planner runs, as with the
  Claude Code or Codex CLI provider (#154). Upstream searched the wiki on such a
  turn only when no skill was loaded, and the chat panel sends every enabled
  skill, so a Deep turn read raw sources alone. Each search keeps the Deep
  result count; the retrieval answer a CLI model gets still lists the first 10
  references, wiki pages first. Faithful-source mode still searches raw sources
  only. `router.rs` changes only its comment on how wiki search is chosen. Tests
  in `runtime.rs`.
- `src/lib/hub-rebuild.ts`, `src/lib/scheduled-maintenance.ts`,
  `src/lib/page-merge.ts` – the scheduled maintenance job rebuilds hub pages
  from a one-off request file (pearson-tfl/llm_wiki#19, fix 3 of #16). After
  the duplicate scan, a due run reads `.llm-wiki/hub-rebuild-request.json`,
  `{"pages": ["wiki/concepts/<hub>.md", ...]}`, written by an agent. For each
  hub it searches by meaning on the hub's title and text (200 pages deep),
  takes the source summaries (`wiki/sources/`) found, within the page budget
  left after the hub, and has one model call rewrite the hub as a synthesis
  linking the summaries it draws on. The hub keeps its own front matter; its
  sources list gains the sources of each summary the rewrite links, and
  `updated` is stamped. The old page goes to
  `.llm-wiki/page-history/hub-rebuild-<time>/` before the write. A rewrite
  with no front matter, or whose body is under 0.7 of the old body (the
  same-path merge's ratio, now exported from `page-merge.ts` with its
  front-matter setter), or that the model client reports cut off at its
  output limit (#32), is rejected and the old page kept. Embeddings off, a
  failed search (the embedding fetch, or the vector store, named as
  `search failed: vector store: …`), no summaries found, a missing page, a
  page with no front matter or a path not under `wiki/` fail that hub with
  the reason, and the next hub runs. The request is then moved to
  `.llm-wiki/hub-rebuild-archive/<time>.json` with each hub's result. The
  run's line in `maintenance-runs.jsonl` lists the hubs rebuilt and rejected.
  Ingest activity (`isIngestActive`, as the merge queue reads it, so a paused
  queue's pending tasks do not hold the run back) and the switch are read at
  the run's start and re-read before each hub and before each write. The
  final read, backup and write of each hub hold the project write lock every
  ingest write and merge takes (#27), and the re-read before the write is made
  once the lock is held; a hub whose page changed on disk during its model
  call fails and is kept as it is. If ingest or the switch changed, the run
  stops with the request in place, stays due, and redoes on the next run any
  hub it had already rebuilt. An unreadable request is left in place and the
  run records why. Tests in `src/lib/scheduled-maintenance.test.ts`.
- `src/lib/embedding-freshness.ts`, `src/lib/embedding.ts`,
  `src/lib/ingest-cache.ts`, `src/lib/scheduled-maintenance.ts`,
  `src/lib/dedup-runner.ts`, `src/lib/hub-rebuild.ts`,
  `src-tauri/src/commands/vectorstore.rs`, `src-tauri/src/lib.rs` – the
  vector index is kept fresh (pearson-tfl/llm_wiki#67, from #15). Each
  scheduled maintenance run first backfills the vector store, before the
  duplicate scan. It lists the wiki's content pages (structural pages
  left out, as the Settings re-index does) and the store's page ids (new
  Rust command `vector_list_page_ids`). It then embeds up to 500 pages:
  first those with no vectors under their folder-qualified id (none at
  all, or only under the old bare slug, whose rows the embed then removes
  when one page owns the name), then those whose file changed since they
  were embedded. "Changed since embedded" is a content hash: every
  successful embed (`embedPage`, so ingest, deep research, merges, hubs and
  the backfill, and the Settings re-index) records the SHA-256 of the
  page's text in `.llm-wiki/embedded-pages.json` (written once per batch
  since #73, below), and a page whose hash is
  missing or differs is re-embedded. Pages embedded through the API/MCP
  route, which keeps its own revision record, are re-embedded once by the
  next backfill. A page with nothing to embed counts as covered. The run's
  line in `maintenance-runs.jsonl` carries `vectorCoverage`: pages,
  covered, embedded this run and failed (#73 adds `orphansRemoved` and
  `stoppedEarly`, below). A duplicate merge removes the merged-away pages'
  vectors before deleting their files; the canonical page and every page
  whose links it rewrote are then re-embedded (since #73, by the merge
  queue once the project lock is released, below); a hub rebuild
  re-embeds each rebuilt hub. A failed embed is logged, gets a line in
  `.llm-wiki/embedding-failures.jsonl` (time, trigger, page, reason) and
  never fails the merge, rebuild or run; the page keeps its old hash, so
  the next backfill tries it again. Tests in
  `src/lib/embedding-freshness.test.ts`,
  `src/lib/dedup-runner.reembed.test.ts`,
  `src/lib/scheduled-maintenance.test.ts` and the Rust
  `v2_list_page_ids_returns_each_page_once`; the in-memory store they
  share is `src/test-helpers/fake-vector-store.ts`.
- `src/lib/embedding-freshness.ts`, `src/lib/embedding.ts`,
  `src/lib/dedup-runner.ts`, `src/lib/dedup-queue.ts`, `src/lib/ingest.ts`
  – vector freshness follow-ups (pearson-tfl/llm_wiki#73, from the #67
  gate). A merge's re-embed of the canonical and rewritten pages runs in
  the merge queue after the project write lock is released, so an
  embedding endpoint that hangs no longer holds an ingest's write; the
  merged-away pages' vectors are still removed inside the lock. The
  backfill, after 5 failed embeds in a row, checks the endpoint with one
  request: if that fails too it stops, the run's `vectorCoverage` says why
  (`stoppedEarly`) and the rest wait for the next tick; if it answers, the
  pages themselves failed and the run carries on. Before embedding, the
  backfill removes the vectors of every stored page id that names no
  content page and whose file is gone
  (`orphansRemoved`), then, in one write, those ids' entries in
  `.llm-wiki/embedded-pages.json` (since #80, `removeEmbeddedHashes`),
  and in the same write, since #82, the entry of every recorded id with no
  vectors that names no content page and whose file is gone, such as one
  left by a delete before #80 or by a merge (whose
  `removeWikiPageEmbeddings` removes vectors only); an entry whose page's
  vectors are written again after its file check is kept (#82). A
  bare-slug id whose name a page still owns is kept, an id the Mac's
  case-insensitive lookup still finds keeps its vectors and its entry,
  and an empty listing removes nothing.
  `.llm-wiki/embedding-failures.jsonl` keeps its newest 1,000 lines.
  `.llm-wiki/embedded-pages.json` is written once per backfill run (twice
  when it removed entries of gone pages), merge re-embed, hub re-embed
  and ingest, not once per page (`embedPage`'s
  `hashes` option and the exported `recordEmbeddedHashes`). Each page's
  vector writes are numbered in the order they land, and a batch records
  a page's hash only if its own write is still the page's latest, so a
  merge re-embed and an ingest on the same page cannot leave old vectors
  under a current hash; the next backfill re-embeds such a page. The merge
  task is reported done and leaves the queue before its re-embed starts,
  so a cancel meanwhile finds nothing to cancel, and the next merge waits
  for the re-embed; since #80 an error in that re-embed is only logged,
  so it cannot bump the finished merge's retry count or report it failed
  after done, and since #82 the same holds for the re-embed after a
  cancel or project switch, whose error is no longer logged as the
  cancel. Tests in
  `src/lib/embedding-freshness.test.ts`,
  `src/lib/dedup-queue.reembed-error.test.ts`,
  `src/lib/dedup-runner.reembed.test.ts`,
  `src/lib/merge-ingest-safety.test.ts`, `src/lib/dedup-queue.test.ts`
  and `src/lib/ingest-embed-record.test.ts`; an opt-in run on a real
  embedding endpoint (a relay that holds the merged page's request, a
  stopped port, and the endpoint itself) in
  `src/lib/embedding-freshness.real-llm.test.ts`.
- `src-tauri/src/commands/file_sync.rs` – the file-change queue is worked
  through in chunks of 25. Upstream rewrote the whole queue file and the whole
  file snapshot for each changed file, so a large outside change cost changed
  files times snapshot size. A chunk is marked Processing together and written
  back together, snapshot first. If that write fails, its tasks return to
  Pending then, or at the start of the next run that can write. Only one run
  works on a project folder at a time, so two runs cannot split a rename
  between them. A file put back, or saved by the app, while its task is
  Processing is hashed again. A change is reported as the file was last read,
  and a missing file is looked for once more first, because the frontend
  removes the wiki pages of a source reported deleted. A file that cannot be
  read is reported as it was queued but never as deleted, so a folder that
  cannot be reached for a moment keeps its wiki pages; a rename out of such a
  folder can still arrive as a deletion and a new file. On Windows the queue
  and snapshot files are replaced in one step, no longer removed first. Tests
  in the same file.
- `src/lib/ingest-queue.ts`, `src/lib/ingest-queue.integration.test.ts` –
  the test-only `clearQueueState()` cannot stop an ingest queue save that
  is already writing, so it hands back a promise that settles once that
  save has landed. The real-file tests await it before they write or read
  the queue file, so a late save no longer empties the file under a
  restore (pearson-tfl/llm_wiki#58). Production switches projects through
  `pauseQueue()`, which already waits for every save. Tests in
  `src/lib/ingest-queue.test.ts`.
- `scripts/estate/build.sh`, `scripts/estate/build.test.sh` – the build
  script and its tests (pearson-tfl/llm_wiki#84); see Build below. Upstream
  has no `scripts/estate/`, so they conflict only if it adds one.
- `scripts/estate/live-cli.sh`, `scripts/estate/live-cli.test.sh` – one
  live run of the installed `claude` as the app's Claude Code provider runs
  it (pearson-tfl/llm_wiki#92), for recording a fixture under
  `src/lib/__tests__/fixtures/claude-cli/` or live-proving a change to the
  CLI transport: `scripts/estate/live-cli.sh <stdin.jsonl> <output>`. It
  passes the flags `build_claude_cli_args("claude-opus-5-5", true)` builds,
  runs from a scratch folder it makes and removes, makes the output's
  folder, and prints the CLI version. It carries the lane fence on
  `--settings` as the lane launchers register it, so the session it starts
  is fenced like the lane that starts it, and the same command typed in a
  lane is not refused; with `--tools ""` the fence never fires. Re-check
  the flags here when `build_claude_cli_args` changes. Not part of the app.
- `scripts/estate/check.sh`, `scripts/estate/check.test.sh` – the check
  script and its tests (pearson-tfl/llm_wiki#88), building Rust in the
  shared target folder (#99), naming its checkout to cargo (#104) and
  locking the folder for `cargo test` (#106); see Build below.
- `src-tauri/build.rs` – one line and its comment ahead of upstream's: cargo
  reruns the build script, and so rebuilds the app crate, whenever
  `LLM_WIKI_CHECKOUT` differs from its last build's
  (pearson-tfl/llm_wiki#104); see Build, Check, below. If upstream changes
  the file, keep the line; `check.test.sh` fails without it.
- `src/lib/llm-client.real-llm.test.ts`, `src/lib/embedding.real-llm.test.ts`
  – `npm run test:llm` passes, so the check runs it
  (pearson-tfl/llm_wiki#89). The three fake-Ollama tests expect
  `Origin: http://localhost`, which the app has sent since upstream v0.4.3;
  they still expected the server's own address. The three fake-server
  embedding halving tests are skipped, naming #89: upstream moved the
  halve-and-retry loop into Rust (`fetch_embedding_with_retry` in
  `src-tauri/src/commands/search.rs`), out of reach of a Node test. At an
  upstream merge that touches either file, keep these two changes unless
  upstream made the same fix.
- `eslint.config.js`, `eslint-suppressions.json`, `package.json`,
  `package-lock.json` – the lint (pearson-tfl/llm_wiki#90): `npm run lint`
  runs typescript-eslint's `no-floating-promises` and `no-misused-promises`
  over `src/`; see Build, Check, below. `package.json` gains the `lint`
  script and three dev dependencies, `eslint`, `typescript-eslint` and
  `eslint-plugin-react-hooks`, so an upstream release that changes its
  dependencies conflicts in both npm files: keep both sides and re-run
  `npm install`. Upstream has no ESLint configuration.
- `scripts/estate/change_list.py`, `scripts/estate/test_change_list.py` –
  the script that checks this list, and its tests (pearson-tfl/llm_wiki#91);
  `check.sh` runs it first. See Build below.
- `.github/workflows/estate-check.yml` – runs `check.sh` on each push to
  `estate` (pearson-tfl/llm_wiki#88), on a checkout with full history, which
  `change_list.py` needs (#91), building Rust in the checkout's own
  `src-tauri/target`, which its Rust cache saves (#99). A file of its own,
  not an edit to upstream's `ci.yml`, which runs only for `main`; it
  conflicts only if upstream adds a workflow of the same name.
- `scripts/estate/ext-rename/` – a one-off rename of the Agent Harness
  Wiki's 68 `learn-agent-arch-ext-*` sources to their titles
  (pearson-tfl/llm_wiki#3): the fixed old-to-new list, the script, its
  tests (`python3 -m unittest discover -s scripts/estate/ext-rename`), and
  `prove-on-copy.sh`, which runs the app's own startup comparison and
  change processing on a renamed copy of a vault. Not part of the app;
  upstream has no `scripts/estate/`.
- `src/test-helpers/fs-temp.ts` – adds `appFs`, the node file layer listed
  as the app lists it: dot-prefixed entries such as `.llm-wiki` hidden unless
  asked for, as `entry_is_visible` in `fs.rs` does. A live test on a copy of a
  real vault needs it, or page history under `.llm-wiki` is taken for wiki
  pages (pearson-tfl/llm_wiki#111). The gated previews of the first
  scheduled run, `src/lib/scheduled-dedup-preview.real-llm.test.ts` and
  `src/lib/scheduled-merge-preview.real-llm.test.ts`, use it, with
  `src/test-helpers/scheduled-preview.ts`.
- `ESTATE.md` – this file.
- `GLOSSARY.md`, `CODING_STANDARDS.md`, `docs/adr/`, `docs/agents/` – the
  project files the `llm-wiki-pm` seat works from (AHR #2941): the domain
  glossary, a pointer to the estate's coding standards, the decision
  record and the tracker docs. Upstream has none of them today, so they
  conflict only if it adds a file of the same name. Upstream's
  `.gitignore` ignores `docs/`, so a new file there is added with
  `git add -f`; once tracked, it stays tracked.

`CLAUDE.md` is not on the list because it is not committed: it is a link to
the estate's project file, `config/projects/llm-wiki.md` in
Agent-Harness-Reconfig, kept out of git by `.git/info/exclude`.

## Build

Build only through the script, never by typing its steps:

```sh
/Users/johnp/Code/llm_wiki/scripts/estate/build.sh
```

It builds the checkout it lives in. It puts Rust (`~/.cargo/bin`) and protoc
(`/opt/homebrew/bin`) on PATH itself, since neither is on the agent PATH;
stops before building, naming the tool, if node, cargo or protoc is missing;
runs `npm ci` and `npx tauri build --bundles app`; and ends by printing the
commit it built (the value Settings > About will show) and the bundle path,
`src-tauri/target/release/bundle/macos/LLM Wiki.app`. Tests:
`scripts/estate/build.test.sh`.

Needs Node 20 or later (built here with 22), Rust and protoc, which
upstream's README lists (`brew install protobuf`). First build about 10
minutes, later builds faster. `--bundles app` skips the `.dmg`: making it
scripts Finder, which can raise a macOS permission dialog.

### Check

Every lane runs the check before its offer, at the head it offers:

```sh
scripts/estate/check.sh
```

It checks the checkout it lives in, with the same PATH set-up and missing tool
stop as `build.sh`. It first runs `scripts/estate/change_list.py`, which fails
on a line over 80 characters in "John's changes on `estate`" above, and on any
file outside `docs/` that the checkout changes from its merge base with
`origin/main` and the list does not name; a name in a `{a,b}` brace form, or a
folder name ending in `/`, names a file. It does not see untracked files:
`git add` a new file first. Then it runs `npm ci` and
`npm --prefix mcp-server ci`, then `npm run typecheck`, `npm run lint`,
`npm run test:mocks`, `npm run test:llm`, `npm run mcp:build` and `cargo test`
in `src-tauri`; it stops at the first failure with a non-zero exit, and on
success prints the commit it checked. On this Mac a run in a fresh worktree
takes about 1.5 minutes, half a minute of it `cargo test` compiling the app's
own crate; with the shared target folder below empty, about 4 minutes. Tests:
`scripts/estate/check.test.sh`, and for `change_list.py`,
`python3 scripts/estate/test_change_list.py`.

`cargo test` builds in one folder shared by every lane and trial on this Mac,
`/Users/johnp/Code/llm_wiki-worktrees/.cargo-target`, not in the tree's own
`src-tauri/target`: each tree's own target grew to about 12 GB, and on 7 Oct
2026 they filled the Mac's disk (#99). A `CARGO_TARGET_DIR` the caller sets
wins. Trees share the folder's compiled dependencies; a check in another tree
recompiles only the app's own crate. Deleting the folder frees the space; the
next check rebuilds it.

Every tree's app crate has the same file names in the shared folder, and
cargo judges a build fresh by file times, so a tree whose files are all older
than another tree's last build could have its check test that tree's code
(#104). Two side effects prevent that today: `npm run mcp:build` rewrites
files the app's build script watches, and Tauri's build script records its
config files by absolute path, which differs per tree. Neither is a
guarantee, so `check.sh` sets `LLM_WIKI_CHECKOUT` to the checkout's own
root, and `src-tauri/build.rs` makes cargo rebuild the app crate whenever
that value differs from the last build's. Cargo compares the value itself,
not file times. It costs nothing extra: the side effects already rebuild the
app crate. A plain `cargo` run, with the variable unset, rebuilds the app
crate once after a check, and the next check rebuilds it once again.

Cargo locks the folder only while it compiles, not while the tests run, and
every tree's test programs have the same names there. So a second check
could rebuild them between the first check's library tests and its app
tests, and the first check would then report the other tree's results. A
live run on 7 Oct 2026 did just that (#106). So `check.sh` runs `cargo test`
under a lock of its own, `.estate-check.lock` in the target folder, held
until the tests end: a second check on the same folder waits for it, with
no message, for as long as the first check's `cargo test` takes, so a hung
`cargo test` holds every later check until it is stopped. A plain `cargo`
run takes no part in this lock.

The lint runs only the two promise rules, type-aware, over `src/`. The 141
violations already in `src/` when it was added (#90), most in upstream's
code, are listed per file and rule in `eslint-suppressions.json`, so they
pass and a new one fails: one more violation of a rule in a file than the
list counts fails the lint and prints every violation of that rule in that
file. A lane fixes its own new violation rather than listing it. When a
listed one is fixed, the lint fails until the list is trimmed with
`npx eslint src --prune-suppressions`. After an upstream release is merged,
its new violations are listed with `npx eslint src --suppress-all`.

The Estate check workflow (`.github/workflows/estate-check.yml`) runs the
same script on GitHub on each push to `estate`, so a broken trunk shows on
the repository's Actions page within minutes of the seat's push.

## Install

John's yes first; record it on the ticket.

1. Ask John to quit LLM Wiki, so it saves its state. Fallback only: `kill`
   its pid. Not `osascript`, which raises an Automation permission dialog.
2. Archive the old app and its data to
   `~/Room-101/<date>-llm-wiki-<old version>/`: the `.app`, plus
   `~/Library/{Application Support,Caches,WebKit}/com.llmwiki.app` under
   `data/`. Add the folder to Room 101's `.gitignore` and an `INDEX.md`
   entry; commit. Leave the data folders in place – the new build reuses them.
3. `ditto` the new `.app` to `/Applications/LLM Wiki.app`.
4. John opens it from the Dock or Finder. Not `open` from an agent's shell:
   the app inherits that session's environment, including its
   `CLAUDE_CONFIG_DIR`, and Claude Code chats then run on the agent's
   profile. Check Settings > About shows the new stamp and John's wikis load.
   John's settings live in `app-state.json` in the Application Support
   folder; compare its keys with the archived copy. Then John sends one chat
   message on the Claude Code provider and it answers.

## Taking an upstream release

The app's own update banner checks nashsu's releases. Treat it as the signal
to run this routine. Do not download the upstream `.dmg`: it replaces the
estate build with nashsu's.

```sh
cd /Users/johnp/Code/llm_wiki
git fetch upstream --tags
git switch main && git merge --ff-only vX.Y.Z && git push origin main
git switch estate && git merge vX.Y.Z     # conflicts only in the files above;
                                          # in vite.config.ts keep the estate stamp
scripts/estate/check.sh                   # the check, as in Build above;
                                          # it also checks the list above
git push origin estate
```

Then Build and Install as above. Record the release, the new commit and the
test result on the ticket.
