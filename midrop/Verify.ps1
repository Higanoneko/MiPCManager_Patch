# Verify before embedding. The public key is extracted from the actual MSIX signer.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$PackagePath,
    [string]$ExpectedCertificate,
    [string]$CertificateOutput,
    [Collections.IDictionary]$Inputs
)
$ErrorActionPreference = 'Stop'

function Get-MiDropEntryBytes([IO.Compression.ZipArchiveEntry]$Entry) {
    $stream = $Entry.Open()
    $memory = [IO.MemoryStream]::new()
    try { $stream.CopyTo($memory); return ,$memory.ToArray() }
    finally { $stream.Dispose(); $memory.Dispose() }
}

# Match the signed MSIX metadata to the archive, then the signed block map to every input.
# https://github.com/microsoft/msix-packaging/blob/master/src/inc/internal/AppxSignature.hpp
function Confirm-MiDropBlocks($Zip, $Cms, [string[]]$Files) {
    if ($Cms.ContentInfo.ContentType.Value -ne '1.3.6.1.4.1.311.2.1.4') { throw 'Unexpected CMS content type.' }
    $reader = [System.Formats.Asn1.AsnReader]::new($Cms.ContentInfo.Content, 'DER')
    $content = $reader.ReadSequence()
    [void]$content.ReadEncodedValue()
    $digest = $content.ReadSequence()
    $algorithm = $digest.ReadSequence()
    if ($algorithm.ReadObjectIdentifier() -ne '2.16.840.1.101.3.4.2.1') { throw 'Expected SHA-256.' }
    $hashes = $digest.ReadOctetString()
    $digest.ThrowIfNotEmpty()
    $content.ThrowIfNotEmpty()
    $reader.ThrowIfNotEmpty()
    $metadata = @{ AXCT = '[Content_Types].xml'; AXBM = 'AppxBlockMap.xml' }
    if ($Zip.GetEntry('AppxMetadata/CodeIntegrity.cat')) { $metadata.AXCI = 'AppxMetadata/CodeIntegrity.cat' }
    if ([Text.Encoding]::ASCII.GetString($hashes, 0, 4) -cne 'APPX' -or
        $hashes.Length -ne 4 + 36 * (2 + $metadata.Count)) { throw 'Invalid MSIX digest.' }
    $hash = [Security.Cryptography.SHA256]::Create()
    try {
        for ($offset = 4; $offset -lt $hashes.Length; $offset += 36) {
            $tag = [Text.Encoding]::ASCII.GetString($hashes, $offset, 4)
            if (!$metadata.ContainsKey($tag)) { continue }
            $name = $metadata[$tag]
            $bytes = Get-MiDropEntryBytes $Zip.GetEntry($name)
            if ([Convert]::ToBase64String($hash.ComputeHash($bytes)) -cne
                [Convert]::ToBase64String($hashes, $offset + 4, 32)) { throw "Invalid signed metadata: $name" }
            if ($tag -ceq 'AXBM') { $map = [xml][Text.Encoding]::UTF8.GetString($bytes) }
            $metadata.Remove($tag)
        }
        if ($metadata.Count -or $map.BlockMap.HashMethod -cne 'http://www.w3.org/2001/04/xmlenc#sha256' -or
            (Compare-Object -CaseSensitive $Files @($map.BlockMap.File.Name))) { throw 'Unexpected MSIX block map.' }
        foreach ($file in $map.BlockMap.File) {
            $entry = $Zip.GetEntry($file.Name)
            if ($entry.Length -ne [long]$file.Size) { throw "Wrong size: $($file.Name)" }
            $inputStream = [IO.BinaryReader]::new($entry.Open())
            try {
                foreach ($block in $file.Block) {
                    $bytes = $inputStream.ReadBytes(65536)
                    if (!$bytes.Length -or [Convert]::ToBase64String($hash.ComputeHash($bytes)) -cne $block.Hash) {
                        throw "Invalid signed file block: $($file.Name)"
                    }
                }
                if ($inputStream.ReadBytes(1).Length) { throw "Unverified trailing data: $($file.Name)" }
            } finally { $inputStream.Dispose() }
        }
    } finally { $hash.Dispose() }
}

$manifest = Join-Path $PSScriptRoot 'AppxManifest.xml'
$identity = ([xml][IO.File]::ReadAllText($manifest)).Package.Identity
$zip = [IO.Compression.ZipFile]::OpenRead($PackagePath)
try {
    $files = @('AppxManifest.xml','NOTICE.txt','mipcplus_midrop.dll','MiDropShare.exe','Logo.png','MiDrop.ico')
    $required = $files + @('AppxBlockMap.xml','[Content_Types].xml','AppxSignature.p7x')
    $allowed = $required + @('AppxMetadata/CodeIntegrity.cat')
    $seen = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
    foreach ($entry in $zip.Entries) {
        if (!$seen.Add($entry.FullName) -or $entry.FullName -cnotin $allowed) {
            throw "Unexpected signed package entry: $($entry.FullName)"
        }
    }
    foreach ($name in $required) {
        if (!$seen.Contains($name)) { throw "Missing package entry: $name" }
    }
    # A pre-signed package must carry the same Explorer and Share icons as a local build.
    if (!$Inputs) {
        $Inputs = @{
            'AppxManifest.xml' = $manifest
            'NOTICE.txt' = Join-Path $PSScriptRoot 'NOTICE.txt'
            'MiDrop.ico' = Join-Path $PSScriptRoot '..\assets\MiDrop.ico'
            'Logo.png' = Join-Path $PSScriptRoot '..\assets\MiDrop.png'
        }
    }
    foreach ($name in $Inputs.Keys) {
        $stream = $zip.GetEntry($name).Open()
        try { $actual = (Get-FileHash -InputStream $stream -Algorithm SHA256).Hash }
        finally { $stream.Dispose() }
        if ($actual -ne (Get-FileHash -LiteralPath $Inputs[$name] -Algorithm SHA256).Hash) {
            throw "Signed package payload mismatch: $name"
        }
    }

    $bytes = Get-MiDropEntryBytes $zip.GetEntry('AppxSignature.p7x')
    if ([Text.Encoding]::ASCII.GetString($bytes, 0, 4) -cne 'PKCX') { throw 'Invalid MSIX signature header.' }
    $cms = [Security.Cryptography.Pkcs.SignedCms]::new()
    $cms.Decode([byte[]]$bytes[4..($bytes.Length - 1)])
    $cms.CheckSignature($true)
    if ($cms.SignerInfos.Count -ne 1 -or
        $cms.SignerInfos[0].DigestAlgorithm.Value -ne '2.16.840.1.101.3.4.2.1') {
        throw 'Expected a single SHA-256 signature.'
    }
    Confirm-MiDropBlocks $zip $cms $files

    $signer = $cms.SignerInfos[0].Certificate
    if (!$signer -or $signer.Subject -cne $identity.Publisher -or
        $signer.NotBefore -gt [DateTime]::Now -or $signer.NotAfter -le [DateTime]::Now) {
        throw 'Invalid signing certificate, publisher or validity period.'
    }
    $kind = 'public'
    if ($signer.Subject -ceq $signer.Issuer) {
        $kind = 'self'
        $constraints = $signer.Extensions['2.5.29.19']
        $usage = $signer.Extensions['2.5.29.15']
        $eku = $signer.Extensions['2.5.29.37'].EnhancedKeyUsages
        if (!$constraints -or $constraints.CertificateAuthority -or
            !$usage -or $usage.KeyUsages -ne 'DigitalSignature' -or
            $eku.Count -ne 1 -or $eku[0].Value -ne '1.3.6.1.5.5.7.3.3') {
            throw 'Only a non-CA leaf restricted to code signing can be offered for trust.'
        }
        if (!$ExpectedCertificate) { throw 'A self-signed package requires its matching public certificate.' }
    } elseif ((Get-AuthenticodeSignature -LiteralPath $PackagePath).Status -ne 'Valid') {
        throw 'The externally signed MSIX is not trusted by Windows.'
    }

    if ($ExpectedCertificate -and
        [Convert]::ToBase64String($signer.RawData) -cne [Convert]::ToBase64String([IO.File]::ReadAllBytes($ExpectedCertificate))) {
        throw 'MSIX signer does not match the expected public certificate.'
    }
    $expires = $signer.NotAfter.ToUniversalTime().ToString('yyyy-MM-dd HH:mm:ss', [Globalization.CultureInfo]::InvariantCulture)
    if ($CertificateOutput) {
        [IO.File]::WriteAllBytes($CertificateOutput, $signer.RawData)
        "$kind $expires"
    } else {
        Write-Host "Verified MSIX signature, metadata, $($files.Count) content files and $($Inputs.Count) build inputs."
        Write-Host "Public certificate SHA-256: $($signer.GetCertHashString([Security.Cryptography.HashAlgorithmName]::SHA256))"
        Write-Host "Public certificate expires (UTC): $expires"
    }
} finally { $zip.Dispose() }
