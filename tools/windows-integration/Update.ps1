# Embedded in the workstation. The application supplies only verified, signed
# catalog entries. Paths never enter the PowerShell command text.
$ErrorActionPreference = 'Stop'
function Open-VerifiedInstaller([string]$Path, [string]$Digest, [string]$Publisher) {
    if ($Digest -notmatch '^[0-9a-f]{64}$' -or $Publisher -notmatch '^[0-9a-f]{64}$' -or
        [IO.Path]::GetFileName($Path) -cne ($Digest + '.exe') -or
        [IO.Path]::GetFileName([IO.Path]::GetDirectoryName($Path)) -ne 'signed-updates') {
        throw 'Unexpected installer location'
    }
    $lock = [IO.File]::Open($Path, 'Open', 'Read', 'Read')
    $hash = [Security.Cryptography.SHA256]::Create()
    try {
        $actual = [BitConverter]::ToString($hash.ComputeHash($lock)).Replace('-','')
        if ($actual -ne $Digest) { throw 'Unexpected package digest' }
        $sign = Microsoft.PowerShell.Security\Get-AuthenticodeSignature -LiteralPath $Path
        if ($sign.Status -ne 'Valid' -or !$sign.SignerCertificate) { throw 'Untrusted package' }
        $id = [BitConverter]::ToString($hash.ComputeHash($sign.SignerCertificate.RawData)).Replace('-','')
        if ($id -ne $Publisher) { throw 'Unexpected publisher' }
        return $lock
    } catch {
        $lock.Dispose()
        throw
    } finally {
        $hash.Dispose()
    }
}
function Invoke-WorkstationInstaller([string]$Path) {
    $parameters = '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP- /NOCLOSEAPPLICATIONS /NORESTARTAPPLICATIONS'
    $process = Start-Process -FilePath $Path -ArgumentList $parameters -PassThru -Wait
    return $process.ExitCode
}
function Start-WorkstationUpdate {
    $current = $null
    $replacement = $null
    try {
        $parent = [Diagnostics.Process]::GetProcessById([int]$env:ZNSH_WAIT_PID)
        $current = Open-VerifiedInstaller $env:ZNSH_CURRENT_PATH $env:ZNSH_CURRENT_DIGEST $env:ZNSH_CERTIFICATE
        $replacement = Open-VerifiedInstaller $env:ZNSH_NEW_PATH $env:ZNSH_NEW_DIGEST $env:ZNSH_CERTIFICATE
        [Console]::WriteLine('VERIFIED')
        [Console]::Out.Flush()
        if (!$parent.WaitForExit(900000)) { return 10 }
        if ([DateTimeOffset]::UtcNow.ToUnixTimeSeconds() -ge [long]$env:ZNSH_CATALOG_EXPIRY) { return 11 }
        $code = Invoke-WorkstationInstaller $env:ZNSH_NEW_PATH
        if ($code -eq 0) { return 0 }
        if ((Invoke-WorkstationInstaller $env:ZNSH_CURRENT_PATH) -eq 0) { return 12 }
        return 13
    } finally {
        if ($current) { $current.Dispose() }
        if ($replacement) { $replacement.Dispose() }
    }
}
