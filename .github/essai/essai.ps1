# Deux Écho sur cette machine : l'un crée un écran virtuel et l'envoie, l'autre l'affiche. Puis on regarde l'image reçue.
param([string]$exe = "target\release\echo.exe", [int]$secondes = 25)
$ErrorActionPreference = "Continue"
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$d = "$pwd\essai"; New-Item -ItemType Directory -Force "$d\a", "$d\b" | Out-Null
$csc = "$env:WINDIR\Microsoft.NET\Framework64\v4.0.30319\csc.exe"
& $csc /nologo /target:exe /out:"$d\mire.exe" /r:System.Windows.Forms.dll /r:System.Drawing.dll .github\essai\mire.cs

function lancer($nom, $arguments, $reglages) {
  $env:ECHO_REGLAGES = "$d\$reglages"; $env:ECHO_CODE = "$d\code.txt"; $env:ECHO_PHOTO = "$d\photo.bmp"
  Start-Process $exe $arguments -PassThru -NoNewWindow -RedirectStandardOutput "$d\$nom.txt" -RedirectStandardError "$d\$nom.err.txt"
}
$echecs = 0
foreach ($tour in 1, 2) {
  "=== séance $tour"
  Remove-Item "$d\code.txt", "$d\photo.bmp" -ErrorAction SilentlyContinue
  $ecran = lancer "ecran$tour" "--essai-ecran $($secondes + 25)" "b"; $null = $ecran.Handle
  Start-Sleep 2
  $mire = Start-Process "$d\mire.exe" "$($secondes + 20)" -PassThru -NoNewWindow -RedirectStandardOutput "$d\mire$tour.txt"
  # La deuxième fois, les deux PC se connaissent déjà : aucun code.
  if ($tour -eq 2) { $env:ECHO_ID = (Get-Content "$d\b\reglages.json" | ConvertFrom-Json).id }
  $principal = lancer "principal$tour" "--essai-principal $secondes" "a"; $null = $principal.Handle
  if (-not $principal.WaitForExit(($secondes + 20) * 1000)) { "ÉCHEC | l'ordinateur principal ne s'arrête pas"; $principal.Kill(); $echecs++ }
  if (-not $ecran.WaitForExit(20000)) { "ÉCHEC | le deuxième écran ne s'arrête pas"; $ecran.Kill(); $echecs++ }
  if (-not $mire.HasExited) { $mire.Kill() }
  foreach ($f in "principal$tour", "ecran$tour", "mire$tour") { "--- $f"; Get-Content "$d\$f.txt", "$d\$f.err.txt" -Encoding UTF8 -ErrorAction SilentlyContinue | Select-Object -First 60 }
  "codes de sortie : principal $($principal.ExitCode), écran $($ecran.ExitCode)"
  if ($principal.ExitCode -or $ecran.ExitCode) { $echecs++ }

  Add-Type -AssemblyName System.Drawing
  if (Test-Path "$d\photo.bmp") {
    $i = [Drawing.Bitmap]::FromFile("$d\photo.bmp")
    $i.Save("$d\photo$tour.png", [Drawing.Imaging.ImageFormat]::Png)
    "image reçue : $($i.Width) × $($i.Height)"
    $bandes = @(255,0,0), @(0,255,0), @(0,0,255), @(255,255,255), @(0,0,0), @(128,128,128), @(165,176,255), @(255,160,40)
    for ($k = 0; $k -lt 8; $k++) {
      $p = $i.GetPixel([int]($i.Width * ($k + 0.5) / 8), [int]($i.Height / 3)); $v = $bandes[$k]
      $e = [Math]::Max([Math]::Max([Math]::Abs($p.R - $v[0]), [Math]::Abs($p.G - $v[1])), [Math]::Abs($p.B - $v[2]))
      "bande $k : attendu $($v -join ','), reçu $($p.R),$($p.G),$($p.B), écart $e"
      if ($e -gt 6) { "ÉCHEC | couleur"; $echecs++ }
    }
    $i.Dispose()
  } else { "ÉCHEC | aucune image reçue"; $echecs++ }
}
"échecs : $echecs"
exit $echecs
