# Releasing mdmail

The repository owner runs these steps from a private PowerShell session with Rust and an
authenticated GitHub CLI that can write Actions settings and push tags to `Kaan88/mdmail`.
Hub and mdmail's signed updater both use the release's per-user Inno Setup installer.

## Configure signed updates once

1. Generate the Ed25519 update keypair locally with mdmail's release tool.

   ```powershell
   cargo run --locked --release --example release_manifest -- keygen
   ```

   The output labels the base64 32-byte **secret seed** `MDMAIL_UPDATE_SIGNING_KEY` and its
   matching base64 **public key** `MDMAIL_UPDATE_PUBKEY`. Back up the seed in your password
   manager. Run this command in a terminal without recording or transcription.

2. Set the repository's Actions secret. Paste only the seed at the hidden prompt.

   ```powershell
   gh secret set MDMAIL_UPDATE_SIGNING_KEY --app actions --repo Kaan88/mdmail
   ```

3. Set the two repository variables. Paste only the public key at the prompt. The feed value
   is the public URL template with the literal `{channel}`. Using GitHub's latest stable
   release directly works for the first release and needs no separate hosting.

   ```powershell
   $publicKey = (Read-Host 'Paste the base64 public key printed by keygen').Trim()
   gh variable set MDMAIL_UPDATE_PUBKEY --repo Kaan88/mdmail --body $publicKey
   gh variable set MDMAIL_UPDATE_FEED --repo Kaan88/mdmail --body 'https://github.com/Kaan88/mdmail/releases/latest/download/{channel}.json'
   ```

   The feed serves `stable.json`, `beta.json` and their corresponding `.json.sig` files.
   Before publishing, the workflow requires the signing secret to match the configured
   public key and verifies the detached signatures against that key. Stable releases
   require both signatures. A prerelease requires its beta signature. If you later want
   beta clients to pick up prereleases, update a public feed for each channel and set
   its URL template before building the clients. GitHub's latest release URL follows stable releases.
   Signed manifests expire after 180 days. Publish newer signed manifests before expiry
   if you want existing clients to keep checking.

Keep `MDMAIL_UPDATE_ASSET_BASE` unset to use the public GitHub installer URLs. Set it only
for a package mirror serving `<base>/<tag>/<file>`.

## Prepare and publish the first release

1. Choose a stable version strictly greater than `0.2.1` for upgrading existing installs.
   Add a `## <version>` or `## <version> - <date>` heading in `CHANGELOG.md` and put the
   release notes under it. The first text line is Hub's short note. The complete entry
   must fit in 64 KiB of UTF-8. Curate the version entry from Unreleased before tagging.
   From the repository root, check that entry and the release
   tools with the version you chose.

   ```powershell
   $version = Read-Host 'Release version (X.Y.Z, without v)'
   pwsh -NoProfile -File tools/changelog-notes.ps1 -Version $version
   pwsh -NoProfile -File tools/test-release-tools.ps1
   ```

2. Commit the changelog and make sure the release commit is on `origin/main` with passing
   CI. Check out that exact commit before tagging. Push one stable tag in the form
   `v<version>`. The Release workflow builds with the version from that tag and publishes
   the GitHub release. A tag such as `v1.2.3-beta.1` publishes a prerelease outside Hub's
   latest-release feed.

   ```powershell
   git tag -a "v$version" -m "mdmail $version"
   git push origin "refs/tags/v$version"
   ```

## Verify after publishing

- In GitHub Actions, confirm the Release run succeeded for the tag. Check the public release
  has the setup, portable ZIP, `SHA256SUMS`, `hub.txt`, `release-notes-<version>.md`,
  and the stable and beta manifests with detached signatures.
- Confirm `releases/latest/download/hub.txt` and both update manifests and signatures
  download without credentials. In Hub, confirm mdmail shows the new version and release
  notes. If Hub marks an existing install as **Installed elsewhere**, use **Adopt** to enable
  Hub updates for it. Hub can cache release information for up to six hours.
- For the upgrade from `0.2.1`, quit mdmail or Barbican manually once with the tray icon's
  **Quit** before starting setup from Hub. Then verify mdmail starts, retains its data, and
  that the installed executable and Hub both show the new version.
- When a subsequent newer signed release is available, use **Settings → About → Check now**
  in the default profile of the Inno install. Confirm About shows the signed download is
  ready to install, then exercise the in-app install separately from the Hub install.
  Background checks save the latest verified signed offer for the selected channel.
  Setup can start offline while that offer is valid and still matches the verified
  download. Use **Check now** to refresh an expired offer or an older staged download
  saved without a signed offer.

## Optional signing

Authenticode and GPG are optional and unnecessary for Hub or the Ed25519 updater.
The workflow can use `WINDOWS_CERT_PFX_BASE64` and `WINDOWS_CERT_PASSWORD` to
Authenticode-sign Windows binaries, and `GPG_PRIVATE_KEY` and `GPG_PASSPHRASE` to
sign `SHA256SUMS`.

[Hub compliance contract](https://github.com/Kaan88/mdhub/blob/main/docs/COMPLIANCE.md) ·
[GitHub CLI secret command](https://cli.github.com/manual/gh_secret_set) ·
[GitHub CLI variable command](https://cli.github.com/manual/gh_variable_set)
