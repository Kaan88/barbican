# Parity gaps vs Bulwark


Current status reflects the v33 audit of mdmail at `cb34cd1`. See [spec/parity.csv](spec/parity.csv) for the Bulwark references and Rust call sites.

## Done in parity round 2 (branch parity-round2)

These were results from the earlier parity round. The current status starts at P0 below.
- P0-1 recipient chips and autocomplete; P0-2 schedule send; P0-3 draft autosave.
- P0-4 reader actions: view source, unsubscribe banner, read receipts, forward as attachment, quick rules, save to Files, download all.
- P0-5 calendar invitations in mail, with a trust warning.
- P0-6 event editor depth; P0-7 calendar reminders firing.
- P0-8 mailto handling, single-instance handoff and default-app registration.
- P0-9 drag and drop and resizable panes.
- P1-1 command palette and search everything; P1-2 search quality; P1-3 keyboard shortcuts.
- P1-4 calendar: agenda, tasks view and editor, .ics import, webcal, birthdays. Find a time was built too, then cut (docs/FEATURE-CUT.md).
- P1-5 contacts: vCard import/export, typed entries, photos, duplicates and merge, directory.
- P1-7 filters: edit, reorder, several conditions and actions, header/size/regex, run on existing mail.
- P1-14 (part): .eml/.mbox import and opening an attached .eml.
- P1-17 (part): the notice for truncated bodies.

## P0: daily-use gaps

Invitation counter-proposals and cancellation, all-day overflow, file reminder choices on local iCalendar imports, webcal guards and cross-login reminders are wired. Linux mailto registration and handoff still need a native desktop check (G-007).

## P1: feature areas missing or thin

1. **Calendar.** Import from a URL remains open (G-106). Local iCalendar import and webcal subscription work. Calendar print and Find a time are cut.
2. **Contacts.** Recent mail and related-person fields work. A full activity timeline and links to related contacts remain (G-011). Contacts Schedule and the directory browser are cut (N-001, N-002).
3. **Files.** Supported previews, details, grid and list views, thumbnails, search, sort, upload conflicts, ZIP, text files and filename rules are wired (G-013, G-015–G-019). SVG and AVIF open externally by owner decision.
4. **Filters.** The rule editor supports multiple conditions and actions, reordering, and Inbox preview and apply for eligible rules. New Reject actions require the server extension (G-020, G-108).
5. **Out of office.** Audience, forwarding, Inbox copy, HTML and built-in templates work (G-021). Organization-managed templates remain web policy.
6. **Identities and signatures.** Identity management, masked addresses and the sub-address helper work. Signature editing supports sanitized HTML source. Visual editing and signatureDetails remain (G-024).
7. **Account security.** Password, TOTP, app passwords, API keys and encryption are exposed when the server supports them. App lock and session timeout are cut.
8. **Templates.** The composer fills placeholders on insert and can save the current draft as a plain-text template (G-034, G-035).
9. **Folders and transfer.** Subscriptions, roles, icons, counters, pin, mute, tree read, folder import/export, reordering and cross-account copy work (G-036–G-042, G-046, G-048). Shared mailboxes appear in the sidebar with access controls. Grant-management UI for folders, calendars and address books is cut.
10. **Live updates and notices.** Calendar, contacts, Files and identities refresh on push. Share and calendar notices persist in the notification centre (G-044, G-045).
11. **Reader and sender safety.** TNEF, the External chip, BIMI, remote-content trust, link safeguards and phishing reports work (G-047, G-050–G-052). Pop-out windows are cut.
12. **JMAP and drafts.** Long bodies can be loaded in full, and Account & addresses shows quota (G-056, G-057). Plain-equivalent drafts reopen with their CID parts. Rich external drafts open intact in the reader and still need an editing path (G-058).

## P2: settings, layout and theming

1. **Settings.** Nested tags still need a visible switch. Tasks off still leaves the Tasks view available. Text size scales the main app, while Settings controls and menus retain their fixed toolkit typography (S-nestedTags, S-enableCalendarTasks, S-fontSize). Shared mailbox settings, default reply mode and desktop link handling are wired.
2. **Themes.** System, Light, Dark, Warm and Cool, plus preset and custom accents, work. The Bulwark theme gallery and theme import remain (G-070).
3. **Language and time zone.** The app uses English UI and the OS time zone. UI translation and the time-zone picker are cut.
4. **Message list and window layout.** Row actions, hover tag picking, verification-code copy and pins work. Automatic small-window layout, toolbar overflow and Compose placement remain (N-006, S-composePlacement). Custom list columns, tabs, structured cards and printing are cut.
5. **Composer.** Recipient mentions, attach from Files, priority, generic classifications and local spelling are implemented. Rich authoring, organization label policy and grammar proofreading remain (N-004, G-077, G-078, S-keyless-040).
6. **Assistant accessibility.** The panel handles streamed chat, approval and draft cards. Screen-reader announcements remain (AI-M13).

## P3: large and low priority

- **Admin (L).** mdmail's admin is read-mostly: dashboard, directory, domains, queue (delete only), reports, logs, tasks, cluster, actions. Bulwark admin/ and Stalwart webui add create/edit for accounts, groups, lists, domains (DKIM/DNS), API keys, OAuth clients, the settings editor, spam training and queue retry. Per the rules none of this should be tested against the live server.
- **Plugins: cut (2026-11-25).** Bulwark has a web plugin runtime (lib/plugin-*.ts: slots, hook catalogue, sandbox, OAuth, secrets, settings). mdmail's own plugin platform was removed (docs/FEATURE-CUT.md); the spam score and the AI assistant are built in.
- **Cut:** offline mode, outbox, Files sync, WebDAV and WOPI editing.
- **Cut:** delegation, impersonation, onboarding, Pro interface, organization announcements and disclaimers.

## Roadmap items still open (user-requested)

- **Distribution and updater.** Windows has earlier releases. The current Windows artifacts, gated MSI/deb/AppImage jobs and signed update download and install need end-to-end verification (G-087, G-088).
- **Linux platform layer.** CI includes Linux builds. Native WebKitGTK, Secret Service, portal color scheme and mailto registration remain unverified (G-007, G-090).
- **Composer IME.** The toolkit composer receives preedit events. A real Windows IME check still needs to cover composition, candidate placement and the caret (G-091).
- **Polish font pass:** the memory note marks it done on 2026-11-16 (Skia renderer, Segoe UI, run-through by driving the real window with drive.ps1). Still open: a side-by-side check of font sizes and weights against Bulwark per view, redone through the hidden automation channel since drive.ps1 is now forbidden.

Files read: `C:/Users/user/Downloads/webmail-main/desktop/ROADMAP.md`, `C:/Users/user/Downloads/webmail-main/desktop/JMAP-COMPLIANCE.md`, `C:/Users/user/Downloads/webmail-main/desktop/src/settings.rs`, `C:/Users/user/Downloads/webmail-main/desktop/src/server_settings.rs`, `C:/Users/user/Downloads/webmail-main/desktop/src/main.rs`, `C:/Users/user/Downloads/webmail-main/desktop/src/ctxmenu.rs`, `C:/Users/user/Downloads/webmail-main/desktop/ui/app.slint`, `C:/Users/user/Downloads/webmail-main/desktop/ui/settings-schema.json`, `C:/Users/user/Downloads/webmail-main/stores/settings-store.ts`, `C:/Users/user/Downloads/webmail-main/lib/keyboard-shortcuts/`.

## Recorded 2026-11-24 (after 0.2.1)

Open items found while reviewing the 0.2 and early 0.3 branches. Each needs a decision or a small follow-up.
- **Settings sync:** Bulwark's settings live on its web server, not on Stalwart, so mdmail cannot share them (ROADMAP Phase 3). mdmail syncs its own settings, and only templates and shared tags are shared.
- **Trusted senders address book:**
  - A session that is not remembered never files this computer's list into the book. Bulwark always files it.
  - A server address typed in a different spelling skips the migration.
  - In the unified inbox, "Trust sender" files into the active account's book.
  - Reply recipients are not trusted on send.
  - With the setting off, the Settings text box adds untagged entries.
- **Notifications:**
  - Only the active login notifies. Other signed-in logins update their counts but never notify, while Bulwark notifies for every login (lib/desktop/new-mail.ts).
  - There is no account-level mute, and no "Reset folder notifications".
- **Templates:**
  - No browser-storage fallback for servers without metadata.
  - No team or per-account templates.
  - Auto-fill dates are English only.
- **Folders:** subscribe/unsubscribe and pinned folders are mdmail's own (Bulwark has neither). Custom folder icons draw only in the Bento theme.
- **Installer and Hub:** the quit signal (0.2.1) is not yet verified end to end through a Hub update. The update from 0.2.0 or older still needs a manual Quit.
