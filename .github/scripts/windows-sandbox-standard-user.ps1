# Runs the sandbox tests again as a new local account that is not an administrator.
# Run from crates/windows-sandbox after the tests were built.
$ErrorActionPreference = 'Stop'

$tests = cargo test --locked --no-run --message-format=json |
  ConvertFrom-Json |
  Where-Object { $_.reason -eq 'compiler-artifact' -and $_.profile.test -and $_.executable } |
  ForEach-Object { $_.executable }
if (-not $tests) { throw 'found no test programs' }

$name = 'yksandbox'
$password = 'Yk1!' + [guid]::NewGuid().ToString('N')
$secure = ConvertTo-SecureString $password -AsPlainText -Force
New-LocalUser -Name $name -Password $secure | Out-Null
Add-LocalGroupMember -Group Users -Member $name
$credential = [pscredential]::new("$env:COMPUTERNAME\$name", $secure)

$work = Join-Path $env:PUBLIC 'sandbox-tests'
New-Item -ItemType Directory -Force $work | Out-Null

# Starting one process creates the profile, which the share below needs.
Start-Process cmd.exe -ArgumentList '/c', 'exit' -Credential $credential -LoadUserProfile `
  -WorkingDirectory $work -Wait
$profileFolder = "C:\Users\$name"
New-SmbShare -Name $name -Path $profileFolder -FullAccess "$env:COMPUTERNAME\$name" | Out-Null

$script = Join-Path $work 'run.ps1'
@'
# The inherited USERNAME is still the caller's.
$env:USERNAME = $name = [Environment]::UserName
$env:USERPROFILE = "C:\Users\$name"
$env:HOMEDRIVE = 'C:'
$env:HOMEPATH = "\Users\$name"
$env:APPDATA = "$env:USERPROFILE\AppData\Roaming"
$env:LOCALAPPDATA = "$env:USERPROFILE\AppData\Local"
$env:TEMP = $env:TMP = "$env:LOCALAPPDATA\Temp"
$env:Path = [Environment]::GetEnvironmentVariable('Path', 'Machine')
$env:YUKIOSHI_TEST_SHARE = $name
if ((whoami /groups) -match 'S-1-5-32-544') { Write-Output 'is an administrator'; exit 1 }
whoami
$failed = 0
foreach ($test in $args) {
  & $test --test-threads=1
  if ($LASTEXITCODE -ne 0) { $failed = 1 }
}
exit $failed
'@ | Set-Content $script

$log = Join-Path $work 'out.log'
$errors = Join-Path $work 'err.log'
$arguments = @('-NoProfile', '-File', $script) + $tests
$run = Start-Process (Get-Command pwsh).Source -ArgumentList $arguments -Credential $credential `
  -LoadUserProfile -WorkingDirectory $work -RedirectStandardOutput $log `
  -RedirectStandardError $errors -PassThru -Wait
Get-Content $log, $errors
exit $run.ExitCode
