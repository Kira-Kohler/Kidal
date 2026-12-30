param(
    [Parameter(Mandatory)][string]$Sdk,
    [Parameter(Mandatory)][string]$OutputDirectory
)
$ErrorActionPreference = 'Stop'
$Sdk = (Resolve-Path -LiteralPath $Sdk).Path
$out = [IO.Path]::GetFullPath($OutputDirectory)
$headers = Join-Path $Sdk 'include'
$libraries = Join-Path $Sdk 'lib'
$modules = @('avcodec-62', 'avformat-62', 'avfilter-11', 'avutil-60', 'swresample-6', 'swscale-9')
foreach ($module in $modules) {
    if (-not (Test-Path -LiteralPath (Join-Path $Sdk "bin/$module.dll"))) {
        throw "Expected FFmpeg 8 shared library $module.dll"
    }
}
$vswhere = Join-Path ([Environment]::GetFolderPath('ProgramFilesX86')) 'Microsoft Visual Studio/Installer/vswhere.exe'
$install = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if (-not $install) { throw 'MSVC x64 build tools are required' }
Import-Module (Join-Path $install 'Common7/Tools/Microsoft.VisualStudio.DevShell.dll')
Enter-VsDevShell -VsInstallPath $install -SkipAutomaticLocation -DevCmdArguments '-arch=x64 -host_arch=x64' | Out-Null
$work = Join-Path ([IO.Path]::GetTempPath()) ("kidal-native-" + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force -Path $work, $out | Out-Null
Push-Location -LiteralPath $work
try {
    $sources = @('capture.cpp', 'capture_audio.cpp', 'capture_video.cpp') | ForEach-Object {Join-Path $PSScriptRoot $_}
    & cl.exe /nologo /std:c++17 /EHsc /O2 /MT /W4 /LD /utf-8 /DNOMINMAX "/external:I$headers" /external:W0 $sources /link "/LIBPATH:$libraries" avformat.lib avfilter.lib avcodec.lib avutil.lib swresample.lib swscale.lib /OUT:kidal_capture.dll
    if ($LASTEXITCODE -ne 0) { throw 'Could not build the capture engine' }
    foreach ($module in $modules) {
        $binary = Join-Path $Sdk "bin/$module.dll"
        $destination = Join-Path $out "$module.dll"
        if (-not (Test-Path -LiteralPath $destination) -or (Get-FileHash -LiteralPath $destination).Hash -ne (Get-FileHash -LiteralPath $binary).Hash) {
            Copy-Item -LiteralPath $binary -Destination $destination -Force
        }
    }
    Copy-Item -LiteralPath (Join-Path $Sdk 'LICENSE.txt') -Destination (Join-Path $out 'COPYING.LGPLv3.txt') -Force
    Copy-Item -LiteralPath (Join-Path $work 'kidal_capture.dll') -Destination $out -Force
} finally {
    Pop-Location
    foreach ($name in @('capture.obj','capture_audio.obj','capture_video.obj','kidal_capture.dll','kidal_capture.lib','kidal_capture.exp','capture.lib','capture.exp')) {
        $item = Join-Path $work $name
        if (Test-Path -LiteralPath $item -PathType Leaf) { Remove-Item -LiteralPath $item }
    }
    if (-not (Get-ChildItem -LiteralPath $work -Force)) { Remove-Item -LiteralPath $work }
}
