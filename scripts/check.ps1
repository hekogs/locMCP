[CmdletBinding()]
param([switch]$InteractiveDesktop, [switch]$Security)
$ErrorActionPreference = 'Stop'
Push-Location (Split-Path -Parent $PSScriptRoot)
function Check([string[]]$Arguments) {
    & cargo @Arguments
    if ($LASTEXITCODE -ne 0) { throw "cargo failed: $($Arguments -join ' ')" }
}
try {
    Check @('check','--locked','--all-targets')
    Check @('clippy','--locked','--all-targets')
    Check @('test','--locked','--lib','--','--test-threads=1')
    Check @('clippy','--manifest-path','ui/Cargo.toml','--locked','--all-targets')
    Check @('test','--manifest-path','ui/Cargo.toml','--locked','--','--test-threads=1')
    Check @('build','--manifest-path','ui/Cargo.toml','--locked')
    if ($InteractiveDesktop) {
        Check @('build','--locked','--example','private_desktop_fixture')
        Check @('run','--locked','--example','shared_desktop_smoke')
        Check @('run','--locked','--example','shared_desktop_smoke','--','--explorer')
        Check @('test','--locked','--lib','explorer_target::tests::real_hud_pixels','--','--ignored','--nocapture','--test-threads=1')
    }
    if ($Security) {
        Check @('audit','--file','Cargo.lock','--target-os','windows','--target-arch','x86_64')
        Check @('audit','--file','ui/Cargo.lock','--target-os','windows','--target-arch','x86_64')
        Check @('deny','--locked','--manifest-path','Cargo.toml','--config','deny.toml','check')
        Check @('deny','--locked','--manifest-path','ui/Cargo.toml','--config','deny.toml','check')
    }
} finally { Pop-Location }
