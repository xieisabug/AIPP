# Enter the sending-only credential interactively. Stage only, no restart and no public signup.
param(
    [Parameter(Mandatory)][ValidatePattern('^[\w.]+@[\w.-]+$')][string]$SshHost,
    [Parameter(Mandatory)][ValidatePattern('^(?:[a-z0-9-]+\.)+[a-z]{2,63}$')][string]$SyncDomain,
    [Parameter(Mandatory)][ValidatePattern('^[a-z0-9._+-]+@(?:[a-z0-9-]+\.)+[a-z]{2,63}$')][string]$FromAddress
)
$ErrorActionPreference = 'Stop'
$secret = Read-Host 'Resend API Key (Sending access only)' -AsSecureString
$ptr = [Runtime.InteropServices.Marshal]::SecureStringToBSTR($secret)
try {
    $key = [Runtime.InteropServices.Marshal]::PtrToStringBSTR($ptr)
    if ($key -cnotmatch '^re_[A-Za-z0-9_-]{12,160}$') {throw 'Invalid key format'}
    $content = @(
        "AIPP_SYNC_BASE_URL=https://$SyncDomain",
        "AIPP_SYNC_MAIL_FROM=AIPP <$FromAddress>",
        "AIPP_SYNC_RESEND_KEY=$key",
        'AIPP_SYNC_PUBLIC_REGISTRATION=false'
    ) -join [char]10
    $remote = @'
import os, pathlib, sys, tempfile
os.umask(0o077)
folder=pathlib.Path.home()/'aipp'/'member-sync'
if folder.resolve()!=folder or folder.stat().st_uid!=os.getuid():raise RuntimeError('invalid directory')
data=sys.stdin.buffer.read(4096).strip()
if not data.startswith(b'AIPP_SYNC_BASE_URL=https://') or len(data.splitlines())!=4:raise RuntimeError('invalid config')
with tempfile.NamedTemporaryFile(dir=folder,delete=False) as f:
    f.write(data+b'\n')
os.replace(f.name,folder/'mail.pending.env')
print('Staged privately. Registration remains closed.')
'@
    $code = [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes($remote))
    $content | ssh -o BatchMode=yes -o StrictHostKeyChecking=yes $SshHost "python3 -c 'import base64;exec(base64.b64decode(`"$code`"))'"
    if ($LASTEXITCODE -ne 0) {throw 'SSH failed'}
} finally {
    [Runtime.InteropServices.Marshal]::ZeroFreeBSTR($ptr)
    $secret.Dispose()
    $key = $null
    $content = $null
}
