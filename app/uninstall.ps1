# Removes what install.ps1 added and the app's saved settings. The record of your orders and the baskets you saved stay.
# -Wait keeps the window open until you have read what happened. Windows starts it that way from Settings > Apps.
param([switch]$Wait)
$to = Join-Path $env:LOCALAPPDATA 'Programs\Northbook'
$data = Join-Path $env:LOCALAPPDATA 'Northbook'
$exe = Join-Path $to 'northbook.exe'

function Close-With([string[]]$say, [int]$code) {
    $say | ForEach-Object { Write-Output $_ }
    if ($Wait) { try { Read-Host 'Press Enter to close this window' | Out-Null } catch { Start-Sleep 8 } }
    exit $code
}
function Remove-These([string[]]$files) {
    foreach ($f in $files) { if (Test-Path -LiteralPath $f) { Remove-Item -LiteralPath $f -Force -ErrorAction SilentlyContinue } }
}

if (Get-Process northbook -ErrorAction SilentlyContinue | Where-Object { $_.Path -like "$to\northbook*.exe" }) {
    Close-With 'Northbook is open. Close it first, then uninstall it again. Nothing was changed.' 1
}
# The program first. If it can't be removed, the rest stays, so that this can be tried again.
Remove-These (@($exe) + @(Get-ChildItem $to -Filter 'northbook.old*.exe' -ErrorAction SilentlyContinue | ForEach-Object { $_.FullName }))
if (Test-Path -LiteralPath $exe) {
    Close-With "Northbook could not be removed, because Windows holds on to $exe. Restart the computer and try again. Nothing else was changed." 1
}
Remove-These (@((Join-Path ([Environment]::GetFolderPath('Programs')) 'Northbook.lnk'), "$to\uninstall.ps1") +
    @('settings.json', 'settings.new', 'settings.old.json', 'returns.bin', 'crash.txt', 'crash.old.txt' | ForEach-Object { Join-Path $data $_ }))
foreach ($d in $to, $data) { if ((Test-Path -LiteralPath $d) -and -not (Get-ChildItem -LiteralPath $d -Force)) { Remove-Item -LiteralPath $d } }
Remove-Item 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Northbook' -ErrorAction SilentlyContinue
$kept = @()
if (Test-Path "$data\orders*.jsonl") { $kept += 'the record of your orders' }
if (Test-Path -LiteralPath "$data\baskets") { $kept += 'the baskets you saved for TWS' }
$say = @('Northbook is uninstalled.')
if ($kept) { $say += "Still in ${data}: $($kept -join ' and ')." }
Close-With $say 0
