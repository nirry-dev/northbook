# Removes what install.ps1 added and the app's saved settings. Order records are kept.
$to = Join-Path $env:LOCALAPPDATA 'Programs\Northbook'
$data = Join-Path $env:LOCALAPPDATA 'Northbook'
if (Get-Process northbook -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq (Join-Path $to 'northbook.exe') }) {
    Write-Output 'Close Northbook first, then uninstall it again.'
    Start-Sleep 4
    exit 1
}
$files = @((Join-Path ([Environment]::GetFolderPath('Programs')) 'Northbook.lnk'), "$to\northbook.exe", "$to\uninstall.ps1", "$data\settings.json", "$data\returns.bin", "$data\crash.txt")
$files += Get-ChildItem $to -Filter 'northbook.old*.exe' -ErrorAction SilentlyContinue | ForEach-Object { $_.FullName }
foreach ($f in $files) { if (Test-Path -LiteralPath $f) { Remove-Item -LiteralPath $f } }
foreach ($d in $to, $data) { if ((Test-Path -LiteralPath $d) -and -not (Get-ChildItem -LiteralPath $d -Force)) { Remove-Item -LiteralPath $d } }
Remove-Item 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Northbook' -ErrorAction SilentlyContinue
Write-Output 'Northbook is uninstalled.'
if (Test-Path -LiteralPath "$data\orders.jsonl") { Write-Output "The record of your orders is still in $data" }
