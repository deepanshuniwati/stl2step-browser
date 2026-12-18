# Start STL2STEP Browser on Windows.
# Run with -Help for options or -InstallPrerequisites on a fresh checkout.
param(
    [switch]$InstallPrerequisites,
    [switch]$NoSetup,
    [switch]$Rebuild,
    [switch]$Fast,
    [ValidateRange(1,65535)]
    [int]$Port = 8765,
    [switch]$Help
)
$ErrorActionPreference = 'Stop'

if ($InstallPrerequisites -and $NoSetup) {
    throw 'Use either -InstallPrerequisites or -NoSetup.'
}
if ($Fast -and $NoSetup) {
    throw 'Use either -Fast or -NoSetup.'
}

function Refresh-Path {
    $machine = [Environment]::GetEnvironmentVariable('Path', 'Machine')
    $user = [Environment]::GetEnvironmentVariable('Path', 'User')
    $env:Path = "$env:Path;$machine;$user;$env:USERPROFILE\.cargo\bin"
}

function Install-Package($Package, [string[]]$Extra = @()) {
    if (-not (Get-Command winget.exe -ErrorAction SilentlyContinue)) {
        throw 'winget is required for automatic installation. See AGENTS.md for manual setup.'
    }
    & winget.exe install --id $Package --exact --accept-source-agreements --accept-package-agreements @Extra
    if ($LASTEXITCODE -ne 0) { throw "winget failed to install $Package (exit $LASTEXITCODE)." }
    Refresh-Path
}

if ($Help) {
    @'
Run .\scripts\run-server.ps1 [-InstallPrerequisites] [-NoSetup | -Rebuild] [-Fast] [-Port 8765]
-InstallPrerequisites installs Visual C++ Build Tools and Rustup as needed.
-NoSetup serves the existing Wasm bundles. -Rebuild forces a fresh build.
-Fast builds unoptimized bundles for local iteration only; never deploy them.
'@ | Write-Output
    exit 0
}

if ($InstallPrerequisites) {
    $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
    $vcTools = if (Test-Path -LiteralPath $vswhere) {
        & $vswhere -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
    }
    if (-not $vcTools) {
        Install-Package 'Microsoft.VisualStudio.2022.BuildTools' @(
            '--override', '--wait --passive --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended'
        )
    }
    if (-not (Get-Command rustup.exe -ErrorAction SilentlyContinue)) { Install-Package 'Rustlang.Rustup' }
    $activeToolchain = & rustup.exe show active-toolchain
    if ($LASTEXITCODE -ne 0 -or -not $activeToolchain) {
        & rustup.exe default stable
        if ($LASTEXITCODE -ne 0) { throw 'Rustup could not install the stable toolchain.' }
    }
}

if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    throw 'Cargo is required. Run with -InstallPrerequisites or install Rust through rustup and retry.'
}
$xtaskManifest = Join-Path $PSScriptRoot '..\rust\xtask\Cargo.toml'
& cargo build --release --manifest-path $xtaskManifest --target-dir (Join-Path $PSScriptRoot '..\rust\xtask\target')
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
$xtaskBin = Join-Path $PSScriptRoot '..\rust\xtask\target\release\xtask.exe'
$launchArgs = @('--port', "$Port")
if ($NoSetup) { $launchArgs += '--no-setup' }
if ($Rebuild) { $launchArgs += '--rebuild' }
if ($Fast) { $launchArgs += '--fast' }
& $xtaskBin @launchArgs
exit $LASTEXITCODE
