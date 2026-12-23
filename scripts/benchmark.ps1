# How long pictures take to appear, from the start of the app to the screen.
#   scripts\benchmark.ps1 <folder> [-Exe <path>] [-Compare <other exe>] [-Runs 9]
# Every picture is opened -Runs times, each time by a freshly started app; then the whole folder is browsed once.
# The versions take turns, so that whatever else the PC does hits them alike.
param(
    [Parameter(Mandatory)][string]$Folder,
    [string]$Exe = "$PSScriptRoot\..\target\release\fast-photo-viewer.exe",
    [string]$Compare,
    [int]$Runs = 9
)
$ErrorActionPreference = 'Stop'

function Invoke-Viewer([string]$Program, [string]$Option, [string]$Path) {
    $start = [Diagnostics.ProcessStartInfo]::new((Resolve-Path $Program).Path, "$Option `"$Path`"")
    $start.RedirectStandardOutput = $true
    $start.UseShellExecute = $false
    $process = [Diagnostics.Process]::Start($start)
    $text = $process.StandardOutput.ReadToEndAsync()
    if (-not $process.WaitForExit(20000)) { $process.Kill(); return '' }
    $text.Result
}

$programs = @($Exe) + @($Compare | Where-Object { $_ })
$files = Get-ChildItem $Folder -File | Sort-Object Name
$times = @{}
foreach ($run in 1..$Runs) {
    foreach ($file in $files) {
        # the first one after a change of picture is at a disadvantage: take turns
        [array]::Reverse($programs)
        foreach ($program in $programs) {
            if ((Invoke-Viewer $program '--time' $file.FullName) -match 'screen (\d+)') {
                $times["$program|$($file.Name)"] += @([int]$Matches[1])
            }
        }
    }
}
$table = foreach ($file in $files) {
    $row = [ordered]@{ Picture = $file.Name; MB = [math]::Round($file.Length / 1MB, 1) }
    foreach ($program in @($Exe) + @($Compare | Where-Object { $_ })) {
        $sorted = @($times["$program|$($file.Name)"] | Sort-Object)
        $name = [IO.Path]::GetFileNameWithoutExtension($program)
        $row["$name (ms)"] = if ($sorted) { $sorted[[math]::Floor($sorted.Count / 2)] } else { 'not shown' }
        $row["$name worst"] = if ($sorted) { $sorted[-1] }
    }
    [pscustomobject]$row
}
$table | Format-Table -AutoSize | Out-String -Width 200
"Browsing: $(Invoke-Viewer $Exe '--browse' $files[0].FullName)"
