$ErrorActionPreference = 'Stop'
Set-Location -LiteralPath $PSScriptRoot
$cache = Join-Path $PSScriptRoot '.cache\voicestudio'
New-Item -ItemType Directory -Path $cache -Force | Out-Null
$installer = Join-Path $cache 'VoiceStudio-0.5.8-win-x64.exe'
$expected = '11238cb8b08ea38b9b4e8e3050cd950ee2a2d3af1856d54e5ce6fb877444ad34'
if (!(Test-Path -LiteralPath $installer)) {
    if (Get-Command gh -ErrorAction SilentlyContinue) {
        gh release download v0.5.8 --repo debpalash/VoiceStudio --pattern 'VoiceStudio-0.5.8-win-x64.exe' --dir $cache
        if ($LASTEXITCODE -ne 0) { throw 'VoiceStudio download failed.' }
    } else {
        Invoke-WebRequest -Uri 'https://github.com/debpalash/VoiceStudio/releases/download/v0.5.8/VoiceStudio-0.5.8-win-x64.exe' -OutFile $installer
    }
}
$actual = (Get-FileHash -LiteralPath $installer -Algorithm SHA256).Hash.ToLowerInvariant()
if ($actual -ne $expected) { throw 'VoiceStudio installer checksum mismatch.' }
$process = Start-Process -FilePath $installer -ArgumentList '/S' -WindowStyle Hidden -PassThru
$process.WaitForExit()
if ($process.ExitCode -ne 0) { throw "VoiceStudio installer exited: $($process.ExitCode)" }
Write-Output 'VoiceStudio installed. Open it once to install local speech models, then return to Jarvis.'
