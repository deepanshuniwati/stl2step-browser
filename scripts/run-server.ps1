# Start STL2STEP Browser on Windows.
# Run with -Help for options or -InstallPrerequisites on a fresh checkout.
param(
    [switch]$InstallPrerequisites,
    [switch]$NoSetup,
    [switch]$Rebuild,
    [ValidateRange(1,65535)]
    [int]$Port = 8765,
    [switch]$Help
)
$ErrorActionPreference = 'Stop'

if ($InstallPrerequisites -and $NoSetup) {
    throw 'Use either -InstallPrerequisites or -NoSetup.'
}

function Find-Python {
    foreach ($launcher in 'py.exe', 'python.exe') {
        $prefix = @()
        if ($launcher -eq 'py.exe') { $prefix = @('-3') }
        foreach ($tool in (Get-Command $launcher -CommandType Application -All -ErrorAction SilentlyContinue)) {
            try {
                $version = & $tool.Source @prefix --version 2>$null
            } catch {
                continue
            }
            if ($LASTEXITCODE -eq 0 -and "$version" -match '^Python (\d+\.\d+)') {
                if ([version]$Matches[1] -ge [version]'3.10') {
                    return @{ Exe = $tool.Source; Prefix = $prefix }
                }
            }
        }
    }
    return $null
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
Run .\scripts\run-server.ps1 [-InstallPrerequisites] [-NoSetup | -Rebuild] [-Port 8765]
-InstallPrerequisites installs Python, Visual C++ Build Tools and Rustup as needed.
-NoSetup serves the existing Wasm bundles. -Rebuild forces a fresh build.
'@ | Write-Output
    exit 0
}

if ($InstallPrerequisites) {
    if (-not (Find-Python)) { Install-Package 'Python.Python.3.12' }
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

$python = Find-Python
if (-not $python) {
    throw 'Python 3.10+ is required. Run with -InstallPrerequisites or install Python and retry.'
}
$prefix = $python.Prefix
$launchArgs = @('--port', "$Port")
if ($NoSetup) { $launchArgs += '--no-setup' }
if ($Rebuild) { $launchArgs += '--rebuild' }
& $python.Exe @prefix (Join-Path $PSScriptRoot 'start_server.py') @launchArgs
exit $LASTEXITCODE
