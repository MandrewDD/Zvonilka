# Run with Windows PowerShell 5.1 against copies of the two release artifacts.
param([string] $Old = 'artifacts/v0.5.7/Zvonilka.exe', [string] $Release = 'artifacts/v0.6.1')
$ErrorActionPreference='Stop'
Set-Location (Split-Path $PSScriptRoot)
$dir=New-Item -ItemType Directory -Path (Join-Path 'artifacts' ("upgrade-" + [guid]::NewGuid().ToString('N')))
$env:ZVONILKA_RENDER_DIR=$dir.FullName
$exe=Join-Path $dir.FullName 'Zvonilka.exe'
Copy-Item -LiteralPath $Old -Destination $exe
$asm=[Reflection.Assembly]::Load([IO.File]::ReadAllBytes($exe))
$type=$asm.GetType('Zvonilka.Updater',$true)
$flags=[Reflection.BindingFlags]'Static,NonPublic'
$meta=[IO.File]::ReadAllBytes((Get-Item "$Release/update.json").FullName)
$asset=$type.GetMethod('ParseRelease',$flags).Invoke($null,(,$meta))
$file=(Get-Item "$Release/Zvonilka.exe").FullName
if ($asset.Size -ne (Get-Item $file).Length -or $asset.Digest -ne ('sha256:'+(Get-FileHash $file).Hash)) {throw 'Hash or size mismatch'}
$type.GetMethod('Replace',$flags).Invoke($null,@($exe.PSObject.BaseObject,[IO.File]::ReadAllBytes($file),$asset.Version.PSObject.BaseObject))
for ($i=0;$i -lt 70;$i++) {
    Start-Sleep -Milliseconds 200
    if ((Test-Path "$dir/volume.png") -and !(Get-ChildItem -LiteralPath $dir.FullName -Filter '*.old')) {break}
}
if ((Get-ChildItem -LiteralPath $dir.FullName -Filter '*.png').Count -ne 4) {throw 'UI did not start'}
if (Get-ChildItem -LiteralPath $dir.FullName -Filter '*.old') {throw 'Backup not cleaned up'}
if ((Get-FileHash $exe).Hash -ne (Get-FileHash $file).Hash) {throw 'Wrong binary'}
Write-Output "OK $($asm.GetName().Version) -> $($asset.Version) $dir"
