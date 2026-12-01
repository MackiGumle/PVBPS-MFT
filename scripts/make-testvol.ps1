#Requires -RunAsAdministrator
<#
.SYNOPSIS
  Creates a throw-away NTFS test volume (expandable VHDX) and fills it with a random file tree.
  Swarm runs with --write should target only this volume while developing.

.EXAMPLE
  .\scripts\make-testvol.ps1                 # T:, 4 GiB max, ~3000 files
  .\scripts\drop-testvol.ps1                 # detach and delete it again
#>
param(
    [string]$Path = (Join-Path $PSScriptRoot '..\testvol\testvol.vhdx'),
    [int]$SizeMB = 4096,
    [char]$Letter = 'T',
    [int]$DirCount = 300,
    [int]$FileCount = 3000,
    [int]$BudgetMB = 2500,     # total size of generated files; keep well under SizeMB
    [int]$Seed = 42
)
$ErrorActionPreference = 'Stop'
$Path = [IO.Path]::GetFullPath($Path)

# Safety: never touch an existing drive letter or an existing image.
if (Test-Path "${Letter}:\") { throw "Drive ${Letter}: already exists; pick another -Letter." }
if (Test-Path $Path) { throw "$Path already exists; run drop-testvol.ps1 first." }
New-Item -ItemType Directory -Force (Split-Path $Path) | Out-Null

$dp = Join-Path $env:TEMP "make-testvol-$PID.txt"
@"
create vdisk file="$Path" maximum=$SizeMB type=expandable
select vdisk file="$Path"
attach vdisk
create partition primary
format fs=ntfs quick label=SWARMTEST
assign letter=$Letter
"@ | Set-Content -Encoding ascii $dp
diskpart /s $dp | Write-Host
Remove-Item $dp
if (-not (Test-Path "${Letter}:\")) { throw "Volume ${Letter}: did not appear." }

# ---- random tree --------------------------------------------------------------------------
$rng = [Random]::new($Seed)
$root = "${Letter}:\data"
$dirs = [Collections.Generic.List[string]]::new()
$dirs.Add($root); New-Item -ItemType Directory $root | Out-Null
$words = 'alpha','beta','gamma','delta','photos','docs','src','build','cache','music','video','backup','logs','tmp','projects','old','new','archive'
for ($i = 0; $i -lt $DirCount; $i++) {
    $parent = $dirs[$rng.Next($dirs.Count)]
    $d = Join-Path $parent ("{0}_{1}" -f $words[$rng.Next($words.Count)], $i)
    New-Item -ItemType Directory $d | Out-Null
    $dirs.Add($d)
}

$exts = '.txt','.jpg','.bin','.dat','.log','.mp4','.zip','.rs','.pdf'
$total = 0L
for ($i = 0; $i -lt $FileCount; $i++) {
    $f = Join-Path $dirs[$rng.Next($dirs.Count)] ("file_{0}{1}" -f $i, $exts[$rng.Next($exts.Count)])
    $r = $rng.NextDouble()
    if ($r -lt 0.60)     { $size = $rng.Next(0, 700) }                    # tiny: resident in the MFT
    elseif ($r -lt 0.93) { $size = $rng.Next(1KB, 1MB) }
    elseif ($r -lt 0.995){ $size = $rng.Next(1MB, 32MB) }
    else                 { $size = [long]$rng.Next(100, 400) * 1MB }        # a handful of giants
    if ($total + $size -gt [long]$BudgetMB * 1MB) { $size = $rng.Next(0, 700) } # stay within budget
    if ($size -le 1MB) {
        $bytes = [byte[]]::new($size); $rng.NextBytes($bytes)
        [IO.File]::WriteAllBytes($f, $bytes)
    } else {
        fsutil file createnew $f $size | Out-Null                          # zero-filled, cheap in a VHDX
    }
    $total += $size
}

# Edge cases the ADS writer must survive.
$ro = Join-Path $root 'readonly.txt'; Set-Content $ro 'read only'; Set-ItemProperty $ro IsReadOnly $true
$hid = Join-Path $root 'hidden.txt'; Set-Content $hid 'hidden'; (Get-Item $hid).Attributes = 'Hidden'
$deep = $root; 1..12 | ForEach-Object { $deep = Join-Path $deep ('very_long_directory_name_number_{0:00}_padding_padding' -f $_) }
New-Item -ItemType Directory "\\?\$deep" | Out-Null
[IO.File]::WriteAllText("\\?\$deep\deep_file.txt", 'beyond MAX_PATH')

"Created ${Letter}: from $Path : $($dirs.Count) dirs, $FileCount files, {0:N1} MiB" -f ($total / 1MB)
