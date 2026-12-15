<#
.SYNOPSIS
Builds everything for a release into target\release\bundle\nexload: the installer, the portable
zip and, with an address and a key, what the updater needs.

.EXAMPLE
scripts\release.ps1
Builds the installer and the zip. These copies do not update themselves.

.EXAMPLE
scripts\release.ps1 -UpdateUrl https://example.com/nexload -KeyFile C:\keys\nexload.key
Also signs the installer and writes latest.json. Put all files at that address. The public
key is read from the file next to the private one (.pub). If the key has a password, set
TAURI_SIGNING_PRIVATE_KEY_PASSWORD before.
#>
param(
    # Address of the folder that will hold the files.
    [string]$UpdateUrl,
    # The private key from "pnpm tauri signer generate -w <file>". Never put it into the repository.
    [string]$KeyFile,
    # What is new, for latest.json.
    [string]$Notes = '',
    # A file with changes to tauri.conf.json, for tests.
    [string]$Config
)
$ErrorActionPreference = 'Stop'
if ([bool]$UpdateUrl -ne [bool]$KeyFile) { throw 'An update needs both -UpdateUrl and -KeyFile.' }

$root = Split-Path $PSScriptRoot
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root 'target' }
$built = Join-Path $target 'release'
$out = Join-Path $built 'bundle\nexload'
$version = [regex]::Match((Get-Content -Raw "$root\Cargo.toml"), '(?m)^version = "(.+?)"').Groups[1].Value
$setup = "Nexload_${version}_x64-setup.exe"

# Without a byte order mark, which is not allowed in JSON.
function Write-Json($path, $value) {
    [IO.File]::WriteAllText($path, ($value | ConvertTo-Json -Depth 5))
}

$changes = New-TemporaryFile
$keyBefore = $env:TAURI_SIGNING_PRIVATE_KEY
try {
    $arguments = @('tauri', 'build')
    if ($KeyFile) {
        $address = $UpdateUrl.TrimEnd('/')
        $env:TAURI_SIGNING_PRIVATE_KEY = (Get-Content -Raw $KeyFile).Trim()
        # Without a password, the tool would wait for one.
        if (-not $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD) { $arguments += '--ci' }
        Write-Json $changes.FullName @{
            bundle  = @{ createUpdaterArtifacts = $true }
            plugins = @{
                updater = @{
                    pubkey    = (Get-Content -Raw "$KeyFile.pub").Trim()
                    endpoints = @("$address/latest.json")
                }
            }
        }
        $arguments += '--config', $changes.FullName
    }
    if ($Config) { $arguments += '--config', (Resolve-Path $Config).Path }
    Push-Location "$root\app"
    try { & pnpm @arguments } finally { Pop-Location }
    if ($LASTEXITCODE) { throw "The build failed ($LASTEXITCODE)." }
} finally {
    $env:TAURI_SIGNING_PRIVATE_KEY = $keyBefore
    Remove-Item $changes
}

if (Test-Path $out) { Remove-Item -Recurse -Force $out }
$null = New-Item -ItemType Directory $out
Copy-Item "$built\bundle\nsis\$setup" $out

# The folder "data" makes the program keep everything next to itself.
$portable = Join-Path $out 'Nexload'
$null = New-Item -ItemType Directory $portable, "$portable\data"
Copy-Item "$built\nexload.exe", "$built\nexload-native-host.exe" $portable
Copy-Item -Recurse "$root\extension\dist" "$portable\extension"
Set-Content -Encoding utf8 "$portable\data\README.txt" 'Nexload keeps its list, settings and logs in this folder. Delete the folder to keep them in your user profile instead.'
Compress-Archive $portable "$out\Nexload_${version}_x64-portable.zip"
Remove-Item -Recurse -Force $portable

if ($KeyFile) {
    $latest = [ordered]@{
        version   = $version
        notes     = $Notes
        pub_date  = (Get-Date).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ')
        platforms = @{
            'windows-x86_64' = [ordered]@{
                signature = (Get-Content -Raw "$built\bundle\nsis\$setup.sig").Trim()
                url       = "$address/$setup"
            }
        }
    }
    Write-Json "$out\latest.json" $latest
}
Get-ChildItem $out | Select-Object Name, Length
