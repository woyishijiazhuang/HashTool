param(
    [switch]$DeployToDesktop
)
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$root = Split-Path -Parent $MyInvocation.MyCommand.Path
Set-Location $root

if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    throw '未找到 cargo，请先安装 Rust 工具链: https://rustup.rs'
}
# ring 在 Windows 上构建汇编需要 nasm；如果 PATH 中没有，尝试从 WinGet 安装的 MinGW 目录补充
if (-not (Get-Command nasm -ErrorAction SilentlyContinue)) {
    $candidates = @(
        (Join-Path $env:LOCALAPPDATA 'Microsoft\WinGet\Packages\BrechtSanders.WinLibs.POSIX.UCRT_Microsoft.Winget.Source_8wekyb3d8bbwe\mingw64\bin'),
        (Join-Path $env:LOCALAPPDATA 'Microsoft\WinGet\Links')
    )
    foreach ($dir in $candidates) {
        if (Test-Path (Join-Path $dir 'nasm.exe')) {
            $env:Path = $dir + ';' + $env:Path
            break
        }
    }
}
if (-not (Get-Command nasm -ErrorAction SilentlyContinue)) {
    Write-Warning '未找到 nasm，ring 的汇编构建可能失败（安装 NASM 后重试）。'
}

cargo build --release --locked
if ($LASTEXITCODE -ne 0) {
    throw 'cargo build 失败'
}

$built = Join-Path $root 'target\release\hash-tool.exe'
$outDir = Join-Path $root 'build'
New-Item -ItemType Directory -Force -Path $outDir | Out-Null
$out = Join-Path $outDir '计算文件HASH.exe'
Copy-Item $built $out -Force
Write-Host ('已生成: ' + $out + ' (' + (Get-Item $out).Length + ' 字节)')

if ($DeployToDesktop) {
    $desktop = [Environment]::GetFolderPath('Desktop')
    $target = Join-Path $desktop '计算文件HASH.exe'
    $backup = Join-Path $root 'legacy\计算文件HASH.原版.exe'
    if ((Test-Path $target) -and (-not (Test-Path $backup))) {
        Copy-Item $target $backup -Force
    }
    Copy-Item $out $target -Force
    Write-Host ('已部署到桌面: ' + $target)
}
