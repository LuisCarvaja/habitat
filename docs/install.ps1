# Installs or updates Habitat on Windows:
#
#   irm https://habitat-ai-labs.github.io/habitat/install.ps1 | iex
#
# Puts habitat.exe and the guest it runs in VMs in
# %LOCALAPPDATA%\Programs\habitat, checks them against the release's
# SHA256SUMS, adds that folder to your PATH, and installs QEMU with winget
# if it is missing.
#
# Environment:
#   HABITAT_VERSION      a release tag such as v0.1.0 (default: the latest)
#   HABITAT_INSTALL_DIR  where to install (default: %LOCALAPPDATA%\Programs\habitat)
#   HABITAT_NO_QEMU=1    do not install QEMU
#   HABITAT_DOWNLOAD_URL where releases are downloaded from (for mirrors)

# Run in a script block so `irm | iex` leaves your session's settings alone.
& {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'
    $repo = 'habitat-ai-labs/habitat'

    if ($env:PROCESSOR_ARCHITECTURE -ne 'AMD64') {
        throw "habitat install: no build for $env:PROCESSOR_ARCHITECTURE yet; build from source: https://github.com/$repo"
    }
    $target = 'x86_64-pc-windows-msvc'
    $archive = "habitat-$target.zip"
    $base = if ($env:HABITAT_DOWNLOAD_URL) { $env:HABITAT_DOWNLOAD_URL } else { "https://github.com/$repo/releases" }
    $url = if ($env:HABITAT_VERSION) { "$base/download/$env:HABITAT_VERSION" } else { "$base/latest/download" }
    $dir = if ($env:HABITAT_INSTALL_DIR) { $env:HABITAT_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA 'Programs\habitat' }

    $tmp = Join-Path ([IO.Path]::GetTempPath()) ("habitat-" + [Guid]::NewGuid())
    New-Item -ItemType Directory $tmp | Out-Null
    try {
        Write-Host "Downloading $archive..."
        Invoke-WebRequest "$url/$archive" -OutFile "$tmp\$archive" -UseBasicParsing
        Invoke-WebRequest "$url/SHA256SUMS" -OutFile "$tmp\SHA256SUMS" -UseBasicParsing
        $line = Get-Content "$tmp\SHA256SUMS" | Where-Object { $_ -match "\s$([regex]::Escape($archive))$" } | Select-Object -First 1
        if (-not $line) { throw "habitat install: SHA256SUMS has no entry for $archive" }
        $expected = ($line -split '\s+')[0].ToLower()
        $actual = (Get-FileHash "$tmp\$archive" -Algorithm SHA256).Hash.ToLower()
        if ($actual -ne $expected) { throw "habitat install: $archive does not match its checksum; nothing was installed" }

        Expand-Archive "$tmp\$archive" -DestinationPath "$tmp\x" -Force
        New-Item -ItemType Directory -Force $dir | Out-Null
        # A running habitat.exe cannot be overwritten, but it can be renamed.
        $exe = Join-Path $dir 'habitat.exe'
        if (Test-Path $exe) {
            Remove-Item "$exe.old" -Force -ErrorAction SilentlyContinue
            Rename-Item $exe 'habitat.exe.old' -ErrorAction SilentlyContinue
        }
        Copy-Item "$tmp\x\*" $dir -Force
        Remove-Item "$exe.old" -Force -ErrorAction SilentlyContinue
    } finally {
        Remove-Item $tmp -Recurse -Force -ErrorAction SilentlyContinue
    }
    Write-Host "Installed $(& $exe --version) in $dir"

    $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
    if (-not (($userPath -split ';') -contains $dir)) {
        $newPath = if ($userPath) { "$($userPath.TrimEnd(';'));$dir" } else { $dir }
        [Environment]::SetEnvironmentVariable('Path', $newPath, 'User')
        Write-Host "Added $dir to your PATH (new terminals see it)."
    }
    if (-not (($env:Path -split ';') -contains $dir)) { $env:Path = "$env:Path;$dir" }

    # QEMU runs the VMs agents live in.
    $qemu = (Get-Command qemu-system-x86_64.exe -ErrorAction SilentlyContinue) -or
        (Test-Path 'C:\Program Files\qemu\qemu-system-x86_64.exe')
    if (-not $qemu -and -not $env:HABITAT_NO_QEMU) {
        if (Get-Command winget -ErrorAction SilentlyContinue) {
            Write-Host 'Installing QEMU with winget, for VMs...'
            winget install -e --id SoftwareFreedomConservancy.QEMU --accept-source-agreements --accept-package-agreements
            if ($LASTEXITCODE -ne 0) { Write-Host 'QEMU did not install; agents can still run with --body host.' }
        } else {
            Write-Host 'For VMs, install QEMU: https://www.qemu.org/download/#windows'
        }
    }

    Write-Host ''
    & $exe bodies
    Write-Host ''
    Write-Host 'If "vm" says Windows Hypervisor Platform is off, turn it on once, in PowerShell as administrator, then restart:'
    Write-Host '  Enable-WindowsOptionalFeature -Online -FeatureName HypervisorPlatform -All'
    Write-Host 'Next: https://habitat-ai-labs.github.io/habitat/getting-started/quickstart/'
}
