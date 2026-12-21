# Inno Setup installs real test-feed service, tray, CLI and updater
# programs on an empty GitHub VM. No engines, models, IPFS or VM run.
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
if (!$IsWindows -or $env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted') {
  throw 'Requires a disposable GitHub Windows runner'
}
Set-Location (Resolve-Path "$PSScriptRoot/../../..")
$lab = (New-Item -ItemType Directory -Path (Join-Path $env:RUNNER_TEMP 'ai-setup')).FullName
$src = Join-Path $lab 'src'
$stage = Join-Path $lab 'stage'
$install = Join-Path $env:ProgramFiles '6529 AI'
$updater = Join-Path $env:ProgramFiles '6529 AI Updater'
$records = Join-Path $env:ProgramData '6529-ai-updater'
$data = Join-Path $env:LOCALAPPDATA '6529-ai'
$tasks = '\6529 AI\'
$compiler = Join-Path ([Environment]::GetFolderPath('ProgramFilesX86')) 'Inno Setup 6/ISCC.exe'
if (!(Test-Path -LiteralPath $compiler)) { throw 'Inno Setup 6 is required' }
foreach ($path in $install,$updater,$records,$data) {
  if (Test-Path -LiteralPath $path) { throw 'Runner has previous application data' }
}
if (Get-ScheduledTask -TaskPath $tasks -ErrorAction SilentlyContinue) { throw 'Runner has previous tasks' }

# Work on a clean export. Only packages whose version comes from the
# workspace change. Cargo checks the resulting lockfile on both builds.
git archive --format=zip "--output=$lab/export.zip" HEAD
if ($LASTEXITCODE) { throw 'Cannot export the source' }
Expand-Archive -LiteralPath "$lab/export.zip" -DestinationPath $src
$manifest = Get-Content "$src/Cargo.toml" -Raw
$lock = Get-Content "$src/Cargo.lock" -Raw
if ($manifest -notmatch '(?m)^version = "([^"]+)"') { throw 'Missing workspace version' }
$old = $Matches[1]
$pattern = '(?m)^(name = "ai-[^"]+"\r?\nversion = ")' + [regex]::Escape($old) + '"'
foreach ($dir in 'bin','engines','licenses','kubo','config','build-info','share') {
  New-Item -ItemType Directory -Path "$stage/$dir" | Out-Null
}
foreach ($dir in 'engines','licenses','kubo','build-info') {
  Set-Content "$stage/$dir/fixture.txt" 'No runtime payload in this test'
}
Copy-Item "$PSScriptRoot/service.ps1","$PSScriptRoot/sessions.ps1" "$stage/share/"
# Capture the service setup result in this run only. Setup can exit with
# success even when PowerShell fails to register the updater.
$recipe = Get-Content "$PSScriptRoot/6529-ai.iss" -Raw
$recipe.Replace('Flags: runhidden waituntilterminated','Flags: runhidden waituntilterminated logoutput') |
  Set-Content "$lab/test.iss" -Encoding utf8
$settings = @'
[update]
check = false
auto = false
'@
Set-Content "$stage/config/cpu-alone.toml" $settings -Encoding utf8
$env:CARGO_TARGET_DIR = (Resolve-Path 'target').Path
$hashes = @{}
foreach ($n in 1..2) {
  $version = "0.0.900-rc.$n"
  $manifest.Replace(('version = "' + $old + '"'),('version = "' + $version + '"')) |
    Set-Content "$src/Cargo.toml" -Encoding utf8 -NoNewline
  [regex]::Replace($lock,$pattern,('${1}' + $version + '"')) |
    Set-Content "$src/Cargo.lock" -Encoding utf8 -NoNewline
  cargo build --manifest-path "$src/Cargo.toml" --locked -p ai-cli -p ai-tray -p ai-service --features 'ai-service/test-feed,ai-cli/test-feed'
  if ($LASTEXITCODE) { throw "Build $n failed" }
  foreach ($name in '6529-ai','6529-ai-cli','6529-ai-tray') {
    Copy-Item "$env:CARGO_TARGET_DIR/debug/$name.exe" "$stage/bin/$name.exe" -Force
    $hashes["$n/$name"] = (Get-FileHash "$stage/bin/$name.exe").Hash
  }
  $identity = & "$stage/bin/6529-ai.exe" --version
  if ($LASTEXITCODE -or $identity[0] -cne "6529-ai $version" -or $identity[1] -notmatch 'TEST-FEED') {
    throw 'Expected a test build with a distinct version'
  }
  & $compiler /Q "/DVERSION=$version" "/DSRC=$stage" "/DOUT=$lab" "/DICONS=$PSScriptRoot/../icons" "$lab/test.iss"
  if ($LASTEXITCODE) { throw 'Installer build failed' }
}
if ($hashes['1/6529-ai'] -eq $hashes['2/6529-ai']) { throw 'Reused an old service binary' }

function Invoke-Installer([string]$file, [string]$extra, [int]$want) {
  $a = "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /RESTARTEXITCODE=3010 /SP- /LOG=""$lab\install.log"" $extra"
  $p = Start-Process -FilePath $file -ArgumentList $a -PassThru -WindowStyle Hidden
  if (!$p.WaitForExit(180000) -or $p.ExitCode -ne $want) { throw "Expected exit $want, got $($p.ExitCode)" }
}

function Test-Installed([int]$n, [bool]$rollback) {
  $version = "0.0.900-rc.$n"
  foreach ($name in '6529-ai','6529-ai-cli','6529-ai-tray') {
    if ((Get-FileHash "$install/bin/$name.exe").Hash -ne $hashes["$n/$name"]) { throw "Wrong $name" }
  }
  $program = Join-Path $updater '6529-ai-updater.exe'
  if (!(Test-Path -LiteralPath $program)) {
    $flags = @("$install/6529-ai.toml", $records, $updater) | ForEach-Object { Test-Path -LiteralPath $_ }
    Write-Host "Config, private records and updater folder present: $flags"
    Get-Content "$lab/install.log" | Select-String -Pattern 'Output:|Exit code|\[Run\]|Error:|ScheduledTask|WARNING|failed|CategoryInfo|Exception|denied|ErrorId|wrote |registered ' | Select-Object -Last 30 |
      ForEach-Object {
        $_.Line.Replace($env:USERNAME,'<user>').Replace($env:COMPUTERNAME,'<host>') -replace 'S-1-5-21-[0-9-]+','<sid>'
      }
    throw 'Setup installed the programs but the scheduled updater is missing'
  }
  if ((Get-FileHash -LiteralPath $program).Hash -ne $hashes["$n/6529-ai-cli"]) { throw 'Wrong updater copy' }
  $record = Get-Content "$records/install.json" -Raw | ConvertFrom-Json
  if ($record.data_dir -ne $data) { throw 'Wrong profile in install.json' }
  $service = Get-ScheduledTask -TaskPath $tasks -TaskName Service
  if ($service.State -ne 'Ready' -or $service.Principal.RunLevel -ne 'Limited') { throw 'Service should remain stopped and limited' }
  $task = Get-ScheduledTask -TaskPath $tasks -TaskName Update
  if ($task.Principal.UserId -notin 'SYSTEM','S-1-5-18','NT AUTHORITY\SYSTEM' -or
      $task.Actions[0].Execute -ne $program -or $task.Actions[0].Arguments -ne 'update install-ready') {
    throw 'Unexpected updater principal or action'
  }
  $status = Join-Path $records 'shown/status.json'
  $before = (Get-ScheduledTaskInfo -InputObject $task).LastRunTime
  Start-ScheduledTask -InputObject $task
  $deadline = (Get-Date).AddSeconds(120)
  do {
    Start-Sleep -Milliseconds 500
    $task = Get-ScheduledTask -TaskPath $tasks -TaskName Update
    $result = Get-ScheduledTaskInfo -InputObject $task
  } while ((Get-Date) -lt $deadline -and ($result.LastRunTime -le $before -or $task.State -ne 'Ready'))
  if ($result.LastRunTime -le $before -or $task.State -ne 'Ready' -or $result.LastTaskResult -ne 0) {
    throw "Update task failed or timed out: $($result.LastTaskResult)"
  }
  $state = Get-Content $status -Raw | ConvertFrom-Json
  if ($state.updater -ne $version -or $state.installed -ne $version -or $state.phase -ne 'idle') {
    throw 'Scheduled updater did not recognize the installed version'
  }
  if ($rollback -and ($state.refused.version -ne '0.0.900-rc.2' -or $state.refused.outcome -ne 'BY_HAND')) {
    throw 'The updater did not record the manually reversed release'
  }
  Write-Host "Verified $version, SHA256 $($hashes["$n/6529-ai"]), idle scheduled updater, stopped service, rollback $rollback"
}

$one = "$lab/6529-ai-0.0.900-rc.1-windows-x64-setup.exe"
$options = '/PLACEMENT=alone /ENGINES=cpu /NOSTART=1'
Invoke-Installer $one "$options /DIR=""$lab\unsuitable""" 7
if (Test-Path "$lab/unsuitable/bin/6529-ai.exe") { throw 'Refused location received a service' }
$config = Join-Path $install '6529-ai.toml'
$first = $true
foreach ($n in 1,2,1,2) {
  Invoke-Installer "$lab/6529-ai-0.0.900-rc.$n-windows-x64-setup.exe" $options 0
  Test-Installed $n (!$first -and $n -eq 1)
  if ($first) {
    if ((Get-Content $config -Raw).Trim() -cne $settings.Trim()) { throw 'Unexpected config' }
    Add-Content $config '# synthetic preference'
    $configHash = (Get-FileHash $config).Hash
    New-Item -ItemType Directory -Path "$data/models" -Force | Out-Null
    Set-Content "$data/models/fixture.bin" 'synthetic'
    $modelHash = (Get-FileHash "$data/models/fixture.bin").Hash
    $first = $false
  }
  if ((Get-FileHash $config).Hash -ne $configHash -or (Get-FileHash "$data/models/fixture.bin").Hash -ne $modelHash) {
    throw 'Changed config or data'
  }
}
Invoke-Installer "$install/unins000.exe" '' 0
if ((Get-ScheduledTask -TaskPath $tasks -ErrorAction SilentlyContinue) -or (Test-Path $records) -or
    (Test-Path $updater) -or (Test-Path "$install/bin/6529-ai.exe")) { throw 'Uninstall left tasks or binaries' }
if ((Get-FileHash "$data/models/fixture.bin").Hash -ne $modelHash) { throw 'Silent uninstall removed data' }
Write-Host 'Manual Inno Setup upgrades and rollback passed. No signed automatic install or model workload ran.'
