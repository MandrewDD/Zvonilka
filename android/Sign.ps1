param([string]$Tools,[string]$Unsigned,[string]$Apk)
$ErrorActionPreference='Stop'
# Windows DPAPI under the current account. Never put the keystore in the project.
$dir=Join-Path $env:LOCALAPPDATA 'Zvonilka-Rust\android-signing'
New-Item -ItemType Directory -Force $dir|Out-Null
$key=Join-Path $dir 'release.p12'
$protected=Join-Path $dir 'pass.dpapi'
if (!(Test-Path $protected)) {
    if (Test-Path $key) {throw 'Restore the password of the existing signing key'}
    $random=[Security.Cryptography.RandomNumberGenerator]::GetBytes(32)
    $secure=ConvertTo-SecureString -AsPlainText -Force -String ([Convert]::ToBase64String($random))
    $secure|ConvertFrom-SecureString|Set-Content -LiteralPath $protected
}
$secure=Get-Content -LiteralPath $protected|ConvertTo-SecureString
$env:ZV_SIGN_PASS=([PSCredential]::new('release',$secure)).GetNetworkCredential().Password
try {
    if (!(Test-Path $key)) {
        & "$env:JAVA_HOME\bin\keytool.exe" -genkeypair -keystore $key -storetype PKCS12 -alias zvonilka -storepass:env ZV_SIGN_PASS -keypass:env ZV_SIGN_PASS -keyalg RSA -keysize 3072 -validity 12000 -dname 'CN=Zvonilka Android'
        if ($LASTEXITCODE){throw 'signing key'}
    }
    & "$env:JAVA_HOME\bin\java.exe" -jar "$Tools\lib\apksigner.jar" sign --ks $key --ks-key-alias zvonilka --ks-pass env:ZV_SIGN_PASS --out $Apk $Unsigned
    if ($LASTEXITCODE){throw 'signing'}
} finally { Remove-Item Env:ZV_SIGN_PASS }
& "$env:JAVA_HOME\bin\java.exe" -jar "$Tools\lib\apksigner.jar" verify --verbose $Apk
if ($LASTEXITCODE){throw 'verify'}
