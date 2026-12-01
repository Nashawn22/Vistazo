# Downloads the two libraries Vistazo uses and checks them before copying:
#   libmpv-2.dll  video and audio   https://github.com/shinchiro/mpv-winbuild-cmake
#   pdfium.dll    PDF               https://github.com/bblanchon/pdfium-binaries
# Old mpv builds disappear from that page with time. For another one, take the
# mpv-dev-x86_64-*.7z of any release and put its libmpv-2.dll next to vistazo.exe.
param([string]$Destination = (Join-Path $PSScriptRoot 'dist'))
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
$tar = Join-Path $env:SystemRoot 'System32\tar.exe'
$items = @(
    @{ Url = 'https://github.com/shinchiro/mpv-winbuild-cmake/releases/download/20261111/mpv-dev-x86_64-20261111-git-bcde6b93cc.7z'
       File = 'libmpv-2.dll'; Hash = '88504EE5560942A955405E99DFB5971368E4CF851321F36565BF2A667271DB1B' }
    @{ Url = 'https://github.com/bblanchon/pdfium-binaries/releases/download/chromium%2F8179/pdfium-win-x64.tgz'
       File = 'pdfium.dll'; Hash = 'B9324FE77556753E24443B8FF1D03B39A3AA01CCD6E56E7DEBB82922438E8965' }
)
New-Item -ItemType Directory -Force $Destination | Out-Null
foreach ($item in $items) {
    $target = Join-Path $Destination $item.File
    if ((Test-Path $target) -and (Get-FileHash $target).Hash -eq $item.Hash) { Write-Host "$($item.File): already there"; continue }
    $work = Join-Path ([IO.Path]::GetTempPath()) ('vistazo-' + [Guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory $work | Out-Null
    try {
        Write-Host "$($item.File): downloading"
        $archive = Join-Path $work 'archive'
        Invoke-WebRequest $item.Url -OutFile $archive -UseBasicParsing
        & $tar -xf $archive -C $work
        $found = Get-ChildItem $work -Recurse -Filter $item.File | Select-Object -First 1
        if (-not $found) { throw "$($item.File) is not in the archive." }
        if ((Get-FileHash $found.FullName).Hash -ne $item.Hash) { throw "$($item.File) is not the expected file." }
        Copy-Item $found.FullName $target -Force
    }
    finally { Remove-Item $work -Recurse -Force }
}
