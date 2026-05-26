$ErrorActionPreference = "Stop"

$repoRoot = Resolve-Path (Join-Path $PSScriptRoot "..")
$tauriRoot = Join-Path $repoRoot "src-tauri"

Write-Host "Running backend converter integration tests..." -ForegroundColor Cyan
Write-Host "Project: $repoRoot"

Push-Location $tauriRoot
try {
    cargo test --test converter_backend -- --nocapture
    if ($LASTEXITCODE -ne 0) {
        throw "cargo test failed with exit code $LASTEXITCODE"
    }
}
finally {
    Pop-Location
}

Write-Host "Backend converter integration tests completed." -ForegroundColor Green
