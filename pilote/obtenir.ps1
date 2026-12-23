# Télécharge le pilote d'écran virtuel (Virtual Display Driver, licence MIT) et vérifie que c'est exactement celui
# qui a été contrôlé : même contenu, et signature valide de la SignPath Foundation.
$ErrorActionPreference = "Stop"
$version = "26.12.3"
$attendu = "9238068c6288e05445381e7bfb111d71e1a554d44f5f9293d5156d181c83c066"
$ici = $PSScriptRoot
gh release download $version --repo VirtualDrivers/Virtual-Display-Driver --pattern "VirtualDisplayDriver-x64.Driver.Only.zip" --dir $ici --clobber
$zip = "$ici\VirtualDisplayDriver-x64.Driver.Only.zip"
$recu = (Get-FileHash $zip -Algorithm SHA256).Hash.ToLower()
"pilote $version : $recu"
if ($attendu -and $recu -ne $attendu) { throw "Le pilote téléchargé n'est pas celui attendu." }
Expand-Archive $zip "$ici\zip" -Force
Get-ChildItem "$ici\zip" -Recurse -Include MttVDD.inf, MttVDD.cat, MttVDD.dll, vdd_settings.xml | Copy-Item -Destination $ici -Force
Remove-Item "$ici\zip" -Recurse -Force
foreach ($f in "MttVDD.cat", "MttVDD.dll") {
  $s = Get-AuthenticodeSignature "$ici\$f"
  "$f : $($s.Status), $($s.SignerCertificate.Subject)"
  if ($s.Status -ne "Valid" -or $s.SignerCertificate.Subject -notmatch "CN=SignPath Foundation") { throw "Signature inattendue pour $f." }
}
# Sa licence accompagne chaque version d'Écho.
gh api "repos/VirtualDrivers/Virtual-Display-Driver/license" -H "Accept: application/vnd.github.raw+json" | Set-Content "$ici\LICENCE.txt" -Encoding utf8NoBOM
if (-not (Select-String "MIT License" "$ici\LICENCE.txt" -Quiet)) { throw "Licence du pilote introuvable." }
