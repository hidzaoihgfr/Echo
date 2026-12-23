# Écho installé comme par quelqu'un qui double-clique dessus : copie, raccourci, démarrage avec Windows, icône près de l'horloge,
# mise à jour, puis retrait complet.
param([string]$exe = "target\release\echo.exe")
$ErrorActionPreference = "Continue"
[Console]::OutputEncoding = [Text.Encoding]::UTF8
Add-Type @"
using System; using System.Collections.Generic; using System.Runtime.InteropServices; using System.Text;
public class Fen {
  [StructLayout(LayoutKind.Sequential)] public struct R { public int l, t, r, b; }
  delegate bool F(IntPtr h, IntPtr p);
  [DllImport("user32.dll")] static extern bool EnumWindows(F f, IntPtr p);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint p);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out R r);
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  static string T(Func<IntPtr, StringBuilder, int, int> f, IntPtr h) { var s = new StringBuilder(200); f(h, s, 200); return s.ToString(); }
  /// Fenêtre visible d'un programme, portant ce titre.
  public static IntPtr Visible(uint pid, string titre) { IntPtr x = IntPtr.Zero; EnumWindows((h, p) => { uint q; GetWindowThreadProcessId(h, out q); if (q == pid && IsWindowVisible(h) && T(GetWindowText, h) == titre) { x = h; return false; } return true; }, IntPtr.Zero); return x; }
  public static IntPtr Classe(string c) { IntPtr x = IntPtr.Zero; EnumWindows((h, p) => { if (T(GetClassName, h) == c) { x = h; return false; } return true; }, IntPtr.Zero); return x; }
}
"@
$echecs = 0
function verifier($quoi, $ok, $note = "") { if ($ok) { "ok | $quoi $note" } else { "ÉCHEC | $quoi $note"; $script:echecs++ } }
function attendre($secondes, $quoi) { for ($i = 0; $i -lt $secondes * 5; $i++) { $r = & $quoi; if ($r) { return $r }; Start-Sleep -Milliseconds 200 }; return $null }
$maison = "$env:LOCALAPPDATA\Programs\Echo"; $place = "$maison\Echo.exe"
$run = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"; $fiche = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Echo"
$raccourci = "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\Écho.lnk"
function tourne { @(Get-Process | Where-Object { $_.Path -eq $place }) }
function fenetre { $p = tourne; if ($p.Count) { $h = [Fen]::Visible($p[0].Id, "Écho"); if ($h -ne [IntPtr]::Zero) { $h } } }
Remove-Item Env:ECHO_* -ErrorAction SilentlyContinue

$tele = "$pwd\essai\telechargements"; New-Item -ItemType Directory -Force $tele | Out-Null
Copy-Item $exe "$tele\Echo.exe"
Start-Process "$tele\Echo.exe"
$h = attendre 30 { fenetre }
verifier "copié à sa place" (Test-Path $place)
verifier "un seul Écho, celui qui est installé" ((tourne).Count -eq 1 -and -not (Get-Process | Where-Object { $_.Path -eq "$tele\Echo.exe" }))
verifier "raccourci dans le menu Démarrer" (Test-Path $raccourci)
verifier "démarre avec Windows" ((Get-ItemProperty $run -ErrorAction SilentlyContinue).Echo -eq "`"$place`" --discret")
verifier "dans les applications installées" ((Get-ItemProperty $fiche -ErrorAction SilentlyContinue).DisplayName -eq "Écho") (Get-ItemProperty $fiche -ErrorAction SilentlyContinue).DisplayVersion
verifier "fenêtre ouverte" ($null -ne $h)
if ($h) {
  Start-Sleep 3
  Add-Type -AssemblyName System.Drawing
  $r = New-Object Fen+R; $null = [Fen]::GetWindowRect($h, [ref]$r); $b = New-Object Drawing.Bitmap ($r.r - $r.l), ($r.b - $r.t)
  $g = [Drawing.Graphics]::FromImage($b); $g.CopyFromScreen($r.l, $r.t, 0, 0, $b.Size); $g.Dispose()
  $m = New-Object IO.MemoryStream; $b.Save($m, [Drawing.Imaging.ImageFormat]::Jpeg)
  [Convert]::ToBase64String($m.ToArray()) -split '(.{300})' | Where-Object { $_ } | ForEach-Object { "PHOTO3|$_" }
  $id = (tourne)[0].Id
  $null = [Fen]::PostMessage($h, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero)
  Start-Sleep 3
  verifier "fenêtre fermée, Écho toujours là" ((tourne).Count -eq 1 -and -not (fenetre))
  verifier "icône près de l'horloge" ([Fen]::Classe("EchoZone") -ne [IntPtr]::Zero)
  $p = (tourne)[0]; $avant = $p.TotalProcessorTime.TotalMilliseconds; Start-Sleep 10; $p.Refresh()
  "au repos : $([Math]::Round($p.PrivateMemorySize64 / 1MB)) Mo, $([Math]::Round(($p.TotalProcessorTime.TotalMilliseconds - $avant) / 100, 2)) % d'un cœur"
  Start-Process $place
  verifier "relancé : la même fenêtre revient" ((attendre 15 { fenetre }) -and (tourne).Count -eq 1 -and (tourne)[0].Id -eq $id)
}
function quitter { $z = [Fen]::Classe("EchoZone"); if ($z -ne [IntPtr]::Zero) { $null = [Fen]::PostMessage($z, 0x8003, [IntPtr]::Zero, [IntPtr]::Zero) }; attendre 15 { (tourne).Count -eq 0 } }
verifier "quitter" (quitter)

# Mise à jour : le même programme, un peu plus long, annoncé sous un autre numéro.
$annonce = "$pwd\essai\annonce"; New-Item -ItemType Directory -Force $annonce | Out-Null
[IO.File]::WriteAllBytes("$annonce\Echo.exe", [IO.File]::ReadAllBytes($place) + [Text.Encoding]::ASCII.GetBytes("nouvelle version"))
$neuf = (Get-FileHash "$annonce\Echo.exe").Hash
@{ version = "9.9.9"; url = "https://github.com/hidzaoihgfr/echo/releases/download/v9.9.9/Echo.exe"; sha256 = $neuf } | ConvertTo-Json | Set-Content "$annonce\version.json" -Encoding utf8NoBOM
$env:ECHO_ANNONCE = $annonce
Start-Process $place "--discret"; Start-Sleep 5
verifier "démarrage discret, sans fenêtre" ((tourne).Count -eq 1 -and -not (fenetre))
$id = (tourne)[0].Id
$fait = attendre 75 { (Get-FileHash $place -ErrorAction SilentlyContinue).Hash -eq $neuf -and (tourne).Count -eq 1 -and (tourne)[0].Id -ne $id }
verifier "mise à jour en place, Écho relancé" $fait
Start-Sleep 12
verifier "ancienne version effacée" (-not (Test-Path "$maison\Echo.ancien.exe") -and -not (Test-Path "$maison\Echo.nouveau.exe"))
verifier "toujours sans fenêtre" (-not (fenetre))
$id = (tourne)[0].Id; Start-Sleep 45
verifier "ne se remet pas à jour en boucle" ((tourne).Count -eq 1 -and (tourne)[0].Id -eq $id)
Remove-Item Env:ECHO_ANNONCE

# Retrait, pilote compris.
$d = Start-Process $place "--desinstaller --discret" -PassThru; $null = $d.Handle
verifier "désinstallation finie" ($d.WaitForExit(60000)) "code $($d.ExitCode)"
Start-Sleep 6
verifier "plus rien de lancé" ((tourne).Count -eq 0)
verifier "dossier retiré" (-not (Test-Path $maison))
verifier "raccourci, démarrage et fiche retirés" (-not (Test-Path $raccourci) -and -not (Get-ItemProperty $run -ErrorAction SilentlyContinue).Echo -and -not (Test-Path $fiche))
verifier "réglages effacés" (-not (Test-Path "$env:APPDATA\Echo"))
verifier "écran virtuel retiré" (-not (Get-PnpDevice -Class Display -ErrorAction SilentlyContinue | Where-Object { $_.InstanceId -like "ROOT\DISPLAY*" -and $_.Status -eq "OK" }))
"échecs : $echecs"
exit $echecs
