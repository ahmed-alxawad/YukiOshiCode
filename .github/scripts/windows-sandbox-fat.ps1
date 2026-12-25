# Creates a FAT32 and an exFAT volume and runs the tests that attack them.
# Run from crates/windows-sandbox.
$ErrorActionPreference = 'Stop'

$work = Join-Path $env:RUNNER_TEMP 'fat'
New-Item -ItemType Directory -Force $work | Out-Null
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
  diskpart /s "$work\diskpart.txt"
}
$env:YUKIOSHI_TEST_FAT = 'X:\,Y:\'
# The whole suite: an attached volume of this kind must not stop any command.
cargo test --locked --no-fail-fast -- --test-threads=1
exit $LASTEXITCODE
