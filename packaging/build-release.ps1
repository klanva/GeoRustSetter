param([string]$MakeNsis = "C:\Program Files (x86)\NSIS\makensis.exe")
$ErrorActionPreference = 'Stop'
Push-Location (Join-Path $PSScriptRoot '..')
try {
    $version = '0.2.0'
    $out = New-Item -ItemType Directory -Force -Path "dist\release-v$version"
    $stage = New-Item -ItemType Directory -Path (Join-Path $out.Parent.FullName ([guid]::NewGuid().ToString()))
    $data = New-Item -ItemType Directory -Path (Join-Path $stage.FullName 'data\geonames')
    foreach ($file in 'cities5000.txt','geonames_ru.tsv','countryInfo.txt','admin1CodesASCII.txt','NOTICE.txt') {
        Copy-Item -LiteralPath "data\geonames\$file" -Destination $data.FullName
    }
    New-Item -ItemType File -Force -Path (Join-Path $stage.FullName 'portable.flag') | Out-Null
    Copy-Item 'LICENSE','README.md' $stage.FullName
    Copy-Item 'docs\en\README.md' (Join-Path $stage.FullName 'README.en.md')
    Copy-Item 'target\release\grs-desktop.exe' (Join-Path $stage.FullName 'GeoRustSetter.exe')
    Copy-Item 'target\release\georustsetter.exe' (Join-Path $stage.FullName 'georustsetter-cli.exe')
    $cli = Join-Path $out.FullName "georustsetter-cli-$version-windows-x64.exe"
    $zip = Join-Path $out.FullName "GeoRustSetter-$version-windows-x64-portable.zip"
    $setup = Join-Path $out.FullName "GeoRustSetter_${version}_x64-setup.exe"
    Copy-Item 'target\release\georustsetter.exe' $cli -Force
    Compress-Archive -Path (Join-Path $stage.FullName '*') -DestinationPath $zip -Force
    & $MakeNsis /INPUTCHARSET UTF8 'packaging\GeoRustSetter.nsi'
    if ($LASTEXITCODE -ne 0) { throw 'NSIS compilation failed' }
    $hashes = foreach ($file in $cli,$zip,$setup) {
        $hash = (Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash.ToLowerInvariant()
        "$hash  $([IO.Path]::GetFileName($file))"
    }
    $hashes | Set-Content (Join-Path $out.FullName 'SHA256SUMS.txt') -Encoding ascii
    Get-ChildItem -LiteralPath $out.FullName | Select-Object Name,Length
} finally {
    if ($stage -and $stage.Parent.FullName -eq $out.Parent.FullName -and $stage.Name -match '^[0-9a-f-]{36}$') {
        Remove-Item -LiteralPath $stage.FullName -Recurse -Force
    }
    Pop-Location
}
