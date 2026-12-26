param([switch] $SkipNative)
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
$tmp=Join-Path $PSScriptRoot ("artifacts/android/"+[guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force $out,"$tmp\java","$tmp\classes","$tmp\assets","$tmp\dex"|Out-Null
& "$PSScriptRoot/Write-Notices.ps1" $meta "$tmp\assets\NOTICES.txt"
& "$build\aapt2.exe" compile --dir android/res -o "$tmp\resources.zip"
if ($LASTEXITCODE){throw 'resources'}
& "$build\aapt2.exe" link -o "$tmp\unsigned.apk" -I $jar --manifest android/AndroidManifest.xml -A "$tmp\assets" --java "$tmp\java" "$tmp\resources.zip"
if ($LASTEXITCODE){throw 'link'}
$files=(Get-ChildItem -Path android/java,"$tmp\java" -Recurse -Filter '*.java').FullName
& "$env:JAVA_HOME\bin\javac.exe" -encoding UTF-8 -source 8 -target 8 -Xlint:-options -bootclasspath "$jar;$build\core-lambda-stubs.jar" -d "$tmp\classes" $files
if ($LASTEXITCODE){throw 'java'}
& "$env:JAVA_HOME\bin\jar.exe" cf "$tmp\classes.jar" -C "$tmp\classes" .
if ($LASTEXITCODE){throw 'jar'}
& "$env:JAVA_HOME\bin\java.exe" -cp "$build\lib\d8.jar" com.android.tools.r8.D8 --release --min-api 26 --lib $jar --output "$tmp\dex" "$tmp\classes.jar"
if ($LASTEXITCODE){throw 'dex'}
$zip=[IO.Compression.ZipFile]::Open("$tmp\unsigned.apk",'Update')
try{
    [IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip,"$tmp\dex\classes.dex",'classes.dex')|Out-Null
    foreach($arch in 'aarch64','x86_64'){
        $abi=if ($arch -eq 'aarch64'){'arm64-v8a'}else{'x86_64'}
        $lib=Join-Path $meta.target_directory "$arch-linux-android/release/libzvonilka_android.so"
        [IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip,$lib,"lib/$abi/libzvonilka_android.so")|Out-Null
    }
}finally{$zip.Dispose()}
& "$build\zipalign.exe" -P 16 4 "$tmp\unsigned.apk" "$tmp\aligned.apk"
if ($LASTEXITCODE){throw 'zipalign'}
& "$PSScriptRoot/android/Sign.ps1" $build "$tmp\aligned.apk" "$out\Zvonilka.apk"
$release=Get-Item "$out\Zvonilka.apk"
$hash=Get-FileHash $release.FullName
$info=@{version=$version;code=[int]$manifest.manifest.versionCode;sha256=$hash.Hash.ToLowerInvariant();size=$release.Length}
[IO.File]::WriteAllText("$out\android.json",($info|ConvertTo-Json -Compress))
$hash
