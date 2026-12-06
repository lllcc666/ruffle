#Requires -Version 7.0
[CmdletBinding(PositionalBinding = $false)]
param(
    [Parameter(Mandatory = $true)][string]$Exe,
    [Parameter(Mandatory = $true)][string]$RuntimeExe,
    [Parameter(Mandatory = $true)][string]$RuntimeLicense,
    [Parameter(Mandatory = $true)][string]$UiHtml,
    [Parameter(Mandatory = $true)][string]$WebLicense,
    [Parameter(Mandatory = $true)][string]$WebNotice
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

Add-Type -Namespace MoleHeroRes -Name Native -MemberDefinition @'
[DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
public static extern IntPtr LoadLibraryExW(string path, IntPtr file, uint flags);
[DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
public static extern IntPtr FindResourceW(IntPtr module, IntPtr name, IntPtr type);
[DllImport("kernel32.dll", SetLastError = true)]
public static extern uint SizeofResource(IntPtr module, IntPtr resource);
[DllImport("kernel32.dll", SetLastError = true)]
public static extern IntPtr LoadResource(IntPtr module, IntPtr resource);
[DllImport("kernel32.dll", SetLastError = true)]
public static extern IntPtr LockResource(IntPtr data);
[DllImport("kernel32.dll", SetLastError = true)]
public static extern bool FreeLibrary(IntPtr module);
'@

function Get-ResourceSha256 {
    param([IntPtr]$Module, [int]$Id)
    $name = [IntPtr]::new($Id)
    $type = [IntPtr]::new(10)
    $info = [MoleHeroRes.Native]::FindResourceW($Module, $name, $type)
    if ($info -eq [IntPtr]::Zero) { throw "RCDATA resource $Id was not found." }
    $size = [MoleHeroRes.Native]::SizeofResource($Module, $info)
    if ($size -eq 0) { throw "RCDATA resource $Id is empty." }
    $handle = [MoleHeroRes.Native]::LoadResource($Module, $info)
    $pointer = [MoleHeroRes.Native]::LockResource($handle)
    if ($pointer -eq [IntPtr]::Zero) { throw "RCDATA resource $Id could not be locked." }
    $bytes = New-Object 'byte[]' ([int]$size)
    [System.Runtime.InteropServices.Marshal]::Copy($pointer, $bytes, 0, [int]$size)
    $algorithm = [System.Security.Cryptography.SHA256]::Create()
    try { $digest = $algorithm.ComputeHash($bytes) } finally { $algorithm.Dispose() }
    return ([System.BitConverter]::ToString($digest)).Replace('-', '').ToLowerInvariant()
}

$checks = @(
    (New-Object psobject -Property @{ Id = 1001; Name = 'runtime executable'; Path = $RuntimeExe }),
    (New-Object psobject -Property @{ Id = 1002; Name = 'runtime license'; Path = $RuntimeLicense }),
    (New-Object psobject -Property @{ Id = 1003; Name = 'desktop ui html'; Path = $UiHtml }),
    (New-Object psobject -Property @{ Id = 1004; Name = 'webview2 license'; Path = $WebLicense }),
    (New-Object psobject -Property @{ Id = 1005; Name = 'webview2 notice'; Path = $WebNotice })
)

$exePath = (Resolve-Path -LiteralPath $Exe).Path
Write-Output "checking $exePath"
$module = [MoleHeroRes.Native]::LoadLibraryExW($exePath, [IntPtr]::Zero, 0x00000002)
if ($module -eq [IntPtr]::Zero) { throw "Could not load the executable as a data file." }
try {
    $failed = 0
    foreach ($check in $checks) {
        $embedded = Get-ResourceSha256 -Module $module -Id $check.Id
        $source = (Get-FileHash -LiteralPath $check.Path -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($embedded -ceq $source) {
            Write-Output ("resource {0} ({1}) ok sha256={2}" -f $check.Id, $check.Name, $embedded)
        } else {
            $failed = $failed + 1
            Write-Output ("resource {0} ({1}) MISMATCH embedded={2} source={3}" -f $check.Id, $check.Name, $embedded, $source)
        }
    }
    if ($failed -ne 0) { throw "$failed embedded resource(s) did not match their inputs." }
    Write-Output 'all embedded resources match their inputs'
} finally {
    [void][MoleHeroRes.Native]::FreeLibrary($module)
}
