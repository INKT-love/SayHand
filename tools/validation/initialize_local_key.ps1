# Creates only a new local validation credential. No API requests or plaintext output.
param(
    [ValidatePattern('^[A-Z][A-Z0-9_]{1,63}$')]
    [string]$VariableName = 'SAYHAND_VALIDATION_SPEECH_KEY'
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Security
$validationStore = Join-Path ([Environment]::GetFolderPath('UserProfile')) '.sayhand'
$validationFile = Join-Path $validationStore ($VariableName + '.dat')
if (Test-Path -LiteralPath $validationFile) {
    throw 'That credential name already exists. No file was changed. Choose a new validation name or deliberately use the existing key.'
}

$randomBytes = New-Object byte[] 32
$plaintextBytes = $null
$generator = [Security.Cryptography.RandomNumberGenerator]::Create()
try {
    $generator.GetBytes($randomBytes)
    $plaintextBytes = [Text.Encoding]::UTF8.GetBytes([Convert]::ToBase64String($randomBytes))
    $sealedBytes = [Security.Cryptography.ProtectedData]::Protect(
        $plaintextBytes, $null, [Security.Cryptography.DataProtectionScope]::CurrentUser
    )
    [IO.Directory]::CreateDirectory($validationStore) | Out-Null
    $file = [IO.File]::Open($validationFile, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None)
    try { $file.Write($sealedBytes, 0, $sealedBytes.Length) } finally { $file.Dispose() }
    Write-Output ('Created an encrypted local validation credential for ' + $VariableName + '. Its value was not printed.')
}
finally {
    $generator.Dispose()
    [Array]::Clear($randomBytes, 0, $randomBytes.Length)
    if ($null -ne $plaintextBytes) { [Array]::Clear($plaintextBytes, 0, $plaintextBytes.Length) }
}
