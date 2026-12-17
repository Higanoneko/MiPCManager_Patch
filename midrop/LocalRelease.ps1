# Called only by Build.ps1 -SelfSigned. No certificate import or deployment.
function New-MiDropLocalSignature {
    param([string]$PackagePath, [string]$CertificatePath, [string]$Publisher, [string]$SignTool)

    # Only a non-exportable per-build signing key exists. No PFX or store enrollment.
    $id = 'MiPCM-MiDropExt-' + [Guid]::NewGuid().ToString('N')
    $params = [Security.Cryptography.CngKeyCreationParameters]::new()
    $params.Provider = [Security.Cryptography.CngProvider]::MicrosoftSoftwareKeyStorageProvider
    $params.KeyUsage = [Security.Cryptography.CngKeyUsages]::Signing
    $params.ExportPolicy = [Security.Cryptography.CngExportPolicies]::None
    $params.Parameters.Add([Security.Cryptography.CngProperty]::new('Length', [BitConverter]::GetBytes([int]3072), 0))
    $cert = $rsa = $null
    $key = [Security.Cryptography.CngKey]::Create([Security.Cryptography.CngAlgorithm]::Rsa, $id, $params)
    try {
        $rsa = [Security.Cryptography.RSACng]::new($key)
        $request = [Security.Cryptography.X509Certificates.CertificateRequest]::new(
            $Publisher, $rsa, [Security.Cryptography.HashAlgorithmName]::SHA256,
            [Security.Cryptography.RSASignaturePadding]::Pkcs1)
        $usages = [Security.Cryptography.OidCollection]::new()
        [void]$usages.Add([Security.Cryptography.Oid]::new('1.3.6.1.5.5.7.3.3'))
        $request.CertificateExtensions.Add([Security.Cryptography.X509Certificates.X509BasicConstraintsExtension]::new($false, $false, 0, $true))
        $request.CertificateExtensions.Add([Security.Cryptography.X509Certificates.X509KeyUsageExtension]::new('DigitalSignature', $true))
        $request.CertificateExtensions.Add([Security.Cryptography.X509Certificates.X509EnhancedKeyUsageExtension]::new($usages, $false))
        $now = [DateTimeOffset]::UtcNow
        $cert = $request.CreateSelfSigned($now.AddMinutes(-10), $now.AddYears(1))
        [IO.File]::WriteAllBytes($CertificatePath, $cert.RawData)
        & $SignTool sign /fd SHA256 /f $CertificatePath /csp $params.Provider.Provider /kc $id $PackagePath
        if ($LASTEXITCODE) {throw 'SignTool could not sign the local MSIX.'}
    } finally {
        if ($cert) {$cert.Dispose()}
        if ($rsa) {$rsa.Dispose()}
        try { $key.Delete() } finally { $key.Dispose() }
    }
    if ([Security.Cryptography.CngKey]::Exists($id, $params.Provider)) {throw 'Temporary signing key still exists.'}
}

function Confirm-MiDropLocalPackage {
    param([string]$PackagePath, [string]$CertificatePath, [Collections.IDictionary]$Inputs)

    # A local signer is not trusted on the build machine. Check the newly created
    # signature and the exact input bytes separately. Windows enforces trust on install.
    $zip = [IO.Compression.ZipFile]::OpenRead($PackagePath)
    try {
        $names = @($Inputs.Keys) + @('AppxBlockMap.xml','[Content_Types].xml','AppxSignature.p7x','AppxMetadata/CodeIntegrity.cat')
        $seen = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
        foreach ($entry in $zip.Entries) {
            if (!$seen.Add($entry.FullName) -or $entry.FullName -cnotin $names) {
                throw "Unexpected signed package entry: $($entry.FullName)"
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
        $stream = $zip.GetEntry('AppxSignature.p7x').Open()
        $memory = [IO.MemoryStream]::new()
        try { $stream.CopyTo($memory); $bytes = $memory.ToArray() }
        finally { $stream.Dispose(); $memory.Dispose() }
        if ([Text.Encoding]::ASCII.GetString($bytes, 0, 4) -cne 'PKCX') { throw 'Invalid MSIX signature header.' }
        $cms = [Security.Cryptography.Pkcs.SignedCms]::new()
        $cms.Decode([byte[]]$bytes[4..($bytes.Length - 1)])
        $cms.CheckSignature($true)
        $expected = [Convert]::ToBase64String([IO.File]::ReadAllBytes($CertificatePath))
        if ($cms.SignerInfos.Count -ne 1 -or
            $cms.SignerInfos[0].DigestAlgorithm.Value -ne '2.16.840.1.101.3.4.2.1' -or
            [Convert]::ToBase64String($cms.SignerInfos[0].Certificate.RawData) -cne $expected) {
            throw 'The signed MSIX and the supplied public certificate do not match.'
        }
        Write-Host "Verified package signature and $($Inputs.Count) payload files."
        Write-Host "Public certificate SHA-256: $((Get-FileHash -LiteralPath $CertificatePath).Hash)"
        Write-Host "Public certificate expires (UTC): $($cms.SignerInfos[0].Certificate.NotAfter.ToUniversalTime().ToString('u'))"
    } finally { $zip.Dispose() }
}

function Write-MiDropArchive {
    param([string]$Path, [Collections.IDictionary]$Files)
    # The allowlist excludes any signing material other than the public certificate.
    $archive = [IO.Compression.ZipFile]::Open($Path, [IO.Compression.ZipArchiveMode]::Create)
    try {
        $lines = foreach ($name in $Files.Keys) {
            [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, $Files[$name], $name)
            '{0}  {1}' -f (Get-FileHash -LiteralPath $Files[$name] -Algorithm SHA256).Hash, $name
        }
        $writer = [IO.StreamWriter]::new($archive.CreateEntry('SHA256SUMS.txt').Open(), [Text.UTF8Encoding]::new($false))
        try { foreach ($line in $lines) { $writer.WriteLine($line) } }
        finally { $writer.Dispose() }
    } finally { $archive.Dispose() }

    $archive = [IO.Compression.ZipFile]::OpenRead($Path)
    try {
        if ($archive.Entries.Count -ne $Files.Count + 1) { throw 'Invalid release archive.' }
        foreach ($name in $Files.Keys) {
            $stream = $archive.GetEntry($name).Open()
            try { $hash = (Get-FileHash -InputStream $stream -Algorithm SHA256).Hash }
            finally { $stream.Dispose() }
            if ($hash -ne (Get-FileHash -LiteralPath $Files[$name]).Hash) { throw "ZIP mismatch: $name" }
        }
    } finally { $archive.Dispose() }
    $sum = (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash
    "$sum  $([IO.Path]::GetFileName($Path))" | Set-Content -LiteralPath "$Path.sha256" -Encoding ascii
    Write-Host "Verified $Path SHA-256: $sum"
}
