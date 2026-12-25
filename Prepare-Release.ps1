param([string]$Source = (Join-Path $PSScriptRoot 'bin/Release/net48/Zvonilka.exe'))
$ErrorActionPreference = 'Stop'
$item = Get-Item -LiteralPath $Source
$version = [Reflection.AssemblyName]::GetAssemblyName($item.FullName).Version.ToString(3)
if ($item.VersionInfo.ProductVersion.Split('+')[0] -ne $version) { throw 'Expected a numbered release build.' }
$dir = Join-Path $PSScriptRoot "artifacts/v$version"
New-Item -ItemType Directory -Path $dir -Force | Out-Null
$exe = Join-Path $dir 'Zvonilka.exe'
Copy-Item -LiteralPath $item.FullName -Destination $exe -Force
$hash = (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash.ToLowerInvariant()
$meta = @{
    tag_name = "v$version"
    assets = @(@{name='Zvonilka.exe'; size=(Get-Item -LiteralPath $exe).Length; digest="sha256:$hash"})
}
[IO.File]::WriteAllText((Join-Path $dir 'update.json'), ($meta | ConvertTo-Json -Depth 4 -Compress))
Write-Output "$dir $hash"
