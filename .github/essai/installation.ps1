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
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, int x, int y, int d, UIntPtr e);
  [DllImport("user32.dll")] static extern IntPtr LoadIcon(IntPtr m, IntPtr id);
  [DllImport("kernel32.dll", CharSet = CharSet.Unicode)] static extern IntPtr LoadLibraryEx(string f, IntPtr r, uint o);
  [DllImport("kernel32.dll")] static extern bool FreeLibrary(IntPtr m);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint p);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out R r);
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  static string T(Func<IntPtr, StringBuilder, int, int> f, IntPtr h) { var s = new StringBuilder(200); f(h, s, 200); return s.ToString(); }
  /// Fenêtre visible d'un programme, portant ce titre.
  public static IntPtr Visible(uint pid, string titre) { IntPtr x = IntPtr.Zero; EnumWindows((h, p) => { uint q; GetWindowThreadProcessId(h, out q); if (q == pid && IsWindowVisible(h) && T(GetWindowText, h) == titre) { x = h; return false; } return true; }, IntPtr.Zero); return x; }
  public static IntPtr Classe(string c) { return Classe(c, false); }
  public static IntPtr Classe(string c, bool vue) { IntPtr x = IntPtr.Zero; EnumWindows((h, p) => { if (T(GetClassName, h) == c && (!vue || IsWindowVisible(h))) { x = h; return false; } return true; }, IntPtr.Zero); return x; }
  /// L'icône que le programme montre près de l'horloge est bien dedans, sous le numéro 1.
  public static bool Icone(string f) { var m = LoadLibraryEx(f, IntPtr.Zero, 2); var ok = m != IntPtr.Zero && LoadIcon(m, (IntPtr)1) != IntPtr.Zero; if (m != IntPtr.Zero) FreeLibrary(m); return ok; }
}
"@
$echecs = 0
function verifier($quoi, $ok, $note = "") { if ($ok) { "ok | $quoi $note" } else { "ÉCHEC | $quoi $note"; $script:echecs++ } }
function attendre($secondes, $quoi) { for ($i = 0; $i -lt $secondes * 5; $i++) { $r = & $quoi; if ($r) { return $r }; Start-Sleep -Milliseconds 200 }; return $null }
$maison = "$env:LOCALAPPDATA\Programs\Echo"; $place = "$maison\Echo.exe"
$run = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"; $fiche = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Echo"
$raccourci = "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\Écho.lnk"
Add-Type -AssemblyName System.Drawing
function photo($nom, $h) {
  $r = New-Object Fen+R; $null = [Fen]::GetWindowRect($h, [ref]$r); $b = New-Object Drawing.Bitmap ($r.r - $r.l), ($r.b - $r.t)
  $g = [Drawing.Graphics]::FromImage($b); $g.CopyFromScreen($r.l, $r.t, 0, 0, $b.Size); $g.Dispose()
  $m = New-Object IO.MemoryStream; $b.Save($m, [Drawing.Imaging.ImageFormat]::Jpeg)
  [Convert]::ToBase64String($m.ToArray()) -split '(.{300})' | Where-Object { $_ } | ForEach-Object { "$nom|$_" }
}
function tourne { @(Get-Process | Where-Object { $_.Path -eq $place }) }
function fenetre { $p = tourne; if ($p.Count) { $h = [Fen]::Visible($p[0].Id, "Écho"); if ($h -ne [IntPtr]::Zero) { $h } } }
Remove-Item Env:ECHO_* -ErrorAction SilentlyContinue

$tele = "$pwd\essai\telechargements"; New-Item -ItemType Directory -Force $tele | Out-Null
Copy-Item $exe "$tele\Echo.exe"
verifier "icône dans le programme" ([Fen]::Icone("$tele\Echo.exe"))
# Comme chez quelqu'un qui avait le prototype : ses réglages sont repris.
New-Item -ItemType Directory -Force "$env:APPDATA\Echo" | Out-Null
'{"id":"0123456789abcdef0123456789abcdef","role":"main","known":[],"place":null}' | Set-Content "$env:APPDATA\Echo\reglages.json" -Encoding utf8NoBOM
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
  photo PHOTO3 $h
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

# Clic droit sur l'icône : le menu s'affiche, et « Quitter Écho » le ferme vraiment.
$null = [Fen]::SetCursorPos(500, 420)
$null = [Fen]::PostMessage([Fen]::Classe("EchoZone"), 0x8001, [IntPtr]::Zero, [IntPtr]0x0205)
$menu = attendre 10 { $x = [Fen]::Classe("#32768", $true); if ($x -ne [IntPtr]::Zero) { $x } }
verifier "menu de l'icône" ($null -ne $menu)
if ($menu) {
  Start-Sleep 1; photo PHOTO4 $menu
  $r = New-Object Fen+R; $null = [Fen]::GetWindowRect($menu, [ref]$r)
  $null = [Fen]::SetCursorPos([int](($r.l + $r.r) / 2), $r.b - 14); Start-Sleep -Milliseconds 400
  [Fen]::mouse_event(2, 0, 0, 0, [UIntPtr]::Zero); [Fen]::mouse_event(4, 0, 0, 0, [UIntPtr]::Zero)
}
verifier "« Quitter Écho » dans le menu" (attendre 15 { (tourne).Count -eq 0 })
$null = quitter

# Mise à jour : le même programme, un peu plus long, annoncé sous un autre numéro.
$annonce = "$pwd\essai\annonce"; New-Item -ItemType Directory -Force $annonce | Out-Null
function annoncer($version) {
  [IO.File]::WriteAllBytes("$annonce\Echo.exe", [IO.File]::ReadAllBytes($place) + [Text.Encoding]::ASCII.GetBytes("version $version"))
  $h = (Get-FileHash "$annonce\Echo.exe").Hash
  @{ version = $version; url = "https://github.com/hidzaoihgfr/echo-ecran/releases/download/v$version/Echo.exe"; sha256 = $h } | ConvertTo-Json | Set-Content "$annonce\version.json" -Encoding utf8NoBOM
  $h
}
function empreinte { (Get-FileHash $place -ErrorAction SilentlyContinue).Hash }
$neuf = annoncer "9.9.9"
$env:ECHO_ANNONCE = $annonce
Start-Process $place "--discret"; Start-Sleep 5
verifier "démarrage discret, sans fenêtre" ((tourne).Count -eq 1 -and -not (fenetre))
$id = (tourne)[0].Id
$fait = attendre 75 { (empreinte) -eq $neuf -and (tourne).Count -eq 1 -and (tourne)[0].Id -ne $id }
verifier "mise à jour en place, Écho relancé" $fait
Start-Sleep 12
verifier "ancienne version effacée" (-not (Test-Path "$maison\Echo.ancien.exe") -and -not (Test-Path "$maison\Echo.nouveau.exe"))
verifier "toujours sans fenêtre" (-not (fenetre))
$id = (tourne)[0].Id; Start-Sleep 45
verifier "ne se remet pas à jour en boucle" ((tourne).Count -eq 1 -and (tourne)[0].Id -eq $id)

# Écho toujours occupé, puis PC éteint net : la version déjà prise passe au démarrage suivant.
$null = quitter
$neuf = annoncer "9.9.10"
Start-Process $place
$pris = attendre 60 { Test-Path "$maison\Echo.nouveau.exe" }; Start-Sleep 25
verifier "la mise à jour attend que la fenêtre soit fermée" ($pris -and (fenetre) -and (empreinte) -ne $neuf)
tourne | Stop-Process -Force; Start-Sleep 1
Start-Process $place "--discret"
verifier "version déjà prise, en place au démarrage suivant" (attendre 25 { (empreinte) -eq $neuf -and (tourne).Count -eq 1 -and (Test-Path "$maison\Echo.ancien.exe") -eq $false })
verifier "réglages gardés" ((Get-Content "$env:APPDATA\Echo\reglages.json" -Raw | ConvertFrom-Json).id -eq "0123456789abcdef0123456789abcdef")
Get-Content "$env:APPDATA\Echo\journal.txt" -Encoding UTF8 | ForEach-Object { "journal | $_" }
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
