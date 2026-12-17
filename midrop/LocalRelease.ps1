# The only persistent signing files are a public DER and a CurrentUser DPAPI blob.
# No certificate is installed in any Windows certificate store by these functions.
function New-MiDropSigningIdentity {
    param([string]$Directory, [string]$Publisher)

    $certPath = Join-Path $Directory 'MiDropExt.cer'
    $protectedPath = Join-Path $Directory 'MiDropExt.pfx.dpapi'
    if ((Test-Path -LiteralPath $certPath) -or (Test-Path -LiteralPath $protectedPath)) {
        throw 'Signing material already exists. Do not replace an existing signer.'
    }
    if (!(Test-Path -LiteralPath $Directory)) {
        $security = [Security.AccessControl.DirectorySecurity]::new()
        $security.SetAccessRuleProtection($true, $false)
        $owner = [Security.Principal.WindowsIdentity]::GetCurrent().User
        $security.AddAccessRule([Security.AccessControl.FileSystemAccessRule]::new(
            $owner, 'FullControl', 'ContainerInherit,ObjectInherit', 'None', 'Allow'))
        [void][IO.FileSystemAclExtensions]::CreateDirectory($security, $Directory)
    }
    if ((Get-Item -LiteralPath $Directory -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) {
        throw 'A signing directory must not be a reparse point.'
    }

    $rsa = [Security.Cryptography.RSACng]::new(4096)
    $cert = $pfx = $null
    try {
        $request = [Security.Cryptography.X509Certificates.CertificateRequest]::new(
            $Publisher, $rsa, [Security.Cryptography.HashAlgorithmName]::SHA256,
            [Security.Cryptography.RSASignaturePadding]::Pkcs1)
        $usages = [Security.Cryptography.OidCollection]::new()
        [void]$usages.Add([Security.Cryptography.Oid]::new('1.3.6.1.5.5.7.3.3'))
        $request.CertificateExtensions.Add([Security.Cryptography.X509Certificates.X509BasicConstraintsExtension]::new($false, $false, 0, $true))
        $request.CertificateExtensions.Add([Security.Cryptography.X509Certificates.X509KeyUsageExtension]::new('DigitalSignature', $true))
        $request.CertificateExtensions.Add([Security.Cryptography.X509Certificates.X509EnhancedKeyUsageExtension]::new($usages, $false))
        # Last expiry accepted by SignTool 10.0.28000.0. The next second fails its expiry filter.
        $expiry = [DateTimeOffset]::new(3001, 1, 1, 7, 59, 59, [TimeSpan]::Zero)
        $cert = $request.CreateSelfSigned([DateTimeOffset]::UtcNow.AddMinutes(-10), $expiry)
        $pfx = $cert.Export([Security.Cryptography.X509Certificates.X509ContentType]::Pfx, [string]::Empty)
        $protected = [Security.Cryptography.ProtectedData]::Protect($pfx, $null, 'CurrentUser')
        foreach ($file in @($protectedPath, $certPath)) {
            $bytes = if ($file -eq $protectedPath) { $protected } else { $cert.RawData }
            $stream = [IO.File]::Open($file, 'CreateNew', 'Write', 'None')
            try { $stream.Write($bytes, 0, $bytes.Length) } finally { $stream.Dispose() }
        }
    } finally {
        if ($pfx) { [Array]::Clear($pfx, 0, $pfx.Length) }
        if ($cert) { $cert.Dispose() }
        $rsa.Dispose()
    }
}

function Set-MiDropLocalSignature {
    param([string]$PackagePath, [string]$Directory, [string]$Publisher, [string]$SignTool)

    $certPath = Join-Path $Directory 'MiDropExt.cer'
    $protectedPath = Join-Path $Directory 'MiDropExt.pfx.dpapi'
    foreach ($file in @($Directory, $protectedPath, $certPath)) {
        if (!(Test-Path -LiteralPath $file)) {
            throw 'Signing files missing. Restore the original pair. For a new identity, use -InitializeSigning once.'
        }
        if ((Get-Item -LiteralPath $file -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) {
            throw 'Signing material must not be a reparse point.'
        }
    }
    # UserKeySet creates a temporary, non-exportable key container for SignTool.
    # Disposing the certificate removes it. The PFX never goes on disk or on a command line.
    $pfx = $cert = $rsa = $null
    try {
        $pfx = [Security.Cryptography.ProtectedData]::Unprotect([IO.File]::ReadAllBytes($protectedPath), $null, 'CurrentUser')
        $cert = [Security.Cryptography.X509Certificates.X509Certificate2]::new(
            $pfx, [string]::Empty, [Security.Cryptography.X509Certificates.X509KeyStorageFlags]::UserKeySet)
        if ($cert.Subject -cne $Publisher -or !$cert.HasPrivateKey -or
            $cert.NotBefore -gt [DateTime]::Now -or $cert.NotAfter -le [DateTime]::Now -or
            [Convert]::ToBase64String($cert.RawData) -cne [Convert]::ToBase64String([IO.File]::ReadAllBytes($certPath))) {
            throw 'Invalid local signing identity. Check the publisher, validity and original certificate pair.'
        }
        $rsa = [Security.Cryptography.X509Certificates.RSACertificateExtensions]::GetRSAPrivateKey($cert)
        $provider = $rsa.Key.Provider
        $id = $rsa.Key.KeyName
        if (!$id -or $provider -ne [Security.Cryptography.CngProvider]::MicrosoftSoftwareKeyStorageProvider) {
            throw 'A Microsoft Software KSP signing key is required.'
        }
        & $SignTool sign /fd SHA256 /f $certPath /csp $provider.Provider /kc $id $PackagePath
        if ($LASTEXITCODE) { throw 'SignTool could not sign the local MSIX.' }
    } finally {
        if ($rsa) { $rsa.Dispose() }
        if ($cert) { $cert.Dispose() }
        if ($pfx) { [Array]::Clear($pfx, 0, $pfx.Length) }
    }
    if ([Security.Cryptography.CngKey]::Exists($id, $provider)) { throw 'Temporary signing key still exists.' }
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
