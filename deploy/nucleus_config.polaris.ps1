# nucleus_config.polaris.ps1 — Windows SSOT for projectNUCLEUS on northGate (polaris)
#
# Mirror of nucleus_config.sh for the Windows seat. Dot-source before running
# nucleus-deploy / darkforest:
#
#   . .\deploy\nucleus_config.polaris.ps1
#   .\target\release\nucleus-deploy.exe deploy --status
#   .\target\release\nucleus-deploy.exe verify --audit-rpc --skip-ssh
#
# Port law: the live polaris stack is biomeOS-supervised and its TCP doors do
# NOT match the compiled registry defaults (e.g. beardog is 9200 here, not
# 9100; songbird IPC is 9901, not 9200). Every door is pinned via the
# {SLUG}_PORT env overrides the registry honors. Dynamic-port primals
# (coralreef, sweetgrass, toadstool) are resolved from live listeners at
# dot-source time — they change on every stack restart.

# --- Paths (polaris layout) ---
$env:NUCLEUS_PROJECT_ROOT = if ($env:NUCLEUS_PROJECT_ROOT) { $env:NUCLEUS_PROJECT_ROOT } else { Split-Path $PSScriptRoot -Parent }
$env:ECOPRIMALS_ROOT = if ($env:ECOPRIMALS_ROOT) { $env:ECOPRIMALS_ROOT } else { 'N:\Development' }
$env:PLASMIDBIN_DIR = if ($env:PLASMIDBIN_DIR) { $env:PLASMIDBIN_DIR } else { 'N:\Development\primals\biomeOS\plasmidBin' }
$env:RUNTIME_DIR = if ($env:RUNTIME_DIR) { $env:RUNTIME_DIR } else { 'N:\Development\gaia\runtime\membrane' }
$env:NUCLEUS_LOG_DIR = if ($env:NUCLEUS_LOG_DIR) { $env:NUCLEUS_LOG_DIR } else { 'N:\Development\build\logs' }

# --- Network ---
$env:NUCLEUS_BIND_ADDRESS = if ($env:NUCLEUS_BIND_ADDRESS) { $env:NUCLEUS_BIND_ADDRESS } else { '127.0.0.1' }

# --- Static primal doors (polaris bind-pin map, Dec 2026) ---
$env:BEARDOG_PORT = if ($env:BEARDOG_PORT) { $env:BEARDOG_PORT } else { '9200' }
$env:SONGBIRD_PORT = if ($env:SONGBIRD_PORT) { $env:SONGBIRD_PORT } else { '9901' }   # IPC door (7700 = federation)
$env:SKUNKBAT_PORT = if ($env:SKUNKBAT_PORT) { $env:SKUNKBAT_PORT } else { '9750' }
$env:NESTGATE_PORT = if ($env:NESTGATE_PORT) { $env:NESTGATE_PORT } else { '9201' }   # 8091 = secondary
$env:RHIZOCRYPT_PORT = if ($env:RHIZOCRYPT_PORT) { $env:RHIZOCRYPT_PORT } else { '9203' }
$env:RHIZOCRYPT_RPC_PORT = if ($env:RHIZOCRYPT_RPC_PORT) { $env:RHIZOCRYPT_RPC_PORT } else { '9204' }
$env:LOAMSPINE_PORT = if ($env:LOAMSPINE_PORT) { $env:LOAMSPINE_PORT } else { '9202' } # 9001 = secondary
$env:BARRACUDA_PORT = if ($env:BARRACUDA_PORT) { $env:BARRACUDA_PORT } else { '9206' }
$env:SWARMVINE_PORT = if ($env:SWARMVINE_PORT) { $env:SWARMVINE_PORT } else { '7800' } # 9205 = secondary
$env:PETALTONGUE_PORT = if ($env:PETALTONGUE_PORT) { $env:PETALTONGUE_PORT } else { '9900' }
$env:BIOMEOS_PORT = if ($env:BIOMEOS_PORT) { $env:BIOMEOS_PORT } else { '31415' }      # Neural API

# --- Dynamic-port primals: resolve from live listeners ---
# toadstool publishes its jsonrpc port file; coralreef/sweetgrass are found
# via their pid files. squirrel has no TCP door (named-pipe only) — left at
# registry default; sourdough/bingocube/dromedary are not deployed on polaris.

function Get-ListenerPort([int]$ProcessId) {
    $c = Get-NetTCPConnection -State Listen -OwningProcess $ProcessId -ErrorAction SilentlyContinue |
        Select-Object -First 1 -ExpandProperty LocalPort
    if ($c) { [string]$c } else { $null }
}

# toadstool: port file is the SSOT ("tcp:127.0.0.1:57749")
if (-not $env:TOADSTOOL_PORT) {
    $f = Join-Path $env:RUNTIME_DIR 'toadstool-jsonrpc-port'
    if (Test-Path $f) {
        $raw = (Get-Content $f -Raw).Trim()
        if ($raw -match ':(\d+)\s*$') { $env:TOADSTOOL_PORT = $Matches[1] }
    }
}
if (-not $env:TOADSTOOL_PORT) {
    $pidFile = Join-Path $env:RUNTIME_DIR 'toadstool-gaia-pi.pid'
    if ((Test-Path $pidFile) -and ($p = (Get-Content $pidFile -Raw).Trim())) {
        $env:TOADSTOOL_PORT = Get-ListenerPort ([int]$p)
    }
}

# coralreef / sweetgrass: pid file -> first listening port
foreach ($slug in @('CORALREEF', 'SWEETGRASS')) {
    if ([Environment]::GetEnvironmentVariable("${slug}_PORT")) { continue }
    $name = $slug.ToLower()
    $pidFile = Join-Path $env:RUNTIME_DIR "$name-gaia-pi.pid"
    if ((Test-Path $pidFile) -and ($p = (Get-Content $pidFile -Raw).Trim())) {
        $port = Get-ListenerPort ([int]$p)
        if ($port) { Set-Item -Path "env:${slug}_PORT" -Value $port }
    }
}

Write-Host "polaris NUCLEUS config loaded:" -ForegroundColor Green
Write-Host "  root:      $env:NUCLEUS_PROJECT_ROOT"
Write-Host "  plasmidBin: $env:PLASMIDBIN_DIR"
Write-Host "  runtime:   $env:RUNTIME_DIR"
Write-Host "  doors:     beardog=$env:BEARDOG_PORT songbird=$env:SONGBIRD_PORT skunkbat=$env:SKUNKBAT_PORT nestgate=$env:NESTGATE_PORT"
Write-Host "             rhizocrypt=$env:RHIZOCRYPT_PORT/+$($env:RHIZOCRYPT_RPC_PORT) loamspine=$env:LOAMSPINE_PORT barracuda=$env:BARRACUDA_PORT"
Write-Host "             swarmvine=$env:SWARMVINE_PORT petaltongue=$env:PETALTONGUE_PORT biomeos=$env:BIOMEOS_PORT"
$squirrelNote = if ($env:SQUIRREL_PORT) { $env:SQUIRREL_PORT } else { 'default (no TCP door on polaris)' }
Write-Host "             toadstool=$($env:TOADSTOOL_PORT) coralreef=$($env:CORALREEF_PORT) sweetgrass=$($env:SWEETGRASS_PORT) squirrel=$squirrelNote"