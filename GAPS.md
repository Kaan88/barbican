# Parity gaps vs Bulwark

mdmail serves one person using their own Stalwart accounts. Team and organisation features, and the
work the owner deferred, are archived in [docs/ARCHIVE.md](docs/ARCHIVE.md). This file lists only
what is still open for one owner with a few own accounts.

[spec/parity.csv](spec/parity.csv) carries the row detail: on 2026-12-05 it reads 236 done, 12
partial, 53 deferred and 60 wont-do.

## Open

1. **Rich composer (L).** Formatting, links, inline images and pasted images in the composer on the
   toolkit, and an editing path for rich external drafts with CID parts [N-004, G-058]. Planned;
   waits for the toolkit IME part.
2. **Visual signature editor (S).** Signatures are edited as sanitised HTML source today [G-024].
   Planned with the rich composer.
3. **AI panel accessibility (S).** The transcript supports selection and copy within a message,
   and the panel exposes messages, links and approval controls to AccessKit. High-contrast selection
   needs a toolkit opt-in. Screen-reader users focus an approval button and press Enter to use the
   existing hardware input guard [AI-M13].
4. **Menu and focus adoption (M).** Move still needs the toolkit's filterable folder picker
   [T-003]. Tag and Copy use rich cascades. Address overflow passed the Set as primary and two-step
   Delete probes against loopback Stalwart [T-005]. Calendar forms use the toolkit's dropdown
   dismissal and repeat handling. TextArea hosts the composer edit, spelling and writing menus,
   and the palette uses the toolkit's query edit menu [T-007]. The configured TextArea popup
   needs a high-contrast highlight setting. Its stock-menu accessor does not expose the configured
   popup.
5. **Windows IME hand check (S).** The composer receives preedit events. Composition, candidate
   placement and the caret still need a real Windows IME run [G-091].
6. **Polish font pass (S).** Side-by-side font sizes and weights against Bulwark, per view, redone
   through the hidden automation channel (`drive.ps1` is not allowed any more).
7. **Packaging and updater (M).** The Hub-format updater has a loopback test through verified download
   and pending approval [G-088]. The owner still needs to run the release workflow and verify an
   actual install and Hub's quit signal [G-087, G-088]. See [RELEASING.md](docs/RELEASING.md).

## Archived and deferred

- **Team and organisation features.** Shared mailboxes, shared calendars and address books, file
  sharing, meeting invitations and RSVP, server change notices, contact groups and mailing lists,
  organisation classification labels, the External sender chip and external-recipient warnings,
  outbound phishing reports, composer @mentions, calendar out-of-office blocks, the push relay URL,
  fine text spacing, the colour-blind palette and contrast, printing leftovers, email templates and
  contact activity: [docs/ARCHIVE.md](docs/ARCHIVE.md) lists one group each (A-Q) with its parity
  rows and the revert commit.
- **Kept from those groups.** A message marked `$phishing` keeps its warning and blocked links
  [G-049]. Priority, previously stored draft label data, recipient autocomplete and smart compose,
  auto-reply templates and the personal Files pages all stay.
- **Still deferred** (ARCHIVE.md, "Deferred planning"): grammar proofreading, the Compose button
  placement, the theme gallery and custom theme import, Settings and menu text scaling, and Linux
  desktop verification (WebKitGTK, Secret Service, portal colour scheme, mailto handoff).
- **Cut, not coming back:** see [docs/FEATURE-CUT.md](docs/FEATURE-CUT.md) (plugins, offline and
  outbox, i18n and time zone, admin writes, delegation and Pro, Files sync and WOPI, pop-out
  windows, app lock, grant management, Find a time, list columns, tabs, the server directory
  browser and the Contacts Schedule action).

## Check

Recorded by earlier audits (2026-11-24 notes and the v33 parity re-check) and not verified again
since; check before planning work on them.

- **Composer priority** [G-077] is still a partial row: priority is built, what remains is not
  written down.
- **Spell check while typing** [G-078, S-keyless-040] is partial: local spelling works; the
  proofreader walk is the grammar work deferred above.
- **Notifications:** only the active login notifies; other signed-in logins update their counts
  silently.
- **Trusted senders:** reply recipients are not trusted on send, and a session that is not
  remembered does not file this computer's list into the address book.
