#requires -Version 5.1
<#
.SYNOPSIS
端到端探测 LibreOffice Portable 是否能在本仓库的 headless 调用方式下工作。

.DESCRIPTION
关键点：Windows 上必须用 soffice.com（控制台子系统）而不是 soffice.exe（GUI 子系统）。
soffice.exe 启动后会脱离调用方控制台，子进程立刻退出但实际转换还没开始，
所以靠 exit code 或 outdir 里的产物来判断结果时永远拿不到正确状态。
本脚本会：
  1. 校验 soffice.com 存在；
  2. 跑 `--version` 验证它是同步返回的；
  3. 在临时目录里建一个 .md 与一个 .docx 样例，分别调 LibreOffice 转出 pdf；
  4. 断言产物存在且非空；
  5. 清理临时目录（失败时保留，方便排查）。

.PARAMETER KeepArtifacts
失败/成功都保留临时目录，方便手动检查。

.EXAMPLE
pwsh scripts/test-soffice.ps1
#>

[CmdletBinding()]
param(
    [switch]$KeepArtifacts
)

$ErrorActionPreference = 'Stop'

$repoRoot = Resolve-Path (Join-Path $PSScriptRoot '..')
$soffice = Join-Path $repoRoot 'src-tauri/resources/LibreOfficePortable/App/libreoffice/program/soffice.com'
$wrongSoffice = Join-Path $repoRoot 'src-tauri/resources/LibreOfficePortable/App/libreoffice/program/soffice.exe'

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

if (-not (Test-Path -LiteralPath $soffice)) {
    Fail "soffice.com 不存在，资源目录是否正确？路径: $soffice"
}
Ok  "找到 soffice.com"

if (-not (Test-Path -LiteralPath $wrongSoffice)) {
    Info "顺便提示：soffice.exe 不存在 —— 这是 LibreOffice Portable 的正常情况之一。"
} else {
    Info "soffice.exe 也存在 —— 但 Rust 后端必须调 soffice.com，不要回退到 .exe。"
}

# --- 1. version smoke test: 必须在 30 秒内同步返回 --------------------------------
Info "调用 soffice.com --version ..."
$versionJob = Start-Job -ScriptBlock {
    param($exe)
    & $exe --version 2>&1
} -ArgumentList $soffice

if (-not (Wait-Job $versionJob -Timeout 30)) {
    Stop-Job $versionJob -PassThru | Remove-Job -Force
    Fail "soffice.com --version 在 30 秒内没有返回 —— 进程很可能挂死，请检查是否用错了 soffice.exe。"
}
$versionOutput = (Receive-Job $versionJob | Out-String).Trim()
Remove-Job $versionJob -Force
if ([string]::IsNullOrWhiteSpace($versionOutput)) {
    Fail "soffice.com --version 没有任何输出（可能调用的是 GUI 子系统二进制）。"
}
if ($versionOutput -notmatch 'LibreOffice') {
    Fail "soffice.com --version 输出不像 LibreOffice: $versionOutput"
}
Ok  "soffice.com --version => $versionOutput"

# --- 2. 准备临时工作目录 ----------------------------------------------------------
$workDir = Join-Path ([System.IO.Path]::GetTempPath()) ("zuzu-soffice-test-" + [Guid]::NewGuid().ToString('N').Substring(0,8))
New-Item -ItemType Directory -Path $workDir | Out-Null
Info "临时工作目录: $workDir"

$profileDir = Join-Path $workDir 'lo-profile'
New-Item -ItemType Directory -Path $profileDir | Out-Null
$profileUri = 'file:///' + ($profileDir -replace '\\','/')

function Invoke-Soffice {
    param(
        [Parameter(Mandatory)] [string]$InputPath,
        [Parameter(Mandatory)] [string]$Format,
        [Parameter(Mandatory)] [string]$OutDir,
        [string]$InFilter
    )
    $args = @(
        '--headless'
        '--norestore'
        '--nologo'
        '--nofirststartwizard'
        "-env:UserInstallation=$profileUri"
    )
    if ($InFilter) {
        $args += "--infilter=$InFilter"
    }
    $args += @(
        '--convert-to'; $Format
        '--outdir';     $OutDir
        $InputPath
    )

    $job = Start-Job -ScriptBlock {
        param($exe, $a)
        & $exe @a 2>&1
        $LASTEXITCODE
    } -ArgumentList $soffice, $args

    if (-not (Wait-Job $job -Timeout 90)) {
        Stop-Job $job -PassThru | Remove-Job -Force
        throw "soffice.com 转换 $InputPath -> $Format 在 90 秒内没有完成"
    }
    $output = Receive-Job $job
    Remove-Job $job -Force
    # Receive-Job 返回的最后一个元素是 $LASTEXITCODE
    $exit = $output[-1]
    $stdout = ($output[0..($output.Length - 2)] | Out-String).Trim()
    Info "soffice 输出: $stdout"
    if ($exit -ne 0) {
        throw "soffice.com 退出码 $exit，输入 $InputPath -> $Format"
    }
}

function Assert-NonEmptyFile {
    param([Parameter(Mandatory)] [string]$Path)
    if (-not (Test-Path -LiteralPath $Path)) {
        throw "预期产物不存在: $Path"
    }
    $size = (Get-Item -LiteralPath $Path).Length
    if ($size -le 0) {
        throw "产物大小为 0: $Path"
    }
    Ok  "产物 $Path  ($size bytes)"
}

$cleanupOnExit = -not $KeepArtifacts
try {
    # --- 3. md -> pdf ----------------------------------------------------------
    $mdPath = Join-Path $workDir 'hello.md'
    "# ZuzuBunny soffice 探针`r`n`r`n这是一行用于验证转换链路的中文。" |
        Out-File -FilePath $mdPath -Encoding utf8 -NoNewline
    Info "MD -> PDF ..."
    Invoke-Soffice -InputPath $mdPath -Format 'pdf' -OutDir $workDir
    Assert-NonEmptyFile (Join-Path $workDir 'hello.pdf')

    # --- 4. md -> docx (跑 Pandoc 走不通的格式之外的另一条路) -----------------
    Info "MD -> DOCX ..."
    Invoke-Soffice -InputPath $mdPath -Format 'docx' -OutDir $workDir
    Assert-NonEmptyFile (Join-Path $workDir 'hello.docx')

    # --- 5. 拿上一步产出的 docx 再转回 odt，验证二次链路 -----------------------
    $docxPath = Join-Path $workDir 'hello.docx'
    Info "DOCX -> ODT ..."
    Invoke-Soffice -InputPath $docxPath -Format 'odt' -OutDir $workDir
    Assert-NonEmptyFile (Join-Path $workDir 'hello.odt')

    # --- 6. PDF -> DOCX：必须显式 --infilter=writer_pdf_import -----------------
    # 直接 `--convert-to docx` PDF 会报 `no export filter`，因为 LibreOffice
    # 默认把 .pdf 关联到 Draw，而 Draw 没有 Writer 系列导出器。
    $pdfPath = Join-Path $workDir 'hello.pdf'
    $convertedDocx = Join-Path $workDir 'hello-from-pdf.docx'
    # 先把已生成的 hello.docx 改名腾位置，避免和 PDF→DOCX 产物撞名。
    if (Test-Path -LiteralPath $convertedDocx) { Remove-Item -LiteralPath $convertedDocx -Force }
    Info "PDF -> DOCX (with --infilter=writer_pdf_import) ..."
    Invoke-Soffice -InputPath $pdfPath -Format 'docx' -OutDir $workDir -InFilter 'writer_pdf_import'
    # soffice 按输入 stem 命名，所以是 hello.docx —— 它会覆盖第 4 步的产物。
    Assert-NonEmptyFile (Join-Path $workDir 'hello.docx')

    # --- 7. 反向验证：不带 --infilter 的 PDF -> DOCX 应该失败 ------------------
    Info "PDF -> DOCX (without --infilter, 预期失败) ..."
    $job = Start-Job -ScriptBlock {
        param($exe, $profileUri, $pdf, $outdir)
        & $exe --headless --norestore --nologo --nofirststartwizard "-env:UserInstallation=$profileUri" --convert-to docx --outdir $outdir $pdf 2>&1
        $LASTEXITCODE
    } -ArgumentList $soffice, $profileUri, $pdfPath, $workDir
    if (-not (Wait-Job $job -Timeout 60)) {
        Stop-Job $job -PassThru | Remove-Job -Force
        throw "未带 --infilter 的 PDF→DOCX 在 60 秒内没返回（应当快速失败）"
    }
    $negOutput = Receive-Job $job
    Remove-Job $job -Force
    $negText = ($negOutput | Out-String)
    if ($negText -notmatch 'no export filter') {
        Fail "未带 --infilter 时 LibreOffice 没有报 `no export filter`，行为与预期不符:`n$negText"
    }
    Ok  "确认了 PDF→DOCX 不带 --infilter 会报 `no export filter`（这是 Rust 端注入 --infilter=writer_pdf_import 的根本原因）"

    Ok "全部转换通过。"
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
