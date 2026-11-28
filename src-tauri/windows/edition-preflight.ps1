param([Parameter(Mandatory)][ValidateSet('regular', 'classroom')][string]$Edition)
$ErrorActionPreference = 'Stop'

# Exit 2 for a known opposite installation and 1 if the check cannot run.
try {
    $regular = 'Digital Habits Blocker', 'Digital Habits: Blocker', 'ReDD Blocker', 'ReDD Block', 'Fristed'
    $opposite = if ($Edition -eq 'classroom') { $regular } else { 'Blocker Classroom' }
    $uninstallKeys = @(
        'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall',
        'HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall',
        'HKLM:\Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall'
    )
    foreach ($path in $uninstallKeys) {
        if (Test-Path -LiteralPath $path) {
            foreach ($entry in Get-ChildItem -LiteralPath $path) {
                if ($entry.PSChildName -in $opposite -or $entry.GetValue('DisplayName') -in $opposite) {
                    exit 2
                }
            }
        }
    }

    $installRoots = $env:LOCALAPPDATA, $env:ProgramFiles, ${env:ProgramFiles(x86)}, $env:ProgramW6432
    foreach ($root in $installRoots | Where-Object { $_ }) {
        foreach ($name in $opposite) {
            $directory = Join-Path $root $name
            foreach ($file in 'redd-block.exe', 'ReDD Blocker.exe', 'ReDD Block.exe', 'Fristed.exe') {
                if (Test-Path -LiteralPath (Join-Path $directory $file) -PathType Leaf) { exit 2 }
            }
        }
    }

    if ($Edition -eq 'classroom') {
        # A Store identity is configured by the publisher. Detect the known
        # executable in installed package manifests without guessing its PFN.
        $env:PSModulePath = (Join-Path $PSHOME 'Modules') + ';' + $env:PSModulePath
        foreach ($package in Get-AppxPackage -PackageTypeFilter Main) {
            if ($package.Name -match 'ReDDBlock|DigitalHabits\.Blocker') { exit 2 }
            $manifest = Get-AppxPackageManifest -Package $package
            foreach ($app in $manifest.Package.Applications.Application) {
                if ([IO.Path]::GetFileName($app.Executable) -eq 'redd-block.exe') { exit 2 }
            }
        }
    }
} catch {
    Write-Error $_ -ErrorAction Continue
    exit 1
}
exit 0
