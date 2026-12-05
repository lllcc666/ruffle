#Requires -Version 7.0
<#
.SYNOPSIS
Verifies and installs a local MoleHero Actions artifact without running it.
.DESCRIPTION
Accepts the downloaded flat ZIP or its exact two-file directory. The caller must
independently know the full recipe commit of the intended Actions run. The local
manifest is checked for consistency, not treated as a signature or attestation.
The installation is additive under this script's project. Do not use a project
or artifact location that an untrusted process can modify concurrently.
.EXAMPLE
./tools/install-actions-build.ps1 -Kind Native -Commit <40-hex-recipe-sha> -ArtifactPath 'D:\Downloads\native.zip'
.EXAMPLE
./tools/install-actions-build.ps1 -Kind WebView2 -Commit <40-hex-recipe-sha> -ArtifactPath 'D:\Downloads\webview2-artifact'
#>
[CmdletBinding(PositionalBinding = $false)]
param(
    [ValidateSet('Native', 'WebView2')][string]$Kind,
    [ValidatePattern('\A[0-9a-fA-F]{40}\z')][string]$Commit,
    [ValidateNotNullOrEmpty()][string]$ArtifactPath
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
Set-StrictMode -Version Latest

# Baseline: the pinned molehero Windows x64 Actions recipes. Acceptance: a matched
# artifact is published as one directory; invalid or differing bytes are not installed.
if (-not $PSBoundParameters.ContainsKey('Kind') -or -not $PSBoundParameters.ContainsKey('Commit') -or
    -not $PSBoundParameters.ContainsKey('ArtifactPath')) {
    throw 'Specify -Kind Native or WebView2, -Commit with the full recipe SHA, and -ArtifactPath with a local ZIP or directory.'
}
if (-not $IsWindows -or $PWD.Provider.Name -ne 'FileSystem') {
    throw 'Use PowerShell 7 on Windows from a file-system location to install these artifacts.'
}

if ($Commit -cnotmatch '\A[0-9a-fA-F]{40}\z') { throw 'Commit must be a full 40-digit hexadecimal recipe SHA.' }
$commit = $Commit.ToLowerInvariant()
$isNative = [string]::Equals($Kind, 'Native', [StringComparison]::OrdinalIgnoreCase)
if ($isNative) {
    $kindName = 'native'
    $exeName = 'ruffle-molehero-native-v0.8.0-win64.exe'
    $manifestName = 'native-build-provenance.txt'
} elseif ([string]::Equals($Kind, 'WebView2', [StringComparison]::OrdinalIgnoreCase)) {
    $kindName = 'webview2'
    $exeName = 'MoleHero-WebView2.exe'
    $manifestName = 'webview2-build-provenance.txt'
} else { throw 'Kind must be Native or WebView2.' }
$maxExeBytes = 256MB
$maxManifestBytes = 64KB
$maxZipBytes = $maxExeBytes + $maxManifestBytes + 1MB

function Get-LocalFullPath([string]$Path, [string]$BasePath) {
    if ([string]::IsNullOrWhiteSpace($Path)) { throw 'Give an explicit artifact path.' }
    $candidate = $Path.Replace('/', '\')
    if ($candidate -cnotmatch '\A[A-Za-z]:\\') {
        if ($candidate -cmatch '\A\\|:') { throw 'Only local drive paths and file-system-relative paths are allowed.' }
        $candidate = [IO.Path]::Combine($BasePath, $candidate)
    }
    # Resolve components lexically before probing the filesystem; do not expand
    # short names or follow a reparse point during normalization.
    if ($candidate -cnotmatch '\A[A-Za-z]:\\[^:<>"|?*\x00-\x1f]*\z') { throw 'Not an ordinary local drive path.' }
    $root = $candidate.Substring(0, 3)
    $segments = [Collections.Generic.List[string]]::new()
    foreach ($part in $candidate.Substring(3).Split([char]'\')) {
        if ($part -ceq '' -or $part -ceq '.') { continue }
        if ($part -ceq '..') {
            if ($segments.Count -eq 0) { throw 'Path traverses above its drive root.' }
            $segments.RemoveAt($segments.Count - 1)
            continue
        }
        if ($part.EndsWith(' ', [StringComparison]::Ordinal) -or $part.EndsWith('.', [StringComparison]::Ordinal) -or
            $part -imatch '\A(?:CON(?:IN\$|OUT\$)?|PRN|AUX|NUL|(?:COM|LPT)[0-9\u00b9\u00b2\u00b3]) *(?:\.|\z)') {
            throw 'DOS device names or ambiguous trailing space/dot path components are not allowed.'
        }
        $segments.Add($part)
    }
    $drive = [IO.DriveInfo]::new($root)
    if ($drive.DriveType -notin @([IO.DriveType]::Fixed, [IO.DriveType]::Removable, [IO.DriveType]::Ram)) {
        throw "Not a supported local drive: $($drive.Name)"
    }
    return $root + ($segments -join '\')
}

function Get-PlainItemType([string]$Path) {
    try { $attributes = [IO.File]::GetAttributes($Path) }
    catch [IO.FileNotFoundException], [IO.DirectoryNotFoundException] { return 'Missing' }
    if (($attributes -band ([IO.FileAttributes]::ReparsePoint -bor [IO.FileAttributes]::Device)) -ne 0) {
        throw "Reparse points and devices are not allowed: $Path"
    }
    if (($attributes -band [IO.FileAttributes]::Directory) -ne 0) { return 'Directory' }
    return 'File'
}

function Assert-PlainDirectory([string]$Path) {
    $ancestors = [Collections.Generic.Stack[string]]::new()
    for ($cursor = $Path; $cursor; $cursor = [IO.Path]::GetDirectoryName($cursor)) {
        $ancestors.Push($cursor)
    }
    foreach ($directory in $ancestors) {
        if ((Get-PlainItemType $directory) -cne 'Directory') {
            throw "Expected an existing ordinary directory: $directory"
        }
    }
}

function Open-PlainRead([string]$Path) {
    Assert-PlainDirectory ([IO.Path]::GetDirectoryName($Path))
    if ((Get-PlainItemType $Path) -cne 'File') { throw "Expected an ordinary file: $Path" }
    return [IO.File]::OpenRead($Path)
}

function New-ExpectedNames {
    $names = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    [void]$names.Add($exeName)
    [void]$names.Add($manifestName)
    # Return the set as a set; PowerShell would otherwise enumerate it.
    return ,$names
}

function Assert-FlatDirectory([string]$Path) {
    Assert-PlainDirectory $Path
    $names = New-ExpectedNames
    foreach ($item in [IO.Directory]::EnumerateFileSystemEntries($Path)) {
        if (-not $names.Remove([IO.Path]::GetFileName($item)) -or (Get-PlainItemType $item) -cne 'File') {
            throw "Directory must contain only $exeName and $manifestName as ordinary files: $Path"
        }
    }
    if ($names.Count -ne 0) { throw "Directory is missing required artifact files: $Path" }
}

function Ensure-PlainDirectory([string]$Path) {
    Assert-PlainDirectory ([IO.Path]::GetDirectoryName($Path))
    if ((Get-PlainItemType $Path) -ceq 'Missing') { [void][IO.Directory]::CreateDirectory($Path) }
    Assert-PlainDirectory $Path
}

function Assert-BoundedZip([IO.Stream]$Stream) {
    # Bound central-directory parsing before ZipArchive allocates its entry list.
    # The small Actions ZIP is single-disk, non-ZIP64, with no archive comment.
    if ($Stream.Length -lt 22 -or $Stream.Length -gt $maxZipBytes) { throw 'ZIP length out of bounds.' }
    $footer = $Stream.Length - 22
    $reader = [IO.BinaryReader]::new($Stream, [Text.Encoding]::UTF8, $true)
    try {
        if ($reader.ReadUInt32() -ne 0x04034B50) { throw 'Expected a ZIP local file header.' }
        $Stream.Position = $footer
        if ($reader.ReadUInt32() -ne 0x06054B50 -or $reader.ReadUInt16() -ne 0 -or
            $reader.ReadUInt16() -ne 0 -or $reader.ReadUInt16() -ne 2 -or $reader.ReadUInt16() -ne 2) {
            throw 'Expected an ordinary single-disk ZIP with exactly two entries.'
        }
        $directoryBytes = $reader.ReadUInt32()
        $directoryOffset = $reader.ReadUInt32()
        if ($reader.ReadUInt16() -ne 0 -or $directoryBytes -lt 92 -or $directoryBytes -gt 64KB -or
            ([long]$directoryOffset + $directoryBytes) -ne $footer) {
            throw 'ZIP central-directory bounds or archive comment are invalid.'
        }
    } finally { $reader.Dispose() }
    $Stream.Position = 0
}

function Read-ExactBytes([IO.Stream]$Source, [byte[]]$Buffer, [int]$Count) {
    for ($offset = 0; $offset -lt $Count; $offset += $read) {
        $read = $Source.Read($Buffer, $offset, $Count - $offset)
        if ($read -le 0) { throw 'An artifact file ended before its declared length.' }
    }
}

function Copy-ExactBytes([IO.Stream]$Source, [IO.Stream]$Destination, [long]$Length) {
    $buffer = [byte[]]::new(64KB)
    for ($remaining = $Length; $remaining -gt 0; $remaining -= $count) {
        $count = [int][Math]::Min([long]$buffer.Length, $remaining)
        Read-ExactBytes $Source $buffer $count
        $Destination.Write($buffer, 0, $count)
    }
    if ($Source.ReadByte() -ne -1) { throw 'Executable data exceeds its declared length.' }
}

function Assert-Field([Collections.Generic.Dictionary[string,string]]$Fields, [string]$Name, [string]$Expected) {
    if (-not $Fields.ContainsKey($Name) -or -not [string]::Equals($Fields[$Name], $Expected, [StringComparison]::Ordinal)) {
        throw "Provenance must declare $Name=$Expected."
    }
}

function Read-ExpectedDigest([byte[]]$Bytes, [long]$ExeLength) {
    $text = [Text.UTF8Encoding]::new($false, $true).GetString($Bytes)
    if ($text.Length -gt 0 -and $text[0] -eq [char]0xFEFF) { $text = $text.Substring(1) }
    $fields = [Collections.Generic.Dictionary[string,string]]::new([StringComparer]::Ordinal)
    foreach ($line in ($text -split '\r?\n')) {
        if ($line.Length -eq 0) { continue }
        if ($line -cnotmatch '\A([a-z][a-z0-9-]*)=([^\p{Cc}]*)\z') { throw 'Invalid provenance key/value line.' }
        if (-not $fields.TryAdd($Matches[1], $Matches[2])) { throw "Duplicate provenance field: $($Matches[1])" }
    }
    Assert-Field $fields 'recipe' 'lllcc666/ruffle@refs/heads/molehero'
    Assert-Field $fields 'recipe-commit' $commit
    Assert-Field $fields 'upstream-commit' 'cd4cb8f45f144d5a9209f496ee09b60ad136b5b3'
    Assert-Field $fields 'target' 'x86_64-pc-windows-msvc'
    Assert-Field $fields 'executable' $exeName
    if ($isNative -or $fields.ContainsKey('upstream')) {
        Assert-Field $fields 'upstream' 'https://github.com/ruffle-rs/ruffle.git'
    }
    if ($isNative -or $fields.ContainsKey('upstream-tag')) { Assert-Field $fields 'upstream-tag' 'v0.8.0' }
    if ($isNative -or $fields.ContainsKey('executable-machine')) {
        Assert-Field $fields 'executable-machine' 'AMD64 PE (0x8664)'
    }
    if (-not $fields.ContainsKey('run') -or $fields['run'] -cnotmatch '\A[1-9][0-9]*/[1-9][0-9]*\z') {
        throw 'Provenance must declare run as positive run-id/attempt.'
    }
    # Earlier native recipes did not record executable-bytes; size is still bounded
    # and checked against the source stream/ZIP entry and SHA-256 in that case.
    if (-not $isNative -or $fields.ContainsKey('executable-bytes')) {
        if (-not $fields.ContainsKey('executable-bytes') -or
            $fields['executable-bytes'] -cnotmatch '\A[1-9][0-9]{0,8}\z' -or
            [long]$fields['executable-bytes'] -ne $ExeLength) {
            throw 'Provenance executable-bytes does not match the input length.'
        }
    }
    if (-not $fields.ContainsKey('executable-sha256') -or $fields['executable-sha256'] -cnotmatch '\A[0-9a-fA-F]{64}\z') {
        throw 'Provenance must declare a 64-digit executable-sha256.'
    }
    return $fields['executable-sha256'].ToLowerInvariant()
}

function Assert-Executable([string]$Path, [long]$Length, [string]$ExpectedDigest) {
    $reader = [IO.BinaryReader]::new((Open-PlainRead $Path))
    try {
        $stream = $reader.BaseStream
        if ($stream.Length -ne $Length -or $Length -lt 64 -or $reader.ReadUInt16() -ne 0x5A4D) {
            throw 'Executable length or MZ signature is invalid.'
        }
        $stream.Position = 0x3C
        $pe = $reader.ReadInt32()
        if ($pe -lt 64 -or $pe -gt ($Length - 26)) { throw 'Executable PE offset is out of bounds.' }
        $stream.Position = $pe
        if ($reader.ReadUInt32() -ne 0x00004550 -or $reader.ReadUInt16() -ne 0x8664) {
            throw 'Executable is not AMD64 PE.'
        }
        $sections = $reader.ReadUInt16()
        $stream.Position = [long]$pe + 20
        $optionalBytes = $reader.ReadUInt16()
        $characteristics = $reader.ReadUInt16()
        if ($sections -lt 1 -or $sections -gt 96 -or $optionalBytes -lt 112 -or
            ([long]$pe + 24 + $optionalBytes + 40 * $sections) -gt $Length -or
            ($characteristics -band 0x2002) -ne 0x0002 -or $reader.ReadUInt16() -ne 0x020B) {
            throw 'Expected a PE32+ executable image, not a DLL or truncated header.'
        }
        $stream.Position = 0
        $sha = [Security.Cryptography.SHA256]::Create()
        try { $digest = [BitConverter]::ToString($sha.ComputeHash($stream)).Replace('-', '').ToLowerInvariant() }
        finally { $sha.Dispose() }
        if ($digest -cne $ExpectedDigest) { throw 'Executable SHA-256 does not match provenance.' }
    } finally { $reader.Dispose() }
}

function Test-SameBytes([string]$First, [string]$Second) {
    $a = Open-PlainRead $First
    try {
        $b = Open-PlainRead $Second
        try {
            if ($a.Length -ne $b.Length) { return $false }
            $aBuffer = [byte[]]::new(16KB)
            $bBuffer = [byte[]]::new(16KB)
            for ($remaining = $a.Length; $remaining -gt 0; $remaining -= $count) {
                $count = [int][Math]::Min([long]$aBuffer.Length, $remaining)
                Read-ExactBytes $a $aBuffer $count
                Read-ExactBytes $b $bBuffer $count
                # Base64 is a lossless byte encoding; compare ordinally, not by hash or collation.
                if (-not [string]::Equals([Convert]::ToBase64String($aBuffer, 0, $count),
                    [Convert]::ToBase64String($bBuffer, 0, $count), [StringComparison]::Ordinal)) {
                    return $false
                }
            }
            return $true
        } finally { $b.Dispose() }
    } finally { $a.Dispose() }
}

$cwd = $PWD.ProviderPath
$toolsRoot = Get-LocalFullPath $PSScriptRoot $cwd
$project = [IO.Path]::GetDirectoryName($toolsRoot)
Assert-PlainDirectory $toolsRoot
if ([IO.Path]::GetFileName($toolsRoot) -ine 'tools' -or
    (Get-PlainItemType $PSCommandPath) -cne 'File' -or
    (Get-PlainItemType ([IO.Path]::Combine($project, 'AGENTS.md'))) -cne 'File' -or
    (Get-PlainItemType ([IO.Path]::Combine($toolsRoot, 'build-ruffle-native.ps1'))) -cne 'File') {
    throw 'Run this script from the checked project tools directory.'
}

$inputPath = Get-LocalFullPath $ArtifactPath $cwd
$inputParent = [IO.Path]::GetDirectoryName($inputPath)
if ($inputParent) { Assert-PlainDirectory $inputParent }
$inputType = Get-PlainItemType $inputPath
$zipStream = $zip = $manifestInput = $exeInput = $stage = $null
$ownedFiles = [Collections.Generic.List[string]]::new()
try {
    if ($inputType -ceq 'Directory') {
        Assert-FlatDirectory $inputPath
        $manifestInput = Open-PlainRead ([IO.Path]::Combine($inputPath, $manifestName))
        $exeInput = Open-PlainRead ([IO.Path]::Combine($inputPath, $exeName))
        $manifestLength = $manifestInput.Length
        $exeLength = $exeInput.Length
    } elseif ($inputType -ceq 'File' -and [string]::Equals([IO.Path]::GetExtension($inputPath), '.zip', [StringComparison]::OrdinalIgnoreCase)) {
        $zipStream = Open-PlainRead $inputPath
        Assert-BoundedZip $zipStream
        $zip = [IO.Compression.ZipArchive]::new($zipStream, [IO.Compression.ZipArchiveMode]::Read, $true)
        if ($zip.Entries.Count -ne 2) { throw 'ZIP must contain exactly two files.' }
        $names = New-ExpectedNames
        foreach ($entry in $zip.Entries) {
            # Exact flat names only. Check both DOS attributes and Unix file type.
            $attributes = $entry.ExternalAttributes
            $unixType = ($attributes -shr 28) -band 0xF
            if (-not $names.Remove($entry.FullName) -or ($attributes -band 0x458) -ne 0 -or $unixType -notin @(0, 8)) {
                throw 'ZIP has an unexpected name or a non-regular entry.'
            }
        }
        $manifestEntry = $zip.GetEntry($manifestName)
        $exeEntry = $zip.GetEntry($exeName)
        $manifestLength = $manifestEntry.Length
        $exeLength = $exeEntry.Length
    } else {
        throw 'ArtifactPath must identify a local ZIP file or the exact artifact directory.'
    }
    if ($manifestLength -lt 1 -or $manifestLength -gt $maxManifestBytes -or $exeLength -lt 64 -or $exeLength -gt $maxExeBytes) {
        throw 'Artifact length out of bounds (provenance max 64 KiB, executable max 256 MiB).'
    }

    if ($null -ne $zip) { $manifestInput = $manifestEntry.Open() }
    $manifest = [byte[]]::new([int]$manifestLength)
    Read-ExactBytes $manifestInput $manifest $manifest.Length
    if ($manifestInput.ReadByte() -ne -1) { throw 'Provenance data exceeds its declared length.' }
    $manifestInput.Dispose()
    $manifestInput = $null
    $expectedDigest = Read-ExpectedDigest $manifest $exeLength
    if ($null -ne $zip) { $exeInput = $exeEntry.Open() }

    $runtime = [IO.Path]::Combine($project, 'runtime')
    $kindRoot = [IO.Path]::Combine($runtime, $kindName)
    $destination = [IO.Path]::Combine($kindRoot, $commit)
    Ensure-PlainDirectory $runtime
    Ensure-PlainDirectory $kindRoot
    $temporary = [IO.Path]::Combine($kindRoot, ('.install-' + [Guid]::NewGuid().ToString('N')))
    if ((Get-PlainItemType $temporary) -cne 'Missing') { throw 'Staging path already exists.' }
    [void][IO.Directory]::CreateDirectory($temporary)
    $stage = $temporary
    Assert-PlainDirectory $stage

    $stagedExe = [IO.Path]::Combine($stage, $exeName)
    $output = [IO.File]::Open($stagedExe, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None)
    try {
        $ownedFiles.Add($stagedExe)
        Copy-ExactBytes $exeInput $output $exeLength
        $output.Flush($true)
    } finally { $output.Dispose() }
    Assert-Executable $stagedExe $exeLength $expectedDigest

    Assert-PlainDirectory $stage
    $stagedManifest = [IO.Path]::Combine($stage, $manifestName)
    $output = [IO.File]::Open($stagedManifest, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None)
    try {
        $ownedFiles.Add($stagedManifest)
        $output.Write($manifest, 0, $manifest.Length)
        $output.Flush($true)
    } finally { $output.Dispose() }

    Assert-FlatDirectory $stage
    if ((Get-PlainItemType $destination) -ceq 'Missing') {
        # Same-volume directory rename publishes both files and never replaces an existing path.
        try {
            [IO.Directory]::Move($stage, $destination)
            $stage = $null
        } catch [IO.IOException] {
            # A concurrent installer may have published first. Require identical bytes below.
            Assert-PlainDirectory $kindRoot
            if ((Get-PlainItemType $destination) -cne 'Directory') { throw }
        }
    }
    $status = 'Installed'
    if ($null -ne $stage) {
        Assert-FlatDirectory $destination
        if (-not (Test-SameBytes $stagedExe ([IO.Path]::Combine($destination, $exeName))) -or
            -not (Test-SameBytes $stagedManifest ([IO.Path]::Combine($destination, $manifestName)))) {
            throw "Refusing to overwrite an installation with different bytes: $destination"
        }
        $status = 'AlreadyInstalled'
    }
} finally {
    try {
        if ($null -ne $exeInput) { $exeInput.Dispose() }
        if ($null -ne $manifestInput) { $manifestInput.Dispose() }
        if ($null -ne $zip) { $zip.Dispose() }
        if ($null -ne $zipStream) { $zipStream.Dispose() }
    } finally {
        if ($null -ne $stage) {
            try {
                Assert-PlainDirectory $stage
                foreach ($file in $ownedFiles) {
                    if ((Get-PlainItemType $file) -ceq 'File') { [IO.File]::Delete($file) }
                }
                [IO.Directory]::Delete($stage, $false)
            } catch { Write-Warning "Could not remove staging directory '$stage': $($_.Exception.Message)" }
        }
    }
}

[pscustomobject]@{
    Status = $status
    Kind = $kindName
    RecipeCommit = $commit
    Executable = [IO.Path]::Combine($destination, $exeName)
    Provenance = [IO.Path]::Combine($destination, $manifestName)
    SHA256 = $expectedDigest
}
