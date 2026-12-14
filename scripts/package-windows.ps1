[CmdletBinding()]
param([string]$TargetDir, [switch]$SkipBuild, [switch]$RequireOfficialSignature)

$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$app = Join-Path $repo 'app'
$target = 'x86_64-pc-windows-gnu'
if (!$TargetDir) { $TargetDir = Join-Path $app 'target' }
$env:CARGO_TARGET_DIR = [IO.Path]::GetFullPath($TargetDir)
$dist = Join-Path $app 'target\dist'

Push-Location $app
try {
    if (!$SkipBuild) {
        cargo build --release --locked --target $target
        if ($LASTEXITCODE -ne 0) { throw 'Release build failed.' }
    }
    $meta = cargo metadata --format-version 1 --locked --filter-platform $target | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { throw 'Cannot read Cargo metadata.' }
    $package = $meta.packages | Where-Object { $_.id -eq $meta.resolve.root }
    $exe = Join-Path $env:CARGO_TARGET_DIR 'release\screeny.exe'
    $explicitTarget = Join-Path $env:CARGO_TARGET_DIR "$target\release\screeny.exe"
    if ((Test-Path -LiteralPath $explicitTarget) -and (!$SkipBuild -or !(Test-Path -LiteralPath $exe))) {
        $exe = $explicitTarget
    }
    $exe = (Resolve-Path -LiteralPath $exe).Path
    $verInfo = [Diagnostics.FileVersionInfo]::GetVersionInfo($exe)
    if ($verInfo.ProductVersion -ne $package.version -or $verInfo.CompanyName -ne 'abartiggut GmbH') {
        throw 'EXE version information does not match Cargo metadata.'
    }

    $signature = Get-AuthenticodeSignature -LiteralPath $exe
    $publisher = if ($signature.SignerCertificate) {
        $signature.SignerCertificate.GetNameInfo([Security.Cryptography.X509Certificates.X509NameType]::SimpleName, $false)
    }
    $officialSignature = ($signature.Status -eq 'Valid' -and $publisher -ieq 'Abartiggut GmbH' -and [bool]$signature.TimeStamperCertificate)
    if ($RequireOfficialSignature -and !$officialSignature) {
        throw 'The release EXE must have a valid, timestamped Authenticode signature by Abartiggut GmbH.'
    }
    $signatureNotice = if ($officialSignature) {
        'Screeny.exe ist digital signiert. Herausgeber: Abartiggut GmbH. Windows SmartScreen kann bei einem neuen Download trotzdem einen Hinweis anzeigen.'
    } else {
        'Dieses Paket hat keine verifizierte offizielle Screeny-Signatur. Verwende es nur aus einer vertrauenswürdigen Quelle.'
    }
    $runtime = @{}
    cargo tree --locked --target $target --edges normal --prefix none --format '{p}' | ForEach-Object {
        if ($_ -match '^(\S+) v(\S+)') { $runtime[($Matches[1]+'@'+$Matches[2])] = $true }
    }
    if ($LASTEXITCODE -ne 0) { throw 'Cannot list runtime dependencies.' }

    $stageRoot = [IO.Path]::GetFullPath((Join-Path $app 'target\package-stage'))
    $stage = Join-Path $stageRoot ([Guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $stage,$dist -Force | Out-Null
    try {
        Copy-Item -LiteralPath $exe -Destination (Join-Path $stage 'Screeny.exe')
        Copy-Item -LiteralPath (Join-Path $repo "LICENSE"),(Join-Path $repo "NOTICE.md") -Destination $stage
        $licenses = Join-Path $stage 'Drittanbieter'
        New-Item -ItemType Directory -Path $licenses | Out-Null
        $notice = [Collections.Generic.List[string]]::new()
        $notice.Add('Screeny: Abhängigkeiten und Lizenzhinweise')
        $notice.Add('')
        foreach ($dep in ($meta.packages | Where-Object {$_.source -and $runtime.ContainsKey(($_.name+'@'+$_.version))} | Sort-Object name,version)) {
            $notice.Add(('{0} {1} | {2} | {3}' -f $dep.name,$dep.version,$dep.license,$dep.repository))
            $src = Split-Path -Parent $dep.manifest_path
            foreach ($file in (Get-ChildItem -LiteralPath $src -Recurse -File | Where-Object {
                $_.Name -match '(^|[-_])(LICENSE|LICENCE|COPYING|COPYRIGHT|NOTICE|UNLICENSE|OFL|UFL|FONTLICENSE)([._ -]|$)' -or ($dep.name -eq 'epaint_default_fonts' -and $_.Name -eq 'Hack-Regular.txt')
            })) {
                $relative = $file.FullName.Substring($src.Length).TrimStart('\','/')
                $dest = Join-Path (Join-Path $licenses ($dep.name+'-'+$dep.version)) $relative
                New-Item -ItemType Directory -Path (Split-Path -Parent $dest) -Force | Out-Null
                Copy-Item -LiteralPath $file.FullName -Destination $dest
            }
        }
        $sysroot = rustc --print sysroot
        if ($LASTEXITCODE -eq 0) {
            $rust = Join-Path $licenses 'Rust'
            New-Item -ItemType Directory -Path $rust -Force | Out-Null
            foreach ($name in @('LICENSE-MIT','LICENSE-APACHE','COPYRIGHT')) {
                $file = Join-Path (Join-Path $sysroot 'share\doc\rust') $name
                if (Test-Path -LiteralPath $file) { Copy-Item -LiteralPath $file -Destination $rust }
            }
            $catalogue = Join-Path $sysroot 'share\doc\rust\licenses'
            foreach ($name in @('MIT.txt','Apache-2.0.txt','GCC-exception-3.1.txt')) {
                $file = Join-Path $catalogue $name
                if (Test-Path -LiteralPath $file) { Copy-Item -LiteralPath $file -Destination $rust }
            }
            $notice.Add('Rust-Standardbibliothek: MIT OR Apache-2.0')
        }
        $notice | Set-Content -LiteralPath (Join-Path $stage 'DRITTANBIETER.txt') -Encoding utf8
        @"
Screeny $($package.version) für Windows 64-Bit
abartiggut GmbH · https://abartiggut.ch/

1. Das ganze ZIP in einen eigenen Ordner entpacken.
2. Screeny.exe aus diesem Ordner öffnen. Kein Installer erforderlich.
3. Mit «Aufnehmen» einen Screenshot erstellen. Unter «Aufnahme» kannst du
   Druck-Taste, Infobereich und «Mit Windows starten» einrichten.
4. Zum vollständigen Beenden im Infobereich «Screeny beenden» wählen.
   Wenn du den Ordner verschiebst, richte einen aktiven Autostart neu ein.

$signatureNotice

Infos zu Version, Hersteller und Website: Schaltfläche «Info» in Screeny.
GPLv3 und Herkunftshinweis: LICENSE und NOTICE.md.
Abhängigkeiten und Lizenztexte: DRITTANBIETER.txt und Ordner Drittanbieter.
Vor der öffentlichen Weitergabe der EXE: passenden vollständigen Quellcode nach GPLv3 zusammen mit dem Download zugänglich machen.
"@ | Set-Content -LiteralPath (Join-Path $stage 'START-HIER.txt') -Encoding utf8

        $zip = Join-Path $dist "Screeny-$($package.version)-Windows-x64.zip"
        Compress-Archive -Path (Join-Path $stage '*') -DestinationPath $zip -CompressionLevel Optimal -Force
        $hash = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash
        "$hash  $(Split-Path -Leaf $zip)" | Set-Content -LiteralPath "$zip.sha256.txt" -Encoding ascii
        Get-Item -LiteralPath $zip | Select-Object FullName, Length
    } finally {
        $real = (Resolve-Path -LiteralPath $stage).Path
        if ((Split-Path -Parent $real) -eq $stageRoot -and (Split-Path -Leaf $real) -match '^[a-f0-9]{32}$') {
            Remove-Item -LiteralPath $real -Recurse -Force
        }
    }
} finally {
    Pop-Location
}
