# Full screenshot pass: 2 presets x 2 modes, 26 states each. Run from the repo root.
# Usage: all.ps1 [-Only tide-dark] [-Tag base] [-Exe target\release\tidemail.exe] [-BenchDb bench.db] [-Fresh]
# -Fresh: every combination starts from a new copy of the database (to compare two builds).
# Then: sheet.ps1 base-tide-dark sheet.png 3 0.4 (contact sheet of one combination).
param([string]$Only = "", [string]$Tag = "base", [string]$Exe = "target\release\tidemail.exe",
      [string]$BenchDb = "bench.db", [switch]$Fresh)
$open = @{ tide = "send:j"; command = "send:{ENTER}" }
# Back to the list: in Command the reader covers it.
$list = @{ tide = "wait:0"; command = "send:{ESC}" }
foreach ($preset in "tide", "command") {
  foreach ($mode in "dark", "light") {
    $name = "$Tag-$preset-$mode"
    if ($Only -and "$preset-$mode" -ne $Only) { continue }
    $steps = @(
      "wait:1200", "shot:01-list",
      $open[$preset], "wait:1500", "shot:02-reader",
      "send:^k", "wait:500", "shot:03-palette", "send:{ESC}", "wait:400", "shot:04-after-esc",
      "send:l", "wait:600", "shot:05-label", "send:{ESC}", "wait:300",
      "send:v", "wait:500", "shot:06-move", "send:{ESC}", "wait:300",
      "send:g", "send:l", "wait:500", "shot:07-go", "send:{ESC}", "wait:300",
      "send:s", "wait:500", "shot:08-toast", "send:^z", "wait:500", "shot:09-undone",
      "send:/", "wait:300", "text:budget", "wait:800", "shot:10-search",
      "send:^k", "wait:400", "shot:11-ctrlk-in-search", "send:{ESC}", "wait:300",
      "send:{ESC}", "wait:400", "shot:12-search-esc", "send:j", "wait:800", "shot:13-j-after-esc",
      "send:/", "wait:300", "text:zzqxw", "wait:800", "shot:14-no-results", "send:{ESC}", "wait:300",
      "send:g", "send:l", "wait:400", "text:drafts", "wait:300", "send:{ENTER}", "wait:1200", "shot:15-drafts",
      "send:/", "wait:300", 'text:"a*(', "wait:800", "shot:16-search-odd", "send:{ESC}", "wait:300",
      "send:g", "send:l", "wait:400", "text:spam", "wait:300", "send:{ENTER}", "wait:1200", "shot:17-spam",
      "send:g", "send:i", "wait:800", $open[$preset], "wait:1200",
      "send:^k", "wait:400", "text:accent col", "wait:300", "send:{ENTER}", "wait:700", "shot:18-appearance",
      "send:{ESC}", "wait:400",
      "send:^k", "wait:400", "text:fonts", "wait:300", "send:{ENTER}", "wait:700", "shot:19-fonts",
      "send:{ESC}", "wait:400",
      "send:^k", "wait:400", "text:accounts and", "wait:300", "send:{ENTER}", "wait:700", "shot:20-accounts",
      "send:{ESC}", "wait:400",
      "send:^k", "wait:400", "text:sync det", "wait:300", "send:{ENTER}", "wait:700", "shot:21-sync-details",
      "send:{ESC}", "wait:400", "shot:22-after-overlays",
      "send:p", "wait:500", "text:shots", "wait:300", "send:{ENTER}", "wait:700", "shot:23-toast-offer",
      "send:c", "wait:800", "shot:24-compose", "send:^k", "wait:500", "shot:25-palette-over-compose",
      "send:{ESC}", "wait:300", "send:{ESC}", "wait:500",
      $list[$preset], "wait:500", "fg", "rclick:500,300", "sshot:26-row-menu", "send:{ESC}"
    ) -join "|"
    & $PSScriptRoot\drive.ps1 -Preset $preset -Mode $mode -Name $name -Exe $Exe -BenchDb $BenchDb -Fresh:$Fresh -Steps $steps | Out-Null
    Write-Output "done $name"
  }
}
