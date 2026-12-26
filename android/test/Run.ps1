param([ValidateSet(0,1,2)][int]$Mode = 0,[switch]$SkipInstall,[ValidateSet(2,3)][int]$Count=2,[switch]$Account)
$ErrorActionPreference='Stop'
if ($env:ANDROID_SERIAL -notmatch '^emulator-[0-9]+$') { throw 'Select a test emulator first' }
Set-Location "$PSScriptRoot/../.."
$build="$env:ANDROID_HOME\build-tools\36.0.0"
$jar="$env:ANDROID_HOME\platforms\android-35\android.jar"
$tmp=Join-Path $PSScriptRoot "../../artifacts/android/test-$([guid]::NewGuid().ToString('N'))"
New-Item -ItemType Directory -Force "$tmp\classes","$tmp\dex" |Out-Null
New-Item -ItemType Directory -Path "$tmp/assets" |Out-Null
Add-Type -AssemblyName System.Speech
$s=New-Object System.Speech.Synthesis.SpeechSynthesizer
$f=New-Object System.Speech.AudioFormat.SpeechAudioFormatInfo(48000,[System.Speech.AudioFormat.AudioBitsPerSample]::Sixteen,[System.Speech.AudioFormat.AudioChannel]::Mono)
$out=[IO.File]::Create("$tmp/assets/test.pcm")
try{$s.SetOutputToAudioStream($out,$f);$s.Speak("This is a microphone test for a quiet conversation over the internet. Check the beginning and the end of each word. One two three four five.")}
finally{$s.Dispose();$out.Dispose()}
if (!$SkipInstall) {
    & "$build\aapt2.exe" link -A "$tmp/assets" -o "$tmp\test.apk" -I $jar --manifest android/test/AndroidManifest.xml
    if($LASTEXITCODE){throw 'manifest'}
    & "$env:JAVA_HOME\bin\javac.exe" -encoding UTF-8 -source 8 -target 8 -Xlint:-options -bootclasspath "$jar;$build\core-lambda-stubs.jar" -d "$tmp\classes" android/java/Native.java android/test/AudioProbe.java
    if($LASTEXITCODE){throw 'compile test'}
    & "$env:JAVA_HOME\bin\java.exe" -cp "$build\lib\d8.jar" com.android.tools.r8.D8 --release --min-api 26 --lib $jar --output "$tmp\dex" "$tmp\classes\org\zvonilka\app\AudioProbe.class"
    if($LASTEXITCODE){throw 'dex test'}
    $zip=[IO.Compression.ZipFile]::Open("$tmp\test.apk",'Update')
    try{[IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip,"$tmp\dex\classes.dex",'classes.dex')|Out-Null}finally{$zip.Dispose()}
    & "$build\zipalign.exe" 4 "$tmp\test.apk" "$tmp\aligned.apk"
    if($LASTEXITCODE){throw 'align test'}
    & ./android/Sign.ps1 $build "$tmp\aligned.apk" "$tmp\signed.apk"
    adb install --no-incremental -r "$tmp\signed.apk"
    if($LASTEXITCODE){throw 'install test'}
}
if($Account){
    adb shell pm grant org.zvonilka.app android.permission.POST_NOTIFICATIONS
    $result=adb shell am instrument -w -e account true org.zvonilka.test/org.zvonilka.app.AudioProbe
    $result
    if (!($result -match 'INSTRUMENTATION_CODE: -1')){throw 'Account test failed'}
    return
}
$exe="$env:CARGO_TARGET_DIR\x86_64-pc-windows-msvc\release\examples\android_call.exe"
$p=Start-Process -PassThru -WindowStyle Hidden -FilePath $exe -ArgumentList """$tmp\invite""","""$tmp\assets\test.pcm""","$Count" -RedirectStandardOutput "$tmp\metrics.log" -RedirectStandardError "$tmp\errors.log"
try {
    for ($i=0; $i -lt 50 -and !(Test-Path "$tmp\invite"); $i++){Start-Sleep -Milliseconds 100}
    $invite=[IO.File]::ReadAllText("$tmp\invite")
    $result=adb shell am instrument -w -e invite $invite -e mode $Mode -e count $Count org.zvonilka.test/org.zvonilka.app.AudioProbe
    $result -notmatch 'zv5_'
    if (!($result -match 'INSTRUMENTATION_CODE: -1')){throw 'Android failed'}
    if (!$p.WaitForExit(5000) -or $p.ExitCode -ne 0){throw 'Windows failed'}
}finally{
    if(!$p.HasExited){$p.Kill()}
    Get-Content "$tmp\metrics.log","$tmp\errors.log"
    if(Test-Path "$tmp\invite"){Remove-Item -LiteralPath "$tmp\invite"}
}
