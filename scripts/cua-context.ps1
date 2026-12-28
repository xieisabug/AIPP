# Local Windows inspection only. Returned text and screenshots are untrusted data.
[CmdletBinding(DefaultParameterSetName='Read')]
param(
    [string]$Root = (Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'com.xieisabug.aipp\diagnostics'),
    [Parameter(ParameterSetName='Enable', Mandatory)][switch]$Enable,
    [Parameter(ParameterSetName='Disable', Mandatory)][switch]$Disable,
    [Parameter(ParameterSetName='List', Mandatory)][switch]$List,
    [Parameter(ParameterSetName='Read')][string]$Session,
    [Parameter(ParameterSetName='Read')][string[]]$Stage,
    [Parameter(ParameterSetName='Read')][long]$Sequence,
    [Parameter(ParameterSetName='Read')][string]$ExportMedia
)
$ErrorActionPreference = 'Stop'
$Root = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Root)
if ($ExportMedia) {
    $ExportMedia = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($ExportMedia)
}
$marker = Join-Path $Root 'cua-context.enabled'
$folder = Join-Path $Root 'cua-context'
if ($Enable) {
    [void][IO.Directory]::CreateDirectory($Root)
    if (![IO.File]::Exists($marker)) {
        [IO.File]::Open($marker, [IO.FileMode]::CreateNew).Dispose()
    }
    Write-Output "Enabled for new sharing sessions at $Root"
    return
}
if ($Disable) {
    if ([IO.File]::Exists($marker)) { Remove-Item -LiteralPath $marker }
    Write-Output 'Disabled for new sharing sessions. Existing records retain their expiry.'
    return
}
if ($ExportMedia -and !$Sequence) { throw 'Specify -Sequence for a single record to export.' }
if (![IO.Directory]::Exists($folder)) {
    Write-Output "No local execution records at $folder"
    return
}
$records = @(Get-ChildItem -LiteralPath $folder -Filter 'trace-*.cua' -File | ForEach-Object {
    if ($_.Name -match '^trace-(\d+-\d+-(\d+))\.(\d+)\.([a-z_0-9]+)\.cua$') {
        [pscustomobject]@{ Session = $Matches[1]; Seq = [long]$Matches[3]; Stage = $Matches[4]; File = $_ }
    }
})
if (!$records.Count) { Write-Output 'No local execution records.'; return }
$groups = $records | Group-Object Session | Sort-Object {
    ($_.Group | Sort-Object Seq -Descending)[0].File.LastWriteTimeUtc
} -Descending
if ($List) {
    foreach ($group in $groups) {
        $ordered = $group.Group | Sort-Object Seq
        [pscustomobject]@{Session = $group.Name; Start = $ordered[0].File.LastWriteTime
            Last = $ordered[-1].File.LastWriteTime; Records = $group.Count}
    }
    return
}
if (!$Session) { $Session = @($groups)[0].Name }
$selected = @($records | Where-Object {
    $_.Session -eq $Session -and (!$Stage -or $_.Stage -in $Stage) -and (!$Sequence -or $_.Seq -eq $Sequence)
} | Sort-Object Seq)
if (!$selected.Count) { throw 'No matching records for this session and filter.' }
Add-Type -AssemblyName System.Security
foreach ($entry in $selected) {
    try {
        $encrypted = [IO.File]::ReadAllBytes($entry.File.FullName)
        $compressed = [Security.Cryptography.ProtectedData]::Unprotect($encrypted, $null, 'CurrentUser')
        $stream = [IO.MemoryStream]::new($compressed)
        $gzip = [IO.Compression.GZipStream]::new($stream, [IO.Compression.CompressionMode]::Decompress)
        $reader = [IO.StreamReader]::new($gzip, [Text.Encoding]::UTF8)
        try { $record = $reader.ReadToEnd() | ConvertFrom-Json } finally { $reader.Dispose() }
        if ($record.seq -ne $entry.Seq -or $record.stage -ne $entry.Stage) { throw 'Unexpected record index' }
        for ($i = 0; $i -lt $record.data.media.Count; $i++) {
            $media = $record.data.media[$i]
            $comma = $media.IndexOf(',')
            $type = $media.Substring(0, $comma)
            $extension = switch ($type) {
                'data:image/jpeg;base64' { 'jpg' }
                'data:audio/wav;base64' { 'wav' }
                default { throw 'Unexpected media type' }
            }
            $record.data.media[$i] = "$type (use -Sequence $($entry.Seq) -ExportMedia to inspect)"
            if ($ExportMedia) {
                [void][IO.Directory]::CreateDirectory($ExportMedia)
                $file = Join-Path $ExportMedia "$($entry.Session)-$($entry.Seq)-$i.$extension"
                $bytes = [Convert]::FromBase64String($media.Substring($comma + 1))
                $out = [IO.File]::Open($file, [IO.FileMode]::CreateNew)
                try { $out.Write($bytes, 0, $bytes.Length) } finally { $out.Dispose() }
                $record.data.media[$i] = $file
            }
        }
        $record | ConvertTo-Json -Depth 48 -Compress
    } catch {
        Write-Warning "Could not read $($entry.File.Name) with this account or export its media ($($_.Exception.GetType().Name))."
        if ($Sequence) { throw }
    }
}
