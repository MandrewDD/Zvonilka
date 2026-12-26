param([switch] $SkipBuild)
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
$target = 'x86_64-pc-windows-msvc'
$env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS = '-C target-feature=+crt-static'
$manifest = Join-Path $PSScriptRoot 'desktop/Cargo.toml'
if (!$SkipBuild) {
    & "$PSScriptRoot/Build-RNNoise.ps1" -PrepareOnly
    cargo build --release --locked --target $target --manifest-path $manifest
    if ($LASTEXITCODE) { throw 'Rust build failed' }
}
$meta = cargo metadata --format-version 1 --locked --filter-platform $target --manifest-path $manifest | ConvertFrom-Json
if ($LASTEXITCODE) { throw 'Cargo metadata failed' }
$exe = Get-Item -LiteralPath (Join-Path $meta.target_directory "$target/release/zvonilka-desktop.exe")
$notices = Join-Path $exe.DirectoryName 'NOTICES.txt'
& "$PSScriptRoot/Write-Notices.ps1" $meta $notices
$packed = $exe.FullName + '.gz'
$inputStream = $exe.OpenRead()
try {
    $stream = [IO.Compression.GZipStream]::new([IO.File]::Create($packed),[IO.Compression.CompressionLevel]::Optimal)
    try { $inputStream.CopyTo($stream) } finally { $stream.Dispose() }
} finally { $inputStream.Dispose() }
dotnet build launcher/Launcher.csproj -c Release -p:RustExe="$packed" -p:Notices="$notices"
if ($LASTEXITCODE) { throw 'Launcher build failed' }
$file = Get-Item launcher/bin/Release/net48/Zvonilka.exe
if ($file.Length -gt 16MB) { throw 'Exceeds legacy update limit' }
& ./Prepare-Release.ps1 -Source $file.FullName
