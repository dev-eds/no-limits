<#
Build the customized Really No Limits offline installer.

The installer embeds:
  - the modular Wobkot autoloader page,
  - elfldr (from the app payload folder),
  - our selected Payload Manager build,
  - the "really_no_limits" autostart folder name.

Requirements: git, Docker Desktop, and the app payloads already downloaded:
  %APPDATA%\com.neo.ps5payloadhub\wobkot\src\ps5\pldmgr.elf
  %APPDATA%\com.neo.ps5payloadhub\wobkot\src\ps5\elfldr.elf
#>
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $MyInvocation.MyCommand.Path
$sdkImage = "ps5-webkit-autoloader-sdk"
$payloadDir = Join-Path $env:APPDATA "com.neo.ps5payloadhub\wobkot\src\ps5"

Push-Location $root
try {
    $pldmgr = Join-Path $payloadDir "pldmgr.elf"
    $elfldr = Join-Path $payloadDir "elfldr.elf"
    if (-not (Test-Path $pldmgr)) { throw "Missing $pldmgr" }
    if (-not (Test-Path $elfldr)) { throw "Missing $elfldr" }

    New-Item -ItemType Directory -Force "local", "build\deps" | Out-Null
    Copy-Item $pldmgr "third_party\ps5-unified-autoloader\pldmgr.elf" -Force
    Copy-Item $elfldr "build\deps\elfldr.elf" -Force

    if (-not (docker images -q $sdkImage)) {
        Write-Host "Building the PS5 SDK image (first run only)..."
        docker build -t $sdkImage -f "third_party\ps5-webkit-remote-loader\Dockerfile.sdk" "third_party\ps5-webkit-remote-loader"
    }

    Write-Host "Building the unified autoloader with the embedded Payload Manager..."
    docker run --rm `
        -v "$root\third_party\ps5-unified-autoloader:/src" `
        -w /src $sdkImage `
        bash -lc "command -v xxd >/dev/null 2>&1 || (apt-get update -qq && apt-get install -y -qq xxd); make clean all"
    Copy-Item "third_party\ps5-unified-autoloader\autoloader.elf" "local\autoload.elf" -Force

    Write-Host "Building the Really No Limits installer..."
    docker run --rm `
        -v "$root`:/src" `
        -w /src `
        -e BUILD_VERSION=1.1.7 `
        -e "BUILD_TITLE=Really No Limits" `
        $sdkImage `
        make clean all PAYLOAD_BIN=local/autoload.elf AUTOLOAD_PAYLOAD_VIRTUAL=really-no-limits-autoloader.elf ELFLDR_VIRTUAL=shared/elfldr-ps5.elf

    $destination = Join-Path $root "..\src-tauri\assets\shortcut.elf"
    Copy-Item "installer.elf" $destination -Force
    Write-Host "Done: $destination"
} finally {
    Pop-Location
}
