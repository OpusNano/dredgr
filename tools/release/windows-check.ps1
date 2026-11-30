# The Windows package on Windows itself (V13-b4, D-445), in the release workflow's Windows job
# (GitHub's runner, an administrator): what Wine cannot show (D-444). Unpacks the zip, then runs
# its service.ps1 exactly as install.md tells users: the service under NT SERVICE\dredgr, the
# data folder closed to other users; /ping and the API key; a stop through the service manager
# ending cleanly (exit code 0, the store closed: no WAL left, "stopping on signal" logged); a
# second start and stop on the same store; a start on a taken port reported (1066, 1); removed.
#   powershell -ExecutionPolicy Bypass -File tools\release\windows-check.ps1 <dredgr-...-x86_64-windows.zip>
param([Parameter(Mandatory = $true)][string]$Zip)
$ErrorActionPreference = 'Stop'
$work = Join-Path ([IO.Path]::GetTempPath()) 'dredgr-windows-check'
if (Test-Path -LiteralPath $work) { Remove-Item -LiteralPath $work -Recurse -Force }
Expand-Archive -LiteralPath $Zip -DestinationPath $work
$dir = (Get-ChildItem -LiteralPath $work -Directory | Select-Object -First 1).FullName
$version = & (Join-Path $dir 'dredgr.exe') --version
if ($LASTEXITCODE -ne 0 -or "$version" -notmatch '^dredgr ') { throw "dredgr.exe --version said: $version" }

$key = '0123456789abcdef0123456789abcdef'
$port = 19696
$base = "http://127.0.0.1:$port"
$data = Join-Path $env:ProgramData 'dredgr'
$log = Join-Path $data 'logs\dredgr.txt'
$script:failed = @()
function No([string]$what) { $script:failed += $what; Write-Host "FAIL: $what" }
function Status([string]$url, [string]$header) {
    $curlArgs = @('-s', '-o', 'NUL', '-w', '%{http_code}', '--max-time', '5')
    if ($header) { $curlArgs += @('-H', $header) }
    return (& curl.exe @curlArgs $url)
}
function Up {
    for ($i = 0; $i -lt 300; $i++) {
        if ((Status "$base/ping") -eq '200') { return $true }
        Start-Sleep -Milliseconds 100
    }
    return $false
}
function Stopped-Cleanly([string]$when) {
    Stop-Service -Name dredgr
    $query = (sc.exe query dredgr) -join "`n"
    if ($query -notmatch 'STATE\s+:\s+1\s+STOPPED') { No "$when`: the service is not stopped: $query" }
    if ($query -notmatch 'WIN32_EXIT_CODE\s+:\s+0\s') { No "$when`: the stop's exit code is not 0: $query" }
    if (Test-Path -LiteralPath (Join-Path $data 'dredgr.db-wal')) { No "$when`: the store's WAL is left (not closed)" }
}

if (Test-Path -LiteralPath $data) { throw "$data exists already: not a clean machine" }
& powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $dir 'service.ps1') install -ApiKey $key -Listen "127.0.0.1:$port"
if ($LASTEXITCODE -ne 0) { throw 'service.ps1 install failed' }

if (-not (Up)) { No 'no /ping answer within 30 s of the service starting' }
if ((Status "$base/dredgr/v1/settings") -ne '401') { No 'the settings without the key are not refused (401)' }
if ((Status "$base/dredgr/v1/settings" "X-Api-Key: $key") -ne '200') { No 'the settings with the key are not served (200)' }
$account = (Get-CimInstance Win32_Service -Filter "Name='dredgr'").StartName
if ($account -ne 'NT SERVICE\dredgr') { No "the service runs as $account, not NT SERVICE\dredgr" }
if (-not (Test-Path -LiteralPath (Join-Path $data 'dredgr.db'))) { No "no store in $data" }
$acl = Get-Acl -LiteralPath $data
if (-not $acl.AreAccessRulesProtected) { No "$data still inherits its parent's permissions" }
$who = @($acl.Access | ForEach-Object { $_.IdentityReference.Translate([Security.Principal.SecurityIdentifier]).Value })
# Users, Authenticated Users, Everyone: none may read the store's folder.
foreach ($sid in @('S-1-5-32-545', 'S-1-5-11', 'S-1-1-0')) { if ($who -contains $sid) { No "$data is readable by $sid" } }
Stopped-Cleanly 'the first stop'
if (-not ((Get-Content -LiteralPath $log -Raw) -match 'stopping on signal')) { No 'the log does not say it stopped on the stop control' }

Start-Service -Name dredgr
if (-not (Up)) { No 'no /ping answer after a second start on the same store' }
Stopped-Cleanly 'the second stop'

# A start that fails: the port taken. The service manager reports service-specific error 1.
$taken = New-Object Net.Sockets.TcpListener([Net.IPAddress]::Loopback, $port)
$taken.Start()
try { Start-Service -Name dredgr -ErrorAction Stop } catch { Write-Host "Start-Service on a taken port: $($_.Exception.Message)" }
for ($i = 0; $i -lt 100 -and (Get-Service dredgr).Status -ne 'Stopped'; $i++) { Start-Sleep -Milliseconds 100 }
$taken.Stop()
$query = (sc.exe query dredgr) -join "`n"
if ($query -notmatch 'WIN32_EXIT_CODE\s+:\s+1066\s' -or $query -notmatch 'SERVICE_EXIT_CODE\s+:\s+1\s') { No "a start on a taken port is not reported as 1066 and 1: $query" }

& powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $dir 'service.ps1') remove
if (Get-Service -Name dredgr -ErrorAction SilentlyContinue) { No 'service.ps1 remove left the service' }

$summary = if ($script:failed.Count -eq 0) { "- Windows: $version, the package's service checked (account, folder, key, clean stops, a failed start, removal)" } else { "- Windows: $($script:failed.Count) failure(s): $($script:failed -join '; ')" }
Write-Host $summary
if ($env:GITHUB_STEP_SUMMARY) { Add-Content -LiteralPath $env:GITHUB_STEP_SUMMARY -Value $summary }
if ($script:failed.Count -ne 0) { exit 1 }
