# Installs and removes the Classroom installer beside stand-ins for the ordinary
# Blocker, and fails if either step harms them. For a throwaway Windows machine
# such as a CI runner: it writes to the user's registry and app folders.
#
#   scripts/test-classroom-installer.ps1 <Digital-Habits-Classroom_…-setup.exe>
param([Parameter(Mandatory = $true)][string]$Installer)
$ErrorActionPreference = 'Stop'
if (-not $env:CI) { throw 'Only for CI: this changes the current user''s setup.' }

function Assert([bool]$ok, [string]$what) {
    if (-not $ok) { throw "FAILED: $what" }
    Write-Host "ok: $what"
}
function Wait-Until([scriptblock]$test) {
    for ($i = 0; $i -lt 40; $i++) {
        if (& $test) { return $true }
        Start-Sleep -Milliseconds 500
    }
    return $false
}
# Not `Start-Process -Wait`: that also waits for what the program starts, and
# Classroom, started by its installer, is meant to keep running.
function Invoke-Quietly([string]$program) {
    $process = Start-Process $program -ArgumentList '/S' -PassThru
    if (-not $process.WaitForExit(120000)) { throw "FAILED: $program is still running after two minutes" }
}
function Get-RunValue([string]$name) {
    (Get-ItemProperty $run -ErrorAction SilentlyContinue).$name
}

$run = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$hosts = 'HKCU:\Software\Google\Chrome\NativeMessagingHosts'
$app = Join-Path $env:LOCALAPPDATA 'Digital Habits Classroom'
$exe = Join-Path $app 'Digital Habits Classroom.exe'

# Stand-ins for an ordinary Blocker from the Store: its running program, its
# browser link, the copy browsers start, and its login item.
$blockerDir = Join-Path $env:LOCALAPPDATA 'Digital Habits Blocker\native-host'
New-Item -ItemType Directory -Force $blockerDir | Out-Null
$blockerExe = Join-Path $blockerDir 'redd-block.exe'
Copy-Item "$env:SystemRoot\System32\PING.EXE" $blockerExe
$blocker = Start-Process $blockerExe -ArgumentList '-n', '600', '127.0.0.1' -WindowStyle Hidden -PassThru
New-Item -Force "$hosts\com.ulriklyngs.mindshield" -Value 'blocker.json' | Out-Null
New-ItemProperty -Force $run -Name 'Digital Habits Blocker' -Value 'blocker' | Out-Null

function Assert-BlockerUntouched([string]$when) {
    Assert (-not $blocker.HasExited) "Blocker still runs $when"
    Assert (Test-Path $blockerExe) "Blocker's copy for browsers is there $when"
    Assert ((Get-Item "$hosts\com.ulriklyngs.mindshield").GetValue('') -eq 'blocker.json') "Blocker's browser link is kept $when"
    Assert ((Get-RunValue 'Digital Habits Blocker') -eq 'blocker') "Blocker's login item is kept $when"
}

try {
    Invoke-Quietly $Installer
    Assert (Test-Path $exe) 'Classroom is installed'
    Assert (Test-Path (Join-Path $app 'classroom-blocked\blocked.html')) 'its block page is installed'
    Assert (Wait-Until { Get-Process 'Digital Habits Classroom' -ErrorAction SilentlyContinue }) 'Classroom starts by itself'
    Start-Sleep -Seconds 5
    Assert ([bool](Get-Process 'Digital Habits Classroom' -ErrorAction SilentlyContinue)) 'and keeps running'
    Assert-BlockerUntouched 'after installing Classroom'

    # As a class with hidden parts leaves them.
    New-Item -Force "$hosts\org.digitalhabits.classroom" -Value 'classroom.json' | Out-Null
    New-ItemProperty -Force $run -Name 'Digital Habits Classroom' -Value 'classroom' | Out-Null

    Invoke-Quietly (Join-Path $app 'uninstall.exe')
    # The uninstaller continues from a copy of itself, so wait for the result.
    Assert (Wait-Until { -not (Test-Path $exe) }) 'Classroom is removed'
    Assert (-not (Get-Process 'Digital Habits Classroom' -ErrorAction SilentlyContinue)) 'and has stopped'
    Assert (-not (Test-Path "$hosts\org.digitalhabits.classroom")) 'its browser link is removed'
    Assert ($null -eq (Get-RunValue 'Digital Habits Classroom')) 'its login item is removed'
    Assert-BlockerUntouched 'after removing Classroom'
}
finally {
    Stop-Process -Id $blocker.Id -Force -ErrorAction SilentlyContinue
}
