<#
.SYNOPSIS
  Regenerates packaging/icons (mdmail-16..512.png, mdmail.ico, mdmail.svg) from ui/mdmail.svg
  and, for 16 px, ui/mdmail-16.svg (src/icon.rs write_icon_assets). Run from anywhere:
    pwsh tools/make-icons.ps1
  Uses $env:CARGO_TARGET_DIR when set.
#>
$ErrorActionPreference = 'Stop'
Push-Location (Join-Path $PSScriptRoot '..')
try {
    cargo test --release --bin mdmail write_icon_assets -- --ignored
    if ($LASTEXITCODE -ne 0) { throw "write_icon_assets failed ($LASTEXITCODE)" }
    Get-ChildItem packaging/icons | Format-Table Name, Length
} finally { Pop-Location }
