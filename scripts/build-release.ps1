#requires -Version 5.1
<#
.SYNOPSIS
Builds the WinExplorer+ release artifacts: portable zip, installer and checksums.

.DESCRIPTION
The version is read from [workspace.package] version in Cargo.toml (the single
source of truth) and embedded in the executables by cargo/tauri-winres.

Outputs to dist/:
  WinExplorerPlus-<version>-x64-portable.zip
  WinExplorerPlus-<version>-x64-setup.exe   (unless -SkipInstaller)
  SHA256SUMS.txt

Code signing is enabled when -CertificatePath or -CertificateThumbprint is
supplied. A PFX file is imported temporarily into CurrentUser\My so the
password never reaches signtool or Inno Setup command lines. Executables are
signed before packaging; Inno Setup signs the setup and its uninstaller through
its SignTool directive, then the setup signature is verified.

.EXAMPLE
pwsh -File scripts/build-release.ps1

.EXAMPLE
pwsh -File scripts/build-release.ps1 -SkipInstaller

.EXAMPLE
pwsh -File scripts/build-release.ps1 -CertificatePath cert.pfx -CertificatePassword $env:PFX_PASSWORD
#>
[CmdletBinding()]
param(
    [switch] $SkipBuild,

    [switch] $SkipInstaller,

    [string] $CertificatePath = '',

    [string] $CertificatePassword = '',

    [string] $CertificateThumbprint = '',

    [string] $TimestampUrl = 'http://timestamp.digicert.com',

    [string] $IsccPath = ''
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$root = Split-Path -Parent $PSScriptRoot

function Get-WorkspaceVersion {
    param([Parameter(Mandatory = $true)][string] $Root)

    $manifestPath = Join-Path $Root 'Cargo.toml'
    $manifest = [System.IO.File]::ReadAllText($manifestPath)
    $section = [regex]::Match(
        $manifest,
        '(?ms)^\[workspace\.package\]\s*\r?\n(.*?)(?=^\[|\z)'
    )
    if (-not $section.Success) {
        throw "No [workspace.package] section in $manifestPath"
    }
    $versionMatch = [regex]::Match($section.Groups[1].Value, '(?m)^version\s*=\s*"([^"]+)"')
    if (-not $versionMatch.Success) {
        throw "No workspace.package.version in $manifestPath"
    }
    $value = $versionMatch.Groups[1].Value
    if ($value -notmatch '^\d+\.\d+\.\d+([-+][0-9A-Za-z.-]+)?$') {
        throw "Unsupported workspace version '$value' (expected semver x.y.z)"
    }
    return $value
}

function Convert-ToVersionInfoVersion {
    param([Parameter(Mandatory = $true)][string] $Version)

    $numeric = ($Version -split '[-+]', 2)[0]
    $parts = @($numeric.Split('.'))
    if ($parts.Count -ne 3) {
        throw "Version '$Version' is not numeric x.y.z"
    }
    return "$($parts[0]).$($parts[1]).$($parts[2]).0"
}

function ConvertTo-ProcessArgument {
    param([Parameter(Mandatory = $true)][AllowEmptyString()][string] $Value)

    if ($Value -eq '') {
        return '""'
    }
    if ($Value -notmatch '[\s"]') {
        return $Value
    }
    # Inno Setup's command-line parser reads doubled quotes inside a quoted
    # argument (e.g. /SWxpSign="""path with spaces"" args $f").
    $escaped = $Value -replace '"', '""'
    $escaped = [regex]::Replace($escaped, '(\\+)$', '$1$1')
    return '"' + $escaped + '"'
}

function Invoke-ExternalProcess {
    param(
        [Parameter(Mandatory = $true)][string] $FilePath,
        [Parameter(Mandatory = $true)][string[]] $ArgumentList
    )

    # Start-Process with a pre-quoted command line preserves the sign command
    # passed to ISCC via /SWxpSign=... .
    $commandLine = ($ArgumentList | ForEach-Object { ConvertTo-ProcessArgument $_ }) -join ' '
    $process = Start-Process -FilePath $FilePath -ArgumentList $commandLine -NoNewWindow -Wait -PassThru
    return $process.ExitCode
}

function Find-SignTool {
    $command = Get-Command signtool.exe -ErrorAction SilentlyContinue
    if ($command) {
        return $command.Source
    }

    $roots = @()
    if (${env:ProgramFiles(x86)}) {
        $roots += (Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\bin')
        $roots += (Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\8.1\bin')
    }
    if ($env:ProgramFiles) {
        $roots += (Join-Path $env:ProgramFiles 'Windows Kits\10\bin')
    }

    foreach ($root in $roots) {
        if (-not (Test-Path -LiteralPath $root)) {
            continue
        }
        $candidate = Get-ChildItem -LiteralPath $root -Directory -ErrorAction SilentlyContinue |
            Sort-Object Name -Descending |
            ForEach-Object { Join-Path $_.FullName 'x64\signtool.exe' } |
            Where-Object { Test-Path -LiteralPath $_ } |
            Select-Object -First 1
        if ($candidate) {
            return $candidate
        }
    }

    throw 'signtool.exe was not found. Install the Windows SDK or add signtool.exe to PATH.'
}

function Get-InnoSignCommand {
    param(
        [Parameter(Mandatory = $true)][string] $SignTool,
        [Parameter(Mandatory = $true)][string] $Thumbprint,
        [Parameter(Mandatory = $true)][string] $Timestamp
    )

    $parts = @(
        '"' + $SignTool + '"',
        'sign', '/fd', 'SHA256',
        '/tr', ('"' + $Timestamp + '"'),
        '/td', 'SHA256',
        '/d', '"WinExplorer+"',
        '/sha1', $Thumbprint,
        '$f'
    )
    # Inno Setup replaces $f with the quoted file name.
    return ($parts -join ' ')
}

function Find-Iscc {
    param([string] $Requested)

    if ($Requested) {
        if (-not (Test-Path -LiteralPath $Requested)) {
            throw "ISCC.exe not found at $Requested"
        }
        return (Resolve-Path -LiteralPath $Requested).Path
    }

    $command = Get-Command iscc.exe -ErrorAction SilentlyContinue
    if ($command) {
        return $command.Source
    }

    $candidates = @()
    if (${env:ProgramFiles(x86)}) {
        $candidates += (Join-Path ${env:ProgramFiles(x86)} 'Inno Setup 6\ISCC.exe')
    }
    if ($env:ProgramFiles) {
        $candidates += (Join-Path $env:ProgramFiles 'Inno Setup 6\ISCC.exe')
    }
    foreach ($candidate in $candidates) {
        if (Test-Path -LiteralPath $candidate) {
            return $candidate
        }
    }

    throw 'ISCC.exe not found. Install Inno Setup 6 (https://jrsoftware.org/isinfo.php), pass -IsccPath, or use -SkipInstaller.'
}

if ($CertificatePath -and $CertificateThumbprint) {
    throw 'Specify either -CertificatePath or -CertificateThumbprint, not both.'
}

$version = Get-WorkspaceVersion -Root $root
$versionInfoVersion = Convert-ToVersionInfoVersion -Version $version
$baseName = "WinExplorerPlus-$version-x64"
$distDir = Join-Path $root 'dist'
$targetRoot = Join-Path $root 'target'
if ($env:CARGO_TARGET_DIR) {
    $targetRoot = $env:CARGO_TARGET_DIR
    if (-not [System.IO.Path]::IsPathRooted($targetRoot)) {
        $targetRoot = Join-Path $root $targetRoot
    }
}
$releaseDir = Join-Path $targetRoot 'release'
$desktopExe = Join-Path $releaseDir 'wxp-desktop.exe'
$cliExe = Join-Path $releaseDir 'wxp.exe'
$readme = Join-Path $root 'README.md'
$signScript = Join-Path $PSScriptRoot 'sign.ps1'
$issScript = Join-Path $root 'installer\wxp.iss'
$signing = ($CertificatePath -ne '') -or ($CertificateThumbprint -ne '')
$importedThumbprint = ''

Write-Host "== WinExplorer+ $version ($versionInfoVersion) =="

try {
    if ($CertificatePath) {
        $importParams = @{
            FilePath          = (Resolve-Path -LiteralPath $CertificatePath).Path
            CertStoreLocation = 'Cert:\CurrentUser\My'
        }
        if ($CertificatePassword) {
            $importParams.Password = ConvertTo-SecureString -String $CertificatePassword -AsPlainText -Force
        }
        Write-Host 'Importing the PFX certificate into CurrentUser\My for signing...'
        $imported = Import-PfxCertificate @importParams
        $importedThumbprint = $imported.Thumbprint
        $CertificateThumbprint = $importedThumbprint
        $CertificatePath = ''
    }

    if (-not $SkipBuild) {
        Push-Location $root
        try {
            Write-Host 'Building workspace in release mode...'
            & cargo build --workspace --release --locked
            if ($LASTEXITCODE -ne 0) {
                throw "cargo build failed (exit code $LASTEXITCODE)."
            }
        }
        finally {
            Pop-Location
        }
    }

    foreach ($file in @($desktopExe, $cliExe)) {
        if (-not (Test-Path -LiteralPath $file)) {
            throw "Missing release binary: $file (run without -SkipBuild)."
        }
    }

    if ($signing) {
        & $signScript `
            -Path @($desktopExe, $cliExe) `
            -CertificateThumbprint $CertificateThumbprint `
            -TimestampUrl $TimestampUrl
    }
    else {
        Write-Warning 'No signing certificate supplied; artifacts will be unsigned.'
    }

    if (Test-Path -LiteralPath $distDir) {
        Remove-Item -LiteralPath $distDir -Recurse -Force
    }
    New-Item -ItemType Directory -Path $distDir | Out-Null

    # Portable build: executables plus the README at the root of the zip.
    $stageDir = Join-Path $distDir 'portable'
    New-Item -ItemType Directory -Path $stageDir | Out-Null
    Copy-Item -LiteralPath $desktopExe -Destination $stageDir
    Copy-Item -LiteralPath $cliExe -Destination $stageDir
    if (Test-Path -LiteralPath $readme) {
        Copy-Item -LiteralPath $readme -Destination $stageDir
    }
    $portableZip = Join-Path $distDir "$baseName-portable.zip"
    Compress-Archive -Path (Join-Path $stageDir '*') -DestinationPath $portableZip -CompressionLevel Optimal
    Remove-Item -LiteralPath $stageDir -Recurse -Force
    Write-Host "Portable archive: $portableZip"

    $installerExe = Join-Path $distDir "$baseName-setup.exe"
    if (-not $SkipInstaller) {
        $iscc = Find-Iscc -Requested $IsccPath
        $isccArgs = @(
            "/DAppVersion=$version",
            "/DVersionInfoVersion=$versionInfoVersion",
            "/DSourceDir=$releaseDir",
            "/DOutputDir=$distDir"
        )
        if ($signing) {
            $innoSign = Get-InnoSignCommand `
                -SignTool (Find-SignTool) `
                -Thumbprint $CertificateThumbprint `
                -Timestamp $TimestampUrl
            $isccArgs += '/DUseSignTool=1'
            $isccArgs += "/SWxpSign=$innoSign"
        }
        $isccArgs += $issScript

        Write-Host "Building installer with $iscc..."
        $isccExit = Invoke-ExternalProcess -FilePath $iscc -ArgumentList $isccArgs
        if ($isccExit -ne 0) {
            throw "ISCC failed (exit code $isccExit)."
        }
        if (-not (Test-Path -LiteralPath $installerExe)) {
            throw "Installer output was not created: $installerExe"
        }

        if ($signing) {
            # Inno Setup signed Setup and its uninstaller via SignTool; verify.
            & $signScript -Path @($installerExe) -VerifyOnly
        }
        Write-Host "Installer: $installerExe"
    }

    $artifacts = @($portableZip)
    if (-not $SkipInstaller) {
        $artifacts += $installerExe
    }
    $checksumLines = foreach ($artifact in $artifacts) {
        $hash = (Get-FileHash -LiteralPath $artifact -Algorithm SHA256).Hash.ToLowerInvariant()
        "$hash  $(Split-Path -Leaf $artifact)"
    }
    $checksums = Join-Path $distDir 'SHA256SUMS.txt'
    [System.IO.File]::WriteAllLines($checksums, [string[]] $checksumLines, (New-Object System.Text.UTF8Encoding($false)))
    Write-Host "Checksums: $checksums"

    Write-Host ''
    Write-Host "Artifacts in ${distDir}:"
    Get-ChildItem -LiteralPath $distDir -File | Sort-Object Name | ForEach-Object {
        Write-Host ("  {0} ({1:N0} bytes)" -f $_.Name, $_.Length)
    }
}
finally {
    if ($importedThumbprint) {
        Remove-Item -LiteralPath "Cert:\CurrentUser\My\$importedThumbprint" -Force -ErrorAction SilentlyContinue
    }
}
