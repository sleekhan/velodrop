<#
.SYNOPSIS
  Registers the VeloDrop verb in the Windows Explorer right-click menu
  (HKCU, no administrator rights needed).

  Right-clicking a file/folder > "VeloDrop으로 전송" opens the VeloDrop GUI
  with that item pre-staged. On Windows 11 the classic verb lives under
  "Show more options" (더 많은 옵션 표시).

.PARAMETER VelodropExe
  Path to velodrop.exe (the CLI; it opens velodrop-gui.exe next to it with the clicked files). Defaults to velodrop.exe next to this script, then PATH.
#>
param(
    [string]$VelodropExe = ""
)

$ErrorActionPreference = "Stop"

if (-not $VelodropExe) {
    $candidate = Join-Path $PSScriptRoot "velodrop.exe"
    if (Test-Path $candidate) {
        $VelodropExe = $candidate
    } elseif (Get-Command velodrop.exe -ErrorAction SilentlyContinue) {
        $VelodropExe = (Get-Command velodrop.exe).Source
    } else {
        throw "velodrop.exe를 찾을 수 없습니다. -VelodropExe <경로> 로 지정하세요. (scripts/build-windows.sh 후 dist\windows-x64\velodrop.exe)"
    }
}

$VelodropExe = (Resolve-Path $VelodropExe).Path
$command = '"{0}" open-send "%1"' -f $VelodropExe

foreach ($root in @(
    "HKCU:\Software\Classes\*\shell\VeloDrop",
    "HKCU:\Software\Classes\Directory\shell\VeloDrop"
)) {
    New-Item -Path $root -Force | Out-Null
    Set-ItemProperty -Path $root -Name "(Default)" -Value "VeloDrop으로 전송"
    Set-ItemProperty -Path $root -Name "Icon" -Value $VelodropExe
    $cmdKey = Join-Path $root "command"
    New-Item -Path $cmdKey -Force | Out-Null
    Set-ItemProperty -Path $cmdKey -Name "(Default)" -Value $command
    Write-Host "registered: $root"
}

Write-Host ""
Write-Host "완료. 탐색기에서 파일/폴더를 우클릭하면 'VeloDrop으로 전송'이 나타납니다."
Write-Host "(Windows 11에서는 '더 많은 옵션 표시' 안에 있습니다.)"
