# Recompile after adding nxraw, tools and their sources to the bundle.
$ErrorActionPreference = "Stop"
$compiler = Join-Path ${env:ProgramFiles(x86)} "Inno Setup 6\ISCC.exe"
if (!(Test-Path $compiler)) {
    choco install innosetup --yes --no-progress
    if ($LASTEXITCODE) { throw "Installing the setup compiler failed" }
}
$script = Get-ChildItem "apps/workstation/.nsh/out/*.iss" | Select-Object -First 1
if (!$script) { throw "Missing setup script" }
$source = (Get-Content $script.FullName -Raw).Replace("CloseApplications=force", "CloseApplications=yes")
# Never delete an entire directory chosen by the user during an upgrade.
$source = $source -replace '(?ms)^\[InstallDelete\].*?(?=^\[Files\])', ''
Set-Content $script.FullName $source -Encoding utf8BOM
& $compiler /Qp "/O$PWD\dist" /Fworkstation-setup $script.FullName
if ($LASTEXITCODE) { throw "Failed to compile the full installer" }
$folder = Join-Path $env:RUNNER_TEMP "Studio trial"
$setup = Join-Path $PWD "dist\workstation-setup.exe"
$argsSilent = "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP-"
$install = Start-Process $setup -ArgumentList "$argsSilent /DIR=""$folder""" -Wait -PassThru
if ($install.ExitCode) { throw "Install failed" }
foreach ($name in "Imaging workstation.exe", "nxraw.exe", "nxexport.exe", "nxcalib.exe", "nxraw-source\COPYING.LESSER") {
    if (!(Test-Path (Join-Path $folder $name))) { throw "Missing $name" }
}
python .github/scripts/verify-desktop.py "$folder"
if ($LASTEXITCODE) { throw "Packaged export failed" }
Set-Content (Join-Path $folder "unrelated.txt") "keep"
$upgrade = Start-Process $setup -ArgumentList "$argsSilent /DIR=""$folder""" -Wait -PassThru
if ($upgrade.ExitCode -or (Get-Content (Join-Path $folder "unrelated.txt")) -ne "keep") {
    throw "In-place install did not preserve local files"
}
$uninstaller = Get-ChildItem "$folder\unins*.exe" | Select-Object -First 1
$uninstall = Start-Process $uninstaller.FullName -ArgumentList $argsSilent -Wait -PassThru
if ($uninstall.ExitCode) { throw "Uninstall failed" }
Start-Sleep -Seconds 3
$left = @(Get-ChildItem $folder -Force)
if ($left.Count -ne 1 -or $left[0].Name -ne "unrelated.txt") { throw "Unexpected files after uninstall" }
if (Test-Path "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\Imaging workstation.lnk") {
    throw "Stale application shortcut"
}
