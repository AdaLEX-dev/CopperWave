#Requires -Version 5.1
<#
.SYNOPSIS
Build paper/copperwave.pdf from paper/copperwave.tex.

.DESCRIPTION
Synchronizes paper/generated_metrics.tex from benchmarks/results/*.json,
compiles the IEEEtran manuscript with Tectonic (preferred; a user-local install
under %LOCALAPPDATA%\Programs\tectonic is detected automatically) or a
PATH-provided pdflatex/latexmk, and copies the resulting PDF to
site/assets/copperwave.pdf.

.PARAMETER RefreshFigures
Also regenerate the architecture/roofline PDFs from the JSON result records.

.PARAMETER SkipMetricsSync
Skip regenerating generated_metrics.tex (use the existing synchronized file).
#>
[CmdletBinding()]
param(
    [switch]$RefreshFigures,
    [switch]$SkipMetricsSync
)

$ErrorActionPreference = 'Stop'
$paperDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$repoRoot = Split-Path -Parent $paperDir
Push-Location $paperDir
try {
    if (-not $SkipMetricsSync) {
        python scripts/sync_metrics.py
        if ($LASTEXITCODE -ne 0) { throw "sync_metrics.py failed with exit code $LASTEXITCODE" }
        python scripts/sync_metrics.py --check
        if ($LASTEXITCODE -ne 0) { throw "generated_metrics.tex is not synchronized" }
    }
    if ($RefreshFigures) {
        python scripts/plot_paper_figures.py
        if ($LASTEXITCODE -ne 0) { throw "plot_paper_figures.py failed with exit code $LASTEXITCODE" }
    }

    $tectonic = $null
    $cmd = Get-Command tectonic -ErrorAction SilentlyContinue
    if ($cmd) {
        $tectonic = $cmd.Source
    } else {
        $local = Join-Path $env:LOCALAPPDATA 'Programs\tectonic\tectonic.exe'
        if (Test-Path $local) { $tectonic = $local }
    }

    if ($tectonic) {
        Write-Host "Using $tectonic"
        & $tectonic --chatter minimal --keep-logs --outdir . copperwave.tex
        if ($LASTEXITCODE -ne 0) { throw "tectonic failed with exit code $LASTEXITCODE" }
    } else {
        $latexmk = Get-Command latexmk -ErrorAction SilentlyContinue
        $pdflatex = Get-Command pdflatex -ErrorAction SilentlyContinue
        if ($latexmk) {
            & $latexmk.Source -pdf -interaction=nonstopmode -halt-on-error copperwave.tex
            if ($LASTEXITCODE -ne 0) { throw "latexmk failed with exit code $LASTEXITCODE" }
        } elseif ($pdflatex) {
            & $pdflatex.Source -interaction=nonstopmode -halt-on-error copperwave.tex | Out-Null
            if ($LASTEXITCODE -ne 0) { throw "pdflatex pass 1 failed with exit code $LASTEXITCODE" }
            & $pdflatex.Source -interaction=nonstopmode -halt-on-error copperwave.tex | Out-Null
            if ($LASTEXITCODE -ne 0) { throw "pdflatex pass 2 failed with exit code $LASTEXITCODE" }
        } else {
            throw "No TeX engine found. Install Tectonic (https://tectonic-typesetting.github.io) or put pdflatex/latexmk on PATH."
        }
    }

    $pdf = Join-Path $paperDir 'copperwave.pdf'
    if (-not (Test-Path $pdf)) { throw "Compilation finished without producing $pdf" }
    $sitePdf = Join-Path $repoRoot 'site\assets\copperwave.pdf'
    if (Test-Path (Split-Path -Parent $sitePdf)) {
        Copy-Item -Force $pdf $sitePdf
        Write-Host "Copied PDF to $sitePdf"
    }
    $bytes = (Get-Item $pdf).Length
    Write-Host "Built $pdf ($bytes bytes)"
} finally {
    Pop-Location
}
