# Capture the actual foreground Windows EXE; do not use a mock egui context.
# Called ONLY by the isolated Release acceptance fixture while its child lives.
# Unsupported desktop sizes, focus or occlusion checks must not become PASS.
param(
    [Parameter(Mandatory=$true)][int]$AppProcessId,
    [Parameter(Mandatory=$true)][ValidateNotNullOrEmpty()][string]$AppTitle,
    [Parameter(Mandatory=$true)][string]$OutputDirectory,
    [Parameter(Mandatory=$true)][ValidatePattern("^ENV14UI[0-9a-f]{32}$")][string]$ProductName,
    [Parameter(Mandatory=$true)][ValidatePattern("^ENV14GR[0-9a-f]{32}$")][string]$GroupName,
    [switch]$Reopen
)
$ErrorActionPreference = 'Stop'
# Sampled active top-level navigation background, not a management subtab.
$MainNavigationActiveRgb = '41,72,92'
# APPDATA/LOCALAPPDATA are intentionally isolated by the Rust fixture.
# Use framework cryptography directly; do not depend on PowerShell module discovery.
function Get-EvidenceSha256([string]$Path) {
    $stream = [System.IO.File]::OpenRead($Path)
    try {
        $sha = [System.Security.Cryptography.SHA256]::Create()
        try { return [System.BitConverter]::ToString($sha.ComputeHash($stream)).Replace('-','') }
        finally { $sha.Dispose() }
    } finally { $stream.Dispose() }
}
if (!(Test-Path -LiteralPath $OutputDirectory -PathType Container)) {
    New-Item -ItemType Directory -Path $OutputDirectory -ErrorAction Stop | Out-Null
}
trap {
    $manifestPath = Join-Path $OutputDirectory 'manifest.json'
    if (!(Test-Path -LiteralPath $manifestPath)) {
        [ordered]@{status='BLOCKED_CAPTURE';reason=$_.Exception.Message;sourceSha=$env:GITHUB_SHA} |
            ConvertTo-Json | Set-Content -LiteralPath $manifestPath -Encoding utf8
    }
    Write-Error $_ -ErrorAction Continue
    exit 1
}
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Windows.Forms
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class BandoEvidenceWin32 {
    [StructLayout(LayoutKind.Sequential)]
    public struct RECT { public int Left, Top, Right, Bottom; }
    [StructLayout(LayoutKind.Sequential)]
    public struct POINT { public int X,Y; }
    [DllImport("user32.dll")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr value);
    [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr after, int x,int y,int w,int hgt,uint flags);
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h,int command);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h,out RECT rect);
    [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr h,ref POINT point);
    [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr h);
    [DllImport("user32.dll")] public static extern IntPtr WindowFromPoint(POINT point);
    [DllImport("user32.dll")] public static extern IntPtr GetAncestor(IntPtr h,uint flags);
    [StructLayout(LayoutKind.Sequential)]
    public struct MOUSEINPUT {
        public int dx,dy;
        public uint mouseData,flags,time;
        public UIntPtr extra;
    }
    [StructLayout(LayoutKind.Sequential)]
    public struct KEYBDINPUT {
        public ushort vk,scan;
        public uint flags,time;
        public UIntPtr extra;
    }
    [StructLayout(LayoutKind.Explicit)]
    public struct INPUTDATA {
        [FieldOffset(0)] public MOUSEINPUT mouse;
        [FieldOffset(0)] public KEYBDINPUT keyboard;
    }
    [StructLayout(LayoutKind.Sequential)]
    public struct INPUT {
        public uint type;
        public INPUTDATA data;
    }
    [DllImport("user32.dll",SetLastError=true)]
    public static extern bool SetCursorPos(int x,int y);
    [DllImport("user32.dll",SetLastError=true)]
    public static extern bool GetCursorPos(out POINT point);
    [DllImport("user32.dll",SetLastError=true)]
    static extern uint SendInput(uint count,INPUT[] input,int size);
    // Deliver down/up in separate native calls across rendered frames.
    // Do not teleport the cursor away before the release is processed.
    public static bool UnicodeKey(char ch,bool down) {
        INPUT[] events = new INPUT[1];
        events[0].type = 1;
        events[0].data.keyboard.scan = (ushort)ch;
        events[0].data.keyboard.flags = down ? 0x0004u : 0x0006u;
        return SendInput(1,events,Marshal.SizeOf(typeof(INPUT))) == 1;
    }
    public static bool Backspace(bool down) {
        INPUT[] events = new INPUT[1];
        events[0].type = 1;
        events[0].data.keyboard.vk = 0x08;
        events[0].data.keyboard.flags = down ? 0u : 2u;
        return SendInput(1,events,Marshal.SizeOf(typeof(INPUT))) == 1;
    }
    public static bool LeftButton(bool down) {
        INPUT[] events = new INPUT[1];
        events[0].data.mouse.flags = down ? 0x0002u : 0x0004u;
        return SendInput(1,events,Marshal.SizeOf(typeof(INPUT))) == 1;
    }
    public static bool Wheel(int delta) {
        INPUT[] events = new INPUT[1];
        events[0].data.mouse.flags = 0x0800u;
        events[0].data.mouse.mouseData = unchecked((uint)delta);
        return SendInput(1,events,Marshal.SizeOf(typeof(INPUT))) == 1;
    }
    // DEVMODEW display union: 16 bytes (position, orientation, fixed output).
    [StructLayout(LayoutKind.Sequential, CharSet=CharSet.Unicode)]
    public struct DEVMODE {
        [MarshalAs(UnmanagedType.ByValTStr,SizeConst=32)] public string DeviceName;
        public ushort SpecVersion, DriverVersion, Size, DriverExtra;
        public uint Fields;
        public int PositionX, PositionY;
        public uint DisplayOrientation, DisplayFixedOutput;
        public short Color, Duplex, YResolution, TTOption, Collate;
        [MarshalAs(UnmanagedType.ByValTStr,SizeConst=32)] public string FormName;
        public ushort LogPixels;
        public uint BitsPerPel, PelsWidth, PelsHeight, DisplayFlags, DisplayFrequency;
        public uint ICMMethod, ICMIntent, MediaType, DitherType, Reserved1, Reserved2, PanningWidth, PanningHeight;
    }
    [DllImport("user32.dll",CharSet=CharSet.Unicode,EntryPoint="EnumDisplaySettingsW")]
    public static extern bool EnumDisplaySettings(string device,int mode,ref DEVMODE value);
    [DllImport("user32.dll",CharSet=CharSet.Unicode,EntryPoint="ChangeDisplaySettingsExW")]
    public static extern int ChangeDisplaySettingsEx(string device,ref DEVMODE mode,IntPtr hwnd,uint flags,IntPtr param);
    public static DEVMODE NewMode() {
        DEVMODE d = new DEVMODE();
        d.Size = (ushort)Marshal.SizeOf(typeof(DEVMODE));
        return d;
    }
}
'@
# Set the capture thread to per-monitor-aware V2 before screen/window calls.
# Unlike process-wide setup, this works if the host has already set its DPI mode.
if ([BandoEvidenceWin32]::SetThreadDpiAwarenessContext([IntPtr](-4)) -eq [IntPtr]::Zero) {
    throw 'Cannot establish per-monitor DPI awareness; physical pixel evidence unavailable'
}
$process = Get-Process -Id $AppProcessId -ErrorAction Stop
$process.Refresh()
$handle = $process.MainWindowHandle
if ($handle -eq [IntPtr]::Zero -or $process.MainWindowTitle -cne $AppTitle) {
    throw 'Target is not the live Asterism main window'
}
$screen = [System.Windows.Forms.Screen]::FromHandle($handle)
$desktop = $screen.Bounds
$initialDesktop = $desktop
$records = @()
$navigation = @()
$controls = @()
$scrollEvidence = @()
$displayMode = [ordered]@{status='UNCHANGED'; attempts=@(); supported=@()}
# Only change display modes on a disposable GitHub-hosted runner, never on
# a developer/store machine or self-hosted runner. No registry persistence.
$originalMode = [BandoEvidenceWin32]::NewMode()
$changedDisplay = $false
try {
    if ($desktop.Width -lt 1920 -or $desktop.Height -lt 1080) {
        if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted') {
            $displayMode.status = 'BLOCKED_NOT_HOSTED_RUNNER'
        } elseif (![BandoEvidenceWin32]::EnumDisplaySettings($screen.DeviceName,-1,[ref]$originalMode)) {
            $displayMode.status = 'BLOCKED_ENUM_CURRENT'
        } else {
            $candidates = @()
            for ($i=0; ; $i++) {
                $mode = [BandoEvidenceWin32]::NewMode()
                if (![BandoEvidenceWin32]::EnumDisplaySettings($screen.DeviceName,$i,[ref]$mode)) { break }
                $displayMode.supported += "$($mode.PelsWidth)x$($mode.PelsHeight)@$($mode.DisplayFrequency)"
                if ($mode.PelsWidth -ge 1920 -and $mode.PelsHeight -ge 1080 -and
                    $mode.BitsPerPel -eq $originalMode.BitsPerPel) {
                    $candidates += $mode
                }
            }
            $displayMode.supported = @($displayMode.supported | Sort-Object -Unique)
            $displayMode.status = 'BLOCKED_NO_SUPPORTED_MODE'
            foreach ($mode in @($candidates | Sort-Object @{Expression={[long]$_.PelsWidth * $_.PelsHeight}}, @{Expression={[Math]::Abs([long]$_.DisplayFrequency - [long]$originalMode.DisplayFrequency)}})) {
                $candidate = $mode
                $test = [BandoEvidenceWin32]::ChangeDisplaySettingsEx($screen.DeviceName,[ref]$candidate,[IntPtr]::Zero,2,[IntPtr]::Zero)
                $attempt = [ordered]@{width=$candidate.PelsWidth;height=$candidate.PelsHeight;testCode=$test}
                $displayMode.attempts += $attempt
                if ($test -ne 0) { continue }
                $apply = [BandoEvidenceWin32]::ChangeDisplaySettingsEx($screen.DeviceName,[ref]$candidate,[IntPtr]::Zero,0,[IntPtr]::Zero)
                $attempt.applyCode = $apply
                if ($apply -ne 0) { continue }
                $changedDisplay = $true
                Start-Sleep -Milliseconds 1000
                $desktop = [System.Windows.Forms.Screen]::FromHandle($handle).Bounds
                $displayMode.status = 'BLOCKED_ACTUAL_SIZE'
                if ($desktop.Width -ge 1920 -and $desktop.Height -ge 1080) {
                    $displayMode.status = 'CHANGED_AND_MEASURED'
                    break
                }
            }
        }
    }
function Get-ClientBounds {
    $rect = New-Object BandoEvidenceWin32+RECT
    $point = New-Object BandoEvidenceWin32+POINT
    if (![BandoEvidenceWin32]::GetClientRect($handle,[ref]$rect) -or
        ![BandoEvidenceWin32]::ClientToScreen($handle,[ref]$point)) {
        throw 'Cannot read physical client bounds'
    }
    return [System.Drawing.Rectangle]::new($point.X,$point.Y,($rect.Right-$rect.Left),($rect.Bottom-$rect.Top))
}
function Assert-Foreground([System.Drawing.Rectangle]$bounds) {
    if ([BandoEvidenceWin32]::GetForegroundWindow() -ne $handle) { throw 'Asterism not foreground' }
    $currentScreen = [System.Windows.Forms.Screen]::FromHandle($handle).Bounds
    if (!$currentScreen.Contains($bounds)) { throw 'Client area is not entirely on screen' }
    # Check a distributed grid for overlapping top-level windows.
    foreach ($dx in @(2,[int]($bounds.Width/2),($bounds.Width-3))) {
        foreach ($dy in @(2,[int]($bounds.Height/2),($bounds.Height-3))) {
            $point = New-Object BandoEvidenceWin32+POINT
            $point.X = $bounds.X+$dx; $point.Y = $bounds.Y+$dy
            $at = [BandoEvidenceWin32]::WindowFromPoint($point)
            if ([BandoEvidenceWin32]::GetAncestor($at,2) -ne $handle) { throw 'Target client area is occluded' }
        }
    }
}
function Save-Capture([string]$label,[int]$width,[int]$height) {
    # Restoration and resizing target the isolated child only.
    [void][BandoEvidenceWin32]::ShowWindow($handle,9)
    if (![BandoEvidenceWin32]::SetWindowPos($handle,[IntPtr]::Zero,$desktop.X,$desktop.Y,$width,$height,0x40)) {
        throw 'Cannot resize Asterism'
    }
    # SetWindowPos uses outer dimensions; compensate using measured client size.
    Start-Sleep -Milliseconds 350
    $bounds = Get-ClientBounds
    if (($bounds.Width -ne $width) -or ($bounds.Height -ne $height)) {
        $outerWidth = $width + ($width-$bounds.Width)
        $outerHeight = $height + ($height-$bounds.Height)
        if (![BandoEvidenceWin32]::SetWindowPos($handle,[IntPtr]::Zero,$desktop.X,$desktop.Y,$outerWidth,$outerHeight,0x40)) {
            throw 'Cannot achieve requested client size'
        }
    }
    [void][BandoEvidenceWin32]::SetForegroundWindow($handle)
    Start-Sleep -Milliseconds 750
    $bounds = Get-ClientBounds
    if ($bounds.Width -ne $width -or $bounds.Height -ne $height) { throw 'Requested client dimensions not achieved' }
    return Save-CurrentCapture $label $width $height
}
function Save-CurrentCapture([string]$label,[int]$width,[int]$height) {
    $bounds = Get-ClientBounds
    if ($bounds.Width -ne $width -or $bounds.Height -ne $height) { throw 'Unexpected client dimensions' }
    Assert-Foreground $bounds
    $image = [System.Drawing.Bitmap]::new($bounds.Width,$bounds.Height)
    $graphics = [System.Drawing.Graphics]::FromImage($image)
    try {
        $graphics.CopyFromScreen($bounds.X,$bounds.Y,0,0,$bounds.Size,[System.Drawing.CopyPixelOperation]::SourceCopy)
        Assert-Foreground $bounds
        $path = Join-Path $OutputDirectory "$label.png"
        $image.Save($path,[System.Drawing.Imaging.ImageFormat]::Png)
    } finally {
        $graphics.Dispose(); $image.Dispose()
    }
    return [ordered]@{ label=$label; status='CAPTURED_NOT_REVIEWED'; width=$bounds.Width; height=$bounds.Height;
        x=$bounds.X; y=$bounds.Y; dpi=[BandoEvidenceWin32]::GetDpiForWindow($handle);
        png=(Split-Path -Leaf $path); sha256=(Get-EvidenceSha256 $path) }
}
# Physical target positions reviewed on artifact 15430928910, exact two
# viewports at 96 DPI. These are test-only observed positions, not app layout
# constants. A changed layout must be reviewed, not clicked blindly.
function Read-Pixel([System.Drawing.Rectangle]$bounds,[int]$x,[int]$y) {
    Assert-Foreground $bounds
    $pixel = [System.Drawing.Bitmap]::new(1,1)
    $g = [System.Drawing.Graphics]::FromImage($pixel)
    try {
        $g.CopyFromScreen(($bounds.X+$x),($bounds.Y+$y),0,0,$pixel.Size,[System.Drawing.CopyPixelOperation]::SourceCopy)
        $color=$pixel.GetPixel(0,0)
        return "$($color.R),$($color.G),$($color.B)"
    } finally { $g.Dispose(); $pixel.Dispose() }
}
# Shared native input path for navigation and observed management controls.
function Invoke-GuardedClick([System.Drawing.Rectangle]$bounds,[int]$x,[int]$y) {
    if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted') { throw 'Native input requires disposable hosted desktop' }
    if ($x -lt 0 -or $y -lt 0 -or $x -ge $bounds.Width -or $y -ge $bounds.Height -or
        [BandoEvidenceWin32]::GetDpiForWindow($handle) -ne 96) { throw 'Native target outside reviewed viewport' }
    $point = New-Object BandoEvidenceWin32+POINT
    $point.X=$bounds.X+$x; $point.Y=$bounds.Y+$y
    Assert-Foreground $bounds
    if ([BandoEvidenceWin32]::GetAncestor([BandoEvidenceWin32]::WindowFromPoint($point),2) -ne $handle) {
        throw 'Click target is not owned by the isolated EXE'
    }
    if (![BandoEvidenceWin32]::SetCursorPos($point.X,$point.Y)) { throw 'Cannot move native pointer' }
    $actual = New-Object BandoEvidenceWin32+POINT
    if (![BandoEvidenceWin32]::GetCursorPos([ref]$actual) -or $actual.X -ne $point.X -or $actual.Y -ne $point.Y) {
        throw 'Native cursor did not reach target'
    }
    # egui needs to observe hover, press and release in separate frames.
    # Verify foreground and target ownership again immediately before input.
    Start-Sleep -Milliseconds 200
    Assert-Foreground $bounds
    if ([BandoEvidenceWin32]::GetAncestor([BandoEvidenceWin32]::WindowFromPoint($point),2) -ne $handle) {
        throw 'Click target changed after pointer movement'
    }
    if (![BandoEvidenceWin32]::LeftButton($true)) { throw 'SendInput mouse-down failed' }
    try {
        Start-Sleep -Milliseconds 180
        Assert-Foreground $bounds
    } finally {
        if (![BandoEvidenceWin32]::LeftButton($false)) { throw 'SendInput mouse-up failed' }
    }
    Start-Sleep -Milliseconds 250
    # Move off the toolbar so hover does not change selected-state sampling.
    if (![BandoEvidenceWin32]::SetCursorPos(($bounds.Right-24),($bounds.Bottom-24))) {
        throw 'Cannot clear pointer from toolbar'
    }
}
# Actual table rails reviewed at 1440x900 / 96 DPI in artifact 15503826444.
# Keep drag input read-only and scoped to the live isolated HWND.
function Move-ObservedPointer([System.Drawing.Rectangle]$bounds,[int]$x,[int]$y) {
    if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or
        [BandoEvidenceWin32]::GetDpiForWindow($handle) -ne 96 -or $bounds.Width -ne 1440 -or $bounds.Height -ne 900 -or
        $x -lt 0 -or $x -ge $bounds.Width -or $y -lt 0 -or $y -ge $bounds.Height) { throw 'Scroll pointer outside reviewed hosted viewport' }
    Assert-Foreground $bounds
    $point=New-Object BandoEvidenceWin32+POINT
    $point.X=$bounds.X+$x; $point.Y=$bounds.Y+$y
    if ([BandoEvidenceWin32]::GetAncestor([BandoEvidenceWin32]::WindowFromPoint($point),2) -ne $handle) { throw 'Scroll target not owned by isolated EXE' }
    if (![BandoEvidenceWin32]::SetCursorPos($point.X,$point.Y)) { throw 'Cannot move scroll pointer' }
    $actual=New-Object BandoEvidenceWin32+POINT
    if (![BandoEvidenceWin32]::GetCursorPos([ref]$actual) -or $actual.X -ne $point.X -or $actual.Y -ne $point.Y) { throw 'Scroll pointer did not reach target' }
}
function Invoke-ObservedRailDrag([System.Drawing.Rectangle]$bounds,[int]$x,[int]$from,[int]$to) {
    Move-ObservedPointer $bounds $x $from
    Start-Sleep -Milliseconds 250
    Assert-Foreground $bounds
    if (![BandoEvidenceWin32]::LeftButton($true)) { throw 'Scroll drag down failed' }
    try {
        Start-Sleep -Milliseconds 200
        for ($i=1;$i -le 8;$i++) {
            Move-ObservedPointer $bounds $x ([int]($from+($to-$from)*$i/8))
            Start-Sleep -Milliseconds 100
        }
        Assert-Foreground $bounds
    } finally {
        if (![BandoEvidenceWin32]::LeftButton($false)) { throw 'Scroll drag up failed' }
    }
    Move-ObservedPointer $bounds 25 100
    Start-Sleep -Milliseconds 750
}
function Capture-TableScroll([string]$page) {
    $bounds=Get-ClientBounds
    $x=1416
    $top=if ($page -eq 'products') {430} else {386}
    $end=if ($page -eq 'products') {870} else {879}
    $navX=if ($page -eq 'products') {710} else {826}
    if ((Read-Pixel $bounds $navX 15) -ne $MainNavigationActiveRgb -or
        (Read-Pixel $bounds $x ($top+20)) -ne '60,60,60' -or
        (Read-Pixel $bounds $x ($end-20)) -ne '255,255,255') { throw "Reviewed scroll rail start mismatch: $page" }
    Invoke-ObservedRailDrag $bounds $x ($top+20) ($end-2)
    $deadline=(Get-Date).AddSeconds(10)
    do {
        Start-Sleep -Milliseconds 250
        $atEnd=(Read-Pixel $bounds $x ($top+20)) -eq '255,255,255' -and
            (Read-Pixel $bounds $x ($end-20)) -eq '60,60,60'
    } until ($atEnd -or (Get-Date) -ge $deadline)
    if (!$atEnd) { throw "Native scrollbar did not reach end: $page" }
    $bottom=Save-CurrentCapture "$page-scroll-bottom" 1440 900
    Invoke-ObservedRailDrag $bounds $x ($end-20) ($top+1)
    $deadline=(Get-Date).AddSeconds(10)
    do {
        Start-Sleep -Milliseconds 250
        $atStart=(Read-Pixel $bounds $x ($top+20)) -eq '60,60,60' -and
            (Read-Pixel $bounds $x ($end-20)) -eq '255,255,255'
    } until ($atStart -or (Get-Date) -ge $deadline)
    if (!$atStart) { throw "Native scrollbar did not return to start: $page" }
    return [ordered]@{page=$page;status='RAIL_ENDPOINTS_CAPTURED_NOT_REVIEWED';x=$x;top=$top;end=$end;bottom=$bottom;returned=(Save-CurrentCapture "$page-scroll-return" 1440 900)}
}
# Only enter the synthetic test token and price digits in reviewed white fields.
function Enter-ObservedField([System.Drawing.Rectangle]$bounds,[int]$x,[int]$y,[int]$sampleX,[int]$sampleY,[string]$value) {
    if ($value -notmatch '^(ENV14(?:UI|GR)[0-9a-f]{32,33}|[0-9]+)$') { throw 'Unexpected synthetic input' }
    if ((Read-Pixel $bounds $sampleX $sampleY) -ne '255,255,255') { throw 'Reviewed editable field precondition mismatch' }
    Invoke-GuardedClick $bounds $x $y
    Assert-Foreground $bounds
    foreach ($ch in $value.ToCharArray()) {
        Assert-Foreground $bounds
        if (![BandoEvidenceWin32]::UnicodeKey($ch,$true)) { throw 'Unicode key down failed' }
        try { Start-Sleep -Milliseconds 15 }
        finally {
            if (![BandoEvidenceWin32]::UnicodeKey($ch,$false)) { throw 'Unicode key up failed' }
        }
        Start-Sleep -Milliseconds 20
    }
    Start-Sleep -Milliseconds 250
}
function Invoke-ObservedNavigation([string]$page,[int]$x,[int]$fromX,[int]$width,[int]$height) {
    if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted') {
        throw 'Native navigation restricted to disposable hosted desktop'
    }
    $bounds = Get-ClientBounds
    if ($bounds.Width -ne $width -or $bounds.Height -ne $height -or
        [BandoEvidenceWin32]::GetDpiForWindow($handle) -ne 96) {
        throw 'Observed navigation coordinates require reviewed 96 DPI viewport'
    }
    # Selected and idle backgrounds were measured on both original captures.
    # Verify the starting page and the destination's unselected state first.
    $selected=$MainNavigationActiveRgb
    $idle='27,27,27'
    if ((Read-Pixel $bounds $fromX 15) -ne $selected -or
        (Read-Pixel $bounds $x 15) -ne $idle) {
        throw "Navigation precondition mismatch: $page"
    }
    Invoke-GuardedClick $bounds $x 32
    $deadline=(Get-Date).AddSeconds(10)
    do {
        Start-Sleep -Milliseconds 200
        if ((Read-Pixel $bounds $x 15) -eq $selected -and
            (Read-Pixel $bounds $fromX 15) -eq $idle) {
            Start-Sleep -Milliseconds 750
            if ((Read-Pixel $bounds $x 15) -eq $selected) {
                return [ordered]@{page=$page;clientX=$x;clientY=32;previousX=$fromX;selectedColor=$selected;input='Win32 SendInput'}
            }
        }
    } while ((Get-Date) -lt $deadline)
    $fromColor=Read-Pixel $bounds $fromX 15
    $toColor=Read-Pixel $bounds $x 15
    throw "Native click did not produce selected navigation state: $page (from=$fromColor; target=$toColor)"
}
# Native wheel evidence for the small reception instruction viewport.
# Coordinates are from reviewed integrated artifact 15500464183 at 96 DPI.
# Compare actual regions, not overall screenshot changes or fabricated text.
function Get-RegionHash([string]$png,[int]$x,[int]$y,[int]$w,[int]$h) {
    $img=[System.Drawing.Bitmap]::new((Join-Path $OutputDirectory $png))
    $crop=$null; $stream=$null; $sha=$null
    try {
        $rect=[System.Drawing.Rectangle]::new($x,$y,$w,$h)
        $crop=$img.Clone($rect,[System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
        $stream=[System.IO.MemoryStream]::new()
        $crop.Save($stream,[System.Drawing.Imaging.ImageFormat]::Png)
        $sha=[System.Security.Cryptography.SHA256]::Create()
        return [System.BitConverter]::ToString($sha.ComputeHash($stream.ToArray())).Replace('-','')
    } finally {
        if ($sha) {$sha.Dispose()}; if ($stream) {$stream.Dispose()}
        if ($crop) {$crop.Dispose()}; $img.Dispose()
    }
}
function Invoke-ReceptionWheel([int]$delta) {
    $bounds=Get-ClientBounds
    if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or
        $bounds.Width -ne 1440 -or $bounds.Height -ne 900 -or
        [BandoEvidenceWin32]::GetDpiForWindow($handle) -ne 96 -or
        (Read-Pixel $bounds 262 15) -ne $MainNavigationActiveRgb) { throw 'Reception wheel precondition mismatch' }
    $point=New-Object BandoEvidenceWin32+POINT
    $point.X=$bounds.X+650; $point.Y=$bounds.Y+420
    Assert-Foreground $bounds
    if (![BandoEvidenceWin32]::SetCursorPos($point.X,$point.Y)) { throw 'Cannot move pointer to intake' }
    Start-Sleep -Milliseconds 200
    for ($n=0;$n -lt 6;$n++) {
        Assert-Foreground $bounds
        if ([BandoEvidenceWin32]::GetAncestor([BandoEvidenceWin32]::WindowFromPoint($point),2) -ne $handle) { throw 'Intake target not owned by isolated EXE' }
        $actual=New-Object BandoEvidenceWin32+POINT
        if (![BandoEvidenceWin32]::GetCursorPos([ref]$actual) -or $actual.X -ne $point.X -or $actual.Y -ne $point.Y) { throw 'Intake pointer mismatch' }
        if (![BandoEvidenceWin32]::Wheel($delta)) { throw 'Native wheel failed' }
        Start-Sleep -Milliseconds 150
    }
    [void][BandoEvidenceWin32]::SetCursorPos(($bounds.Right-24),($bounds.Bottom-24))
    Start-Sleep -Milliseconds 900
}
function Capture-ReceptionScroll {
    $before=Save-CurrentCapture 'small-1440x900-intake-before' 1440 900
    Invoke-ReceptionWheel -120
    $after=Save-CurrentCapture 'small-1440x900-intake-end' 1440 900
    Invoke-ReceptionWheel 120
    $reset=Save-CurrentCapture 'small-1440x900-intake-reset' 1440 900
    # Header and adjacent divider must not move. Body must actually change.
    $header=@($before,$after,$reset | ForEach-Object { Get-RegionHash $_.png 400 70 282 49 })
    $divider=@($before,$after,$reset | ForEach-Object { Get-RegionHash $_.png 400 479 282 12 })
    $body=@($before,$after,$reset | ForEach-Object { Get-RegionHash $_.png 410 130 245 334 })
    $stable=($header[0] -eq $header[1] -and $header[0] -eq $header[2] -and $divider[0] -eq $divider[1] -and $divider[0] -eq $divider[2])
    $changed=($body[0] -ne $body[1] -and $body[0] -eq $body[2])
    return [ordered]@{status=$(if ($stable -and $changed) {'NATIVE_SCROLL_CHANGED_FIXED_CHROME_NOT_VISUAL_PASS'} else {'BLOCKED_SCROLL'});before=$before;end=$after;reset=$reset;headerStable=$stable;bodyChangedAndRestored=$changed}
}
# Read-only restart evidence: use the real search fields measured in artifact 15440504955.
# A longer nonexistent token is a negative control. Removing its last character
# must restore the persisted row. Pixel counts prove a row was painted, not OCR
# or exact text recognition; retain the full PNGs for independent visual review.
function Count-RowInk([System.Drawing.Rectangle]$bounds,[int]$top) {
    Assert-Foreground $bounds
    $bmp=[System.Drawing.Bitmap]::new(329,29)
    $g=[System.Drawing.Graphics]::FromImage($bmp)
    try {
        $g.CopyFromScreen(($bounds.X+416),($bounds.Y+$top),0,0,$bmp.Size,[System.Drawing.CopyPixelOperation]::SourceCopy)
        $n=0
        for ($y=0;$y -lt $bmp.Height;$y++) {
            for ($x=0;$x -lt $bmp.Width;$x++) {
                $px=$bmp.GetPixel($x,$y)
                if ($px.R -gt 110 -and $px.G -gt 110 -and $px.B -gt 110) { $n++ }
            }
        }
        return $n
    } finally { $g.Dispose(); $bmp.Dispose() }
}
function Capture-ReopenedSearch([string]$page,[string]$token,[int]$rowTop) {
    $bounds=Get-ClientBounds
    if ($bounds.Width -ne 1440 -or $bounds.Height -ne 900 -or
        (Read-Pixel $bounds 420 295) -ne '255,255,255') { throw "Reopen search field precondition mismatch: $page" }
    Enter-ObservedField $bounds 530 307 420 295 ($token+'0')
    $deadline=(Get-Date).AddSeconds(15)
    do {
        Start-Sleep -Milliseconds 300
        $negativeInk=Count-RowInk $bounds $rowTop
    } until ($negativeInk -lt 30 -or (Get-Date) -ge $deadline)
    if ($negativeInk -ge 30) { throw "Reopen negative search did not clear row: $page" }
    Start-Sleep -Milliseconds 750
    $negativeInk=Count-RowInk $bounds $rowTop
    if ($negativeInk -ge 30) { throw "Reopen negative row was not stable: $page" }
    $negative=Save-CurrentCapture "$page-negative" 1440 900
    Assert-Foreground $bounds
    if (![BandoEvidenceWin32]::Backspace($true)) { throw 'Search backspace down failed' }
    try { Start-Sleep -Milliseconds 150 }
    finally { if (![BandoEvidenceWin32]::Backspace($false)) { throw 'Search backspace up failed' } }
    $deadline=(Get-Date).AddSeconds(15)
    do {
        Start-Sleep -Milliseconds 300
        $positiveInk=Count-RowInk $bounds $rowTop
    } until ($positiveInk -gt 180 -or (Get-Date) -ge $deadline)
    if ($positiveInk -le 180) { throw "Persisted search row not painted: $page" }
    Start-Sleep -Milliseconds 750
    $positiveInk=Count-RowInk $bounds $rowTop
    if ($positiveInk -le 180) { throw "Persisted search row not stable: $page" }
    $positive=Save-CurrentCapture "$page-positive" 1440 900
    return [ordered]@{page=$page;token=$token;negativeInk=$negativeInk;positiveInk=$positiveInk;negative=$negative;positive=$positive;status='ROW_PAINTED_TEXT_REVIEW_PENDING'}
}
if ($Reopen) {
    $null=Save-Capture 'reopen-start' 1440 900
    $null=Invoke-ObservedNavigation 'products' 710 262 1440 900
    $controls += Capture-ReopenedSearch 'product' $ProductName 435
    $null=Invoke-ObservedNavigation 'freight' 826 710 1440 900
    $bounds=Get-ClientBounds
    if ((Read-Pixel $bounds 620 120) -eq '16,16,16' -and (Read-Pixel $bounds 480 120) -eq '41,41,41') {
        Invoke-GuardedClick $bounds 620 132
        $deadline=(Get-Date).AddSeconds(10)
        do { Start-Sleep -Milliseconds 250 } until ((Read-Pixel $bounds 620 120) -eq '41,41,41' -or (Get-Date) -ge $deadline)
        Start-Sleep -Milliseconds 750
    }
    if ((Read-Pixel $bounds 620 120) -ne '41,41,41') { throw 'Reopen freight rates tab not selected' }
    $controls += Capture-ReopenedSearch 'freight' $GroupName 391
} else {
$intakeScroll=$null
foreach ($case in @(@{label='default-1920x1080';width=1920;height=1080},@{label='small-1440x900';width=1440;height=900})) {
    if ($desktop.Width -lt $case.width -or $desktop.Height -lt $case.height) {
        $records += [ordered]@{ label=$case.label; status='BLOCKED_DESKTOP_SIZE'; requestedWidth=$case.width; requestedHeight=$case.height }
    } else {
        try {
            $records += Save-Capture $case.label $case.width $case.height
            if ($case.width -eq 1440) { $intakeScroll=Capture-ReceptionScroll }
            foreach ($target in @(@{page='products';x=710},@{page='freight';x=826})) {
                $entry = Invoke-ObservedNavigation $target.page $target.x 262 $case.width $case.height
                $entry.viewport=$case.label
                $entry.capture=Save-CurrentCapture "$($case.label)-$($target.page)" $case.width $case.height
                $entry.status='NATIVE_NAV_CAPTURED_NOT_REVIEWED'
                $navigation += $entry
                if ($case.width -eq 1440) { $scrollEvidence += Capture-TableScroll $target.page }
                $null=Invoke-ObservedNavigation 'reception' 262 $target.x $case.width $case.height
            }
        } catch {
            $blocked=[ordered]@{viewport=$case.label;status='BLOCKED_NAVIGATION_OR_CAPTURE';reason=$_.Exception.Message}
            try {
                $blocked.capture=Save-CurrentCapture "$($case.label)-navigation-failure" $case.width $case.height
            } catch {
                $blocked.captureError=$_.Exception.Message
            }
            $navigation += $blocked
        }
    }
}
# Run additional controls only after all original navigation contracts pass.
# Source: actual artifact 15434505984, both viewports reviewed at 96 DPI.
# These clicks acquire evidence; a changed picture is not proof of saved data.
if (@($navigation | Where-Object {$_.status -eq 'NATIVE_NAV_CAPTURED_NOT_REVIEWED'}).Count -eq 4 -and
    @($navigation | Where-Object {$_.status -eq 'BLOCKED_NAVIGATION_OR_CAPTURE'}).Count -eq 0) {
    try {
        $null=Invoke-ObservedNavigation 'freight' 826 262 1440 900
        $bounds=Get-ClientBounds
        if ((Read-Pixel $bounds 480 120) -ne '41,41,41' -or (Read-Pixel $bounds 620 120) -ne '16,16,16') {
            throw 'Reviewed freight tab precondition mismatch'
        }
        Invoke-GuardedClick $bounds 620 132
        $deadline=(Get-Date).AddSeconds(10)
        do {
            Start-Sleep -Milliseconds 250
            $tabSelected=(Read-Pixel $bounds 620 120) -eq '41,41,41' -and (Read-Pixel $bounds 480 120) -eq '16,16,16'
        } until ($tabSelected -or (Get-Date) -ge $deadline)
        if (!$tabSelected) { throw 'Freight management tab selection not confirmed' }
        Start-Sleep -Milliseconds 750
        $controls += [ordered]@{control='freight-rates-tab';status='NATIVE_CONTROL_CAPTURED_NOT_REVIEWED';clientX=620;clientY=132;capture=(Save-CurrentCapture 'small-1440x900-freight-rates' 1440 900)}
        $controls += [ordered]@{control='freight-rates-tab';status='NATIVE_CONTROL_CAPTURED_NOT_REVIEWED';capture=(Save-Capture 'default-1920x1080-freight-rates' 1920 1080)}
        $null=Invoke-ObservedNavigation 'reception' 262 826 1920 1080
        $null=Invoke-ObservedNavigation 'products' 710 262 1920 1080
        $bounds=Get-ClientBounds
        if ((Read-Pixel $bounds 710 15) -ne $MainNavigationActiveRgb -or
            (Read-Pixel $bounds 1853 294) -ne '255,255,255' -or
            (Read-Pixel $bounds 1815 307) -ne '255,255,255' -or
            (Read-Pixel $bounds 1891 307) -ne '255,255,255' -or
            (Read-Pixel $bounds 1853 320) -ne '255,255,255') {
            throw 'Reviewed enabled product add target precondition mismatch'
        }
        Invoke-GuardedClick $bounds 1853 307
        $deadline=(Get-Date).AddSeconds(10)
        do {
            Start-Sleep -Milliseconds 250
            $modalChanged=(Read-Pixel $bounds 710 15) -ne $MainNavigationActiveRgb -and (Read-Pixel $bounds 1853 294) -ne '255,255,255'
        } until ($modalChanged -or (Get-Date) -ge $deadline)
        if (!$modalChanged) { throw 'Product add click did not produce expected modal backdrop change' }
        Start-Sleep -Milliseconds 750
        $controls += [ordered]@{control='product-add';status='NATIVE_CONTROL_CAPTURED_NOT_REVIEWED';clientX=1853;clientY=307;capture=(Save-CurrentCapture 'default-1920x1080-product-add' 1920 1080)}
        $controls += [ordered]@{control='product-add';status='NATIVE_CONTROL_CAPTURED_NOT_REVIEWED';capture=(Save-Capture 'small-1440x900-product-add' 1440 900)}
        # Product editor and rates coordinates are from artifact 15435587631.
        # Use the reviewed small viewport for write validation; both sizes
        # already have registration dialog geometry evidence.
        $bounds=Get-ClientBounds
        if ($bounds.Width -ne 1440 -or $bounds.Height -ne 900 -or
            (Read-Pixel $bounds 710 15) -ne '18,31,40' -or
            (Read-Pixel $bounds 1000 180) -ne '24,24,24') {
            throw 'Reviewed product modal precondition mismatch'
        }
        Enter-ObservedField $bounds 1100 319 960 307 $ProductName
        Enter-ObservedField $bounds 1040 556 960 545 '1000'
        Enter-ObservedField $bounds 1040 600 960 589 '1500'
        Enter-ObservedField $bounds 1040 644 960 633 '2000'
        $controls += [ordered]@{control='product-filled';status='NATIVE_CONTROL_CAPTURED_NOT_REVIEWED';capture=(Save-CurrentCapture 'small-1440x900-product-filled' 1440 900)}
        if ((Read-Pixel $bounds 1296 756) -ne '255,255,255' -or
            (Read-Pixel $bounds 1260 768) -ne '255,255,255' -or
            (Read-Pixel $bounds 1330 768) -ne '255,255,255' -or
            (Read-Pixel $bounds 1296 780) -ne '255,255,255') {
            throw 'Reviewed product registration button precondition mismatch'
        }
        Invoke-GuardedClick $bounds 1296 768
        $deadline=(Get-Date).AddSeconds(15)
        do {
            Start-Sleep -Milliseconds 250
            $productClosed=(Read-Pixel $bounds 710 15) -eq $MainNavigationActiveRgb
        } until ($productClosed -or (Get-Date) -ge $deadline)
        if (!$productClosed) { throw 'Product registration did not close its editor' }
        Start-Sleep -Milliseconds 750
        $controls += [ordered]@{control='product-submit';status='NATIVE_CONTROL_CAPTURED_NOT_REVIEWED';clientX=1296;clientY=768;capture=(Save-CurrentCapture 'small-1440x900-product-submitted' 1440 900)}
        # Rust verifies the persisted unique product and all three prices
        # from the isolated DB after the EXE is closed; no test writes it.
        $null=Invoke-ObservedNavigation 'freight' 826 710 1440 900
        $bounds=Get-ClientBounds
        if ((Read-Pixel $bounds 620 120) -eq '16,16,16' -and (Read-Pixel $bounds 480 120) -eq '41,41,41') {
            Invoke-GuardedClick $bounds 620 132
            $deadline=(Get-Date).AddSeconds(10)
            do { Start-Sleep -Milliseconds 250 } until ((Read-Pixel $bounds 620 120) -eq '41,41,41' -or (Get-Date) -ge $deadline)
            Start-Sleep -Milliseconds 750
        }
        if ((Read-Pixel $bounds 620 120) -ne '41,41,41' -or
            (Read-Pixel $bounds 1356 294) -ne '255,255,255' -or
            (Read-Pixel $bounds 1304 307) -ne '255,255,255' -or
            (Read-Pixel $bounds 1408 307) -ne '255,255,255' -or
            (Read-Pixel $bounds 1356 320) -ne '255,255,255') { throw 'Reviewed freight add target precondition mismatch' }
        Invoke-GuardedClick $bounds 1356 307
        $deadline=(Get-Date).AddSeconds(10)
        do {
            Start-Sleep -Milliseconds 250
            $groupModal=(Read-Pixel $bounds 826 15) -ne $MainNavigationActiveRgb -and (Read-Pixel $bounds 1356 294) -ne '255,255,255'
        } until ($groupModal -or (Get-Date) -ge $deadline)
        if (!$groupModal) { throw 'Freight add click did not produce expected modal backdrop' }
        Start-Sleep -Milliseconds 750
        $controls += [ordered]@{control='freight-add';status='NATIVE_CONTROL_CAPTURED_NOT_REVIEWED';clientX=1356;clientY=307;capture=(Save-CurrentCapture 'small-1440x900-freight-add' 1440 900)}
        $controls += [ordered]@{control='freight-add';status='NATIVE_CONTROL_CAPTURED_NOT_REVIEWED';capture=(Save-Capture 'default-1920x1080-freight-add' 1920 1080)}
        # Artifact 15438053127: actual 1440x900 freight modal reviewed and PNG hash verified.
        # Return to the measured small viewport before any field input.
        $controls += [ordered]@{control='freight-add-return';status='NATIVE_CONTROL_CAPTURED_NOT_REVIEWED';capture=(Save-Capture 'small-1440x900-freight-add-return' 1440 900)}
        $bounds=Get-ClientBounds
        if ($bounds.Width -ne 1440 -or $bounds.Height -ne 900 -or
            (Read-Pixel $bounds 826 15) -ne '18,31,40' -or
            (Read-Pixel $bounds 1000 480) -ne '24,24,24' -or
            (Read-Pixel $bounds 800 520) -ne '255,255,255' -or
            (Read-Pixel $bounds 1120 581) -ne '27,27,27' -or
            (Read-Pixel $bounds 1120 609) -ne '27,27,27' -or
            (Read-Pixel $bounds 1065 595) -ne '27,27,27' -or
            (Read-Pixel $bounds 1175 595) -ne '27,27,27') {
            throw 'Reviewed freight name field or disabled submit precondition mismatch'
        }
        Enter-ObservedField $bounds 900 529 800 520 $GroupName
        $deadline=(Get-Date).AddSeconds(10)
        do {
            Start-Sleep -Milliseconds 250
            $groupEnabled=(Read-Pixel $bounds 1120 581) -eq '255,255,255' -and
                (Read-Pixel $bounds 1120 609) -eq '255,255,255' -and
                (Read-Pixel $bounds 1065 595) -eq '255,255,255' -and
                (Read-Pixel $bounds 1175 595) -eq '255,255,255'
        } until ($groupEnabled -or (Get-Date) -ge $deadline)
        if (!$groupEnabled) { throw 'Freight submit did not enable after name entry' }
        $controls += [ordered]@{control='freight-filled';status='NATIVE_CONTROL_CAPTURED_NOT_REVIEWED';capture=(Save-CurrentCapture 'small-1440x900-freight-filled' 1440 900)}
        Invoke-GuardedClick $bounds 1120 595
        $deadline=(Get-Date).AddSeconds(15)
        do {
            Start-Sleep -Milliseconds 250
            $groupClosed=(Read-Pixel $bounds 826 15) -eq $MainNavigationActiveRgb -and
                (Read-Pixel $bounds 620 120) -eq '41,41,41'
        } until ($groupClosed -or (Get-Date) -ge $deadline)
        if (!$groupClosed) { throw 'Freight registration did not close its editor' }
        Start-Sleep -Milliseconds 750
        $controls += [ordered]@{control='freight-submit';status='NATIVE_CONTROL_CAPTURED_NOT_REVIEWED';clientX=1120;clientY=595;capture=(Save-CurrentCapture 'small-1440x900-freight-submitted' 1440 900)}
        # Rust independently reads the group from the same isolated SQLite DB after the EXE closes.
    } catch {
        $blocked=[ordered]@{status='BLOCKED_CONTROL';reason=$_.Exception.Message}
        try {
            $bounds=Get-ClientBounds
            $blocked.capture=Save-CurrentCapture 'management-control-failure' $bounds.Width $bounds.Height
        } catch { $blocked.captureError=$_.Exception.Message }
        $controls += $blocked
    }
}
}
} finally {
    if ($changedDisplay) {
        $restore = [BandoEvidenceWin32]::ChangeDisplaySettingsEx($screen.DeviceName,[ref]$originalMode,[IntPtr]::Zero,0,[IntPtr]::Zero)
        $displayMode.restoreCode = $restore
        if ($restore -ne 0) { $displayMode.status = 'BLOCKED_RESTORE_FAILED' }
    }
}
$process.Refresh()
if ($process.HasExited) { throw 'Target exited during evidence capture' }
$exe = $process.Path
if ($Reopen) {
    $manifest=[ordered]@{status=$(if ($controls.Count -eq 2 -and $displayMode.status -ne 'BLOCKED_RESTORE_FAILED') {'REOPEN_ROWS_PAINTED_TEXT_REVIEW_PENDING'} else {'BLOCKED_CAPTURE'});sourceSha=$env:GITHUB_SHA;exeSha256=(Get-EvidenceSha256 $exe);processId=$AppProcessId;syntheticProductName=$ProductName;syntheticGroupName=$GroupName;displayMode=$displayMode;searches=$controls}
    $manifest | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath (Join-Path $OutputDirectory 'manifest.json') -Encoding utf8
    $manifest | ConvertTo-Json -Depth 8 | Write-Host
    if ($manifest.status -ne 'REOPEN_ROWS_PAINTED_TEXT_REVIEW_PENDING') { throw 'Reopen row evidence incomplete' }
    exit 0
}
$manifest = [ordered]@{
    status=$(if (@($records | Where-Object {$_.status -eq 'CAPTURED_NOT_REVIEWED'}).Count -eq 2 -and @($navigation | Where-Object {$_.status -eq 'NATIVE_NAV_CAPTURED_NOT_REVIEWED'}).Count -eq 4 -and @($navigation | Where-Object {$_.status -eq 'BLOCKED_NAVIGATION_OR_CAPTURE'}).Count -eq 0 -and @($controls | Where-Object {$_.status -eq 'NATIVE_CONTROL_CAPTURED_NOT_REVIEWED'}).Count -eq 11 -and @($controls | Where-Object {$_.status -eq 'BLOCKED_CONTROL'}).Count -eq 0 -and @($scrollEvidence | Where-Object {$_.status -eq 'RAIL_ENDPOINTS_CAPTURED_NOT_REVIEWED'}).Count -eq 2 -and $intakeScroll.status -eq 'NATIVE_SCROLL_CHANGED_FIXED_CHROME_NOT_VISUAL_PASS' -and $displayMode.status -ne 'BLOCKED_RESTORE_FAILED') {'CAPTURE_ONLY_NOT_VISUAL_PASS'} else {'BLOCKED_CAPTURE'}); sourceSha=$env:GITHUB_SHA;
    exeSha256=(Get-EvidenceSha256 $exe);
    processId=$AppProcessId; desktopWidth=$desktop.Width; desktopHeight=$desktop.Height;
    initialDesktopWidth=$initialDesktop.Width; initialDesktopHeight=$initialDesktop.Height; displayMode=$displayMode;
    capturedAt=[DateTimeOffset]::UtcNow.ToString('o'); captures=$records; navigation=$navigation; controls=$controls; scrollEvidence=$scrollEvidence; intakeScroll=$intakeScroll; syntheticProductName=$ProductName; syntheticGroupName=$GroupName;
    remaining=@('review actual control PNG pixels','restart evidence is in reopen/manifest.json; exact text requires review','seven visual criteria and DPI review')
}
$manifest | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath (Join-Path $OutputDirectory 'manifest.json') -Encoding utf8
$manifest | ConvertTo-Json -Depth 8 | Write-Host
if ($manifest.status -ne 'CAPTURE_ONLY_NOT_VISUAL_PASS') {
    throw 'Initial, navigation and observed management control captures are required; see evidence manifest'
}
