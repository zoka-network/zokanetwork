# Fails if a compiled file names the Windows user of this PC, so that no release
# carries the folders of whoever built it. Looks inside .zip, .apk, .aab and .jar.
#
#   scripts\check-local-paths.ps1 -Path target\release\zoka.exe, target\release\zokahd.exe
param([Parameter(Mandatory = $true)][string[]]$Path)

$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.IO.Compression.FileSystem

$latin = [System.Text.Encoding]::GetEncoding(28591)
$names = @($env:USERNAME, (Split-Path -Leaf $env:USERPROFILE))
# C:\Users\LONGNA~1, the short form that Windows gives to long names.
$names += (New-Object -ComObject Scripting.FileSystemObject).GetFolder($env:USERPROFILE).ShortName
$words = foreach ($name in ($names | Where-Object { $_ } | Select-Object -Unique)) {
    # A short name can be an ordinary word: it only counts as a home folder.
    if ($name.Length -ge 6) { $name } else { "Users\$name\"; "Users/$name/"; "Users\\$name\\" }
}
$words = @($words) + @($words | ForEach-Object { $latin.GetString([System.Text.Encoding]::Unicode.GetBytes($_)) })

$script:found = @()
function Test-Bytes([byte[]]$Bytes, [string]$Label) {
    $text = $latin.GetString($Bytes)
    foreach ($word in $words) {
        if ($text.IndexOf($word, [System.StringComparison]::OrdinalIgnoreCase) -ge 0) {
            $script:found += $Label
            return
        }
    }
}

$checked = 0
foreach ($item in $Path) {
    $file = (Resolve-Path -LiteralPath $item).Path
    $checked++
    Test-Bytes ([System.IO.File]::ReadAllBytes($file)) $file
    if ([System.IO.Path]::GetExtension($file) -in ".zip", ".apk", ".aab", ".jar") {
        $zip = [System.IO.Compression.ZipFile]::OpenRead($file)
        try {
            foreach ($entry in $zip.Entries) {
                $memory = New-Object System.IO.MemoryStream
                $stream = $entry.Open()
                try { $stream.CopyTo($memory) } finally { $stream.Dispose() }
                Test-Bytes $memory.ToArray() "$file > $($entry.FullName)"
            }
        } finally { $zip.Dispose() }
    }
}

if ($script:found.Count) {
    throw "These files name the Windows user of this PC. Build them with scripts\path-flags.ps1. A C++ library that was compiled before, such as RandomX, also needs 'cargo clean --release -p randomx-rs' first, because cargo does not notice a new C++ flag:`n  " + ($script:found -join "`n  ")
}
Write-Host "No local paths in $checked file(s)."
