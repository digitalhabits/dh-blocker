// A small window that says whether it can be seen. See app-matrix.mjs.
using System;
using System.IO;
using System.Windows.Forms;

static class StandIn {
    [STAThread]
    static void Main(string[] args) {
        string state = args[0];
        int place = Math.Abs(state.GetHashCode() % 300);
        var form = new Form { Text = Path.GetFileNameWithoutExtension(Application.ExecutablePath), Width = 340, Height = 240,
            StartPosition = FormStartPosition.Manual, Left = 40 + place, Top = 40 + place / 2 };
        var timer = new Timer { Interval = 200 };
        timer.Tick += delegate {
            string ask = state + ".show";
            try {
                if (File.Exists(ask)) { File.Delete(ask); form.WindowState = FormWindowState.Normal; form.Show(); }
                File.WriteAllText(state, form.Visible && form.WindowState != FormWindowState.Minimized ? "open" : "away");
            } catch (IOException) { }
        };
        timer.Start();
        Application.Run(form);
    }
}
