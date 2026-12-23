# Deux Écho sur cette machine : l'un crée un écran virtuel et l'envoie, l'autre l'affiche. Puis on regarde l'image reçue.
param([string]$exe = "target\release\echo.exe", [int]$secondes = 25)
$ErrorActionPreference = "Continue"
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$d = "$pwd\essai"; New-Item -ItemType Directory -Force "$d\a", "$d\b" | Out-Null
$csc = "$env:WINDIR\Microsoft.NET\Framework64\v4.0.30319\csc.exe"
& $csc /nologo /target:exe /out:"$d\mire.exe" /r:System.Windows.Forms.dll /r:System.Drawing.dll .github\essai\mire.cs

function lancer($nom, $arguments, $reglages) {
  $env:ECHO_REGLAGES = "$d\$reglages"; $env:ECHO_CODE = "$d\code.txt"; $env:ECHO_PHOTOS = $d; $env:ECHO_SEANCES = 2
  Start-Process $exe $arguments -PassThru -NoNewWindow -RedirectStandardOutput "$d\$nom.txt" -RedirectStandardError "$d\$nom.err.txt"
}
function lire($nom) { "--- $nom"; Get-Content "$d\$nom.txt", "$d\$nom.err.txt" -Encoding UTF8 -ErrorAction SilentlyContinue | Select-Object -First 90 }
$echecs = 0
Remove-Item "$d\code.txt", "$d\photo*" -ErrorAction SilentlyContinue
# Un seul deuxième écran pour les deux séances, comme un portable qu'on laisse ouvert.
$ecran = lancer "ecran" "--essai-ecran $(2 * $secondes + 60)" "b"; $null = $ecran.Handle
Start-Sleep 2
foreach ($tour in 1, 2) {
  "=== séance $tour"
  $mire = Start-Process "$d\mire.exe" "$($secondes + 20)" -PassThru -NoNewWindow -RedirectStandardOutput "$d\mire$tour.txt"
  # La deuxième fois, les deux PC se connaissent déjà : aucun code.
  # Et le réseau lâche trois secondes : l'écran virtuel et la fenêtre doivent rester en place.
  if ($tour -eq 2) { $env:ECHO_ID = (Get-Content "$d\b\reglages.json" | ConvertFrom-Json).id; $env:ECHO_COUPURE = 11 }
  $principal = lancer "principal$tour" "--essai-principal $secondes" "a"; $null = $principal.Handle
  if (-not $principal.WaitForExit(($secondes + 20) * 1000)) { "ÉCHEC | l'ordinateur principal ne s'arrête pas"; $principal.Kill(); $echecs++ }
  if (-not $mire.HasExited) { $mire.Kill() }
  lire "principal$tour"; lire "mire$tour"
  "code de sortie : $($principal.ExitCode)"
  if ($principal.ExitCode) { $echecs++ }
  Start-Sleep 2
}
if (-not $ecran.WaitForExit(20000)) { "ÉCHEC | le deuxième écran ne s'arrête pas"; $ecran.Kill(); $echecs++ }
lire "ecran"
$jb = Get-Content "$d\b\journal.txt" -Encoding UTF8; $p2 = Get-Content "$d\principal2.txt" -Encoding UTF8
"fenêtres ouvertes : $(@($jb | Select-String 'fenêtre ouverte').Count), reprises : $(@($jb | Select-String 'liaison reprise').Count)"
if (@($jb | Select-String 'fenêtre ouverte').Count -ne 2 -or @($jb | Select-String 'liaison reprise').Count -ne 1) { "ÉCHEC | la coupure a refait la fenêtre, ou n'a pas été rattrapée"; $echecs++ }
if (-not ($p2 | Select-String 'pendant la coupure.*active: true')) { "ÉCHEC | l'écran virtuel a disparu pendant la coupure"; $echecs++ }
"code de sortie : $($ecran.ExitCode)"
if ($ecran.ExitCode) { $echecs++ }

foreach ($tour in 1, 2) {
  Add-Type -AssemblyName System.Drawing
  if (Test-Path "$d\photo$tour.bmp") {
    $i = [Drawing.Bitmap]::FromFile("$d\photo$tour.bmp")
    $i.Save("$d\photo$tour.png", [Drawing.Imaging.ImageFormat]::Png)
    "séance $tour, image reçue : $($i.Width) × $($i.Height)"
    $bandes = @(255,0,0), @(0,255,0), @(0,0,255), @(255,255,255), @(0,0,0), @(128,128,128), @(165,176,255), @(255,160,40)
    for ($k = 0; $k -lt 8; $k++) {
      $p = $i.GetPixel([int]($i.Width * ($k + 0.5) / 8), [int]($i.Height / 3)); $v = $bandes[$k]
      $e = [Math]::Max([Math]::Max([Math]::Abs($p.R - $v[0]), [Math]::Abs($p.G - $v[1])), [Math]::Abs($p.B - $v[2]))
      "bande $k : attendu $($v -join ','), reçu $($p.R),$($p.G),$($p.B), écart $e"
      if ($e -gt 6) { "ÉCHEC | couleur"; $echecs++ }
    }
    # La souris est posée au milieu de la bande noire : ses pixels clairs doivent s'y voir.
    $cx = [int]($i.Width * 9 / 16); $cy = [int]($i.Height / 2); $clairs = 0
    for ($x = -4; $x -lt 40; $x += 2) { for ($y = -4; $y -lt 40; $y += 2) { if ($i.GetPixel($cx + $x, $cy + $y).GetBrightness() -gt 0.4) { $clairs++ } } }
    "souris : $clairs points clairs"
    # Ces machines n'ont pas de souris : si Windows cache le curseur, il n'y a rien à vérifier.
    if (Select-String -Quiet "curseur caché" "$d\mire$tour.txt" -Encoding utf8) { "souris : cachée par Windows, invérifiable ici" }
    elseif ($clairs -lt 10 -or $clairs -gt 300) { "ÉCHEC | souris"; $echecs++ }
    # Une petite copie dans le journal, pour voir l'image sans la télécharger.
    $petite = New-Object Drawing.Bitmap 480, 270; $g = [Drawing.Graphics]::FromImage($petite); $g.DrawImage($i, 0, 0, 480, 270); $g.Dispose()
    $m = New-Object IO.MemoryStream; $petite.Save($m, [Drawing.Imaging.ImageFormat]::Jpeg)
    [Convert]::ToBase64String($m.ToArray()) -split '(.{300})' | Where-Object { $_ } | ForEach-Object { "PHOTO$tour|$_" }
    $i.Dispose()
  } else { "ÉCHEC | aucune image reçue"; $echecs++ }
}
"échecs : $echecs"
exit $echecs
