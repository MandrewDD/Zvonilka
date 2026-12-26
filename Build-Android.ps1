param([switch] $SkipNative,[switch] $Preview)
$ErrorActionPreference='Stop'
Set-Location $PSScriptRoot
if (!$SkipNative) {
    & "$PSScriptRoot/Build-RNNoise.ps1" -PrepareOnly
    & "$PSScriptRoot/android/NativeBuild.ps1"
}
$meta=cargo metadata --locked --format-version 1 --manifest-path android/Cargo.toml --filter-platform aarch64-linux-android | ConvertFrom-Json
if ($LASTEXITCODE){throw 'metadata'}
$version=($meta.packages|Where-Object name -eq 'zvonilka-android').version
[xml]$manifest=Get-Content android/AndroidManifest.xml -Raw
if ($manifest.manifest.versionName -ne $version) {throw 'Android version mismatch'}
$build="$env:ANDROID_HOME\build-tools\36.0.0"
$jar="$env:ANDROID_HOME\platforms\android-35\android.jar"
$out=Join-Path $PSScriptRoot "artifacts/v$version"
if ($Preview) { $out=Join-Path $PSScriptRoot "artifacts/android/preview" }
$tmp=Join-Path $PSScriptRoot ("artifacts/android/"+[guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force $out,"$tmp\java","$tmp\classes","$tmp\assets","$tmp\dex"|Out-Null
& "$PSScriptRoot/Write-Notices.ps1" $meta "$tmp\assets\NOTICES.txt"
foreach($arch in 'aarch64','x86_64'){
    $abi=if ($arch -eq 'aarch64'){'arm64-v8a'}else{'x86_64'}
    New-Item -ItemType Directory -Force "$tmp\lib\$abi" | Out-Null
    Copy-Item (Join-Path $meta.target_directory "$arch-linux-android/release/libzvonilka_android.so") "$tmp\lib\$abi"
}
& gradle.bat -p android "-Pstaging=$tmp" assembleRelease
if($LASTEXITCODE){throw 'Gradle'}
$unsigned=@(Get-ChildItem artifacts/android/gradle/outputs/apk/release -Filter '*-unsigned.apk')
if($unsigned.Count -ne 1){throw 'Missing unsigned APK'}
Copy-Item $unsigned[0].FullName "$tmp\aligned.apk"
& "$PSScriptRoot/android/Sign.ps1" $build "$tmp\aligned.apk" "$out\Zvonilka.apk"
$release=Get-Item "$out\Zvonilka.apk"
$hash=Get-FileHash $release.FullName
$info=@{version=$version;code=[int]$manifest.manifest.versionCode;sha256=$hash.Hash.ToLowerInvariant();size=$release.Length}
[IO.File]::WriteAllText("$out\android.json",($info|ConvertTo-Json -Compress))
$hash
