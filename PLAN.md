# Barbican working plan

The long plan is `ROADMAP.md`. The UI milestones are U0-U12 in `docs/UI-TOOLKIT-EVAL.md`, and
`docs/FEATURE-CUT.md` lists what is cut. This file is the short record for the current push: what is
in flight, what has been decided, and what is still open. Keep it current. A chat history is not the
record.

## How work is run

- Rules: never `cargo check`; one cargo command at a time; never launch the GUI or touch a real
  profile or the Credential Manager; no live servers; no secrets. Keep CRLF. Commit with the
  noreply identity and a `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>` trailer. Run
  `sh tools/privacy-check.sh HEAD main`; it must say clean.
- After a merge: run the full tests, the privacy check (`sh tools/privacy-check.sh HEAD origin/main`),
  then push main. No tags and no releases without the owner.
- UI screens are reviewed against `docs/mockups/`. The owner approved the mockups and wants the UI to
  match them.

## State (2026-11-26)

main is at 20d1222 (pushed), plus the local PLAN.md commits. R1-R3, the second cut and AI M1-M4 are merged.

| Branch | Commit | What | State |
|---|---|---|---|
| v09-u0-list | b0c6d8c | U0 mail list | merged and pushed (2273570) |
| v09-u0-reader | 4a2a792 | U0 reader | approved in round 3, merged locally (1b4ae3a) |
| v09-u0-views | 73c7afc | U0 calendar, files, contacts | approved in round 5, merged locally (402cf37) |
| v08-ai-m5 | 071886c | AI M5: prompts, context, markdown | approved in round 5, merged locally (ef9eaf5) |

The merged main has not had a full test run: the low-memory guard stopped it twice. It must pass
`cargo test -j 2` and the privacy check before the push. Each branch passed its own tests.

### Decisions made in review
- M5 departs from a strict 1:1 clone, for safety:
  - closing tags in inserted mail text are neutralised;
  - header values are collapsed to one line;
  - only the quote is cut, never the user's own text.
  The spec's 2.0 and 2.13 notes record this.
- The AI login id is a random 128-bit id in `ai-logins.json` beside the settings, keyed by
  `assistant::logins::login_key(base, user)`. It is never stored in the account store: that is one
  Credential Manager blob, capped at about 2.5 KB and written under RefreshLock. M6 must pass
  `login_key(&c.base, &c.username)`. M13 must call `restore_tags` on answers and escape the text.

### Left low (not blocking)
- Reader:
  - when the same message is reopened while its "Load full body" is running, the folder count can lag;
  - the old body is not dimmed on the slow-page path;
  - "Download all" can take the new message's attachments during a cache-hit window. This is
    pre-existing.
- Views: a failed full load that a delta asked for ignores pushes for up to 90 s (`LOAD_STALE`). This
  is pre-existing.
- M5:
  - `ai-logins.json` is never pruned;
  - two instances making an id at the same instant may differ until a restart.

## Next

1. Test and push main (U0 plus M5).
2. AI M6 onwards, and U1-U3.
3. U1-U3 (wrappers, the gen-viewmodel stand-in behind `ui-mdshared`, bindings in Rust).
4. U4, the first visible UI (read-only). It needs toolkit BT1/BT2/BT3 from the shared-toolkit session.
   On 2026-11-26 the toolkit session reported that P8b (the handover, PR #29) is merged at ff4b484, that
   the toolkit main tip is 09b01c1 (the version to pin), and that BT1 comes next, starting with K5
   (the layout helper). K5 is merged (toolkit PR #34, main at ac4e4e5). K11, K7 and K14 are still to come for BT1.
   2026-11-26: on the owner's word, the toolkit session was asked to fast-track T1 (K11, K7, K14) and T2 (K4) for U4, ahead of T3/T4, and to message barbican with the commit to pin as each lands.
   Toolkit reply (2026-11-26): T1 is complete on toolkit main; pin 7fd559f. K11 scrollarea has no momentum, thumb drag or accessibility (caller's job); K14 picture decodes PNG/JPEG only (GIF/WebP/ICO/SVG via our own `Decoder`). K4 (T2) is on feat/k4-controls (ddeb034), needs re-review, PR, CI and the owner's look at the specimen sheet; toolkit will message the commit. Open for us: diff the toolkit CATALOGUE.md rows (layout, scrollarea, richtext, picture) against docs/UI-TOOLKIT-EVAL.md and send mismatches to the toolkit session (fold into the U2 brief).
   2026-11-26: main (34a0e0e) passed the full `cargo test` (1218 passed) and the privacy check; not yet pushed. U1 (uncommitted fixes on 37c4b12, 1221 passed) and M6 (uncommitted, 1268 passed) are verified by tests, unreviewed.
   Toolkit reply (2026-11-29): K4 (T2/BT2) merged (#93, 11088fa); pin toolkit main fb8e29e for U2-U4 (K4, K3 WebView2 child windows, tray fix). K10 (Windows IME) lands next. API notes to compare with this repo's docs: toolkit docs/CATALOGUE.md (also FEATURES.md, ROADMAP.md). For a read-only mail window: `rows` (fixed-height virtual list), `table`, `tree`, `splitter`/`pane`, `layout`, `glyph` icons, K14 pictures, `richtext`. Missing: no HTML renderer (HTML bodies go in a K3 WebView2 child), no variable-height rows, no shell icons/thumbnails, no file clipboard; K8 drag and drop, K2 popups and K12 accessibility not started. BT2's done-when needs the owner to look at the K4 specimen sheet (generated by the toolkit's controls_specimen example).
   Toolkit reply 2 (2026-11-29): T3 (BT3/K1) is on main (#42, df8d4e1), so U4 can start on fb8e29e: named timers (Cx::timer_at/cancel_timer, App::timer_fired), hide/show window, opt-in App::damage_regions (max 16, else one union rect). Skeletons in the toolkit's crates/mdshared-ui/examples (run with --features host): host.rs (start here), host_regions.rs (list + caret damage), child_windows.rs (WebView2 reader child), bare_window.rs. Tray: the app's job. Only Windows run; Linux/macOS compiled only.
   Toolkit reply 3 (2026-11-29): a search field in the title row works. Put a K4 `FramedField` in the title row and record its hit before `Target::Title` (see host.rs). Keep `chrome::DRAG_MIN` (56 px) of empty title row for dragging; snap layouts come from `cx.set_maximize_button`. Focus: `focus` has a Tab order, keyboard-only rings, and dialog/menu scopes. F6 pane groups (`next_group`, `focused_group`) are being added on toolkit feat/focus-groups; until they land, catch F6 and call `focus.focus(first id of the next pane)`.
5. Small R3 fixes, not done yet:
   - the 1.5 s watchdog can be shorter than a slow page;
   - the wrong message's capture can show briefly in redraw_stale;
   - an undimmed old body can show when a parked reader comes back during a fetch.
6. Dependabot alert 1, glib < 0.20 (moderate). glib is pulled in only on Linux, through the GTK side of wry, so it does not affect the Windows build. It clears when wry/tao move to glib 0.20.

## Waiting on the owner

- Whether to start a read-only U4 preview now, using temporary stand-ins behind `ui-mdshared`.
- The form of K9. It must be decided before U6.
- Older open points:
  - guest Free/Busy pills;
  - allow-modals;
  - plugin-data cleanup;
  - the "Sonnet 4.20250514" display quirk;
  - the push-device replacement in the mockups;
  - deleting the `v05-print` branch.

## Not verified

- Nothing in the U0 branches has been run in the GUI. Only the tests have run.

## U1 — view types and host window calls

- `src/ui_types.rs` re-exports the current Slint types. The three winit event filters still
  register separately; the wrapper only forwards registration. Combining the filters would
  change behaviour and is not part of U1.
- Reader shortcut replay and automation dispatch use the same input wrappers. Automation uses
  Slint's named key values and passes the renderer's pixel buffer to the PNG writer without copying it.
- The generated window and row models stay with Slint until U2. No `.slint` changes.
- Windows: `cargo test` with `CARGO_TARGET_DIR=..\target-u1` passed after the rustc wrapper fix:
  1221 unit tests passed, 2 ignored; the version-resource integration test passed. No failures.
- GUI parity and Linux were not checked; review remains open. The git-based
  privacy check was not run under the brief's git restriction.

## AI assistant M6 — tool framework, loop and mail

- The new core in `src/assistant/` has the 13 §5.4–5.5 tools, the lookup/action policy (including
  per-call risk), approval callbacks, deadlines and result caps, and the 30-turn agent loop. The
  agent gets definitions, frozen settings and one Stop signal from the same tool context.
- Messages resolve by `(login, account, id)`. The login comes from `login_key(base, username)` in
  `ai-logins.json`; it is not kept in the account store. The model does not get the login's server
  URL as an account field. The step sink gets search headers separately from provider history.
- Move/copy are same-account; copy adds a mailbox membership as specified in §8.4. Transfer cards
  show and pin the exact resolved destination before approval. Delete always requires explicit
  approval and checks all targets before offering it and again before acting. Mixed-account writes
  are not transactional; report an error if JMAP does not confirm every requested item.
- Parity interpretations: §5.5 lists junk flags, but the Barbican mapping in §8.4 also calls for the
  Junk/Inbox move, which is implemented. With both `raw` and `headers`, raw wins and returns the
  stored RFC 822 source (already includes headers); there is no client-side decryption. Blob output
  uses bounded memory; attachment markup stays closed at the result limit.
- Stop/timeout returns without waiting for a blocking JMAP dispatch. The tool stops issuing further
  requests at its checkpoints, but the shared blocking client cannot cancel a dispatch already
  entered (including its auth/queue wait). Check the server before retrying an unconfirmed write.
  The eventual host must dismiss pending approvals on Stop and invalidate the tool context on
  logout/account changes; it must not log approval, step, provider or message contents.
- No app wiring or GUI in M6; swap-in and the tag saver are for M12. Claude-local's own loop is
  M11. When rendering tool-derived text, M13 should handle the escaped `attachment` and
  `all-headers` closing tags alongside M5's `restore_tags`. No live provider, JMAP, GUI, real
  profile or Credential Manager verification.
- Full offline `cargo test -j 2` in `target-m6` (the filtered build first caught a blob-writer
  lifetime error, fixed before this run):
  - `test result: ok. 1268 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 15.32s`
  - `test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.75s`
