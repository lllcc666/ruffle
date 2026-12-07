#Requires -Version 7.0
[CmdletBinding(PositionalBinding = $false)]
param([Parameter(Mandatory)][string]$Exe, [Parameter(Mandatory)][string]$RuntimeExe, [ValidatePattern('^[0-9a-fA-F]{64}$')][string]$RuntimeSha256, [Parameter(Mandatory)][string]$RuntimeLicense, [Parameter(Mandatory)][string]$UiHtml, [Parameter(Mandatory)][string]$WebLicense, [Parameter(Mandatory)][string]$WebNotice)
$ErrorActionPreference = 'Stop'; Set-StrictMode -Version Latest
if (-not ('MoleHeroRes.Native' -as [type])) {
    Add-Type -Namespace MoleHeroRes -Name Native -MemberDefinition @'
[DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)] public static extern IntPtr LoadLibraryExW(string path, IntPtr file, uint flags);
[DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)] public static extern IntPtr FindResourceW(IntPtr module, IntPtr name, IntPtr type);
[DllImport("kernel32.dll", SetLastError = true)] public static extern uint SizeofResource(IntPtr module, IntPtr resource);
[DllImport("kernel32.dll", SetLastError = true)] public static extern IntPtr LoadResource(IntPtr module, IntPtr resource);
[DllImport("kernel32.dll", SetLastError = true)] public static extern IntPtr LockResource(IntPtr data);
[DllImport("kernel32.dll", SetLastError = true)] public static extern bool FreeLibrary(IntPtr module);
'@
}
$checks = @(@{Id=1001;Name='runtime executable';Path=$RuntimeExe}, @{Id=1002;Name='runtime license';Path=$RuntimeLicense}, @{Id=1003;Name='desktop ui html';Path=$UiHtml}, @{Id=1004;Name='webview2 license';Path=$WebLicense}, @{Id=1005;Name='webview2 notice';Path=$WebNotice})
$exePath = (Resolve-Path -LiteralPath $Exe).Path; Write-Output "checking $exePath"
$module = [MoleHeroRes.Native]::LoadLibraryExW($exePath, [IntPtr]::Zero, 2)
if ($module -eq [IntPtr]::Zero) { throw 'Could not load the executable as a data file.' }
$sha = [Security.Cryptography.SHA256]::Create()
try {
    $failed = 0
    foreach ($c in $checks) {
        $info = [MoleHeroRes.Native]::FindResourceW($module, [IntPtr]::new($c.Id), [IntPtr]::new(10))
        if ($info -eq [IntPtr]::Zero) { throw "RCDATA resource $($c.Id) was not found." }
        $size = [int][MoleHeroRes.Native]::SizeofResource($module, $info)
        $ptr = [MoleHeroRes.Native]::LockResource([MoleHeroRes.Native]::LoadResource($module, $info))
        if ($size -le 0 -or $ptr -eq [IntPtr]::Zero) { throw "RCDATA resource $($c.Id) could not be read." }
        $bytes = [byte[]]::new($size); [Runtime.InteropServices.Marshal]::Copy($ptr, $bytes, 0, $size)
        $embedded = [BitConverter]::ToString($sha.ComputeHash($bytes)).Replace('-', '').ToLowerInvariant()
        $source = if ($c.Id -eq 1001 -and $RuntimeSha256) { $RuntimeSha256.ToLowerInvariant() } else { (Get-FileHash -LiteralPath $c.Path -Algorithm SHA256).Hash.ToLowerInvariant() }
        if ($embedded -ceq $source) { Write-Output "resource $($c.Id) ($($c.Name)) ok sha256=$embedded" }
        else { $failed++; Write-Output "resource $($c.Id) ($($c.Name)) MISMATCH embedded=$embedded source=$source" }
    }
    if ($failed -ne 0) { throw "$failed embedded resource(s) did not match their inputs." }
    Write-Output 'all embedded resources match their inputs'
} finally { $sha.Dispose(); [void][MoleHeroRes.Native]::FreeLibrary($module) }
