# Installs Northbook for the current user: the program, an entry in Settings > Apps and a Start menu shortcut.
# No administrator rights, nothing starts with Windows.
$ErrorActionPreference = 'Stop'
$from = Join-Path $PSScriptRoot 'target\release\northbook.exe'
$to = Join-Path $env:LOCALAPPDATA 'Programs\Northbook'
if (-not (Test-Path $from)) { throw "Build it first: cargo build --release" }
$exe = Join-Path $to 'northbook.exe'
New-Item -ItemType Directory -Force $to | Out-Null
# A window that is open keeps running from its old file, moved aside until a later install can delete it.
Get-ChildItem $to -Filter 'northbook.old*.exe' | Remove-Item -Force -ErrorAction SilentlyContinue
$open = Get-Process northbook -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe }
if ($open -and (Test-Path $exe)) { Move-Item $exe (Join-Path $to "northbook.old$(Get-Date -Format yyyyMMddHHmmss).exe") }
Copy-Item $from $exe -Force
Copy-Item (Join-Path $PSScriptRoot 'uninstall.ps1') $to -Force

# The entry that can take it off again comes before anything that may fail.
$key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Northbook'
New-Item -Path $key -Force | Out-Null
$remove = "powershell.exe -NoProfile -ExecutionPolicy Bypass -File `"$to\uninstall.ps1`""
@{ DisplayName = 'Northbook'; DisplayVersion = '1.1.0'; Publisher = 'Northbook'; DisplayIcon = $exe; InstallLocation = $to; UninstallString = "$remove -Wait"; QuietUninstallString = $remove }.GetEnumerator() |
    ForEach-Object { New-ItemProperty -Path $key -Name $_.Key -Value $_.Value -Force | Out-Null }
New-ItemProperty -Path $key -Name EstimatedSize -Value ([int]((Get-Item $exe).Length / 1KB)) -PropertyType DWord -Force | Out-Null
New-ItemProperty -Path $key -Name NoModify -Value 1 -PropertyType DWord -Force | Out-Null
New-ItemProperty -Path $key -Name NoRepair -Value 1 -PropertyType DWord -Force | Out-Null

# Each day's returns, if you have made them from your own prices. The Ideas page needs them to recalculate.
$returns = Join-Path $PSScriptRoot '..\data\returns.bin'
$kept = Join-Path $env:LOCALAPPDATA 'Northbook'
if (Test-Path $returns) {
    try { New-Item -ItemType Directory -Force $kept | Out-Null; Copy-Item $returns $kept -Force }
    catch { Write-Output "The daily returns could not be copied, so the Ideas page keeps those it has: $($_.Exception.Message)" }
}
try {
    $link = (New-Object -ComObject WScript.Shell).CreateShortcut((Join-Path ([Environment]::GetFolderPath('Programs')) 'Northbook.lnk'))
    $link.TargetPath = $exe
    $link.WorkingDirectory = $to
    $link.Description = 'Quant research desk'
    $link.Save()
}
catch { Write-Output "There is no Start menu shortcut, because Windows did not allow it: $($_.Exception.Message)" }
Write-Output "Installed $exe"
if ($open) { Write-Output 'The Northbook window that is open is still the old version. Close it and open Northbook again.' }
