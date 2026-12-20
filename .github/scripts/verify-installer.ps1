param([switch]$IntegrationOnly)
# Recompile after adding nxraw, tools and their sources to the bundle.
$ErrorActionPreference = "Stop"
$compiler = Join-Path ${env:ProgramFiles(x86)} "Inno Setup 6\ISCC.exe"
if (!(Test-Path $compiler)) {
    choco install innosetup --yes --no-progress
    if ($LASTEXITCODE) { throw "Installing the setup compiler failed" }
}
$bundle = Join-Path $PWD "apps/workstation/.nsh/out/Imaging workstation"
if ($IntegrationOnly) {
    New-Item -Path $bundle, "dist" -ItemType Directory -Force | Out-Null
    Copy-Item "$env:WINDIR\System32\where.exe" "$bundle\Imaging workstation.exe"
    Set-Content "$bundle\..\Trial.iss" @"
[Setup]
AppName=Workstation trial
AppVersion=1
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
DefaultDirName={localappdata}\Trial
[Files]
Source: "$bundle\*"; DestDir: "{app}"
"@
}
& .\tools\windows-integration\BuildThumbnail.cmd "$bundle"
if ($LASTEXITCODE) { throw "Building the thumbnail handler failed" }
$csc = "$env:WINDIR\Microsoft.NET\Framework64\v4.0.30319\csc.exe"
& $csc /nologo /target:winexe /platform:x64 "/out:$bundle\NxViewBridge.exe" "$PWD\tools\windows-integration\NxViewBridge.cs"
if ($LASTEXITCODE) { throw "Building the COM server failed" }
$script = Get-ChildItem "apps/workstation/.nsh/out/*.iss" | Select-Object -First 1
if (!$script) { throw "Missing setup script" }
$source = (Get-Content $script.FullName -Raw).Replace("CloseApplications=force", "CloseApplications=yes")
# Never delete an entire directory chosen by the user during an upgrade.
$source = $source -replace '(?ms)^\[InstallDelete\].*?(?=^\[Files\])', ''
$source += [Environment]::NewLine + (Get-Content tools/windows-integration/Integration.iss -Raw)
Set-Content $script.FullName $source -Encoding utf8BOM
& $compiler /Qp "/O$PWD\dist" /Fworkstation-setup $script.FullName
if ($LASTEXITCODE) { throw "Failed to compile the full installer" }
$folder = Join-Path $env:RUNNER_TEMP "Studio trial"
$setup = Join-Path $PWD "dist\workstation-setup.exe"
$argsSilent = "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP-"
Copy-Item tools/windows-integration/Install-Workstation.cmd dist/
& .\dist\Install-Workstation.cmd /s "$folder"
if ($LASTEXITCODE) { throw "Install failed" }
$handler = '\ShellEx\{e357fccd-a995-4576-b01f-234630154e96}'
$thumbnail = "HKCU:\Software\Classes\.nefx$handler"
$existing = "HKCU:\Software\Classes\.nrw$handler"
$another = "{5d9170ea-6d23-4de2-a409-c7bafff0153a}"
if (Test-Path $existing) { throw "Expected a fresh runner for association tests" }
New-Item -Path $existing -Force | Out-Null
Set-Item -Path $existing -Value $another
$registrations = @(
    'HKCU:\Software\Classes\CLSID\{b74e9110-064b-4787-9219-5afe65fc7ba2}\InprocServer32',
    'HKCU:\Software\Classes\Directory\shell\ZnshWorkstation\command',
    'HKCU:\Software\Classes\SystemFileAssociations\image\shell\ZnshWorkstation\command',
    'HKCU:\Software\Classes\NxView.Application\CLSID',
    'HKCU:\Software\Classes\CLSID\{2f84405b-c124-4414-8e96-e9f214099701}\LocalServer32'
)
foreach ($key in $registrations) {
    if (Test-Path $key) { throw "Integration was enabled by default" }
}
if (!$IntegrationOnly) {
    foreach ($name in "Imaging workstation.exe", "nxraw.exe", "nxexport.exe", "nxcalib.exe", "nxraw-source\COPYING.LESSER") {
        if (!(Test-Path (Join-Path $folder $name))) { throw "Missing $name" }
    }
    python .github/scripts/verify-desktop.py "$folder"
    if ($LASTEXITCODE) { throw "Packaged export failed" }
    $library = Join-Path $env:RUNNER_TEMP "Trial library"
    New-Item -ItemType Directory $library | Out-Null
    $time = [System.Diagnostics.Stopwatch]::StartNew()
    $ui = Start-Process "$folder\Imaging workstation.exe" -ArgumentList "--znsh-open ""$library""" -PassThru
    try {
        while ($ui.MainWindowHandle -eq 0 -and $time.ElapsedMilliseconds -lt 15000) {
            if ($ui.HasExited) { throw "Workstation exited at launch" }
            Start-Sleep -Milliseconds 50
            $ui.Refresh()
        }
        if (!$ui.MainWindowHandle) { throw "No visible window" }
        Write-Host "First Windows window in $($time.ElapsedMilliseconds) ms (target 4000 ms)"
        while (!(Test-Path "$library\.znsh\library.db") -and $time.ElapsedMilliseconds -lt 20000) {
            if ($ui.HasExited) { throw "Workstation closed unexpectedly" }
            Start-Sleep -Milliseconds 100
        }
        if (!(Test-Path "$library\.znsh\library.db")) { throw "Requested library did not open" }
        # Use Windows PowerShell for the system .NET Framework automation client.
        & powershell.exe -NoProfile -NonInteractive -File "$PSScriptRoot/verify-accessibility.ps1" -WindowHandle ($ui.MainWindowHandle.ToInt64())
        if ($LASTEXITCODE) { throw "Installed UI Automation check failed" }
        $forward = Start-Process "$folder\Imaging workstation.exe" -ArgumentList "--znsh-open ""$library""" -PassThru
        if (!$forward.WaitForExit(10000) -or $forward.ExitCode -or $ui.HasExited) {
            if (!$forward.HasExited) { $forward.Kill() }
            throw "Expected a single running workstation"
        }
    } finally {
        if (!$ui.HasExited) {
            [void]$ui.CloseMainWindow()
            if (!$ui.WaitForExit(5000)) { $ui.Kill(); $ui.WaitForExit() }
        }
    }
}
Set-Content (Join-Path $folder "unrelated.txt") "keep"
$upgrade = Start-Process $setup -ArgumentList "$argsSilent /TASKS=""explorer,automation,thumbnails"" /DIR=""$folder""" -Wait -PassThru
if ($upgrade.ExitCode -or (Get-Content (Join-Path $folder "unrelated.txt")) -ne "keep") {
    throw "In-place install did not preserve local files"
}
foreach ($key in $registrations) {
    if (!(Test-Path $key)) { throw "Missing $key" }
    $value = (Get-Item $key).GetValue("")
    if ($key.EndsWith("\command") -and $value -ne """$folder\Imaging workstation.exe"" --znsh-open ""%1""") { throw $value }
    if ($key.EndsWith("\LocalServer32") -and $value -ne """$folder\NxViewBridge.exe""") { throw $value }
}
if ((Get-Item $existing).GetValue("") -ne $another) { throw "Replaced a previous handler" }
if ((Get-Item $thumbnail).GetValue("") -ne "{b74e9110-064b-4787-9219-5afe65fc7ba2}") {
    throw "Expected the optional NEFX handler"
}
& "$env:RUNNER_TEMP\ThumbnailSmoke.exe"
if ($LASTEXITCODE) { throw "Thumbnail provider test failed at step $LASTEXITCODE" }
# The user may switch to another handler before uninstall.
Set-Item -Path $thumbnail -Value $another
$automation = Start-Process "$folder\NxViewBridge.exe" -ArgumentList "--self-test" -PassThru
if (!$automation.WaitForExit(30000) -or $automation.ExitCode) { throw "COM smoke failed $($automation.ExitCode)" }
$uninstaller = Get-ChildItem "$folder\unins*.exe" | Select-Object -First 1
$uninstall = Start-Process $uninstaller.FullName -ArgumentList $argsSilent -Wait -PassThru
if ($uninstall.ExitCode) { throw "Uninstall failed" }
Start-Sleep -Seconds 3
$left = @(Get-ChildItem $folder -Force)
if ($left.Count -ne 1 -or $left[0].Name -ne "unrelated.txt") { throw "Unexpected files after uninstall" }
if (Test-Path "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\Imaging workstation.lnk") {
    throw "Stale application shortcut"
}
foreach ($key in $registrations) {
    if (Test-Path $key) { throw "Stale $key after uninstall" }
}

foreach ($association in $existing, $thumbnail) {
    if ((Get-Item $association).GetValue("") -ne $another) { throw "Uninstall removed a third-party handler" }
    Remove-Item -Path $association
}
$nef = "HKCU:\Software\Classes\.nef$handler"
if ((Test-Path $nef) -and (Get-Item $nef).GetValue("") -eq "{b74e9110-064b-4787-9219-5afe65fc7ba2}") {
    throw "Uninstall left an orphaned thumbnail association"
}
