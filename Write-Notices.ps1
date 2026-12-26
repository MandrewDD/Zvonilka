param([Parameter(Mandatory)]$meta,[Parameter(Mandatory)][string]$notices)
$ErrorActionPreference='Stop'
$body = [Text.StringBuilder]::new()
$seen = @{}
[void]$body.AppendLine("RNNoise v0.2 · https://github.com/xiph/rnnoise")
[void]$body.AppendLine([IO.File]::ReadAllText("$PSScriptRoot/artifacts/rnnoise/COPYING"))
foreach ($p in $meta.packages) {
    if (!$p.source) { continue }
    $dir = Split-Path -Parent $p.manifest_path
    [void]$body.AppendLine("$($p.name) $($p.version) · $($p.license) · $($p.repository)")
    $files = @(Get-ChildItem -LiteralPath $dir -File | Where-Object Name -Match '^(COPYING|LICEN[CS]E|NOTICE|COPYRIGHT|AUTHORS)')
    if ($p.name -eq 'opusic-sys') { $files += Get-Item (Join-Path $dir 'opus/COPYING') }
    foreach ($file in $files) {
        $key = (Get-FileHash $file.FullName).Hash
        if (!$seen.ContainsKey($key)) {
            $seen[$key] = $p.name
            [void]$body.AppendLine([IO.File]::ReadAllText($file.FullName))
        } else {
            [void]$body.AppendLine("$($file.Name) — see $($seen[$key]) above")
        }
    }
}
[IO.File]::WriteAllText($notices, $body.ToString())
