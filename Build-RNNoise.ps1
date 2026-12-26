# Build RNNoise v0.2 from the pinned Xiph release, including the default 48 kHz model.
param([switch] $PrepareOnly)
$ErrorActionPreference = 'Stop'
$vswhere = Join-Path "${env:ProgramFiles(x86)}" 'Microsoft Visual Studio\Installer\vswhere.exe'
$vs = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if (!$vs) { throw 'Install MSVC for x86/x64 and a Windows SDK.' }

function Get-CheckedArchive($name, $url, $hash) {
    if (!(Test-Path -LiteralPath $name)) { Invoke-WebRequest -UseBasicParsing -Uri $url -OutFile $name }
    if ((Get-FileHash -LiteralPath $name).Hash -ne $hash) { throw "Unexpected SHA-256 for $name" }
}

$work = Join-Path $PSScriptRoot 'artifacts\rnnoise'
New-Item -ItemType Directory -Force -Path $work | Out-Null
Push-Location $work
try {
    Get-CheckedArchive src.tar.gz 'https://codeload.github.com/xiph/rnnoise/tar.gz/904a876dce1f9ab8860c0a5000ed151f9f6eef58' '975488A6B6ED404B176F9E7A72B418470E50B1E7596F875EB7799F5B785E3EBF'
    Get-CheckedArchive model.tar.gz 'https://media.xiph.org/rnnoise/models/rnnoise_data-0b50c45.tar.gz' '4AC81C5C0884EC4BD5907026AAAE16209B7B76CD9D7F71AF582094A2F98F4B43'
    tar.exe -xf src.tar.gz --strip-components 1
    if ($LASTEXITCODE) { throw 'Cannot extract RNNoise' }
    tar.exe -xf model.tar.gz src/rnnoise_data.c src/rnnoise_data.h
    if ($LASTEXITCODE) { throw 'Cannot extract RNNoise model' }
    if ($PrepareOnly) { return }
    # MSVC x86 hits C1001 when returning a SIMD register from a conditional expression.
    $vec = 'src/vec_avx.h'
    (Get-Content $vec -Raw).Replace('_mm256_extractf128_ps(X, 1)', 'X.hi').Replace('_mm256_extractf128_ps(X, 0)', 'X.lo') |
        Set-Content -LiteralPath $vec -Encoding ascii

    $files = 'denoise','rnn','pitch','kiss_fft','celt_lpc','nnet','nnet_default','parse_lpcnet_weights','rnnoise_data','rnnoise_tables'
    $sources = $files | ForEach-Object { "src/$_.c" }
    foreach ($target in 'x86','x64') {
        $arch = if ($target -eq 'x64') { 'amd64' } else { 'x86' }
        & "$vs\Common7\Tools\Launch-VsDevShell.ps1" -Arch $arch -HostArch amd64 -SkipAutomaticLocation
        $dir = Join-Path $PSScriptRoot ("costura" + $target.ToUpperInvariant())
        New-Item -ItemType Directory -Force -Path $dir | Out-Null
        & cl.exe /nologo /std:c11 /O2 /fp:fast /LD /MT /D_CRT_SECURE_NO_WARNINGS /D_USE_MATH_DEFINES /DOPUS_X86_MAY_HAVE_SSE2 /DWIN32 /DRNNOISE_BUILD /DDLL_EXPORT /DDISABLE_DEBUG_FLOAT /Isrc /Iinclude $sources /link "/MACHINE:$target" "/OUT:$dir\zvrn.dll" /Brepro
        if ($LASTEXITCODE) { throw "RNNoise build failed for $target" }
    }
}
finally { Pop-Location }
