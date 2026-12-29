$ErrorActionPreference = 'Stop'
$sdk = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\makeappx.exe" |
    Sort-Object { [version]$_.Directory.Parent.Name } -Descending | Select-Object -First 1
if (!$sdk) { throw 'Install the Windows SDK to build an MSIX.' }

[xml]$manifest = Get-Content packaging/AppxManifest.xml -Raw
$package = $manifest.Package
$kind = 'Test'
if ($env:STORE_NAME -or $env:STORE_PUBLISHER -or $env:STORE_PUBLISHER_DISPLAY_NAME) {
    if (!$env:STORE_NAME -or !$env:STORE_PUBLISHER -or !$env:STORE_PUBLISHER_DISPLAY_NAME) {
        throw 'Set all three Store identity values from Partner Center.'
    }
    $package.Identity.SetAttribute('Name', $env:STORE_NAME)
    $package.Identity.SetAttribute('Publisher', $env:STORE_PUBLISHER)
    $package.Properties.PublisherDisplayName = $env:STORE_PUBLISHER_DISPLAY_NAME
    $kind = 'Store'
}
# The Store requires a nonzero major version and reserves the fourth field.
$version = "1.0.$([int]$env:GITHUB_RUN_NUMBER).0"
$package.Identity.SetAttribute('Version', $version)
$manifest.Save("$PWD\target\bundle\AppxManifest.xml")
$msix = "$PWD\target\installers\Minnow-$kind-$version-x64.msix"
& $sdk.FullName pack /d target\bundle /p $msix /o
if ($LASTEXITCODE) { throw 'MSIX packaging failed' }
& $sdk.FullName unpack /p $msix /d target\unpacked /o
if ($LASTEXITCODE) { throw 'MSIX unpacking failed' }
foreach ($name in 'bin\minnow.exe','share\licenses\Minnow.txt','Assets\Logo150.png') {
    if ((Get-FileHash "target\bundle\$name").Hash -ne (Get-FileHash "target\unpacked\$name").Hash) {
        throw "MSIX content mismatch for $name"
    }
}

# Only trust a temporary test certificate on a disposable GitHub runner.
# The upload stays unsigned for Microsoft to sign after certification.
if ($env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or $kind -ne 'Test') { return }
$test = Join-Path $env:RUNNER_TEMP 'Minnow-Test.msix'
Copy-Item $msix $test
$cert = New-SelfSignedCertificate -Type CodeSigningCert -Subject $package.Identity.Publisher -CertStoreLocation Cert:\CurrentUser\My
try {
    & "$($sdk.DirectoryName)\signtool.exe" sign /fd SHA256 /sha1 $cert.Thumbprint $test
    if ($LASTEXITCODE) { throw 'Test copy signing failed' }
    $public = Export-Certificate -Cert $cert -FilePath "$test.cer"
    $trust = Import-Certificate -FilePath $public.FullName -CertStoreLocation Cert:\LocalMachine\TrustedPeople
    Add-AppxPackage -Path $test
    $installed = Get-AppxPackage -Name Minnow.LocalTest
    if (!$installed -or $installed.Version -ne $version) { throw 'MSIX installation failed' }
    $env:GSK_RENDERER = 'cairo'
    $env:G_DEBUG = 'fatal-criticals'
    $app = Start-Process "$($installed.InstallLocation)\bin\minnow.exe" -ArgumentList '--check-install' -PassThru
    if (!$app.WaitForExit(90000)) { $app.Kill(); throw 'MSIX startup timed out' }
    if ($app.ExitCode -ne 0) { throw "MSIX startup failed with exit code $($app.ExitCode)" }
} finally {
    if ($installed) { Remove-AppxPackage -Package $installed.PackageFullName -ErrorAction Continue }
    if ($trust) { Remove-Item -LiteralPath $trust.PSPath }
    Remove-Item -LiteralPath $cert.PSPath -DeleteKey
}
