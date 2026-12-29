$ErrorActionPreference = 'Stop'
$compiler = "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe"
if (!(Test-Path $compiler)) {
    choco install innosetup -y --no-progress
    if ($LASTEXITCODE) { throw 'Inno Setup installation failed' }
}
$version = (Get-Content Cargo.toml | Select-String '^version = "([^"]+)"').Matches[0].Groups[1].Value
& $compiler /Qp "/DVersion=$version" packaging\installer.iss
if ($LASTEXITCODE) { throw 'Inno Setup failed' }
$setup = (Get-Item "target\installers\Minnow-$version-Windows-x64-Setup.exe").FullName
foreach ($file in $setup, "target\bundle\bin\minnow.exe") {
    $info = (Get-Item $file).VersionInfo
    # Inno Setup pads its fixed-length version strings with spaces.
    if ($info.ProductName.TrimEnd() -ne 'Minnow' -or $info.ProductVersion.TrimEnd() -ne $version) {
        throw "Unexpected product metadata in $file ($($info.ProductName), $($info.ProductVersion))"
    }
}
$folder = Join-Path $env:RUNNER_TEMP 'Minnow Install Test'
function Invoke-CheckedProgram($program, $arguments) {
    $proc = Start-Process -FilePath $program -ArgumentList $arguments -PassThru
    if (!$proc.WaitForExit(90000)) { $proc.Kill(); throw "Timed out running $program" }
    if ($proc.ExitCode -ne 0) { throw "$program failed with exit code $($proc.ExitCode)" }
}
# Exercise install, upgrade and removal without MSYS2 on the runtime search path.
$env:Path = "$env:WINDIR\System32;$env:WINDIR"
$env:GSK_RENDERER = 'cairo'
$env:G_DEBUG = 'fatal-criticals'
Set-Location $env:RUNNER_TEMP
foreach ($attempt in 1..2) {
    Invoke-CheckedProgram $setup "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /DIR=`"$folder`""
    Invoke-CheckedProgram "$folder\bin\minnow.exe" '--check-install'
}
Invoke-CheckedProgram "$folder\unins000.exe" '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART'
if (Test-Path "$folder\bin\minnow.exe") { throw 'Uninstall did not remove Minnow' }
