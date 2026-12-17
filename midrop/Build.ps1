# Build using Windows PowerShell 5.1 or pwsh on an x64 MSVC toolchain.
# -ExtensionOnly creates the SDK-validated layout and the MSIX for offline signing.
# -SignedMsix accepts a previously signed copy and never enables development mode.
# -SelfSigned builds a local release with a one-time signer and a public .cer.
[CmdletBinding(DefaultParameterSetName = 'Development')]
param(
    [string]$TargetDir = 'target',
    [switch]$ExtensionOnly,
    [Parameter(Mandatory, ParameterSetName = 'Signed')]
    [ValidateNotNullOrEmpty()]
    [string]$SignedMsix,
    [Parameter(Mandatory, ParameterSetName = 'Local')]
    [switch]$SelfSigned
)

$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$oldPayload = $env:MIPCM_MIDROP_PAYLOAD
$oldCertificate = $env:MIPCM_MIDROP_LOCAL_CERTIFICATE
Push-Location -LiteralPath $repo
try {
    $env:MIPCM_MIDROP_PAYLOAD = $null
    $env:MIPCM_MIDROP_LOCAL_CERTIFICATE = $null
    if ($SelfSigned) {
        if ($PSVersionTable.PSVersion.Major -lt 7) { throw 'Use PowerShell 7 for -SelfSigned.' }
        . (Join-Path $PSScriptRoot 'LocalRelease.ps1')
    }
    if (!(rustc -vV | Select-String '^host: x86_64-pc-windows-msvc$')) {
        throw 'MiDropExt requires x64 Windows and the MSVC toolchain.'
    }
    $target = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($TargetDir)
    $manifest = Join-Path $PSScriptRoot 'AppxManifest.xml'
    $package = [xml][IO.File]::ReadAllText($manifest)
    $metadata = cargo metadata --locked --no-deps --format-version 1 | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { throw 'Unable to read Cargo metadata' }
    $version = ($metadata.packages | Where-Object name -eq 'mipcmanager_patch').version
    if ($package.Package.Identity.Version -ne "$version.0") {
        throw 'The MiDropExt manifest and patcher versions must match.'
    }

    if ($SignedMsix) {
        $payload = (Resolve-Path -LiteralPath $SignedMsix).Path
        if ([IO.Path]::GetExtension($payload) -ne '.msix' -or
            (Get-AuthenticodeSignature -LiteralPath $payload).Status -ne 'Valid') {
            throw 'SignedMsix must be a trusted, signed MSIX.'
        }
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        $zip = [IO.Compression.ZipFile]::OpenRead($payload)
        try {
            $reader = [IO.StreamReader]::new($zip.GetEntry('AppxManifest.xml').Open())
            try { $inner = [xml]$reader.ReadToEnd() } finally { $reader.Dispose() }
            if ($inner.OuterXml -cne $package.OuterXml) { throw 'Unexpected signed manifest.' }
        } finally { $zip.Dispose() }
    } else {
        $sdk = Get-ChildItem -Path "$([Environment]::GetFolderPath('ProgramFilesX86'))\Windows Kits\10\bin\10.*\x64\makeappx.exe" -File |
            Sort-Object { [version]$_.Directory.Parent.Name } -Descending | Select-Object -First 1
        if (!$sdk) { throw 'Install the Windows 11 SDK (MakeAppx.exe).' }
        & cargo build --locked --release --target-dir $target -p mipcm-midrop
        if ($LASTEXITCODE -ne 0) { throw 'Unable to build MiDropExt' }

        $out = Join-Path $target 'midrop'
        $payload = Join-Path $out 'layout'
        [void][IO.Directory]::CreateDirectory($payload)
        $inputs = [ordered]@{
            'AppxManifest.xml' = $manifest
            'NOTICE.txt' = Join-Path $PSScriptRoot 'NOTICE.txt'
            'mipcm_midrop.dll' = Join-Path $target 'release\mipcm_midrop.dll'
            'MiDropShare.exe' = Join-Path $target 'release\MiDropShare.exe'
            'Logo.png' = Join-Path $repo 'assets\MiPCManager.png'
            'MiDrop.ico' = Join-Path $repo 'assets\MiPCManager.ico'
        }
        foreach ($entry in (Get-ChildItem -LiteralPath $payload -Force)) {
            if (!$inputs.Contains($entry.Name) -or $entry.PSIsContainer -or
                ($entry.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
                throw "Unexpected layout entry: $($entry.Name)"
            }
        }
        foreach ($name in $inputs.Keys) {
            Copy-Item -LiteralPath $inputs[$name] -Destination (Join-Path $payload $name) -Force
        }
        $msix = Join-Path $out 'MiDropExt.msix'
        & $sdk.FullName pack /d $payload /p $msix /o /h SHA256
        if ($LASTEXITCODE -ne 0) { throw 'The Windows SDK rejected the extension package.' }
        if ($SelfSigned) {
            $release = Join-Path $out ("release-$version-" + [DateTime]::UtcNow.ToString('yyyyMMdd-HHmmssfff'))
            [void](New-Item -Path $release -ItemType Directory)
            $signed = Join-Path $release 'MiDropExt.msix'
            $certPath = Join-Path $release 'MiDropExt.cer'
            $signTool = Join-Path $sdk.Directory.FullName 'signtool.exe'
            Copy-Item -LiteralPath $msix -Destination $signed
            New-MiDropLocalSignature $signed $certPath $package.Package.Identity.Publisher $signTool
            Confirm-MiDropLocalPackage $signed $certPath $inputs
            $payload = $signed
            $env:MIPCM_MIDROP_LOCAL_CERTIFICATE = $certPath
            Write-Host "Local release directory: $release"
        } else {
            Write-Host "Unsigned MSIX for signing: $msix"
        }
    }
    if (!$ExtensionOnly) {
        $env:MIPCM_MIDROP_PAYLOAD = $payload
        & cargo build --locked --release --target-dir $target --bin MiPCM_CLI --bin MiPCM_GUI
        if ($LASTEXITCODE -ne 0) { throw 'Unable to embed MiDropExt' }
    }
    if ($SelfSigned) {
        $shared = [ordered]@{
            'MiDropExt.cer' = $certPath
            'Install.zh-CN.txt' = Join-Path $PSScriptRoot 'Install.zh-CN.txt'
            'NOTICE.txt' = Join-Path $PSScriptRoot 'NOTICE.txt'
            'LICENSE' = Join-Path $repo 'LICENSE'
        }
        Write-MiDropArchive (Join-Path $release "MiDropExt_v${version}_x64.zip") ($shared + @{
            'MiDropExt.msix' = $signed
        })
        if (!$ExtensionOnly) {
            Write-MiDropArchive (Join-Path $release "MiPCM_Patch_v${version}_x64.zip") ($shared + @{
                'MiPCM_CLI.exe' = Join-Path $target 'release\MiPCM_CLI.exe'
                'MiPCM_GUI.exe' = Join-Path $target 'release\MiPCM_GUI.exe'
            })
        }
    }
} finally {
    $env:MIPCM_MIDROP_PAYLOAD = $oldPayload
    $env:MIPCM_MIDROP_LOCAL_CERTIFICATE = $oldCertificate
    Pop-Location
}
