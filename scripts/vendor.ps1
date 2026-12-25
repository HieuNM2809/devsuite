# Downloads Monaco Editor, xterm.js and Mermaid into web/public/vendor (embedded in the binary at build time).
# Uses curl with the Windows certificate store, so it also works behind a TLS-inspecting proxy.
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$dl = Join-Path $root "web\.vendor-dl"
$vendor = Join-Path $root "web\public\vendor"
New-Item -ItemType Directory -Force $dl | Out-Null
$pkgs = @(
  @{ name = "monaco-editor"; url = "monaco-editor/-/monaco-editor-0.52.2.tgz" },
  @{ name = "xterm"; url = "@xterm/xterm/-/xterm-5.5.0.tgz" },
  @{ name = "addon-fit"; url = "@xterm/addon-fit/-/addon-fit-0.10.0.tgz" },
  @{ name = "mermaid"; url = "mermaid/-/mermaid-12.4.1.tgz" }
)
# Windows' own tar: a GNU tar earlier on PATH (Git) reads "C:" as a host name.
$tar = Join-Path $env:SystemRoot "System32\tar.exe"
foreach ($p in $pkgs) {
  # Named by version, so raising a version above does not reuse the old download.
  $tgz = Join-Path $dl ($p.url -split "/")[-1]
  $out = Join-Path $dl $p.name
  if (-not (Test-Path $tgz)) {
    # Under another name until complete: a broken download must not count as done next time.
    curl.exe -sS --ssl-no-revoke -fL -o "$tgz.part" ("https://registry.npmjs.org/" + $p.url)
    if ($LASTEXITCODE -ne 0) { throw "Download failed (curl exit code $LASTEXITCODE): $($p.url)" }
    Move-Item -Force "$tgz.part" $tgz
  }
  if (Test-Path $out) { Remove-Item -Recurse -Force $out }
  New-Item -ItemType Directory -Force $out | Out-Null
  & $tar -xzf $tgz -C $out
  if ($LASTEXITCODE -ne 0) { throw "Cannot unpack $tgz (delete it to download it again)" }
}
if (Test-Path $vendor) { Remove-Item -Recurse -Force $vendor }
New-Item -ItemType Directory -Force "$vendor\monaco", "$vendor\xterm", "$vendor\mermaid" | Out-Null
Copy-Item -Recurse "$dl\monaco-editor\package\min\vs" "$vendor\monaco\vs"
Copy-Item "$dl\xterm\package\lib\xterm.js", "$dl\xterm\package\css\xterm.css", "$dl\addon-fit\package\lib\addon-fit.js" "$vendor\xterm\"
Copy-Item "$dl\mermaid\package\dist\mermaid.min.js" "$vendor\mermaid\"
Write-Host "Vendor files ready in $vendor"
