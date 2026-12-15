<#
.SYNOPSIS
Builds what the browsers' stores need into target\store: the packages, the pictures, and the website
with the download and the privacy policy. What to do with it is in store\README.md.

The address of the website and the address for questions come from extension\package.json
("homepage" and "bugs"). Run scripts\release.ps1 before, so that the website has the installer.
#>
$ErrorActionPreference = 'Stop'

$root = Split-Path $PSScriptRoot
$extension = Join-Path $root 'extension'
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root 'target' }
$out = Join-Path $target 'store'
$about = Get-Content -Raw "$extension\package.json" | ConvertFrom-Json
$version = $about.version

Push-Location $extension
try {
    & pnpm install --frozen-lockfile
    if (-not $LASTEXITCODE) { & pnpm build }
    if ($LASTEXITCODE) { throw "The build failed ($LASTEXITCODE)." }
    # The same files as in the repository, which is what Firefox's reviewers build from.
    $sources = & git ls-files --cached --others --exclude-standard
} finally { Pop-Location }

if (Test-Path $out) { Remove-Item -Recurse -Force $out }
$null = New-Item -ItemType Directory $out

# Compress-Archive writes "\" into the names, which stores reject.
function New-Package($name, $folder, $files) {
    & "$env:SystemRoot\System32\tar.exe" -a -c -f "$out\$name" -C $folder @files
    if ($LASTEXITCODE) { throw "Cannot make $name ($LASTEXITCODE)." }
}
$chromium = "$extension\store\chromium"
$firefox = "$extension\dist\firefox"
New-Package "nexload-chrome-edge-$version.zip" $chromium (Get-ChildItem -Name $chromium)
New-Package "nexload-firefox-$version.zip" $firefox (Get-ChildItem -Name $firefox)
New-Package "nexload-firefox-source-$version.zip" $extension $sources

Copy-Item -Recurse "$root\store\images" $out

$setup = "Nexload_${version}_x64-setup.exe"
$site = Join-Path $out 'site'
Copy-Item -Recurse "$root\store\site" $site
Copy-Item "$root\app\src-tauri\icons\icon.svg" "$site\logo.svg"
$values = @{
    version = $version
    setup   = $setup
    contact = $about.bugs.email
}
foreach ($page in Get-ChildItem "$site\*.html") {
    $text = Get-Content -Raw -Encoding utf8 $page
    foreach ($name in $values.Keys) { $text = $text.Replace("{{$name}}", $values[$name]) }
    [IO.File]::WriteAllText($page, $text)
}
$installer = Join-Path $target "release\bundle\nexload\$setup"
if (Test-Path $installer) { Copy-Item $installer $site }
else { Write-Warning 'The website has no installer. Run scripts\release.ps1 first.' }
if (-not $about.homepage) { Write-Warning 'There is no "homepage" in extension\package.json.' }
if (-not $about.bugs.email) { Write-Warning 'There is no "bugs.email" in extension\package.json.' }

Get-ChildItem -Recurse -File $out | ForEach-Object { $_.FullName.Substring($out.Length + 1) }
