// Mire : des couleurs connues, un carré qui bouge et la souris sur la bande noire, sur l'écran virtuel dès qu'il apparaît.
using System; using System.Drawing; using System.Linq; using System.Runtime.InteropServices; using System.Windows.Forms;
class Mire : Form {
  static readonly Color[] Bandes = { Color.FromArgb(255, 0, 0), Color.FromArgb(0, 255, 0), Color.FromArgb(0, 0, 255), Color.White, Color.Black, Color.FromArgb(128, 128, 128), Color.FromArgb(165, 176, 255), Color.FromArgb(255, 160, 40) };
  int n;
  [StructLayout(LayoutKind.Sequential)] struct Touches { public uint taille, options, vitesse, delai, ctrl, r1, r2; }
  [StructLayout(LayoutKind.Sequential)] struct Curseur { public int taille, etat; public IntPtr forme; public int x, y; }
  [DllImport("user32.dll")] static extern bool SystemParametersInfo(uint action, uint taille, ref Touches t, uint options);
  [DllImport("user32.dll")] static extern bool GetCursorInfo(ref Curseur c);
  [DllImport("user32.dll")] static extern void mouse_event(uint quoi, int dx, int dy, uint donnees, UIntPtr extra);
  static string Souris() { var c = new Curseur { taille = Marshal.SizeOf(typeof(Curseur)) }; GetCursorInfo(ref c); return "curseur " + (c.etat == 1 ? "visible" : "caché (" + c.etat + ")") + " en " + c.x + ", " + c.y; }
  Mire(Rectangle r) {
    FormBorderStyle = FormBorderStyle.None; StartPosition = FormStartPosition.Manual; Bounds = r; DoubleBuffered = true; ShowInTaskbar = false; TopMost = true;
    var t = new Timer { Interval = 15 }; t.Tick += (s, e) => { n++; Cursor.Position = new Point(r.Left + r.Width * 9 / 16, r.Top + r.Height / 2); mouse_event(1, n % 2 == 0 ? 1 : -1, 0, 0, UIntPtr.Zero); Invalidate(new Rectangle(0, Height * 3 / 4, Width, Height / 4)); }; t.Start();
  }
  protected override void OnPaint(PaintEventArgs e) {
    for (int i = 0; i < 8; i++) using (var b = new SolidBrush(Bandes[i])) e.Graphics.FillRectangle(b, Width * i / 8, 0, Width / 8 + 1, Height * 3 / 4);
    e.Graphics.FillRectangle(Brushes.DarkSlateGray, 0, Height * 3 / 4, Width, Height / 4);
    e.Graphics.FillRectangle(Brushes.Gold, (n * 12) % Width, Height * 3 / 4 + 40, 160, 160);
    using (var f = new Font("Segoe UI", 40)) e.Graphics.DrawString("Écho " + n, f, Brushes.White, 60, Height * 3 / 4 + 60);
  }
  [STAThread] static void Main(string[] a) {
    var fin = DateTime.Now.AddSeconds(double.Parse(a[0]));
    Screen s = null;
    // Windows n'annonce un nouvel écran qu'aux programmes qui lisent leurs messages.
    while (DateTime.Now < fin && (s = Screen.AllScreens.FirstOrDefault(x => !x.Primary)) == null) { Application.DoEvents(); System.Threading.Thread.Sleep(100); }
    if (s == null) { Console.WriteLine("ÉCHEC | aucun deuxième écran"); return; }
    Console.WriteLine("mire sur " + s.DeviceName + " " + s.Bounds);
    // Sans souris branchée, Windows cache le curseur ; les « touches souris » l'obligent à le montrer.
    var k = new Touches { taille = 28, options = 3, vitesse = 80, delai = 1000 };
    Console.WriteLine("touches souris : " + SystemParametersInfo(0x37, 28, ref k, 0));
    var f = new Mire(s.Bounds);
    var t = new Timer { Interval = 300 }; int tours = 0; t.Tick += (x, e) => { if (tours++ == 10) Console.WriteLine(Souris()); if (DateTime.Now > fin || Screen.AllScreens.Length < 2) Application.Exit(); }; t.Start();
    Application.Run(f);
  }
}
