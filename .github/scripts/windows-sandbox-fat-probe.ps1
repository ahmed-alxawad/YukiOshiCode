# Shows whether a low integrity process can write to FAT and exFAT volumes.
$ErrorActionPreference = 'Stop'

$work = Join-Path $env:RUNNER_TEMP 'fat'
New-Item -ItemType Directory -Force $work | Out-Null
$low = Join-Path $work 'lowcmd.exe'
Copy-Item "$env:SystemRoot\System32\cmd.exe" $low
icacls $low /setintegritylevel low | Out-Null

function Test-Write($folder) {
  Set-Content "$folder\existing" 'old'
  & $low /c "echo x> $folder\new & del /q $folder\existing & whoami /groups | findstr Mandatory"
  "${folder}: created=$(Test-Path "$folder\new") deleted=$(-not (Test-Path "$folder\existing"))"
}

Test-Write $work
foreach ($drive in @{ fs = 'fat32'; letter = 'X' }, @{ fs = 'exfat'; letter = 'Y' }) {
  $disk = Join-Path $work "$($drive.fs).vhd"
  @(
    "create vdisk file=$disk maximum=128 type=expandable"
    "select vdisk file=$disk"
    'attach vdisk'
    'create partition primary'
    "format fs=$($drive.fs) quick"
    "assign letter=$($drive.letter)"
  ) | Set-Content "$work\diskpart.txt"
  diskpart /s "$work\diskpart.txt" | Out-Null
  Test-Write "$($drive.letter):"
}
