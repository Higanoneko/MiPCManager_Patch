# Build using Windows PowerShell 5.1 or pwsh on an x64 MSVC toolchain.
# -ExtensionOnly creates the SDK-validated layout and the MSIX for offline signing.
# -SignedMsix accepts a previously signed copy and never enables development mode.
[CmdletBinding()]
param(
    [string]$TargetDir = 'target',
    [switch]$ExtensionOnly,
    [string]$SignedMsix
)

$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$oldPayload = $env:MIPCM_MIDROP_PAYLOAD
Push-Location -LiteralPath $repo
try {
    $env:MIPCM_MIDROP_PAYLOAD = $null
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
        Write-Host "Unsigned MSIX for signing: $msix"
    }
    if (!$ExtensionOnly) {
        $env:MIPCM_MIDROP_PAYLOAD = $payload
        & cargo build --locked --release --target-dir $target --bin MiPCM_CLI --bin MiPCM_GUI
        if ($LASTEXITCODE -ne 0) { throw 'Unable to embed MiDropExt' }
    }
} finally {
    $env:MIPCM_MIDROP_PAYLOAD = $oldPayload
    Pop-Location
}
