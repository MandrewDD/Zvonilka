# Build the unmodified libjuice 1.7.6 client for the two supported Windows targets.
$ErrorActionPreference = 'Stop'
$vswhere = Join-Path "${env:ProgramFiles(x86)}" 'Microsoft Visual Studio\Installer\vswhere.exe'
$vs = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if (!$vs) { throw 'Install MSVC for x86/x64 and a Windows SDK.' }
$rev = '9924b454794e00237192c799b7d07d9c7b00af2e'
$work = Join-Path $PSScriptRoot 'artifacts\libjuice'
New-Item -ItemType Directory -Force -Path $work | Out-Null
Push-Location $work
try {
    if (!(Test-Path -LiteralPath src.tar.gz)) {
        Invoke-WebRequest -UseBasicParsing -Uri "https://codeload.github.com/paullouisageneau/libjuice/tar.gz/$rev" -OutFile src.tar.gz
    }
    if ((Get-FileHash -LiteralPath src.tar.gz).Hash -ne 'FAE77FFE265E7D0634D70B19FE4D1B19DE7268A2F89B48691A49768095F00338') {
        throw 'Unexpected libjuice archive'
    }
    tar.exe -xf src.tar.gz --strip-components 1
    if ($LASTEXITCODE) { throw 'Cannot extract libjuice' }
    $sources = 'addr','agent','base64','conn','conn_mux','conn_poll','conn_thread','const_time','crc32','hash','hmac','ice','juice','log','random','server','stun','tcp','timestamp','turn','udp' | ForEach-Object { "src/$_.c" }
    foreach ($target in 'x86','x64') {
        $arch = if ($target -eq 'x64') { 'amd64' } else { 'x86' }
        & "$vs\Common7\Tools\Launch-VsDevShell.ps1" -Arch $arch -HostArch amd64 -SkipAutomaticLocation
        $dir = Join-Path $PSScriptRoot ("costura" + $target.ToUpperInvariant())
        New-Item -ItemType Directory -Force -Path $dir | Out-Null
        & cl.exe /nologo /std:c11 /O2 /LD /MT /DWIN32_LEAN_AND_MEAN /DNOMINMAX /D_CRT_SECURE_NO_WARNINGS /DJUICE_EXPORTS /DNO_SERVER /DUSE_NETTLE=0 /Iinclude/juice /Isrc $sources /link ws2_32.lib bcrypt.lib iphlpapi.lib "/MACHINE:$target" "/OUT:$dir\zvice.dll" /Brepro
        if ($LASTEXITCODE) { throw "libjuice build failed for $target" }
    }
}
finally { Pop-Location }
