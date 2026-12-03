# dredgr as a Windows service (V13-b4, D-445), as docs\install.md "Windows" tells users to set it
# up. In PowerShell as administrator, in the unpacked folder:
#
#   powershell -ExecutionPolicy Bypass -File .\service.ps1 install [-ApiKey <key>] [-Listen <address:port>]
#   powershell -ExecutionPolicy Bypass -File .\service.ps1 remove
#
# install: copies dredgr.exe to C:\Program Files\dredgr; creates the service "dredgr", started
# with Windows under its own account NT SERVICE\dredgr; makes C:\ProgramData\dredgr readable only
# by SYSTEM, the administrators and that account; writes dredgr.json there unless it exists (the
# key given, or a new one, printed; listening on 0.0.0.0:9696 unless -Listen says otherwise);
# starts the service. To import a Prowlarr backup instead of starting empty, see
# docs\switching.md first. remove: stops and deletes the service; the program and the data stay.
param(
    [Parameter(Mandatory = $true, Position = 0)][ValidateSet('install', 'remove')][string]$Action,
    [string]$ApiKey,
    [string]$Listen = '0.0.0.0:9696',
    [string]$ProgramDir = (Join-Path $env:ProgramFiles 'dredgr'),
    [string]$DataDir = (Join-Path $env:ProgramData 'dredgr')
)
$ErrorActionPreference = 'Stop'
$name = 'dredgr'

function Invoke-Checked([string]$what) {
    if ($LASTEXITCODE -ne 0) { throw "$what failed (exit code $LASTEXITCODE)" }
}

if ($Action -eq 'remove') {
    $service = Get-Service -Name $name -ErrorAction SilentlyContinue
    if ($service) {
        if ($service.Status -ne 'Stopped') { Stop-Service -Name $name }
        sc.exe delete $name | Out-Null
        Invoke-Checked 'sc.exe delete'
        Write-Host "The service $name is removed; $ProgramDir and $DataDir are left as they are."
    } else {
        Write-Host "There is no service $name."
    }
    exit 0
}

if (Get-Service -Name $name -ErrorAction SilentlyContinue) {
    throw "A service $name exists already; remove it first: .\service.ps1 remove"
}
$source = Join-Path $PSScriptRoot 'dredgr.exe'
if (-not (Test-Path -LiteralPath $source -PathType Leaf)) { throw "No dredgr.exe next to this script ($source)." }
New-Item -ItemType Directory -Force -Path $ProgramDir | Out-Null
$exe = Join-Path $ProgramDir 'dredgr.exe'
if ((Resolve-Path -LiteralPath $source).Path -ne $exe) { Copy-Item -LiteralPath $source -Destination $exe -Force }

$config = Join-Path $DataDir 'dredgr.json'
New-Service -Name $name -DisplayName $name -Description 'dredgr indexer manager' -StartupType Automatic `
    -BinaryPathName ('"{0}" service --config "{1}"' -f $exe, $config) | Out-Null
sc.exe config $name obj= "NT SERVICE\$name" | Out-Null
Invoke-Checked 'sc.exe config (the service account)'

# The folder's permissions by SID, which no language changes: SYSTEM (S-1-5-18), Administrators
# (S-1-5-32-544); the service's account by name, as Windows only knows it once the service exists.
New-Item -ItemType Directory -Force -Path $DataDir | Out-Null
icacls.exe $DataDir /inheritance:r /grant:r '*S-1-5-18:(OI)(CI)F' '*S-1-5-32-544:(OI)(CI)F' "NT SERVICE\${name}:(OI)(CI)M" | Out-Null
Invoke-Checked 'icacls (the data folder)'

if (Test-Path -LiteralPath $config) {
    Write-Host "Keeping $config as it is."
} else {
    if (-not $ApiKey) {
        $bytes = New-Object byte[] 16
        [Security.Cryptography.RandomNumberGenerator]::Create().GetBytes($bytes)
        $ApiKey = -join ($bytes | ForEach-Object { $_.ToString('x2') })
    }
    $json = [ordered]@{ data_dir = $DataDir; api_key = $ApiKey; listen = $Listen } | ConvertTo-Json
    # UTF-8 without a byte order mark.
    [IO.File]::WriteAllText($config, $json)
    Write-Host "Wrote $config; the API key is $ApiKey"
}

Start-Service -Name $name
Write-Host "The service $name is $((Get-Service -Name $name).Status); its log: $(Join-Path $DataDir 'logs\dredgr.txt')"
