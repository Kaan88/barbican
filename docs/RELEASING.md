# Releasing mdmail 0.5.0

Hub and the in-app updater use the same public GitHub release and per-user Windows
installer. The in-app updater follows stable releases. Pre-releases stay on their
own GitHub release pages.

1. Add a `## 0.5.0` entry to `CHANGELOG.md` with the release highlights. The complete
   entry must fit within 64 KiB of UTF-8. Hub uses the first text line as its short
   note. Check the entry before committing it to the release commit.

   ```powershell
   pwsh -NoProfile -File tools/changelog-notes.ps1 -Version 0.5.0
   ```

2. From that commit on `main`, create and push the stable tag. The Release workflow
   takes the executable version from the tag, uploads the draft's assets, checks the
   uploaded `hub.txt`, and publishes the release.

   ```powershell
   git tag -a v0.5.0 -m "mdmail 0.5.0"
   git push origin refs/tags/v0.5.0
   ```

## Verify after publishing

- Confirm the Release run succeeded and GitHub's latest release contains
  `hub.txt`, `mdmail-Setup-0.5.0.exe`, the portable ZIP, `SHA256SUMS`, and
  `release-notes-0.5.0.md`. Check that the latest `hub.txt` downloads publicly.
- Confirm Hub shows version `0.5.0` and its notes. Hub can cache release
  information for up to six hours. For an upgrade from `0.2.1`, use the tray
  icon's **Quit** once before starting Setup from Hub. Check that mdmail retains
  its data and that Hub and the installed executable both show `0.5.0`.
- On the next newer stable release, use **Settings → About → Check now** in the
  default profile of an Inno install and verify the in-app update separately.
  The updater uses GitHub HTTPS and compares the installer size and SHA-256 with
  `hub.txt` before staging and again before setup.

The D-007 Hub stand-down rule is pending. Hub and the in-app updater can both
offer updates. The Windows setup mutex guards concurrent installer launches.
[Hub compliance contract](https://github.com/Kaan88/mdhub/blob/main/docs/COMPLIANCE.md)
