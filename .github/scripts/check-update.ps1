# Exercise the production verifier with an unsigned package and check the
# rollback decision separately from platform trust and process launching.
$ErrorActionPreference = "Stop"
. "$PSScriptRoot\..\..\tools\windows-integration\Update.ps1"

$folder = Join-Path $env:RUNNER_TEMP "signed-updates"
New-Item -ItemType Directory -Force $folder | Out-Null
$inputFile = Join-Path $env:RUNNER_TEMP "unsigned.exe"
Set-Content -LiteralPath $inputFile -Value "Disposable update test"
$hash = (Get-FileHash $inputFile -Algorithm SHA256).Hash.ToLowerInvariant()
$fixture = Join-Path $folder "$hash.exe"
Copy-Item $inputFile $fixture
$refused = $false
try {
    $file = Open-VerifiedInstaller $fixture $hash ("a" * 64)
    $file.Dispose()
} catch {
    $refused = $true
}
if (!$refused) { throw "Accepted an unsigned installer" }
Remove-Item $fixture

function Open-VerifiedInstaller { return [IO.MemoryStream]::new() }
function Invoke-WorkstationInstaller([string]$Path) {
    $script:invocations.Add($Path)
    if ($Path -eq "current") { return 0 }
    return $script:code
}
$env:ZNSH_CURRENT_PATH = "current"
$env:ZNSH_NEW_PATH = "new"
$script:invocations = [Collections.Generic.List[string]]::new()
foreach ($case in "failed", "success", "expired") {
    $script:invocations.Clear()
    $script:code = if ($case -eq "failed") { 2 } else { 0 }
    $env:ZNSH_CATALOG_EXPIRY = if ($case -eq "expired") { "1" } else { "4102444800" }
    $parent = Start-Process -FilePath "$env:WINDIR\System32\WindowsPowerShell\v1.0\powershell.exe" -ArgumentList "-NoProfile -NonInteractive -Command Start-Sleep -Seconds 1" -PassThru
    $env:ZNSH_WAIT_PID = $parent.Id
    $result = Start-WorkstationUpdate
    $order = $script:invocations -join ","
    if ($case -eq "failed" -and ($result -ne 12 -or $order -ne "new,current")) { throw "Rollback failed" }
    if ($case -eq "success" -and ($result -ne 0 -or $order -ne "new")) { throw "Unexpected rollback" }
    if ($case -eq "expired" -and ($result -ne 11 -or $order)) { throw "Expired manifest" }
}
