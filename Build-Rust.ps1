param([switch] $SkipBuild)
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
$target = 'x86_64-pc-windows-msvc'
$env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS = '-C target-feature=+crt-static'
$manifest = Join-Path $PSScriptRoot 'desktop/Cargo.toml'
if (!$SkipBuild) {
    cargo build --release --locked --target $target --manifest-path $manifest
    if ($LASTEXITCODE) { throw 'Rust build failed' }
}
$meta = cargo metadata --format-version 1 --locked --filter-platform $target --manifest-path $manifest | ConvertFrom-Json
if ($LASTEXITCODE) { throw 'Cargo metadata failed' }
$exe = Get-Item -LiteralPath (Join-Path $meta.target_directory "$target/release/zvonilka-desktop.exe")
$notices = Join-Path $exe.DirectoryName 'NOTICES.txt'
$body = [Text.StringBuilder]::new()
$seen = @{}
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
dotnet build launcher/Launcher.csproj -c Release -p:RustExe="$($exe.FullName)" -p:Notices="$notices"
if ($LASTEXITCODE) { throw 'Launcher build failed' }
$file = Get-Item launcher/bin/Release/net48/Zvonilka.exe
if ($file.Length -gt 16MB) { throw 'Exceeds legacy update limit' }
& ./Prepare-Release.ps1 -Source $file.FullName
