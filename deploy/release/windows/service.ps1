# Sets 6529 AI up to run in the background for the user who installs it,
# with the updater beside it, or takes both down. The installer runs it,
# elevated, as that user, or as SYSTEM when the updater installs a newer
# release:
#
#   service.ps1 -Action install [-Placement alone|validator] [-Engines vulkan|cpu|auto] [-NoStart 0|1]
#               [-ForSid SID -ForData LOCALAPPDATA] [-App FOLDER]
#   service.ps1 -Action check [-App FOLDER] [-Report FILE]
#   service.ps1 -Action stop [-App FOLDER]
#   service.ps1 -Action stop-service
#   service.ps1 -Action uninstall
#
# -App names the install folder; unless given, it is the folder above this
# script's. Setup runs its own copy of this script, from its temporary
# folder, with -App: it runs no script that the install folder holds,
# which may be an earlier release's.
#
# check exits 1, and writes why into FILE, when an account other than
# SYSTEM, the administrators and TrustedInstaller could change what runs
# from the folder: the folder or anything in it, or a folder above it.
# Each must be owned by one of them, and no other account may write to
# it, delete it or change its permissions; a folder above may still let
# others add folders of their own, as C:\ does. A link or junction on the
# way fails, as does a folder that isn't on a fixed disk of this computer.
# For a folder not made yet, the nearest one above it must pass as the
# folder itself would, since what Setup makes inherits its permissions.
# Program Files passes. Setup runs check before it changes anything, and
# install runs it again once the files are in; install registers no task
# for a folder that fails.
#
# install writes 6529-ai.toml beside the programs from the installer's
# choices when it is missing, and keeps it when it is there. It then
# registers the scheduled task "\6529 AI\Service", which starts 6529-ai.exe
# at every boot as this user, logged on or not (logon type S4U), with no
# window, and starts it unless -NoStart 1. For an administrator's account,
# Windows runs such a task with the account's full token whatever its run
# level; 6529-ai.exe then starts itself again with a normal user's token,
# at medium integrity (crates/ai-service/src/lower.rs).
#
# The -For parameters name the account that started Setup, when an
# administrator approved Setup for it at Windows' prompt, so Setup runs as
# that administrator: the service, the icon and the data folder are that
# account's. Windows lets only an account itself register an S4U task, and
# only an administrator's, so that account's task runs only while it is
# signed in (logon type Interactive), from its sign-in, through
# bin\6529-ai-tray.exe service, which shows no console window.
#
# The data folder is the user's %LOCALAPPDATA%\6529-ai, where 6529-ai-cli
# finds it, and the service's log is logs\6529-ai.log in it. -Engines auto
# takes Vulkan when Windows lists a GPU with its maker's driver and the
# Vulkan loader is there, by the installer's rule, else the CPU engines.
#
# When 6529 AI is in its own folder in Program Files, install also sets the
# updater up (docs/updates.md, section 8.2): its own copy of 6529-ai-cli.exe
# in "Program Files\6529 AI Updater", its folder %ProgramData%\6529-ai-updater
# that only SYSTEM and the administrators may change, install.json there
# naming the user and the data folder, and the task "\6529 AI\Update", run
# as SYSTEM 5 minutes after boot and every 15 minutes. The user may start
# that task, for Update now. Run as SYSTEM, install takes the user and the
# data folder from install.json.
#
# install also adds an inbound rule to Windows Defender Firewall, in the
# group "6529 AI", for kubo\ipfs.exe, so IPFS peers reach Kubo while IPFS is
# on; uninstall removes it.
#
# install registers the task "\6529 AI\Tray" too, which starts
# bin\6529-ai-tray.exe, the tray icon (crates/ai-tray), in the user's own
# session at each sign-in, and starts it now when the user is signed in.
# The icon stops and starts the service through 6529-ai-cli, as the user,
# without elevation. 6529-ai-cli start runs "\6529 AI\Service", which
# install lets the user read, run and end. 6529-ai-cli stop runs the task
# "\6529 AI\Stop", which install registers as SYSTEM and lets the user
# run: it runs stop-service, which ends "\6529 AI\Service" and the
# programs of this folder it ran, and leaves the tray icon and the
# command line. The task holds that code itself, as an encoded command,
# so it runs no file of the install folder. The user can't end those
# programs: for an administrator's
# account the S4U task starts 6529-ai.exe with the administrators' token,
# at high integrity, and that process, which the user's own programs may
# not end, waits while its lowered copy runs the service.
#
# stop ends every program of this folder, for Setup to replace them;
# install starts the tray icon again when it is done.
param(
    [Parameter(Mandatory = $true)][ValidateSet('install', 'check', 'stop', 'stop-service', 'uninstall')][string]$Action,
    [ValidateSet('alone', 'validator')][string]$Placement = 'alone',
    [ValidateSet('vulkan', 'cpu', 'auto')][string]$Engines = 'auto',
    [ValidateSet('0', '1')][string]$NoStart = '0',
    [string]$ForSid = '',
    [string]$ForData = '',
    [string]$App = '',
    [string]$Report = ''
)
$ErrorActionPreference = 'Stop'
if (-not $App) { $App = Split-Path -Parent $PSScriptRoot }
$App = [IO.Path]::GetFullPath($App)
if ($App.Length -gt 3) { $App = $App.TrimEnd('\') }
$Folder = '\6529 AI\'
$UpdaterBin = Join-Path $env:ProgramFiles '6529 AI Updater'
$UpdaterDir = Join-Path $env:ProgramData '6529-ai-updater'
$Record = Join-Path $UpdaterDir 'install.json'
$System = 'S-1-5-18'
$Admins = 'S-1-5-32-544'
$Me = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value

# The account that started Setup, from -ForSid and -ForData: its name,
# SID and data folder, or $null for none, or for one Windows doesn't know.
# A program that account ran wrote both, so they are its word: the name
# comes from the SID, and the data folder must be in the SID's profile,
# else the profile's AppData\Local is taken.
function Resolve-For {
    if (-not $ForSid -or $Me -eq $System) { return $null }
    try {
        $sid = [Security.Principal.SecurityIdentifier]$ForSid
        if ($sid.Value -eq $Me) { return $null }
        $name = $sid.Translate([Security.Principal.NTAccount]).Value
        $prof = (Get-ItemProperty -LiteralPath "HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList\$($sid.Value)").ProfileImagePath
    } catch {
        Write-Warning "Setup was started by $ForSid, which Windows doesn't know as an account with a profile ($_); setting 6529 AI up for $env:USERNAME"
        return $null
    }
    $local = Join-Path $prof 'AppData\Local'
    if ($ForData) {
        $full = [IO.Path]::GetFullPath($ForData).TrimEnd('\')
        if ($full.StartsWith($prof.TrimEnd('\') + '\', [StringComparison]::OrdinalIgnoreCase)) { $local = $full }
    }
    return @{ User = $name; Sid = $sid.Value; Data = Join-Path $local '6529-ai' }
}

# Whose service this is: the user who installs; when SYSTEM runs this for
# the updater, the user install.json names; when Setup runs as an
# administrator who approved it for another account, that account.
$For = Resolve-For
if ($Me -eq $System -and (Test-Path -LiteralPath $Record)) {
    $rec = Get-Content -LiteralPath $Record -Raw | ConvertFrom-Json
    $User = $rec.user
    $UserSid = $rec.sid
    $Data = $rec.data_dir
} elseif ($For) {
    $User = $For.User
    $UserSid = $For.Sid
    $Data = $For.Data
} else {
    $User = "$env:USERDOMAIN\$env:USERNAME"
    $UserSid = $Me
    $Data = Join-Path $env:LOCALAPPDATA '6529-ai'
}
# Only the account itself may register its S4U task; for another account
# the task runs only while it is signed in.
$SignedInOnly = $UserSid -ne $Me -and $Me -ne $System

# The installer's rule (IsVulkanGpu in 6529-ai.iss): a working PCI display
# adapter whose driver isn't Microsoft's basic, render, Hyper-V or remote
# one, and the Vulkan loader in System32.
function Test-VulkanGpu {
    if (-not (Test-Path (Join-Path $env:SystemRoot 'System32\vulkan-1.dll'))) { return $false }
    $gpus = Get-CimInstance -ClassName Win32_VideoController -ErrorAction SilentlyContinue | Where-Object {
        $_.PNPDeviceID -like 'PCI\*' -and $_.ConfigManagerErrorCode -eq 0 -and $_.AdapterCompatibility -and
        $_.AdapterCompatibility -ne '(Standard display types)' -and $_.AdapterCompatibility -notlike 'Microsoft*' -and
        $_.Name -notmatch 'Basic Display|Basic Render|Remote Display|Hyper-V'
    }
    return [bool]$gpus
}

# Ends the service's task and the programs of this folder: every one, or
# with -ServiceOnly all but the tray icon and the command line, which may
# be what asked for the stop.
function Stop-6529([switch]$ServiceOnly) {
    foreach ($t in @(
        (Get-ScheduledTask -TaskPath $Folder -TaskName 'Service' -ErrorAction SilentlyContinue),
        # The task of 0.1.0-rc.1 and rc.2.
        (Get-ScheduledTask -TaskPath '\' -TaskName '6529 AI' -ErrorAction SilentlyContinue)
    )) {
        if ($t) { $t | Stop-ScheduledTask -ErrorAction SilentlyContinue }
    }
    # The service and the engines it started, by the folder they run from.
    $prefix = $App.TrimEnd('\') + '\'
    $spare = @('bin\6529-ai-tray.exe', 'bin\6529-ai-cli.exe') | ForEach-Object { Join-Path $App $_ }
    Get-Process | Where-Object {
        $_.Path -and $_.Path.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase) -and
        -not ($ServiceOnly -and $spare -contains $_.Path)
    } | Stop-Process -Force -ErrorAction SilentlyContinue
}

# Whether only SYSTEM and the administrators own and may change $p: no
# allowed entry for anyone else that carries a right to write, delete or
# change permissions.
function Test-Ours([string]$p) {
    # Setup runs Windows PowerShell even if its caller uses another
    # PowerShell version. Read the directory ACL as Get-Opening does so
    # the caller's module search path cannot select an incompatible cmdlet.
    $a = [IO.Directory]::GetAccessControl($p)
    $o = $a.GetOwner([Security.Principal.SecurityIdentifier]).Value
    if ($o -ne $System -and $o -ne $Admins) { return $false }
    $rules = $a.GetAccessRules($true, $true, [Security.Principal.SecurityIdentifier])
    $bad = @($rules | Where-Object { $_.AccessControlType -eq 'Allow' -and (([int]$_.FileSystemRights) -band 0x000D0156) } |
        ForEach-Object { $_.IdentityReference.Value } |
        Where-Object { $_ -ne $System -and $_ -ne $Admins })
    return $bad.Count -eq 0
}

$TrustedInstaller = 'S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464'
# Rights that let an account change a file or folder or what a folder
# holds: write data or add a file, append data or add a folder, write
# extended attributes, delete a child, write attributes, delete, change
# permissions, take ownership, and generic all and generic write.
$WriteRights = 0x500D0156
# On a folder above the install folder: delete a child, delete it, change
# its permissions or owner, and generic all. Adding a folder of one's own
# there, as C:\ lets anyone, changes nothing on the install folder's path.
$AboveRights = 0x100D0040

# The accounts an install folder may let change it: SYSTEM, the
# administrators, TrustedInstaller, the administrators' members, and the
# account this runs as when it is an administrator's, elevated.
function Get-Trusted {
    $t = @{ $System = 1; $Admins = 1; $TrustedInstaller = 1 }
    $id = [Security.Principal.WindowsIdentity]::GetCurrent()
    if (([Security.Principal.WindowsPrincipal]$id).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
        $t[$Me] = 1
    }
    try {
        foreach ($m in @(Get-LocalGroupMember -SID $Admins -ErrorAction Stop)) { if ($m.SID) { $t[$m.SID.Value] = 1 } }
    } catch { }
    return $t
}

function Get-AccountName([string]$sid) {
    try { return ([Security.Principal.SecurityIdentifier]$sid).Translate([Security.Principal.NTAccount]).Value } catch { return $sid }
}

# Why an account that isn't trusted could change $p, or $null: a link or
# junction, an owner who isn't trusted, or an allowed entry for another
# account with one of $Rights. -Inheritable counts entries that only what
# the folder holds inherits too.
function Get-Opening([string]$p, [int64]$Rights, [bool]$Inheritable, $Trusted) {
    try {
        # The attributes of $p itself, a link's too, not of what it points to.
        $attr = [IO.File]::GetAttributes($p)
        if ($attr -band [IO.FileAttributes]::ReparsePoint) { return "$p is a link or a junction" }
        $acl = if ($attr -band [IO.FileAttributes]::Directory) { [IO.Directory]::GetAccessControl($p) } else { [IO.File]::GetAccessControl($p) }
    } catch {
        return "$p can't be read: $($_.Exception.Message)"
    }
    $owner = $acl.GetOwner([Security.Principal.SecurityIdentifier]).Value
    if (-not $Trusted.ContainsKey($owner)) { return "$p is owned by $(Get-AccountName $owner)" }
    foreach ($r in $acl.GetAccessRules($true, $true, [Security.Principal.SecurityIdentifier])) {
        $sid = $r.IdentityReference.Value
        # CREATOR OWNER and OWNER RIGHTS stand for the owner, checked above.
        if ($r.AccessControlType -ne 'Allow' -or $Trusted.ContainsKey($sid) -or $sid -eq 'S-1-3-0' -or $sid -eq 'S-1-3-4') { continue }
        if (-not $Inheritable -and ($r.PropagationFlags -band [Security.AccessControl.PropagationFlags]::InheritOnly)) { continue }
        if (([int64]$r.FileSystemRights) -band $Rights) { return "$(Get-AccountName $sid) may change $p" }
    }
    return $null
}

# Why programs that run elevated or as SYSTEM can't run from the folder
# $p: each reason found, or none when it is safe (check, at the top).
function Test-InstallFolder([string]$p) {
    $faults = New-Object Collections.Generic.List[string]
    $full = [IO.Path]::GetFullPath($p)
    if ($full -notmatch '^[A-Za-z]:\\') { return @("$full is not on a disk of this computer") }
    $kind = (New-Object IO.DriveInfo ($full.Substring(0, 1))).DriveType
    if ($kind -ne 'Fixed') { return @("$full is on a drive of the kind $kind, not a fixed disk of this computer") }
    $full = $full.TrimEnd('\')
    if ($full.Length -le 2) { return @("$full\ is a drive's root") }
    $trusted = Get-Trusted
    # The drive's root, then each folder down to $full that is there.
    $have = @($full.Substring(0, 3))
    foreach ($part in $full.Substring(3).Split('\')) {
        $next = Join-Path $have[-1] $part
        try { $null = [IO.File]::GetAttributes($next) } catch { break }
        $have += $next
    }
    for ($i = 0; $i -lt $have.Count - 1; $i++) {
        $why = Get-Opening $have[$i] $AboveRights $false $trusted
        if ($why) { $faults.Add($why) }
    }
    $last = $have[-1]
    if ((Test-Path -LiteralPath $last -PathType Leaf)) { $faults.Add("$last is a file"); return $faults.ToArray() }
    $why = Get-Opening $last $WriteRights $true $trusted
    if ($why) { $faults.Add($why) }
    if ($last -ne $full -or $why) { return $faults.ToArray() }
    # The folder is there: everything in it, without following a link.
    $dirs = New-Object Collections.Generic.Queue[string]
    $dirs.Enqueue($full)
    while ($dirs.Count -and $faults.Count -lt 10) {
        foreach ($e in [IO.Directory]::GetFileSystemEntries($dirs.Dequeue())) {
            $why = Get-Opening $e $WriteRights $true $trusted
            if ($why) { $faults.Add($why) }
            elseif ([IO.File]::GetAttributes($e) -band [IO.FileAttributes]::Directory) { $dirs.Enqueue($e) }
        }
    }
    return $faults.ToArray()
}

# A folder of SYSTEM's and the administrators' alone. One found there that
# fails the check is moved aside, never used.
function New-OurFolder([string]$p, [bool]$Private) {
    if (Test-Path -LiteralPath $p) {
        if ((Get-Item -LiteralPath $p -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) {
            Remove-Item -LiteralPath $p -Force
        } elseif (-not (Test-Ours $p)) {
            $aside = "$p.moved-$([DateTime]::UtcNow.ToString('yyyyMMddHHmmss'))"
            Rename-Item -LiteralPath $p -NewName (Split-Path -Leaf $aside)
            "moved $p, which another account may change, to $aside"
        }
    }
    if (-not (Test-Path -LiteralPath $p)) { New-Item -ItemType Directory -Path $p | Out-Null }
    if ($Private) {
        & icacls.exe $p /inheritance:r /grant:r "*${System}:(OI)(CI)F" "*${Admins}:(OI)(CI)F" | Out-Null
        & icacls.exe $p /setowner "*$Admins" | Out-Null
    }
    if (-not (Test-Ours $p)) { throw "$p may be changed by another account; the updater isn't set up" }
}

function Install-Updater {
    $own = (Join-Path $env:ProgramFiles '6529 AI').TrimEnd('\')
    if ($App.TrimEnd('\') -ne $own) {
        Write-Warning "6529 AI is in $App, not its own folder $own in Program Files, so it updates by hand"
        Remove-Updater
        return
    }
    New-OurFolder $UpdaterDir $true
    # Private too: a folder made in Program Files inherits an entry that
    # lets TrustedInstaller change it, which the check refuses.
    New-OurFolder $UpdaterBin $true
    $shown = Join-Path $UpdaterDir 'shown'
    if (-not (Test-Path -LiteralPath $shown)) { New-Item -ItemType Directory -Path $shown | Out-Null }
    # The user may read what the updater shows; nothing else of its folder.
    & icacls.exe $shown /grant "*${UserSid}:(OI)(CI)RX" | Out-Null
    $json = @{ user = $User; sid = $UserSid; data_dir = $Data } | ConvertTo-Json -Compress
    [IO.File]::WriteAllText($Record, $json)
    # The updater's own copy, so Setup can replace bin\ while it runs. A
    # copy that runs now is renamed aside, which Windows allows, and goes
    # at the next install.
    $exe = Join-Path $UpdaterBin '6529-ai-updater.exe'
    Get-ChildItem -LiteralPath $UpdaterBin -Filter '*.old.exe' -ErrorAction SilentlyContinue |
        Remove-Item -Force -ErrorAction SilentlyContinue
    Copy-Item -LiteralPath (Join-Path $App 'bin\6529-ai-cli.exe') -Destination "$exe.new" -Force
    if (Test-Path -LiteralPath $exe) {
        Rename-Item -LiteralPath $exe -NewName "6529-ai-updater.$([DateTime]::UtcNow.ToString('yyyyMMddHHmmss')).old.exe"
    }
    Rename-Item -LiteralPath "$exe.new" -NewName '6529-ai-updater.exe'
    if (-not (Get-ScheduledTask -TaskPath $Folder -TaskName 'Update' -ErrorAction SilentlyContinue)) {
        $run = New-ScheduledTaskAction -Execute $exe -Argument 'update install-ready' -WorkingDirectory $UpdaterBin
        $boot = New-ScheduledTaskTrigger -AtStartup
        $boot.Delay = 'PT5M'
        $every = New-ScheduledTaskTrigger -Once -At ((Get-Date).AddMinutes(5)) -RepetitionInterval (New-TimeSpan -Minutes 15)
        $principal = New-ScheduledTaskPrincipal -UserId 'NT AUTHORITY\SYSTEM' -LogonType ServiceAccount -RunLevel Highest
        $settings = New-ScheduledTaskSettingsSet -ExecutionTimeLimit (New-TimeSpan -Hours 2) -AllowStartIfOnBatteries `
            -DontStopIfGoingOnBatteries -StartWhenAvailable -MultipleInstances IgnoreNew
        Register-ScheduledTask -TaskPath $Folder -TaskName 'Update' -Action $run -Trigger @($boot, $every) `
            -Principal $principal -Settings $settings `
            -Description 'Installs a 6529 AI release the service downloaded, once every check passes' | Out-Null
        "registered the updater's task '${Folder}Update' as SYSTEM"
    }
    # Let the user start the task, for Update now: a run only checks again.
    # The service runs as the user without elevation, so the
    # administrators' entry doesn't let it.
    try {
        $svc = New-Object -ComObject Schedule.Service
        $svc.Connect()
        $t = $svc.GetFolder('\6529 AI').GetTask('Update')
        $t.SetSecurityDescriptor("D:(A;;FA;;;SY)(A;;FA;;;BA)(A;;GRGX;;;$UserSid)", 0)
    } catch {
        Write-Warning "the user can't start the updater's task ($_); Update now waits for its next run, within 15 minutes"
    }
}

# Who may do what with the task "\6529 AI\<name>": SYSTEM and the
# administrators everything, and the user, whose token runs without the
# administrators' group even when the account is one, may read the task,
# run it and end it (GRGX).
function Grant-Task([string]$name) {
    $svc = New-Object -ComObject Schedule.Service
    $svc.Connect()
    $t = $svc.GetFolder('\6529 AI').GetTask($name)
    $t.SetSecurityDescriptor("D:(A;;FA;;;SY)(A;;FA;;;BA)(A;;GRGX;;;$UserSid)", 0)
}

# The tray icon's task: bin\6529-ai-tray.exe as the user, in the session
# they sign in to, at each sign-in. Interactive: it runs only while the
# user is signed in, with their own token, where the icon can show.
function Register-Tray {
    $exe = Join-Path $App 'bin\6529-ai-tray.exe'
    if (-not (Test-Path -LiteralPath $exe)) {
        Write-Warning "$exe is missing; the tray icon isn't set up"
        return
    }
    $run = New-ScheduledTaskAction -Execute $exe -WorkingDirectory $App
    $trigger = New-ScheduledTaskTrigger -AtLogOn -User $User
    $principal = New-ScheduledTaskPrincipal -UserId $User -LogonType Interactive -RunLevel Limited
    # Priority 5 is a normal process: the icon answers a click at once.
    $settings = New-ScheduledTaskSettingsSet -ExecutionTimeLimit ([TimeSpan]::Zero) -Priority 5 `
        -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -MultipleInstances IgnoreNew
    Register-ScheduledTask -TaskPath $Folder -TaskName 'Tray' -Action $run -Trigger $trigger `
        -Principal $principal -Settings $settings `
        -Description 'Shows the 6529 AI icon in the notification area when you sign in' -Force | Out-Null
    "registered the scheduled task '${Folder}Tray' for $User"
}

# The task the user runs for Stop 6529 AI: stop-service as SYSTEM, with no
# trigger of its own. Its command holds Stop-6529 itself, encoded, so it
# reads no script from the install folder.
function Register-Stop {
    $ps = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
    $code = "`$ErrorActionPreference = 'Stop'`n`$App = '$($App.Replace("'", "''"))'`n`$Folder = '$Folder'`n" +
        "$(${function:Stop-6529}.Ast.Extent.Text)`nStop-6529 -ServiceOnly`n"
    $encoded = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($code))
    $run = New-ScheduledTaskAction -Execute $ps -WorkingDirectory (Join-Path $env:SystemRoot 'System32') `
        -Argument "-NoProfile -NonInteractive -EncodedCommand $encoded"
    $principal = New-ScheduledTaskPrincipal -UserId 'NT AUTHORITY\SYSTEM' -LogonType ServiceAccount -RunLevel Highest
    $settings = New-ScheduledTaskSettingsSet -ExecutionTimeLimit (New-TimeSpan -Minutes 5) -AllowStartIfOnBatteries `
        -DontStopIfGoingOnBatteries -MultipleInstances IgnoreNew
    Register-ScheduledTask -TaskPath $Folder -TaskName 'Stop' -Action $run -Principal $principal -Settings $settings `
        -Description 'Stops the 6529 AI service, for Stop 6529 AI in its tray icon' -Force | Out-Null
}

# Kubo, for IPFS, takes connections from IPFS peers on port 4001 while IPFS
# is on in the page. Windows Defender Firewall refuses them unless a rule
# allows them, and asks the person at the desk only for a program in their
# own session, never for the service's. This rule lets in connections to
# this install's kubo\ipfs.exe alone, on every network profile, as the
# page says before IPFS turns on. It does nothing while Kubo doesn't run.
$KuboRuleGroup = '6529 AI'

function Set-KuboRule {
    Remove-NetFirewallRule -Group $KuboRuleGroup -ErrorAction SilentlyContinue
    $kubo = Join-Path $App 'kubo\ipfs.exe'
    New-NetFirewallRule -DisplayName '6529 AI: Kubo, for IPFS' -Group $KuboRuleGroup -Direction Inbound `
        -Program $kubo -Action Allow -Profile Any `
        -Description 'Lets IPFS peers connect to Kubo, which 6529 AI runs while IPFS is on in its page' | Out-Null
    "let connections to $kubo through Windows Defender Firewall"
}

function Remove-Updater {
    $t = Get-ScheduledTask -TaskPath $Folder -TaskName 'Update' -ErrorAction SilentlyContinue
    if ($t) {
        $t | Disable-ScheduledTask -ErrorAction SilentlyContinue | Out-Null
        $t | Stop-ScheduledTask -ErrorAction SilentlyContinue
        Unregister-ScheduledTask -TaskPath $Folder -TaskName 'Update' -Confirm:$false -ErrorAction SilentlyContinue
    }
    foreach ($p in @($UpdaterBin, $UpdaterDir)) {
        if (Test-Path -LiteralPath $p) { Remove-Item -LiteralPath $p -Recurse -Force -ErrorAction SilentlyContinue }
    }
}

switch ($Action) {
    'check' {
        $faults = @(Test-InstallFolder $App)
        if ($Report) { [IO.File]::WriteAllLines($Report, [string[]]$faults) }
        if ($faults.Count) {
            $faults | ForEach-Object { "refused: $_" }
            exit 1
        }
        "$App passes: only SYSTEM, the administrators and TrustedInstaller can change it"
        exit 0
    }
    'stop' { Stop-6529 }
    'stop-service' { Stop-6529 -ServiceOnly }
    'uninstall' {
        Stop-6529
        Unregister-ScheduledTask -TaskPath $Folder -TaskName 'Service' -Confirm:$false -ErrorAction SilentlyContinue
        Unregister-ScheduledTask -TaskPath $Folder -TaskName 'Tray' -Confirm:$false -ErrorAction SilentlyContinue
        Unregister-ScheduledTask -TaskPath $Folder -TaskName 'Stop' -Confirm:$false -ErrorAction SilentlyContinue
        Unregister-ScheduledTask -TaskPath '\' -TaskName '6529 AI' -Confirm:$false -ErrorAction SilentlyContinue
        Remove-Updater
        Remove-NetFirewallRule -Group $KuboRuleGroup -ErrorAction SilentlyContinue
    }
    'install' {
        Stop-6529
        # Again once the files are in: no task runs a program from a folder
        # others could change since Setup checked it.
        $faults = @(Test-InstallFolder $App)
        if ($faults.Count) {
            throw "6529 AI isn't set up to run from $App, which accounts other than the administrators could change: $($faults -join '; ')"
        }
        if ($Engines -eq 'auto') {
            $Engines = if (Test-VulkanGpu) { 'vulkan' } else { 'cpu' }
        }
        $conf = Join-Path $App '6529-ai.toml'
        if (-not (Test-Path $conf)) {
            Copy-Item (Join-Path $App "config\$Engines-$Placement.toml") $conf
            "wrote $conf for the $Engines engines, $Placement"
        } else {
            "kept $conf as it is"
        }
        $exe = Join-Path $App 'bin\6529-ai.exe'
        # The service logs to stderr, which a task drops; cmd keeps it in
        # the data folder's logs\6529-ai.log, appended at each start. cmd
        # makes the folder first, each time, so a data folder deleted
        # since the install doesn't stop the service from starting.
        $logs = Join-Path $Data 'logs'
        $log = Join-Path $logs '6529-ai.log'
        # PowerShell's names ignore case, so none here may be $action.
        if ($SignedInOnly) {
            $run = New-ScheduledTaskAction -Execute (Join-Path $App 'bin\6529-ai-tray.exe') `
                -Argument "service --config `"$conf`"" -WorkingDirectory $App
            $trigger = New-ScheduledTaskTrigger -AtLogOn -User $User
            $principal = New-ScheduledTaskPrincipal -UserId $User -LogonType Interactive -RunLevel Limited
        } else {
            $run = New-ScheduledTaskAction -Execute "$env:SystemRoot\System32\cmd.exe" `
                -Argument "/d /c `"mkdir `"$logs`" 2>nul & `"$exe`" --config `"$conf`" >> `"$log`" 2>&1`"" `
                -WorkingDirectory $App
            $trigger = New-ScheduledTaskTrigger -AtStartup
            $principal = New-ScheduledTaskPrincipal -UserId $User -LogonType S4U -RunLevel Limited
        }
        # Task Scheduler runs a task below normal priority unless told;
        # beside a validator that is what the config's guard asks for too.
        $priority = if ($Placement -eq 'validator') { 7 } else { 5 }
        $settings = New-ScheduledTaskSettingsSet -ExecutionTimeLimit ([TimeSpan]::Zero) -Priority $priority `
            -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -StartWhenAvailable -MultipleInstances IgnoreNew `
            -RestartCount 3 -RestartInterval (New-TimeSpan -Minutes 1)
        # The task of 0.1.0-rc.1 and rc.2 had the folder's name.
        Unregister-ScheduledTask -TaskPath '\' -TaskName '6529 AI' -Confirm:$false -ErrorAction SilentlyContinue
        $have = Get-ScheduledTask -TaskPath $Folder -TaskName 'Service' -ErrorAction SilentlyContinue
        if ($Me -eq $System -and $have) {
            # The updater installs a release: the task the user's install
            # registered stays. Windows denies SYSTEM registering a task that
            # runs as another user, and its paths don't change between
            # releases.
            "kept the scheduled task '${Folder}Service' as $User"
        } else {
            Register-ScheduledTask -TaskPath $Folder -TaskName 'Service' -Action $run -Trigger $trigger `
                -Principal $principal -Settings $settings -Description 'Runs the 6529 AI service for this user' `
                -Force | Out-Null
            if ($SignedInOnly) { "registered '${Folder}Service' for $User, who isn't the account Setup runs as: it runs while $User is signed in" }
        }
        try { Grant-Task 'Service' } catch {
            Write-Warning "$User can't start the service without an administrator ($_)"
        }
        try { Register-Stop; Grant-Task 'Stop' } catch {
            Write-Warning "$User can't stop the service without an administrator ($_)"
        }
        # As SYSTEM, for the updater, the Tray task the user's install
        # registered stays; over an install from before the icon, SYSTEM
        # registers it, which Windows Server 2025 allowed for this task's
        # Interactive logon. A refusal leaves the icon to the next install
        # the user runs.
        if (-not ($Me -eq $System -and (Get-ScheduledTask -TaskPath $Folder -TaskName 'Tray' -ErrorAction SilentlyContinue))) {
            try { Register-Tray } catch { Write-Warning "the tray icon's task isn't set up: $_" }
        }
        # The user may start the icon's task too, to show the icon again.
        if (Get-ScheduledTask -TaskPath $Folder -TaskName 'Tray' -ErrorAction SilentlyContinue) {
            try { Grant-Task 'Tray' } catch { Write-Warning "$User can't start the tray icon's task: $_" }
        }
        # An unsupported path selects manual updates inside Install-Updater.
        # A registration failure in Program Files must fail Setup.
        Install-Updater
        try { Set-KuboRule } catch { Write-Warning "Windows Defender Firewall keeps IPFS peers from connecting to Kubo: $_" }
        # The icon now, in the user's session, when they are signed in; it
        # ended with the programs that Stop-6529 ended above.
        if (Get-ScheduledTask -TaskPath $Folder -TaskName 'Tray' -ErrorAction SilentlyContinue) {
            try { Start-ScheduledTask -TaskPath $Folder -TaskName 'Tray' -ErrorAction Stop } catch {
                "the tray icon shows at $User's next sign-in"
            }
        }
        if ($NoStart -eq '1') {
            "registered the scheduled task '${Folder}Service' as $User; it stays stopped, as it was"
            return
        }
        Start-ScheduledTask -TaskPath $Folder -TaskName 'Service'
        "started the scheduled task '${Folder}Service' as $User"
        $api = Join-Path $Data 'run\api.json'
        for ($i = 0; $i -lt 60 -and -not (Test-Path $api); $i++) { Start-Sleep -Seconds 1 }
        if (Test-Path $api) { "the service runs; its data folder is $Data" }
        else { Write-Warning "the service has not started within 60 seconds; the task's history in Task Scheduler says why" }
    }
}
