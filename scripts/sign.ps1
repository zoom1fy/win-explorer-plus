#requires -Version 5.1
<#
.SYNOPSIS
Signs WinExplorer+ executables and verifies the signatures with signtool.exe.

.DESCRIPTION
Uses either a PFX file (CertificatePath + optional CertificatePassword) or an
already imported certificate in the current user's certificate store
(CertificateThumbprint). Every file is signed with SHA-256 and an RFC 3161
timestamp, then verified with `signtool verify /pa /v`.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string[]] $Path,

    [string] $CertificatePath = '',

    [string] $CertificatePassword = '',

    [string] $CertificateThumbprint = '',

    [string] $TimestampUrl = 'http://timestamp.digicert.com',

    [string] $Description = 'WinExplorer+',

    [switch] $VerifyOnly
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

if (-not $Path -or $Path.Count -eq 0) {
    throw 'No files to sign.'
}
if (-not $VerifyOnly) {
    if (-not $CertificatePath -and -not $CertificateThumbprint) {
        throw 'Provide either -CertificatePath or -CertificateThumbprint.'
    }
    if ($CertificatePath -and $CertificateThumbprint) {
        throw 'Provide either -CertificatePath or -CertificateThumbprint, not both.'
    }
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

$signTool = Find-SignTool
$resolvedCertificate = ''
if ($CertificatePath) {
    $resolvedCertificate = (Resolve-Path -LiteralPath $CertificatePath).Path
}

foreach ($item in $Path) {
    if (-not (Test-Path -LiteralPath $item)) {
        throw "File to sign does not exist: $item"
    }
    $file = (Resolve-Path -LiteralPath $item).Path
    if (-not $VerifyOnly) {
        $arguments = @(
            'sign',
            '/fd', 'SHA256',
            '/tr', $TimestampUrl,
            '/td', 'SHA256',
            '/d', $Description
        )
        if ($resolvedCertificate) {
            $arguments += @('/f', $resolvedCertificate)
            if ($CertificatePassword) {
                $arguments += @('/p', $CertificatePassword)
            }
        }
        else {
            $arguments += @('/sha1', $CertificateThumbprint)
        }
        $arguments += $file

        Write-Host "Signing $file"
        & $signTool @arguments
        if ($LASTEXITCODE -ne 0) {
            throw "signtool sign failed for $file (exit code $LASTEXITCODE)."
        }
    }

    & $signTool verify /pa /v $file
    if ($LASTEXITCODE -ne 0) {
        throw "signtool verify failed for $file (exit code $LASTEXITCODE)."
    }
    Write-Host "Verified $file"
}
