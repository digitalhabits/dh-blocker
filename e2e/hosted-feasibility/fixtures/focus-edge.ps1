param([Parameter(Mandatory=$true)][int]$BrowserPid)
$ErrorActionPreference = 'Stop'
if ($env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or $env:GITHUB_ACTIONS -ne 'true') {
    throw 'Only run this on a GitHub-hosted desktop'
}
Add-Type -AssemblyName System.Drawing
Add-Type -ReferencedAssemblies System.Drawing @'
using System;
using System.Drawing;
using System.Runtime.InteropServices;
public static class EdgeFocus {
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr hwnd, IntPtr after, int x, int y, int width, int height, uint flags);
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr hwnd, int show);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hwnd, out Rectangle rect);
    [DllImport("user32.dll")] public static extern IntPtr WindowFromPoint(Point point);
    [DllImport("user32.dll")] public static extern IntPtr GetAncestor(IntPtr hwnd, uint flags);
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern void mouse_event(uint flags, uint x, uint y, uint data, UIntPtr extra);
}
'@
$edge = Get-Process -Id $BrowserPid
$window = $edge.MainWindowHandle
if ($edge.ProcessName -ne 'msedge' -or !$window -or $edge.MainWindowTitle -notlike '*DH-Edge-Fixture*') {
    throw "Expected the disposable Edge fixture window for PID $BrowserPid, got $window ($($edge.MainWindowTitle))"
}
# CDP brings a tab to the front inside Edge. The watcher needs the OS foreground.
[void][EdgeFocus]::ShowWindow($window, 3)
# The Blocker window may still cover Edge after warning acknowledgement.
# Raise only our disposable browser without moving or resizing it.
if (![EdgeFocus]::SetWindowPos($window, [IntPtr](-1), 0, 0, 0, 0, 3)) {
    throw 'Could not raise the fixture window'
}
[void][EdgeFocus]::SetForegroundWindow($window)
Start-Sleep -Milliseconds 400
# An inactive window may be denied foreground activation. Only click if the
# point is on the owned browser window, never on a dialog or another app.
$rect = New-Object System.Drawing.Rectangle
if (![EdgeFocus]::GetWindowRect($window, [ref]$rect)) { throw 'No Edge bounds' }
# GetWindowRect returns left, top, right, bottom in the four integer fields.
$x = [int](($rect.X + $rect.Width) / 2)
$y = [int](($rect.Y + $rect.Height) / 2)
[void][EdgeFocus]::SetCursorPos($x, $y)
$point = New-Object System.Drawing.Point($x, $y)
$hit = [EdgeFocus]::GetAncestor([EdgeFocus]::WindowFromPoint($point), 2)
if ($hit -ne $window) { throw "Edge is covered by another window: expected $window, got $hit" }
[EdgeFocus]::mouse_event(2, 0, 0, 0, [UIntPtr]::Zero)
[EdgeFocus]::mouse_event(4, 0, 0, 0, [UIntPtr]::Zero)
Start-Sleep -Milliseconds 300
$front = [EdgeFocus]::GetForegroundWindow()
if ($front -ne $window) { throw "Edge did not take foreground: expected $window, got $front" }
Write-Output "Confirmed Edge PID $BrowserPid, HWND $front"
