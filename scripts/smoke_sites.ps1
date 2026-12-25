param(
    [string]$ExePath = "E:\oxibrowser\target\release\oxibrowser.exe",
    [string]$OutDir = "",
    [string[]]$Sites = @(
        "https://tr.wikipedia.org/wiki/Rust_(programlama_dili)",
        "https://1.1.1.1/help",
        "https://www.google.com/",
        "https://www.youtube.com/watch?v=jNQXAC9IVRw",
        "https://github.com/"
    )
)

$ErrorActionPreference = "Stop"
if ([string]::IsNullOrWhiteSpace($OutDir)) {
    $OutDir = Join-Path $env:TEMP ("oxibrowser-smoke-sites-" + [System.Diagnostics.Process]::GetCurrentProcess().Id)
}
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

Add-Type -AssemblyName System.Drawing
Add-Type @"
using System;
using System.Runtime.InteropServices;
using System.Text;

public class WSmoke {
    public delegate bool EWP(IntPtr h, IntPtr l);
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
    [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
    [StructLayout(LayoutKind.Sequential)] public struct INPUT { public uint type; public InputUnion u; }
    [StructLayout(LayoutKind.Explicit)]
    public struct InputUnion {
        [FieldOffset(0)] public MOUSEINPUT mi;
        [FieldOffset(0)] public KEYBDINPUT ki;
    }
    [StructLayout(LayoutKind.Sequential)] public struct MOUSEINPUT { public int dx, dy; public uint mouseData, dwFlags, time; public UIntPtr dwExtraInfo; }
    [StructLayout(LayoutKind.Sequential)] public struct KEYBDINPUT { public ushort wVk, wScan; public uint dwFlags, time; public UIntPtr dwExtraInfo; }

    [DllImport("user32.dll")] public static extern uint SendInput(uint nInputs, INPUT[] pInputs, int cbSize);
    [DllImport("user32.dll")] public static extern bool EnumWindows(EWP f, IntPtr l);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint p);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr h, ref POINT p);
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int X, int Y);
    [DllImport("user32.dll")] public static extern void mouse_event(uint f, int dx, int dy, int d, UIntPtr e);
    [DllImport("user32.dll")] public static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
    [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();

    public static IntPtr Find(uint tp) {
        IntPtr b = IntPtr.Zero; long ba = 0;
        EnumWindows((h,l) => {
            uint p; GetWindowThreadProcessId(h, out p);
            if (p == tp && IsWindowVisible(h)) {
                RECT r;
                if (GetWindowRect(h, out r)) {
                    long a = (long)(r.Right - r.Left) * (r.Bottom - r.Top);
                    if (a > 40000 && a > ba) { ba = a; b = h; }
                }
            }
            return true;
        }, IntPtr.Zero);
        return b;
    }
    public static string Title(IntPtr h) {
        var s = new StringBuilder(512);
        GetWindowText(h, s, s.Capacity);
        return s.ToString();
    }
    public static void PressVk(ushort vk) {
        INPUT d = new INPUT(); d.type = 1; d.u.ki.wVk = vk;
        INPUT u = new INPUT(); u.type = 1; u.u.ki.wVk = vk; u.u.ki.dwFlags = 2;
        SendInput(1, new INPUT[] { d }, Marshal.SizeOf(typeof(INPUT)));
        System.Threading.Thread.Sleep(25);
        SendInput(1, new INPUT[] { u }, Marshal.SizeOf(typeof(INPUT)));
        System.Threading.Thread.Sleep(40);
    }
    public static void TypeUnicode(string text) {
        foreach (char ch in text) {
            INPUT d = new INPUT(); d.type = 1; d.u.ki.wScan = (ushort)ch; d.u.ki.dwFlags = 4;
            INPUT u = new INPUT(); u.type = 1; u.u.ki.wScan = (ushort)ch; u.u.ki.dwFlags = 6;
            SendInput(1, new INPUT[] { d }, Marshal.SizeOf(typeof(INPUT)));
            System.Threading.Thread.Sleep(14);
            SendInput(1, new INPUT[] { u }, Marshal.SizeOf(typeof(INPUT)));
            System.Threading.Thread.Sleep(16);
        }
    }
}
"@
[WSmoke]::SetProcessDPIAware() | Out-Null

$profile = Join-Path $OutDir "profile"
New-Item -ItemType Directory -Force -Path $profile | Out-Null
$env:OXIBROWSER_PROFILE_DIR = $profile
$results = @()
$proc = $null

try {
    $proc = Start-Process -FilePath $ExePath -PassThru
    $h = [IntPtr]::Zero
    for ($i = 0; $i -lt 60; $i++) {
        Start-Sleep -Milliseconds 250
        if ($proc.HasExited) { throw "Exited early: $($proc.ExitCode)" }
        $h = [WSmoke]::Find([uint32]$proc.Id)
        if ($h -ne [IntPtr]::Zero) { break }
    }
    if ($h -eq [IntPtr]::Zero) { throw "Main window not found" }
    [WSmoke]::ShowWindow($h, 9) | Out-Null
    [WSmoke]::SetForegroundWindow($h) | Out-Null
    Start-Sleep -Milliseconds 3500

    $cr = New-Object WSmoke+RECT
    [WSmoke]::GetClientRect($h, [ref]$cr) | Out-Null
    $scale = ($cr.Right - $cr.Left) / 1200.0

    for ($idx = 0; $idx -lt $Sites.Count; $idx++) {
        $site = $Sites[$idx]
        $pt = New-Object WSmoke+POINT; $pt.X = 0; $pt.Y = 0
        [WSmoke]::ClientToScreen($h, [ref]$pt) | Out-Null
        [WSmoke]::SetCursorPos($pt.X + [int][Math]::Round(480 * $scale), $pt.Y + [int][Math]::Round(63 * $scale)) | Out-Null
        Start-Sleep -Milliseconds 100
        [WSmoke]::mouse_event(0x0002, 0, 0, 0, [UIntPtr]::Zero)
        Start-Sleep -Milliseconds 60
        [WSmoke]::mouse_event(0x0004, 0, 0, 0, [UIntPtr]::Zero)
        Start-Sleep -Milliseconds 200
        [WSmoke]::TypeUnicode($site)
        [WSmoke]::PressVk([uint16]0x0D)
        Start-Sleep -Milliseconds 5000

        $r = New-Object WSmoke+RECT; [WSmoke]::GetWindowRect($h, [ref]$r) | Out-Null
        $w = $r.Right - $r.Left; $ht = $r.Bottom - $r.Top
        $shot = Join-Path $OutDir ("site_{0}.png" -f ($idx + 1))
        $bmp = New-Object System.Drawing.Bitmap($w, $ht)
        $g = [System.Drawing.Graphics]::FromImage($bmp)
        $g.CopyFromScreen($r.Left, $r.Top, 0, 0, (New-Object System.Drawing.Size($w, $ht)))
        $g.Dispose()
        $bmp.Save($shot, [System.Drawing.Imaging.ImageFormat]::Png)
        $bmp.Dispose()

        $title = [WSmoke]::Title($h)
        $results += [pscustomobject]@{ url = $site; title = $title; screenshot = $shot; ok = (-not [string]::IsNullOrWhiteSpace($title) -and $title -notmatch 'Yeni Sekme') }
    }

    $report = Join-Path $OutDir "smoke_report.json"
    $results | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath $report -Encoding UTF8
    Write-Output ($results | ConvertTo-Json -Compress)
} finally {
    if ($proc -and -not $proc.HasExited) {
        Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue
    }
}
