# Turns on Windows Hypervisor Platform, the optional feature through which
# OpenVMM runs each session's Linux VM, for the installer's choice to turn
# it on. It needs an administrator, as the installer is. It never restarts
# Windows; the installer asks you to.
#
#   sessions.ps1 -Action enable   exit 0: on; 3010: Windows must restart
#                                 to finish; 1: it can't be turned on
#   sessions.ps1 -Action status   exit 0: on; 2: off; 1: Windows doesn't say
param(
    [Parameter(Mandatory = $true)][ValidateSet('enable', 'status')][string]$Action
)
$ErrorActionPreference = 'Stop'
try {
    $f = Get-WindowsOptionalFeature -Online -FeatureName HypervisorPlatform
} catch {
    "Windows can't say whether Windows Hypervisor Platform is on: $_"
    exit 1
}
if (-not $f) {
    "this Windows has no Windows Hypervisor Platform"
    exit 1
}
if ($Action -eq 'status') {
    "Windows Hypervisor Platform: $($f.State)"
    if ($f.State -eq 'Enabled') { exit 0 } else { exit 2 }
}
switch ($f.State) {
    'Enabled' { "Windows Hypervisor Platform is on already"; exit 0 }
    'EnablePending' { "Windows Hypervisor Platform is on once Windows restarts"; exit 3010 }
}
try {
    $r = Enable-WindowsOptionalFeature -Online -FeatureName HypervisorPlatform -All -NoRestart -WarningAction SilentlyContinue
} catch {
    "couldn't turn on Windows Hypervisor Platform: $_"
    exit 1
}
if ($r.RestartNeeded) {
    "turned on Windows Hypervisor Platform; Windows restarts to finish"
    exit 3010
}
"turned on Windows Hypervisor Platform"
exit 0
