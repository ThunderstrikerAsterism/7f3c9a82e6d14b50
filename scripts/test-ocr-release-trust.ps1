# Synthetic only: no production paths, executables or customer data.
$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest
. (Join-Path $PSScriptRoot "ocr-release-trust.ps1")
$base = Join-Path ([IO.Path]::GetTempPath()) ("bando-trust-test-" + [guid]::NewGuid().ToString("N"))
$root = Join-Path $base "bundle"
$manifest = Join-Path $base "approved.json"
function Expect-Rejected([scriptblock]$Action,[string]$Case) {
    $rejected = $false
    try { & $Action } catch { $rejected = $true }
    if (!$rejected) { throw "Expected rejection: $Case" }
    Write-Host "[PASS] $Case"
}
try {
    New-Item -ItemType Directory -Path (Join-Path $root "runtime") -Force | Out-Null
    $file = Join-Path $root "runtime\fixture.bin"
    Set-Content -LiteralPath $file -Value "synthetic" -Encoding Ascii
    @{schemaVersion=1;files=@(@{path="runtime/fixture.bin";sha256=(Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash})} |
        ConvertTo-Json -Depth 4 | Set-Content -LiteralPath $manifest -Encoding UTF8
    $digest = (Get-FileHash -LiteralPath $manifest -Algorithm SHA256).Hash
    Assert-ApprovedTree $root $manifest $digest @('runtime')
    Write-Host "[PASS] approved synthetic tree"
    $blockedNames = @(Get-BandoBlockedOcrPaths @('runtime/Lib/site-packages/example/test.csv','runtime/example.db/sub/file.bin','runtime/example.db/other.bin','runtime/normal.py'))
    if ($blockedNames.Count -ne 2 -or $blockedNames -notcontains 'runtime/Lib/site-packages/example/test.csv' -or $blockedNames -notcontains 'runtime/example.db') { throw "Blocked path diagnostic mismatch." }
    $privateFile = Join-Path $root "runtime\fixture.csv"
    Set-Content -LiteralPath $privateFile -Value "synthetic" -Encoding Ascii
    $message = ''
    try { Assert-ApprovedTree $root $manifest $digest @('runtime') } catch { $message = $_.Exception.Message }
    if (!$message.Contains('runtime/fixture.csv')) { throw "Blocked file diagnostic omitted its path." }
    Remove-Item -LiteralPath $privateFile
    Write-Host "[PASS] blocked file names reported without weakening the policy"
    $numpyFixtures = @(Get-BandoNumpyTestFixtures)
    if ($numpyFixtures.Count -ne 30 -or @($numpyFixtures | Sort-Object -Unique).Count -ne 30) { throw "Expected exactly 30 NumPy test fixtures." }
    if (@(Get-BandoBlockedOcrPaths $numpyFixtures).Count -ne 0) { throw "NumPy fixture paths must be accepted." }
    $unexpectedCsv = 'runtime/Lib/site-packages/numpy/_core/tests/data/customer.csv'
    $otherFolder = 'runtime/other/umath-validation-set-arccos.csv'
    $blockedNames = @(Get-BandoBlockedOcrPaths @($unexpectedCsv,$otherFolder,'runtime/customer.sqlite','runtime/secret.key',($numpyFixtures[0] + '/nested.bin')))
    if ($blockedNames.Count -ne 5) { throw "Exception must not allow unrelated CSV, databases, keys or nested directories." }
    if (@(Get-BandoBlockedOcrPaths @($numpyFixtures[0] + '/') -Directory).Count -ne 1) { throw "Exception must not allow a directory named like a NumPy fixture." }
    Write-Host "[PASS] only 30 exact NumPy fixture leaf paths exempted"
    Expect-Rejected { Assert-ApprovedTree $root $manifest ('0'*64) @('runtime') } "wrong approval hash"
    Set-Content -LiteralPath $file -Value "changed" -Encoding Ascii
    Expect-Rejected { Assert-ApprovedTree $root $manifest $digest @('runtime') } "modified file"
    Set-Content -LiteralPath $file -Value "synthetic" -Encoding Ascii
    $extra = Join-Path $root "runtime\extra.bin"
    Set-Content -LiteralPath $extra -Value "extra" -Encoding Ascii
    Expect-Rejected { Assert-ApprovedTree $root $manifest $digest @('runtime') } "unlisted file"
    Remove-Item -LiteralPath $extra
    Remove-Item -LiteralPath $file
    Expect-Rejected { Assert-ApprovedTree $root $manifest $digest @('runtime') } "missing approved file"
    Set-Content -LiteralPath $file -Value "synthetic" -Encoding Ascii
    $outside = Join-Path $base "outside"
    New-Item -ItemType Directory -Path $outside | Out-Null
    $junction = Join-Path $root "runtime\junction"
    New-Item -ItemType Junction -Path $junction -Target $outside | Out-Null
    try {
        Expect-Rejected { Assert-ApprovedTree $root $manifest $digest @('runtime') } "directory junction"
    } finally {
        [IO.Directory]::Delete($junction)
    }
    Assert-ApprovedTree $root $manifest $digest @('runtime')
    # Baseline ZIP inspection exercises only dummy files, never OCR.
    $full = Join-Path $base "full"
    $ocr = Join-Path $full "ocr"
    $fingerprint = 'a'*64
    $components = @('runtime/python.exe','bundle-info.json','bando-runtime-id.txt',
        'models/PP-OCRv5_mobile_det/inference.json','models/PP-OCRv5_mobile_det/inference.pdiparams','models/PP-OCRv5_mobile_det/inference.yml',
        'models/korean_PP-OCRv5_mobile_rec/inference.json','models/korean_PP-OCRv5_mobile_rec/inference.pdiparams','models/korean_PP-OCRv5_mobile_rec/inference.yml')
    $components += $numpyFixtures
    $entries = @(foreach ($relative in $components) {
        $path = Join-Path $ocr $relative
        New-Item -ItemType Directory -Path (Split-Path -Parent $path) -Force | Out-Null
        Set-Content -LiteralPath $path -Value $(if ($relative -eq 'bando-runtime-id.txt') { $fingerprint } else { 'synthetic' }) -Encoding Ascii
        @{path=$relative;sha256=(Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash}
    })
    @{schemaVersion=1;files=$entries} | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath $manifest -Encoding UTF8
    $digest = (Get-FileHash -LiteralPath $manifest -Algorithm SHA256).Hash
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zip = Join-Path $base "baseline.zip"
    [IO.Compression.ZipFile]::CreateFromDirectory($full,$zip)
    Assert-ApprovedOcrBaseline $zip $fingerprint $manifest $digest
    $resolved = Resolve-BandoOcrApproval $manifest $digest
    if ($resolved.Manifest -ne (Resolve-Path -LiteralPath $manifest).Path -or $resolved.Digest -ne $digest) { throw "Approval reuse failed." }
    Expect-Rejected { Resolve-BandoOcrApproval $manifest ('0'*64) } "invalid explicit approval digest"
    Expect-Rejected { Resolve-BandoOcrApproval $manifest '' } "partial explicit approval"
    Assert-ApprovedOcr $ocr $manifest $digest
    $fixture = Join-Path $ocr $numpyFixtures[0]
    Set-Content -LiteralPath $fixture -Value 'tampered fixture' -Encoding Ascii
    Expect-Rejected { Assert-ApprovedOcr $ocr $manifest $digest } "NumPy fixture bytes remain hash checked"
    $fixtureZip = Join-Path $base "modified-fixture.zip"
    [IO.Compression.ZipFile]::CreateFromDirectory($full,$fixtureZip)
    Expect-Rejected { Assert-ApprovedOcrBaseline $fixtureZip $fingerprint $manifest $digest } "NumPy fixture ZIP bytes remain hash checked"
    Set-Content -LiteralPath $fixture -Value 'synthetic' -Encoding Ascii
    Expect-Rejected { Assert-ApprovedOcrBaseline $zip ('b'*64) $manifest $digest } "incompatible baseline identity"
    Set-Content -LiteralPath (Join-Path $ocr 'runtime/python.exe') -Value 'tampered' -Encoding Ascii
    $changed = Join-Path $base "changed.zip"
    [IO.Compression.ZipFile]::CreateFromDirectory($full,$changed)
    Expect-Rejected { Assert-ApprovedOcrBaseline $changed $fingerprint $manifest $digest } "modified baseline entry"
    . (Join-Path $PSScriptRoot "ocr-package-identity.ps1")
    # A full image-migration ZIP has the same independently verified OCR
    # payload. The old filename filter silently missed this package type.
    Set-Content -LiteralPath (Join-Path $ocr 'runtime/python.exe') -Value 'synthetic' -Encoding Ascii
    foreach ($fileName in @('ocr-required-id.txt','build-info.json','BANDO-HUB.exe')) {
        Set-Content -LiteralPath (Join-Path $full $fileName) -Value 'synthetic' -Encoding Ascii
    }
    $migrationZip = Join-Path $base 'BANDO-HUB-v0.8.0-windows-x64-image-migration.zip'
    [IO.Compression.ZipFile]::CreateFromDirectory($full,$migrationZip)
    if ((Find-BandoFullOcrBaseline $base $fingerprint) -ne $migrationZip) { throw "Image migration full baseline was not discovered." }
    if ((Find-BandoFullOcrBaseline $base $fingerprint $migrationZip) -ne $migrationZip) { throw "Explicit full baseline was not discovered." }
    if (Find-BandoFullOcrBaseline $base ('b'*64)) { throw "Incompatible full baseline was accepted." }
    Assert-ApprovedOcrBaseline $migrationZip $fingerprint $manifest $digest
    $newZip = Join-Path $base 'Asterism-v0.8.3-windows-x64.zip'
    $currentExe = [string][char]0xBCC4 + [char]0xBB34 + [char]0xB9AC + '.exe'
    $previousZip = Join-Path $base 'Asterism-v0.8.2-windows-x64.zip'
    Move-Item -LiteralPath (Join-Path $full 'BANDO-HUB.exe') -Destination (Join-Path $full $currentExe)
    [IO.Compression.ZipFile]::CreateFromDirectory($full,$previousZip)
    if ((Find-BandoFullOcrBaseline $base $fingerprint $previousZip) -ne $previousZip) { throw "Previous Unicode full baseline was not discovered." }
    Assert-ApprovedOcrBaseline $previousZip $fingerprint $manifest $digest
    Move-Item -LiteralPath (Join-Path $full $currentExe) -Destination (Join-Path $full 'Asterism.exe')
    [IO.Compression.ZipFile]::CreateFromDirectory($full,$newZip)
    if ((Find-BandoFullOcrBaseline $base $fingerprint) -ne $newZip) { throw "Asterism full baseline was not discovered." }
    Assert-ApprovedOcrBaseline $newZip $fingerprint $manifest $digest
    Write-Host "[PASS] old and Asterism full ZIP baseline discovery uses the same approval"
    if (!(Test-BandoNewOcrBaselineVersion '0.8.1' $false)) { throw "v0.8.1 must default to a fresh full baseline." }
    if (Test-BandoNewOcrBaselineVersion '0.8.2' $false) { throw "Later versions must use ordinary compatibility selection." }
    if (Test-BandoNewOcrBaselineVersion '0.8.1' $true) { throw "Explicit acceptance update must verify a new full reference." }
    Write-Host "[PASS] new baseline version policy"
    $fixtureRepo = Join-Path $base "fingerprint-repo"
    foreach ($relative in @('security/ocr/requirements.lock','egui-app/assets/ocr/recognize.py','scripts/build-fresh-ocr.py','scripts/package-ocr-runtime.ps1')) {
        $filePath = Join-Path $fixtureRepo $relative
        New-Item -ItemType Directory -Path (Split-Path -Parent $filePath) -Force | Out-Null
        Set-Content -LiteralPath $filePath -Value 'synthetic' -Encoding Ascii
    }
    $before = Get-BandoOcrFingerprint $fixtureRepo
    $retired = Join-Path $fixtureRepo 'src-tauri/resources/ocr/recognize.py'
    New-Item -ItemType Directory -Path (Split-Path -Parent $retired) -Force | Out-Null
    Set-Content -LiteralPath $retired -Value 'synthetic' -Encoding Ascii
    Expect-Rejected { Get-BandoOcrFingerprint $fixtureRepo } 'retired OCR path present'
    Remove-Item -LiteralPath $retired
    if ((Get-BandoOcrFingerprint $fixtureRepo) -cne $before) { throw "Retired path cleanup changed the OCR identity." }
    Set-Content -LiteralPath (Join-Path $fixtureRepo 'scripts/package-ocr-runtime.ps1') -Value 'security-only change' -Encoding Ascii
    if ((Get-BandoOcrFingerprint $fixtureRepo) -cne $before) { throw "Packaging-only edit changed OCR identity." }
    Set-Content -LiteralPath (Join-Path $fixtureRepo 'security/ocr/requirements.lock') -Value 'dependency change' -Encoding Ascii
    if ((Get-BandoOcrFingerprint $fixtureRepo) -ceq $before) { throw "Dependency change did not change OCR identity." }
    Write-Host "[PASS] OCR identity depends on compatibility inputs, not packaging script changes"
    Write-Host "[PASS] all synthetic integrity checks"
} finally {
    Remove-Item -LiteralPath $base -Recurse -Force -ErrorAction SilentlyContinue
}
