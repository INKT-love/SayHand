param(
    [Parameter(Mandatory = $true)][string]$OutputDirectory,
    [switch]$SelfTest
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$source = Join-Path $PSScriptRoot 'UserLauncher.cs'
$compiler = Join-Path $env:WINDIR 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'
if (-not (Test-Path -LiteralPath $compiler -PathType Leaf)) {
    $compiler = Join-Path $env:WINDIR 'Microsoft.NET\Framework\v4.0.30319\csc.exe'
}
if (-not (Test-Path -LiteralPath $compiler -PathType Leaf)) { throw 'The offline .NET Framework C# compiler is unavailable.' }
$output = [IO.Path]::GetFullPath($OutputDirectory)
$names = @('SayHand-Voice.exe', 'SayHand-Cloud.exe', 'SayHand-Local.exe')
if ($SelfTest) { $names += 'SayHand-Launcher-SelfTest.exe' }
foreach ($name in $names) {
    if (Test-Path -LiteralPath (Join-Path $output $name)) { throw 'Refusing to overwrite an existing launcher.' }
}
[void][IO.Directory]::CreateDirectory($output)
foreach ($name in $names) {
    $target = Join-Path $output $name
    $kind = if ($name -eq 'SayHand-Launcher-SelfTest.exe') { 'exe' } else { 'winexe' }
    & $compiler /nologo "/target:$kind" /optimize+ /platform:anycpu /reference:System.dll /reference:System.Core.dll /reference:System.Windows.Forms.dll /reference:System.Web.Extensions.dll "/out:$target" $source
    if ($LASTEXITCODE -ne 0) { throw 'Launcher compilation failed.' }
}
if ($SelfTest) {
    & (Join-Path $output 'SayHand-Launcher-SelfTest.exe') --self-test
    if ($LASTEXITCODE -ne 0) { throw 'Launcher self-test failed.' }
}
Write-Output 'Offline launcher build completed. No runtime or user settings were started or changed.'
