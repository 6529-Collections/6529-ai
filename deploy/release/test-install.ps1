# Checks an installed 6529 AI on Windows: the scheduled tasks run the
# service and the updater, the page answers, the command line reaches the service, a
# registry model downloads and answers a chat request, and the sign-in
# link comes out. Then the tray icon's task is there and its icon runs, and
# 6529-ai-cli stop and start, which the icon's menu runs, stop the service
# and start it again without elevation. Run it as the user who installed
# 6529 AI, in a PowerShell that isn't elevated:
#
#   powershell -ExecutionPolicy Bypass -File deploy\release\test-install.ps1 [-Model qwen3-0.6b] [-ExpectEngines cpu|vulkan]
#
# The config must name a gateway that serves the registry. It prints which
# engines the config runs, Vulkan or CPU, and with -ExpectEngines fails
# when they are the others. It prints each check and exits 1 at the first
# that fails.
param([string]$Model = 'qwen3-0.6b', [ValidateSet('cpu', 'vulkan')][string]$ExpectEngines)
$ErrorActionPreference = 'Stop'
function Ok($m) { Write-Output "ok    $m" }
function Fail($m) { Write-Output "FAIL  $m"; exit 1 }

$app = Join-Path ${env:ProgramFiles} '6529 AI'
$cli = Join-Path $app 'bin\6529-ai-cli.exe'
$data = Join-Path $env:LOCALAPPDATA '6529-ai'
$task = Get-ScheduledTask -TaskPath '\6529 AI\' -TaskName 'Service' -ErrorAction SilentlyContinue
if (-not $task) { Fail "no scheduled task '\6529 AI\Service'" }
Ok "the scheduled task '\6529 AI\Service' is $($task.State), as $($task.Principal.UserId), logon type $($task.Principal.LogonType)"
$updater = Get-ScheduledTask -TaskPath '\6529 AI\' -TaskName 'Update' -ErrorAction SilentlyContinue
if (-not $updater) { Fail "no scheduled task '\6529 AI\Update': the updater isn't set up" }
Ok "the updater's task '\6529 AI\Update' is $($updater.State), as $($updater.Principal.UserId)"

# The installer writes the engines it chose into the config's llama_server.
$config = Join-Path $app '6529-ai.toml'
$line = Select-String -LiteralPath $config -Pattern '^\s*llama_server\s*=\s*"([^"]*)"' | Select-Object -First 1
if (-not $line) { Fail "$config names no llama_server" }
$llama = $line.Matches[0].Groups[1].Value
$engines = if ($llama -match 'engines[\\/](vulkan|cpu)[\\/]') { $Matches[1] } else { 'unknown' }
if ($ExpectEngines -and $engines -ne $ExpectEngines) { Fail "the config runs the $engines engines ($llama), not $ExpectEngines" }
Ok "the config runs the $engines engines: llama_server = $llama"

$api = Join-Path $data 'run\api.json'
if (-not (Test-Path $api)) { Fail "no $api`: the service is not running" }
$info = Get-Content $api -Raw | ConvertFrom-Json
Ok "the service runs at $($info.url), process $($info.pid)"

$r = Invoke-WebRequest -UseBasicParsing -Uri "$($info.url)/"
if ($r.StatusCode -ne 200) { Fail "the page answered HTTP $($r.StatusCode)" }
Ok "the page answers HTTP 200 at $($info.url)/"

$status = & $cli status 2>&1
if ($LASTEXITCODE -ne 0) { $status; Fail '6529-ai-cli status' }
Ok '6529-ai-cli status:'
$status | ForEach-Object { "      $_" }

& $cli registry serve $Model
if ($LASTEXITCODE -ne 0) { Fail "6529-ai-cli registry serve $Model" }
$body = @{ model = $Model; max_tokens = 64
    messages = @(@{ role = 'user'; content = 'Name the capital of France in one word. /no_think' }) } | ConvertTo-Json -Depth 4
$headers = @{ Authorization = "Bearer $($info.token)" }
$watch = [Diagnostics.Stopwatch]::StartNew()
$answer = $null
while ($watch.Elapsed.TotalMinutes -lt 20) {
    try {
        $answer = Invoke-RestMethod -Method Post -Uri "$($info.url)/v1/chat/completions" -Headers $headers `
            -ContentType 'application/json' -Body $body -TimeoutSec 120
        if ($answer.choices) { break }
    } catch { }
    Start-Sleep -Seconds 10
}
if (-not $answer.choices) { & $cli status; Fail "no answer from $Model within 20 minutes" }
Ok "$Model answered $([int]$watch.Elapsed.TotalSeconds) seconds after serve, download included:"
"      " + (($answer | ConvertTo-Json -Depth 6 -Compress) -replace '^(.{0,600}).*$', '$1')

$link = (& $cli open --print | Select-Object -First 1)
if (-not $link.StartsWith("$($info.url)/login?token=")) { Fail "open --print gave $link" }
Ok "6529-ai-cli open --print gives a sign-in link on $($info.url)"

$tray = Get-ScheduledTask -TaskPath '\6529 AI\' -TaskName 'Tray' -ErrorAction SilentlyContinue
if (-not $tray) { Fail "no scheduled task '\6529 AI\Tray': the tray icon isn't set up" }
Ok "the tray icon's task '\6529 AI\Tray' is $($tray.State), as $($tray.Principal.UserId), logon type $($tray.Principal.LogonType)"
# 6529-ai-tray.exe service, a standard account's service, isn't the icon.
$icon = Get-CimInstance Win32_Process -Filter "Name = '6529-ai-tray.exe'" -ErrorAction SilentlyContinue |
    Where-Object { $_.SessionId -eq (Get-Process -Id $PID).SessionId -and $_.CommandLine -notmatch '\sservice\s' }
if ($icon) { Ok "the tray icon runs in this session, process $($icon.ProcessId)" } else { Write-Output "note  no tray icon runs in this session" }

# Stop and Start, as the tray icon's menu runs them.
$shown = & $cli service --json | ConvertFrom-Json
if ($shown.state -ne 'running') { Fail "6529-ai-cli service says $($shown.state), not running" }
Ok "6529-ai-cli service: $($shown.headline); $($shown.lines -join '; ')"
$out = & $cli stop 2>&1
if ($LASTEXITCODE -ne 0) { $out; Fail '6529-ai-cli stop' }
$shown = & $cli service --json | ConvertFrom-Json
if ($shown.state -ne 'stopped') { Fail "after 6529-ai-cli stop the service is $($shown.state)" }
Ok "6529-ai-cli stop: $out; the service is stopped"
$out = & $cli start 2>&1
if ($LASTEXITCODE -ne 0) { $out; Fail '6529-ai-cli start' }
$watch = [Diagnostics.Stopwatch]::StartNew()
do {
    Start-Sleep -Seconds 2
    $shown = & $cli service --json | ConvertFrom-Json
} while ($shown.state -ne 'running' -and $watch.Elapsed.TotalSeconds -lt 90)
if ($shown.state -ne 'running') { Fail "90 seconds after 6529-ai-cli start the service is $($shown.state)" }
Ok "6529-ai-cli start: $out; the service answers again after $([int]$watch.Elapsed.TotalSeconds) seconds"
