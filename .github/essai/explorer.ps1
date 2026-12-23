# Que permet une vraie machine Windows ? Pilote d'écran virtuel, capture, compression.
$ErrorActionPreference = "Continue"
function titre($t) { "`n=== $t" }
Add-Type @"
using System; using System.Runtime.InteropServices; using System.Collections.Generic;
public static class Ecrans {
  [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)] public struct DD { public int cb; [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string Name; [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string Str; public int Flags; [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string ID; [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string Key; }
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern bool EnumDisplayDevicesW(string d, uint i, ref DD dd, uint f);
  public static IEnumerable<string> Liste() {
    for (uint i = 0; ; i++) { var a = new DD(); a.cb = Marshal.SizeOf(a); if (!EnumDisplayDevicesW(null, i, ref a, 0)) yield break;
      yield return a.Name + " | " + a.Str + " | actif=" + ((a.Flags & 1) != 0) + " | " + a.ID;
      for (uint j = 0; ; j++) { var m = new DD(); m.cb = Marshal.SizeOf(m); if (!EnumDisplayDevicesW(a.Name, j, ref m, 0)) break; yield return "     écran " + m.Str + " | " + m.ID; } }
  }
}
"@
titre "Windows"; (Get-CimInstance Win32_OperatingSystem).Caption; (Get-CimInstance Win32_VideoController | ForEach-Object { $_.Name })
titre "Écrans avant"; [Ecrans]::Liste() | Where-Object { $_ -match "actif=True|écran" }
titre "Pilote"
gh release list --repo VirtualDrivers/Virtual-Display-Driver --limit 6
gh release view --repo VirtualDrivers/Virtual-Display-Driver --json tagName,assets --jq '.tagName, (.assets[] | "\(.name) \(.size)")'
gh release download --repo VirtualDrivers/Virtual-Display-Driver --pattern "*x86*" --pattern "*x64*" --dir pilote --clobber
Get-ChildItem pilote\*.zip | ForEach-Object { Expand-Archive $_.FullName "pilote\$($_.BaseName)" -Force }
Get-ChildItem pilote -Recurse -File | ForEach-Object { "$($_.FullName.Substring($pwd.Path.Length)) $($_.Length)" } | Select-Object -First 60
$inf = Get-ChildItem pilote -Recurse -Filter *.inf | Select-Object -First 1
if ($inf) {
  Get-ChildItem $inf.DirectoryName | ForEach-Object { $s = Get-AuthenticodeSignature $_.FullName; "$($_.Name) : $($s.Status) | $($s.SignerCertificate.Subject) | $($s.SignerCertificate.Issuer)" }
  Get-Content $inf.FullName | Select-String "Root|MttVDD|DriverVer|Provider|UmdfExtensions" | Select-Object -First 14
  $cat = Get-ChildItem $inf.DirectoryName -Filter *.cat | Select-Object -First 1
  $cert = (Get-AuthenticodeSignature $cat.FullName).SignerCertificate
  $store = New-Object System.Security.Cryptography.X509Certificates.X509Store("TrustedPublisher", "LocalMachine"); $store.Open("ReadWrite"); $store.Add($cert); $store.Close()
  $xml = Get-ChildItem pilote -Recurse -Filter vdd_settings.xml | Select-Object -First 1
  if ($xml) { New-Item -ItemType Directory -Force C:\VirtualDisplayDriver | Out-Null; Copy-Item $xml.FullName C:\VirtualDisplayDriver\; Get-Content $xml.FullName -TotalCount 70 }
  gh release download --repo nefarius/nefcon --pattern "*.zip" --dir nefcon --clobber
  Get-ChildItem nefcon\*.zip | ForEach-Object { Expand-Archive $_.FullName nefcon -Force }
  $n = Get-ChildItem nefcon -Recurse -Filter nefconc.exe | Where-Object { $_.FullName -match "x64" } | Select-Object -First 1
  & $n.FullName --create-device-node --hardware-id Root\MttVDD --class-name Display --class-guid 4d36e968-e325-11ce-bfc1-08002be10318; "nœud : $LASTEXITCODE"
  & $n.FullName --install-driver --inf-path $inf.FullName; "pilote : $LASTEXITCODE"
  Start-Sleep 8
  Get-PnpDevice -Class Display | Format-Table Status, Problem, FriendlyName, InstanceId -AutoSize | Out-String -Width 200
}
titre "Écrans après"; [Ecrans]::Liste() | Where-Object { $_ -match "actif=True|écran" }
titre "Compression"
gh release download --repo BtbN/FFmpeg-Builds --pattern "ffmpeg-n8*-win64-lgpl-8*.zip" --dir ff --clobber
if (-not (Get-ChildItem ff\*.zip -ErrorAction SilentlyContinue)) { gh release download --repo BtbN/FFmpeg-Builds --pattern "ffmpeg-master-latest-win64-lgpl.zip" --dir ff }
Get-ChildItem ff\*.zip | Select-Object -First 1 | ForEach-Object { "$($_.Name) $($_.Length)"; Expand-Archive $_.FullName ff\x -Force }
$f = (Get-ChildItem ff\x -Recurse -Filter ffmpeg.exe)[0].FullName
& $f -hide_banner -version | Select-Object -First 1; "taille : $((Get-Item $f).Length / 1MB) Mo"
& $f -hide_banner -encoders 2>&1 | Select-String "h264|hevc"
& $f -hide_banner -h filter=ddagrab 2>&1 | Select-Object -Skip 3 -First 16
Get-WindowsFeature Server-Media-Foundation -ErrorAction SilentlyContinue | Format-Table Name, InstallState | Out-String
foreach ($a in 0, 1, 2) { foreach ($o in 0, 1) {
  titre "capture carte $a sortie $o"
  & $f -hide_banner -loglevel warning -stats -init_hw_device "d3d11va=d:$a" -filter_hw_device d -f lavfi -i "ddagrab=output_idx=${o}:framerate=60" -t 3 -vf "hwdownload,format=bgra,format=nv12" -c:v h264_mf -b:v 8M -f flv -y "c$a$o.flv" 2>&1 | Select-Object -Last 6
  if (Test-Path "c$a$o.flv") { "fichier : $((Get-Item "c$a$o.flv").Length)" }
} }
exit 0
