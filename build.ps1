# Builds Vistazo into .\dist. Needs the .NET 10 SDK; -Libraries also downloads mpv and PDFium.
param([switch]$Libraries)
$ErrorActionPreference = 'Stop'
$dist = Join-Path $PSScriptRoot 'dist'

# WinUI's tools do not cope with very long paths, so build from a short one.
$letter = [char[]](90..70) | Where-Object { -not (Test-Path "${_}:\") } | Select-Object -First 1
subst "${letter}:" $PSScriptRoot
try {
    Push-Location "${letter}:\"
    dotnet publish 'src\Viewer\Vistazo.Viewer.csproj' -c Release -p:Platform=x64 -o 'dist' -nologo -v:minimal
    if ($LASTEXITCODE -ne 0) { throw 'The viewer did not build.' }
}
finally { Pop-Location; subst "${letter}:" /D }

$csc = Join-Path $env:SystemRoot 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'
& $csc /nologo /target:winexe /platform:x64 /optimize+ "/out:$dist\Vistazo.exe" "$PSScriptRoot\src\Agent\Vistazo.cs"
if ($LASTEXITCODE -ne 0) { throw 'The agent did not build.' }
Remove-Item "$dist\*.pdb" -ErrorAction SilentlyContinue

if ($Libraries) { & (Join-Path $PSScriptRoot 'get-libraries.ps1') -Destination $dist }
Write-Host "Ready: $dist\Vistazo.exe"
