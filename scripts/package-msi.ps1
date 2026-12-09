# 打 Windows 安装包（MSI）：先编 TSF DLL 与 ArchType.exe，再用 WiX v5 打包。
#
# 用法（在 Windows runner 上）：
#   scripts/package-msi.ps1 -Version 0.9.3 -DataDir dist/data -X86Dir win-rs/target/i686-pc-windows-msvc/release -SettingsDir "settings-nsh/.nsh/out/ArchType 设置" -OutDir dist/windows
# 需要：Rust（x86_64-pc-windows-msvc）、WiX 5（dotnet tool install --global wix --version 5.*）。
param(
    [Parameter(Mandatory = $true)][string]$Version,
    [Parameter(Mandatory = $true)][string]$DataDir,
    # 32 位 DLL（i686-pc-windows-msvc 的 release 目录）
    [string]$X86Dir = "",
    # nsh package 产出的应用目录（包含 "ArchType 设置.exe" 与 nsh\ 子目录）；留空则不带设置界面
    [string]$SettingsDir = "",
    [string]$OutDir = "dist/windows",
    # CI 已提前编好 win-rs 时跳过重复编译
    [switch]$SkipBuild
)
$ErrorActionPreference = "Stop"

if (-not (Test-Path $DataDir)) { throw "找不到数据目录 $DataDir（CI 的 data 任务会产出）" }
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

if (-not $SkipBuild) {
    cargo build --release --locked --manifest-path win-rs/Cargo.toml
    if ($LASTEXITCODE -ne 0) { throw "win-rs 编译失败" }
}

$source = (Resolve-Path "win-rs/target/release").Path
$data = (Resolve-Path $DataDir).Path
$repo = (Get-Location).Path
$wixArgs = @()

if ($X86Dir -ne "") {
    if (-not (Test-Path "$X86Dir\archtype_tsf.dll")) { throw "32 位 DLL 不在 $X86Dir" }
    $wixArgs += @("-d", "X86Dir=$((Resolve-Path $X86Dir).Path)")
} else {
    throw "必须提供 32 位 DLL（-X86Dir）；Windows 的 32 位应用需要它"
}

if ($SettingsDir -ne "") {
    if (-not (Test-Path $SettingsDir -PathType Container)) { throw "设置界面目录不存在：$SettingsDir" }
    $resolvedSettings = (Resolve-Path $SettingsDir).Path
    $settingsExe = Join-Path $resolvedSettings "ArchType 设置.exe"
    $nshBundle = Join-Path $resolvedSettings "nsh\bundle.nshc"
    $nshAppJson = Join-Path $resolvedSettings "nsh\app.json"
    if (-not (Test-Path $settingsExe -PathType Leaf)) { throw "缺少设置主程序：$settingsExe" }
    if (-not (Test-Path $nshBundle -PathType Leaf)) { throw "缺少 nsh 界面字节码：$nshBundle" }
    if (-not (Test-Path $nshAppJson -PathType Leaf)) { throw "缺少 nsh 应用清单：$nshAppJson" }
    $wixArgs += @("-d", "SettingsDir=$resolvedSettings")
} else {
    $wixArgs += @("-d", "SettingsDir=")
}

# WiX <Package Version> 只接受纯数字四段以内版本号，预发布版（如 0.9.6-beta.1）要剥离后缀；
# ActiveSetupVersion 第 4 段区分预发布（1..998）与正式版（999），确保 beta 升正式版时 Active Setup 会重跑。
$numericParts = @($Version -replace '[^0-9.].*$', '' -split '\.' | Where-Object { $_ -ne '' })
while ($numericParts.Count -lt 3) { $numericParts += '0' }
$msiVersion = ($numericParts[0..2] -join '.')
if ($Version -match '-.*?(\d+)$') {
    $rev = [Math]::Min([Math]::Max([int]$Matches[1], 1), 998)
} elseif ($Version -match '-') {
    $rev = 1
} else {
    $rev = 999
}
$activeSetupVersion = (($numericParts[0..2] + @("$rev")) -join ',')

$msi = Join-Path (Resolve-Path $OutDir).Path "ArchType-$Version-x64.msi"
$hasNnlm = if (Test-Path (Join-Path $data "nnlm.bin") -PathType Leaf) { "1" } else { "0" }
$hasManifest = if (Test-Path (Join-Path $data "DATA-MANIFEST") -PathType Leaf) { "1" } else { "0" }

# 每个 -d 的值都要单独引用：路径里有空格、或者写成 (Get-Location).Path 时，
# PowerShell 会把括号当字面量传给 wix，wix 就把它当成输入文件了
wix build -arch x64 -o "$msi" `
    -d "Version=$msiVersion" `
    -d "ActiveSetupVersion=$activeSetupVersion" `
    -d "SourceDir=$source" `
    -d "DataDir=$data" `
    -d "RepoDir=$repo" `
    -d "HasNnlm=$hasNnlm" `
    -d "HasManifest=$hasManifest" `
    $wixArgs `
    "windows/ArchType.wxs"
if ($LASTEXITCODE -ne 0) { throw "wix build 失败" }

Write-Output "MSI: $msi"
