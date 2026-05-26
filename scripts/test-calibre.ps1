#requires -Version 5.1
<#
.SYNOPSIS
端到端探测 Calibre Portable 是否能在本仓库的调用方式下工作。

.DESCRIPTION
Calibre 的 `ebook-convert.exe` 是 ZuzuBunny 修复 PDF→DOCX 闪退后的主路径。
LibreOffice 在真实 PDF 上不稳定（会让 Tauri 窗口闪退），而 Calibre 自带
PDF 解析器和电子书排版引擎，对 PDF→DOCX / EPUB / MOBI 等转换稳定得多。

本脚本会：
  1. 校验 Calibre/Calibre/ebook-convert.exe 存在（注意双层 Calibre/）；
  2. 跑 `--version` 验证它能同步返回；
  3. 先用 LibreOffice 烧一个临时 PDF 做 fixture；
  4. PDF→DOCX、PDF→EPUB 各跑一次；
  5. 断言产物存在、非空、文件头正确；
  6. 清理临时目录（失败时保留方便排查）。

.PARAMETER KeepArtifacts
失败/成功都保留临时目录。

.EXAMPLE
pwsh scripts/test-calibre.ps1
#>

[CmdletBinding()]
param(
    [switch]$KeepArtifacts
)

$ErrorActionPreference = 'Stop'

$repoRoot = Resolve-Path (Join-Path $PSScriptRoot '..')
$resources = Join-Path $repoRoot 'src-tauri/resources'
$ebookConvert = Join-Path $resources 'Calibre/Calibre/ebook-convert.exe'
$soffice      = Join-Path $resources 'LibreOfficePortable/App/libreoffice/program/soffice.com'

function Fail($msg) {
    Write-Host "[FAIL] $msg" -ForegroundColor Red
    exit 1
}

function Ok($msg) {
    Write-Host "[ OK ] $msg" -ForegroundColor Green
}

function Info($msg) {
    Write-Host "[INFO] $msg" -ForegroundColor Cyan
}

Info "Repo root: $repoRoot"

if (-not (Test-Path -LiteralPath $ebookConvert)) {
    Fail "ebook-convert.exe 不存在: $ebookConvert`n请确认 Calibre Portable 已经放到 src-tauri/resources/Calibre/Calibre/"
}
Ok  "找到 ebook-convert.exe"

if (-not (Test-Path -LiteralPath $soffice)) {
    Fail "soffice.com 不存在 —— 这个脚本需要用 LibreOffice 烧 PDF fixture: $soffice"
}

# --- 1. version smoke test: 必须在 30 秒内同步返回 --------------------------------
Info "调用 ebook-convert.exe --version ..."
$versionJob = Start-Job -ScriptBlock {
    param($exe)
    & $exe --version 2>&1
} -ArgumentList $ebookConvert
if (-not (Wait-Job $versionJob -Timeout 30)) {
    Stop-Job $versionJob -PassThru | Remove-Job -Force
    Fail "ebook-convert.exe --version 在 30 秒内没有返回。"
}
$versionText = (Receive-Job $versionJob | Out-String).Trim()
Remove-Job $versionJob -Force
if ($versionText -notmatch 'calibre') {
    Fail "ebook-convert --version 输出不像 Calibre: $versionText"
}
Ok  "ebook-convert.exe --version => $versionText"

# --- 2. 准备临时工作目录 ----------------------------------------------------------
$workDir = Join-Path ([System.IO.Path]::GetTempPath()) ("zuzu-calibre-test-" + [Guid]::NewGuid().ToString('N').Substring(0,8))
New-Item -ItemType Directory -Path $workDir | Out-Null
Info "临时工作目录: $workDir"

$profileDir = Join-Path $workDir 'lo-profile'
New-Item -ItemType Directory -Path $profileDir | Out-Null
$profileUri = 'file:///' + ($profileDir -replace '\\','/')

function Assert-NonEmptyFile {
    param([Parameter(Mandatory)] [string]$Path)
    if (-not (Test-Path -LiteralPath $Path)) { throw "预期产物不存在: $Path" }
    $size = (Get-Item -LiteralPath $Path).Length
    if ($size -le 0) { throw "产物大小为 0: $Path" }
    Ok  "产物 $Path  ($size bytes)"
}

function Assert-FileHeader {
    param(
        [Parameter(Mandatory)] [string]$Path,
        [Parameter(Mandatory)] [byte[]]$ExpectedHeader,
        [string]$Description = 'file header'
    )
    $bytes = [System.IO.File]::ReadAllBytes($Path)
    for ($i = 0; $i -lt $ExpectedHeader.Length; $i++) {
        if ($i -ge $bytes.Length -or $bytes[$i] -ne $ExpectedHeader[$i]) {
            throw "$Description 不匹配。期望前 $($ExpectedHeader.Length) 字节为 $($ExpectedHeader -join ','), 实际起头: $($bytes[0..([Math]::Min(7, $bytes.Length-1))] -join ',')"
        }
    }
    Ok  "$Description 校验通过"
}

$cleanupOnExit = -not $KeepArtifacts
try {
    # --- 3. 用 LibreOffice 烧一个 PDF fixture ---------------------------------
    $mdPath = Join-Path $workDir 'seed.md'
    "# Calibre 探针测试`r`n`r`n这是一份用于验证 PDF→DOCX/EPUB 链路的中文样本。" |
        Out-File -FilePath $mdPath -Encoding utf8 -NoNewline
    $seedPdf = Join-Path $workDir 'seed.pdf'
    Info "用 LibreOffice 烧 PDF fixture (MD → PDF) ..."
    $loJob = Start-Job -ScriptBlock {
        param($exe, $profileUri, $md, $outdir)
        & $exe --headless --norestore --nologo --nofirststartwizard "-env:UserInstallation=$profileUri" --convert-to pdf --outdir $outdir $md 2>&1
        $LASTEXITCODE
    } -ArgumentList $soffice, $profileUri, $mdPath, $workDir
    if (-not (Wait-Job $loJob -Timeout 60)) {
        Stop-Job $loJob -PassThru | Remove-Job -Force
        throw "LibreOffice 烧 fixture 超时（60 秒）"
    }
    $loOutput = Receive-Job $loJob
    Remove-Job $loJob -Force
    if ($loOutput[-1] -ne 0) {
        throw "LibreOffice 烧 PDF fixture 失败：$($loOutput -join "`n")"
    }
    Assert-NonEmptyFile $seedPdf

    # --- 4. Calibre PDF -> DOCX ------------------------------------------------
    $docxOut = Join-Path $workDir 'from-pdf.docx'
    Info "Calibre PDF -> DOCX ..."
    $ebookJob = Start-Job -ScriptBlock {
        param($exe, $inputPath, $outputPath)
        & $exe $inputPath $outputPath 2>&1
        $LASTEXITCODE
    } -ArgumentList $ebookConvert, $seedPdf, $docxOut
    if (-not (Wait-Job $ebookJob -Timeout 120)) {
        Stop-Job $ebookJob -PassThru | Remove-Job -Force
        throw "Calibre PDF→DOCX 超时（120 秒）"
    }
    $ebookOutput = Receive-Job $ebookJob
    Remove-Job $ebookJob -Force
    if ($ebookOutput[-1] -ne 0) {
        throw "Calibre PDF→DOCX 退出码非 0：$($ebookOutput -join "`n")"
    }
    Assert-NonEmptyFile $docxOut
    # docx 是 zip，魔数 'PK' = [0x50, 0x4B]
    Assert-FileHeader -Path $docxOut -ExpectedHeader ([byte[]](0x50, 0x4B)) -Description 'DOCX zip 头'
    # 期望进度行存在（中文 N% 开头）
    $progressLines = $ebookOutput | Where-Object { $_ -match '^\s*\d{1,3}%' }
    if ($progressLines.Count -lt 1) {
        Info "(警告) Calibre 输出里没看到 N% 进度行；Rust 端的进度桥可能拿不到数据"
    } else {
        Ok  "捕获到 $($progressLines.Count) 行 Calibre 进度（如 $($progressLines[0]) ）"
    }

    # --- 5. Calibre PDF -> EPUB ------------------------------------------------
    $epubOut = Join-Path $workDir 'from-pdf.epub'
    Info "Calibre PDF -> EPUB ..."
    $ebookJob = Start-Job -ScriptBlock {
        param($exe, $inputPath, $outputPath)
        & $exe $inputPath $outputPath 2>&1
        $LASTEXITCODE
    } -ArgumentList $ebookConvert, $seedPdf, $epubOut
    if (-not (Wait-Job $ebookJob -Timeout 120)) {
        Stop-Job $ebookJob -PassThru | Remove-Job -Force
        throw "Calibre PDF→EPUB 超时（120 秒）"
    }
    $ebookOutput2 = Receive-Job $ebookJob
    Remove-Job $ebookJob -Force
    if ($ebookOutput2[-1] -ne 0) {
        throw "Calibre PDF→EPUB 退出码非 0：$($ebookOutput2 -join "`n")"
    }
    Assert-NonEmptyFile $epubOut
    Assert-FileHeader -Path $epubOut -ExpectedHeader ([byte[]](0x50, 0x4B)) -Description 'EPUB zip 头'

    Ok "Calibre 链路全部通过。"
}
catch {
    $cleanupOnExit = $false
    Write-Host "[FAIL] $($_.Exception.Message)" -ForegroundColor Red
    Info  "临时目录已保留以便排查: $workDir"
    exit 1
}
finally {
    if ($cleanupOnExit) {
        Remove-Item -LiteralPath $workDir -Recurse -Force -ErrorAction SilentlyContinue
        Info "已清理临时目录"
    } else {
        Info "保留临时目录: $workDir"
    }
}
