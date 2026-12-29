# Install envprobe from GitHub Releases on Windows.
#
# Usage:
#   irm https://raw.githubusercontent.com/HoshiyomiLusia/envprobe/main/install.ps1 | iex
#
# Environment variables:
#   ENVPROBE_VERSION      Specific version to install (e.g. v0.1.0). Default: latest.
#   ENVPROBE_INSTALL_DIR  Override install directory.
#                         Default: %LOCALAPPDATA%\Programs\envprobe

#Requires -Version 5.1
$ErrorActionPreference = 'Stop'

$repo = 'HoshiyomiLusia/envprobe'
$githubUrl = "https://github.com/$repo"
$apiUrl = "https://api.github.com/repos/$repo"

function Resolve-EnvprobeVersion {
    if ($env:ENVPROBE_VERSION) {
        if ($env:ENVPROBE_VERSION -match '^v') { return $env:ENVPROBE_VERSION }
        return "v$($env:ENVPROBE_VERSION)"
    }
    $headers = @{ 'User-Agent' = 'envprobe-install'; 'Accept' = 'application/vnd.github+json' }
    $release = Invoke-RestMethod -Uri "$apiUrl/releases/latest" -Headers $headers
    if (-not $release.tag_name) {
        throw "could not resolve the latest envprobe version from $apiUrl/releases/latest"
    }
    return $release.tag_name
}

function Resolve-InstallDir {
    if ($env:ENVPROBE_INSTALL_DIR) { return $env:ENVPROBE_INSTALL_DIR }
    return (Join-Path $env:LOCALAPPDATA 'Programs\envprobe')
}

function Send-SettingChange {
    if (-not ('EnvTools.Native' -as [type])) {
        Add-Type -Namespace EnvTools -Name Native -MemberDefinition @'
[System.Runtime.InteropServices.DllImport("user32.dll", SetLastError = true, CharSet = System.Runtime.InteropServices.CharSet.Auto)]
public static extern System.IntPtr SendMessageTimeout(System.IntPtr hWnd, uint Msg, System.IntPtr wParam, string lParam, uint fuFlags, uint uTimeout, out System.UIntPtr lpdwResult);
'@
    }
    $result = [System.UIntPtr]::Zero
    [void][EnvTools.Native]::SendMessageTimeout([System.IntPtr]0xffff, 0x1A, [System.IntPtr]::Zero, 'Environment', 2, 5000, [ref]$result)
}

function Add-ToUserPath {
    param([string]$Dir)
    # Read and write through the registry so an existing REG_EXPAND_SZ Path keeps
    # that type and its %VAR% entries are not frozen to their expanded values, which
    # [Environment]::SetEnvironmentVariable would do by rewriting Path as REG_SZ.
    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $true)
    try {
        $current = [string]$key.GetValue('Path', '', [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
        $parts = @($current -split ';' | Where-Object { $_ -ne '' })
        if ($parts -contains $Dir) { return $false }
        $new = (@($parts) + $Dir) -join ';'
        $key.SetValue('Path', $new, [Microsoft.Win32.RegistryValueKind]::ExpandString)
    }
    finally {
        if ($key) { $key.Dispose() }
    }
    Send-SettingChange
    return $true
}

# Only x86_64 Windows binaries are published; they run on ARM via emulation.
$arch = 'x86_64'
$version = Resolve-EnvprobeVersion
$installDir = Resolve-InstallDir
$name = "envprobe-$version-windows-$arch"
$asset = "$name.zip"
$assetUrl = "$githubUrl/releases/download/$version/$asset"
$checksumUrl = "$assetUrl.sha256"

$tmp = Join-Path $env:TEMP "envprobe-install-$PID"
New-Item -ItemType Directory -Force -Path $tmp | Out-Null
try {
    $zip = Join-Path $tmp $asset
    Write-Host "Downloading $asset ..."
    Invoke-WebRequest -Uri $assetUrl -OutFile $zip -UseBasicParsing

    Write-Host "Verifying SHA-256 ..."
    # GitHub serves the .sha256 asset as application/octet-stream, so on Windows
    # PowerShell 5.1 .Content comes back as Byte[]; decode it to text before Trim.
    $checksumContent = (Invoke-WebRequest -Uri $checksumUrl -UseBasicParsing).Content
    if ($checksumContent -is [byte[]]) {
        $checksumContent = [System.Text.Encoding]::UTF8.GetString($checksumContent)
    }
    $expected = (($checksumContent.Trim()) -split '\s+')[0].ToLower()
    $actual = (Get-FileHash -Path $zip -Algorithm SHA256).Hash.ToLower()
    if ($actual -ne $expected) {
        throw "checksum mismatch for $asset (expected $expected, got $actual)"
    }

    Write-Host "Extracting ..."
    Expand-Archive -Path $zip -DestinationPath $tmp -Force
    $exe = Join-Path $tmp "$name\envprobe.exe"
    if (-not (Test-Path $exe)) {
        throw "extracted archive does not contain $name\envprobe.exe"
    }

    New-Item -ItemType Directory -Force -Path $installDir | Out-Null
    Copy-Item -Path $exe -Destination (Join-Path $installDir 'envprobe.exe') -Force

    Write-Host ""
    Write-Host "Installed envprobe $version to $installDir\envprobe.exe"
    if (Add-ToUserPath $installDir) {
        Write-Host "Added $installDir to your user PATH. Open a new terminal, then run: envprobe"
    } else {
        Write-Host "Run: envprobe"
    }
    Write-Host "To update later, re-run this command."
}
finally {
    Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
}
