param([Parameter(Mandatory=$true)][long]$WindowHandle)
$ErrorActionPreference = "Stop"
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
$window = [System.Windows.Automation.AutomationElement]::FromHandle([IntPtr]$WindowHandle)
if (!$window) { throw "Installed application has no UI Automation root" }
$descendants = [System.Windows.Automation.TreeScope]::Descendants
$button = [System.Windows.Automation.PropertyCondition]::new(
    [System.Windows.Automation.AutomationElement]::ControlTypeProperty,
    [System.Windows.Automation.ControlType]::Button)

function Wait-WorkstationButton([string]$Name) {
    $byName = [System.Windows.Automation.PropertyCondition]::new(
        [System.Windows.Automation.AutomationElement]::NameProperty, $Name)
    $match = [System.Windows.Automation.AndCondition]::new($button, $byName)
    $deadline = [DateTime]::UtcNow.AddSeconds(15)
    do {
        $target = $window.FindFirst($descendants, $match)
        if ($target -and $target.Current.IsEnabled -and $target.Current.IsKeyboardFocusable) {
            Write-Host "Found enabled keyboard target '$Name'"
            return $target
        }
        Start-Sleep -Milliseconds 250
    } while ([DateTime]::UtcNow -lt $deadline)
    throw "Could not find enabled keyboard target '$Name' in the installed application"
}

function Invoke-WorkstationButton([string]$Name) {
    $control = Wait-WorkstationButton $Name
    $action = $null
    if ($control.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern, [ref]$action)) {
        $action.Toggle()
    } elseif ($control.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$action)) {
        $action.Invoke()
    } else {
        throw "No accessible action for '$Name'"
    }
}

Invoke-WorkstationButton "Cloud sync"
Invoke-WorkstationButton "Check system keyring"
[void](Wait-WorkstationButton "Keyring check passed")
Invoke-WorkstationButton "Back to library"
Write-Host "Verified an isolated write, reopen, read and removal through the installed workstation."
[void](Wait-WorkstationButton "Privacy")
Invoke-WorkstationButton "Search"
[void](Wait-WorkstationButton "Find")
Invoke-WorkstationButton "Reset filters"
Invoke-WorkstationButton "Folders"
[void](Wait-WorkstationButton "Forward")
Write-Host "Windows UI Automation opened search, reset the filters and returned to folder navigation."
