#Requires -RunAsAdministrator
<#
.SYNOPSIS
  Detaches and deletes the test VHDX created by make-testvol.ps1.
#>
param([string]$Path = (Join-Path $PSScriptRoot '..\testvol\testvol.vhdx'))
$ErrorActionPreference = 'Stop'
$Path = [IO.Path]::GetFullPath($Path)
if (-not (Test-Path $Path)) { throw "$Path does not exist." }

$dp = Join-Path $env:TEMP "drop-testvol-$PID.txt"
@"
select vdisk file="$Path"
detach vdisk
"@ | Set-Content -Encoding ascii $dp
diskpart /s $dp | Write-Host
Remove-Item $dp
Remove-Item $Path
"Removed $Path"
