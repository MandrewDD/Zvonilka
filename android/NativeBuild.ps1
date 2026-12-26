$ErrorActionPreference = 'Stop'
$llvm = Join-Path $env:ANDROID_NDK_HOME 'toolchains/llvm/prebuilt/windows-x86_64/bin'
$env:CMAKE_GENERATOR = 'Ninja'
$env:PATH = "$llvm;$env:PATH"
foreach ($arch in 'aarch64','x86_64') {
    $triple = "$arch-linux-android"
    $suffix = $triple.Replace('-', '_')
    $key = $suffix.ToUpperInvariant()
    $clang = Join-Path $llvm "$($triple)26-clang.cmd"
    Set-Item "Env:CC_$suffix" $clang
    Set-Item "Env:AR_$suffix" (Join-Path $llvm 'llvm-ar.exe')
    Set-Item "Env:CARGO_TARGET_$($key)_LINKER" $clang
    Set-Item "Env:CARGO_TARGET_$($key)_RUSTFLAGS" '-C link-arg=-Wl,-z,max-page-size=16384'
    cargo build -q --locked --target $triple --release --manifest-path "$PSScriptRoot/Cargo.toml"
    if ($LASTEXITCODE) { throw "Native build failed for $arch" }
}
