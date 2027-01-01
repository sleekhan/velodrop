<# Removes the VeloDrop Explorer context-menu verb registered by install-explorer-menu.ps1. #>
$ErrorActionPreference = "Stop"

foreach ($root in @(
    "HKCU:\Software\Classes\*\shell\VeloDrop",
    "HKCU:\Software\Classes\Directory\shell\VeloDrop"
)) {
    if (Test-Path $root) {
        Remove-Item -Path $root -Recurse -Force
        Write-Host "removed: $root"
    }
}

Write-Host "탐색기 메뉴에서 VeloDrop 항목을 제거했습니다."
