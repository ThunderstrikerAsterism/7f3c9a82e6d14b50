# Conservative compatibility identity for the native offline OCR bundle.
# Hash file contents, not the overall application version or commit.
# v0.8.1 establishes the new full-package reference. Explicit update is
# retained for verifying a newly approved full reference in acceptance CI.
function Test-BandoNewOcrBaselineVersion([string]$Version,[bool]$Update) {
    return ($Version -eq '0.8.1' -and !$Update)
}
function Get-BandoOcrFingerprint([string]$RepoRoot) {
    # Compatibility inputs, not the code that copies, audits or zips them.
    # Change the contract only when the runtime/model interface changes.
    $contract = 'Windows x64 CPython 3.11|PP-OCRv5_mobile_det|korean_PP-OCRv5_mobile_rec'
    # Preserve the legacy logical key; reject the retired physical path.
    $old = Join-Path $RepoRoot 'src-tauri/resources/ocr/recognize.py'
    if ((Test-Path -LiteralPath $old) -or (Get-Item -LiteralPath $old -Force -ErrorAction SilentlyContinue)) {
        throw 'Retired OCR source still exists'
    }
    $inputs = @(
        @{role='security/ocr/requirements.lock';path='security/ocr/requirements.lock'},
        @{role='src-tauri/resources/ocr/recognize.py';path='egui-app/assets/ocr/recognize.py'},
        @{role='scripts/build-fresh-ocr.py';path='scripts/build-fresh-ocr.py'}
    )
    $records = @($inputs | ForEach-Object {
        $file = Get-Item -LiteralPath (Join-Path $RepoRoot $_.path) -Force -ErrorAction Stop
        if ($file.PSIsContainer -or ($file.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw 'Invalid OCR compatibility input'
        }
        $parent = $file.Directory
        while ($parent) {
            if ($parent.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Linked OCR compatibility input parent' }
            $parent = $parent.Parent
        }
        $_.role + ':' + (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
    })
    $sha = [Security.Cryptography.SHA256]::Create()
    try {
        return ([BitConverter]::ToString($sha.ComputeHash([Text.Encoding]::UTF8.GetBytes((@($contract) + $records -join "`n"))))).Replace('-', '').ToLowerInvariant()
    } finally { $sha.Dispose() }
}

function Test-BandoOcrIdentity([string]$Root, [string]$Fingerprint) {
    $stamp = Join-Path $Root 'bando-runtime-id.txt'
    return ((Test-Path -LiteralPath $stamp -PathType Leaf) -and
        ((Get-Content -LiteralPath $stamp -Raw).Trim() -ceq $Fingerprint))
}

function Find-BandoFullOcrBaseline([string]$Release, [string]$Fingerprint, [string]$ExplicitZip = '') {
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $files = if ($ExplicitZip) {
        @(Get-Item -LiteralPath $ExplicitZip -ErrorAction Stop)
    } else {
        @(Get-ChildItem -LiteralPath $Release -Filter '*-v*-windows-x64*.zip' -File |
            Where-Object { $_.Name -match '^(?:Asterism|BANDO-HUB)-v[0-9]+\.[0-9]+\.[0-9]+-windows-x64(?:-image-migration)?\.zip$' } |
            Sort-Object LastWriteTimeUtc -Descending)
    }
    foreach ($file in $files) {
        if ($file.PSIsContainer -or ($file.Attributes -band [IO.FileAttributes]::ReparsePoint)) { continue }
        $archive = $null
        $reader = $null
        try {
            $archive = [IO.Compression.ZipFile]::OpenRead($file.FullName)
            $entry = $archive.GetEntry('ocr/bando-runtime-id.txt')
            if (!$entry -or $entry.Length -gt 128) { continue }
            $required = @('ocr/runtime/python.exe','ocr/bundle-info.json','ocr-required-id.txt','build-info.json')
            foreach ($model in @('PP-OCRv5_mobile_det','korean_PP-OCRv5_mobile_rec')) {
                foreach ($name in @('inference.json','inference.pdiparams','inference.yml')) {
                    $required += "ocr/models/$model/$name"
                }
            }
            $missing = @($required | Where-Object {
                $item = $archive.GetEntry($_)
                !$item -or $item.Length -le 0
            })
            if ($missing.Count -gt 0) { continue }
            $previousExe = [string][char]0xBCC4 + [char]0xBB34 + [char]0xB9AC + '.exe'
            $executables = @('BANDO-HUB.exe',$previousExe,'Asterism.exe') | Where-Object {
                $item = $archive.GetEntry($_)
                $item -and $item.Length -gt 0
            }
            if (@($executables).Count -eq 0) { continue }
            $reader = [IO.StreamReader]::new($entry.Open())
            if ($reader.ReadToEnd().Trim() -ceq $Fingerprint) { return $file.FullName }
        } catch {
            Write-Warning "Ignoring unreadable OCR baseline: $($file.Name)"
        } finally {
            if ($reader) { $reader.Dispose() }
            if ($archive) { $archive.Dispose() }
        }
    }
    return $null
}
