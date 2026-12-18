# PowerShell 7, x64 MSVC, Windows SDK. Only the integrated MIPCPlus ZIP is distributed.
# -InitializeSigning is explicit and never overwrites an existing identity.
# -SignedMsix accepts a pre-signed build input without accessing any private key.
[CmdletBinding(DefaultParameterSetName = 'Local')]
param(
    [string]$TargetDir = 'target',
    [Parameter(ParameterSetName = 'Local')]
    [switch]$SelfSigned,
    [Parameter(ParameterSetName = 'Local')]
    [switch]$InitializeSigning,
    [Parameter(ParameterSetName = 'Local')]
    [string]$SigningDirectory = 'D:\WorkFiles\AppSignature\Windows',
    [Parameter(Mandatory, ParameterSetName = 'Signed')]
    [ValidateNotNullOrEmpty()]
    [string]$SignedMsix,
    [Parameter(ParameterSetName = 'Signed')]
    [string]$PublicCertificate
)

$ErrorActionPreference = 'Stop'
if ($PSVersionTable.PSVersion.Major -lt 7) { throw 'Use PowerShell 7 for integrated builds.' }
. (Join-Path $PSScriptRoot 'LocalRelease.ps1')
function Assert-MiDropFileVersion {
    param([string]$Path, [string]$ExpectedVersion)
    $name = [IO.Path]::GetFileName($Path)
    $info = [Diagnostics.FileVersionInfo]::GetVersionInfo($Path)
    if ($info.ProductName -cne 'MIPCPlus' -or $info.OriginalFilename -cne $name -or
        $info.ProductVersion -cne $ExpectedVersion -or $info.FileVersion -cne $ExpectedVersion) {
        throw "Incorrect Windows file properties in $name (expected MIPCPlus $ExpectedVersion)"
    }
}

$repo = Split-Path -Parent $PSScriptRoot
$verify = Join-Path $PSScriptRoot 'Verify.ps1'
$oldPayload = $env:MIPCM_MIDROP_PAYLOAD
$oldCertificate = $env:MIPCM_MIDROP_LOCAL_CERTIFICATE
$oldSkip = $env:MIPCM_SKIP_GUI_MANIFEST
Push-Location -LiteralPath $repo
try {
    $env:MIPCM_MIDROP_PAYLOAD = $null
    $env:MIPCM_MIDROP_LOCAL_CERTIFICATE = $null
    $env:MIPCM_SKIP_GUI_MANIFEST = $null
    if (!(rustc -vV | Select-String '^host: x86_64-pc-windows-msvc$')) {
        throw 'MiDropExt requires x64 Windows and the MSVC toolchain.'
    }
    $target = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($TargetDir)
    $manifest = Join-Path $PSScriptRoot 'AppxManifest.xml'
    $package = [xml][IO.File]::ReadAllText($manifest)
    $metadata = cargo metadata --locked --no-deps --format-version 1 | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { throw 'Unable to read Cargo metadata' }
    $version = ($metadata.packages | Where-Object name -eq 'mipcplus').version
    if ($version -notmatch '^\d+\.\d+\.\d+$' -or
        ($metadata.packages | Where-Object name -eq 'mipcplus-midrop').version -ne $version -or
        $package.Package.Identity.Version -ne "$version.0") {
        throw 'Both Cargo packages and the MiDropExt manifest must share one version.'
    }

    if ($SignedMsix) {
        $payload = (Resolve-Path -LiteralPath $SignedMsix).Path
        $certPath = if ($PublicCertificate) { (Resolve-Path -LiteralPath $PublicCertificate).Path }
        & $verify -PackagePath $payload -ExpectedCertificate $certPath
    } else {
        $signing = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($SigningDirectory)
        if ($signing.StartsWith("$repo\", [StringComparison]::OrdinalIgnoreCase) -or $signing -eq $repo) {
            throw 'Keep signing material outside the repository.'
        }
        $certPath = Join-Path $signing 'MiDropExt.cer'
        if ($InitializeSigning) {
            New-MiDropSigningIdentity $signing $package.Package.Identity.Publisher
        }
        if (!(Test-Path -LiteralPath $certPath) -or !(Test-Path -LiteralPath (Join-Path $signing 'MiDropExt.pfx.dpapi'))) {
            throw 'No persistent signing identity. Restore the original pair or use -InitializeSigning once for a new publisher.'
        }
        $sdk = Get-ChildItem -Path "$([Environment]::GetFolderPath('ProgramFilesX86'))\Windows Kits\10\bin\10.*\x64\makeappx.exe" -File |
            Sort-Object { [version]$_.Directory.Parent.Name } -Descending | Select-Object -First 1
        if (!$sdk) { throw 'Install the Windows 11 SDK (MakeAppx.exe).' }
        & cargo build --locked --release --target-dir $target -p mipcplus-midrop
        if ($LASTEXITCODE -ne 0) { throw 'Unable to build MiDropExt' }

        $out = Join-Path $target 'midrop'
        $layout = Join-Path $out 'layout-mipcplus'
        [void][IO.Directory]::CreateDirectory($layout)
        $inputs = [ordered]@{
            'AppxManifest.xml' = $manifest
            'NOTICE.txt' = Join-Path $PSScriptRoot 'NOTICE.txt'
            'mipcplus_midrop.dll' = Join-Path $target 'release\mipcplus_midrop.dll'
            'MiDropShare.exe' = Join-Path $target 'release\MiDropShare.exe'
            'Logo.png' = Join-Path $repo 'assets\MiDrop.png'
            'MiDrop.ico' = Join-Path $repo 'assets\MiDrop.ico'
        }
        foreach ($name in 'mipcplus_midrop.dll', 'MiDropShare.exe') {
            Assert-MiDropFileVersion $inputs[$name] $version
        }
        foreach ($entry in (Get-ChildItem -LiteralPath $layout -Force)) {
            if (!$inputs.Contains($entry.Name) -or $entry.PSIsContainer -or
                ($entry.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
                throw "Unexpected layout entry: $($entry.Name)"
            }
        }
        foreach ($name in $inputs.Keys) {
            Copy-Item -LiteralPath $inputs[$name] -Destination (Join-Path $layout $name) -Force
        }
        $payload = Join-Path $out 'MiDropExt.msix'
        $reuse = $false
        if (Test-Path -LiteralPath $payload) {
            $previous = Get-Item -LiteralPath $payload -Force
            if ($previous.PSIsContainer -or ($previous.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
                throw 'Unexpected MSIX output path.'
            }
            try {
                & $verify -PackagePath $payload -ExpectedCertificate $certPath -Inputs $inputs
                $reuse = $true
                Write-Host 'Reusing verified MSIX. No signing key was opened.'
            } catch {
                Write-Host "Rebuilding MSIX: $($_.Exception.Message)"
            }
        }
        if (!$reuse) {
            & $sdk.FullName pack /d $layout /p $payload /o /h SHA256
            if ($LASTEXITCODE -ne 0) { throw 'The Windows SDK rejected the extension package.' }
            $signTool = Join-Path $sdk.Directory.FullName 'signtool.exe'
            Set-MiDropLocalSignature $payload $signing $package.Package.Identity.Publisher $signTool
            & $verify -PackagePath $payload -ExpectedCertificate $certPath -Inputs $inputs
        }
    }

    $env:MIPCM_MIDROP_PAYLOAD = $payload
    $env:MIPCM_MIDROP_LOCAL_CERTIFICATE = $certPath
    & cargo build --locked --release --target-dir $target --bin MIPCPlus_CLI --bin MIPCPlus_GUI
    if ($LASTEXITCODE -ne 0) { throw 'Unable to embed signed MiDropExt' }

    $folder = "MIPCPlus-$version-x64-" + [DateTime]::UtcNow.ToString('yyyyMMdd-HHmmssfff')
    $release = Join-Path $target "releases\$folder"
    [void](New-Item -Path $release -ItemType Directory -Force)
    $archive = Join-Path $release "MIPCPlus_v$($version)_x64.zip"
    $files = [ordered]@{
        'MIPCPlus_CLI.exe' = Join-Path $target 'release\MIPCPlus_CLI.exe'
        'MIPCPlus_GUI.exe' = Join-Path $target 'release\MIPCPlus_GUI.exe'
        'NOTICE.txt' = Join-Path $PSScriptRoot 'NOTICE.txt'
        'LICENSE' = Join-Path $repo 'LICENSE'
    }
    if ($certPath) {
        $files['Install.zh-CN.txt'] = Join-Path $PSScriptRoot 'Install.zh-CN.txt'
        $files['MiDropExt.cer'] = $certPath
    }
    # A successful Cargo exit alone does not prove that both release targets used the signed inputs.
    $content = [Text.Encoding]::Latin1
    $msix = $content.GetString([IO.File]::ReadAllBytes($payload))
    $der = if ($certPath) { $content.GetString([IO.File]::ReadAllBytes($certPath)) }
    foreach ($name in 'MIPCPlus_CLI.exe', 'MIPCPlus_GUI.exe') {
        Assert-MiDropFileVersion $files[$name] $version
        $exe = $content.GetString([IO.File]::ReadAllBytes($files[$name]))
        if (!$exe.Contains($msix, [StringComparison]::Ordinal) -or
            ($der -and !$exe.Contains($der, [StringComparison]::Ordinal))) {
            throw "Signed extension or public certificate missing from $name"
        }
    }
    Write-MiDropArchive $archive $files
} finally {
    $env:MIPCM_MIDROP_PAYLOAD = $oldPayload
    $env:MIPCM_MIDROP_LOCAL_CERTIFICATE = $oldCertificate
    $env:MIPCM_SKIP_GUI_MANIFEST = $oldSkip
    Pop-Location
}
