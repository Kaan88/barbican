# mdmail

A Rust mail, calendar and contacts client for Stalwart (called Barbican until v25), aiming at 1:1 parity with Bulwark
webmail. The plan is in `ROADMAP.md` (gaps in `GAPS.md`); what the dropped C# port left us is in
`CSHARP-LESSONS.md`.

## Hub

This app is installed and updated by Hub (`Kaan88/mdhub`). What a release, the installer and the exe
must do for that is in https://github.com/Kaan88/mdhub/blob/main/docs/COMPLIANCE.md. Before changing
the release workflow, the installer, the exe's version resource or `tools/write-hub-txt.ps1`, read it.
