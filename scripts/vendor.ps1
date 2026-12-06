# Downloads Monaco Editor and xterm.js into web/public/vendor (embedded in the binary at build time).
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
foreach ($p in $pkgs) {
  $tgz = Join-Path $dl ($p.name + ".tgz")
  $out = Join-Path $dl $p.name
  if (-not (Test-Path $tgz)) { curl.exe -sS --ssl-no-revoke -fL -o $tgz ("https://registry.npmjs.org/" + $p.url) }
  New-Item -ItemType Directory -Force $out | Out-Null
  tar -xzf $tgz -C $out
}
Remove-Item -Recurse -Force $vendor -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force "$vendor\monaco", "$vendor\xterm", "$vendor\mermaid" | Out-Null
Copy-Item -Recurse "$dl\monaco-editor\package\min\vs" "$vendor\monaco\vs"
Copy-Item "$dl\xterm\package\lib\xterm.js", "$dl\xterm\package\css\xterm.css", "$dl\addon-fit\package\lib\addon-fit.js" "$vendor\xterm\"
Copy-Item "$dl\mermaid\package\dist\mermaid.min.js" "$vendor\mermaid\"
Write-Host "Vendor files ready in $vendor"
