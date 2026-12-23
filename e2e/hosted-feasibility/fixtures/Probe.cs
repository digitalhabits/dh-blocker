using System;
using System.IO;
using System.Windows.Forms;
using System.Diagnostics;
using System.Runtime.Versioning;
[assembly: TargetFramework(".NETFramework,Version=v4.8")]
class Probe {
    [STAThread]
    static void Main(string[] args) {
        string directory = args[0], identity = args[1];
        // A WinForms exception dialog disables the fixture while its timer can
        // keep pumping. Preserve the error and fail instead of a live false oracle.
        Application.SetUnhandledExceptionMode(UnhandledExceptionMode.CatchException);
        Application.ThreadException += delegate(object sender, System.Threading.ThreadExceptionEventArgs error) {
            File.WriteAllText(Path.Combine(directory, "fixture-error.txt"), error.Exception.ToString());
            Environment.Exit(1);
        };
        Application.EnableVisualStyles();
        var form = new Form { Text = identity, Width = 480, Height = 220 };
        // Recovery scenarios exercise the quit deadlines. Simulate an app
        // that won't stay minimized so the watcher has to use that path.
        if (Array.IndexOf(args, "--resist-minimize") >= 0) {
            form.Resize += delegate {
                if (form.WindowState == FormWindowState.Minimized) {
                    form.WindowState = FormWindowState.Normal;
                }
            };
        }
        // Restores itself from a timer, so the watcher sees it minimized first.
        if (args.Length > 2 && args[2] == "delayed") {
            var restore = new Timer { Interval = 200 };
            restore.Tick += delegate { restore.Stop(); form.WindowState = FormWindowState.Normal; };
            form.Resize += delegate {
                if (form.WindowState == FormWindowState.Minimized) restore.Start();
            };
        }
        // Too busy at first to act on a minimize request, like a long save.
        if (args.Length > 2 && args[2] == "busy") {
            form.Shown += delegate { form.BeginInvoke(new MethodInvoker(delegate { System.Threading.Thread.Sleep(2000); })); };
        }
        var button = new Button { Text = "Save marker", Name = "save-marker", AccessibleName = "Save marker", Left = 130, Top = 65, Width = 220, Height = 44 };
        button.Click += delegate {
            var nonce = File.ReadAllText(Path.Combine(directory, "request"));
            File.WriteAllText(Path.Combine(directory, "gui-response"), nonce);
            File.WriteAllText(Path.Combine(directory, "saved-marker"), nonce);
        };
        form.Controls.Add(button);
        // This draft is generated once per process and is never loaded from disk.
        var draft = new TextBox { Text = Guid.NewGuid().ToString(), Left = 30, Top = 15, Width = 400 };
        form.Controls.Add(draft);
        string previousHide = null;
        string previous = null;
        string shown = null;
        var timer = new Timer { Interval = 200 };
        timer.Tick += delegate {
            var request = Path.Combine(directory, "request");
            try {
                if (!File.Exists(request)) return;
                var nonce = File.ReadAllText(request);
                if (nonce.StartsWith("hide:") && nonce != previousHide) {
                    previousHide = nonce;
                    form.WindowState = FormWindowState.Minimized;
                }
                if (nonce.StartsWith("show:") && nonce != previous) {
                    previous = nonce;
                    form.WindowState = FormWindowState.Normal;
                    form.Activate();
                    shown = form.Visible && form.WindowState != FormWindowState.Minimized ? "visible" : "invisible";
                }
                if (nonce.StartsWith("hide:") || nonce.StartsWith("window:") || nonce.StartsWith("show:")) {
                    string state = !form.Visible ? "invisible" : form.WindowState == FormWindowState.Minimized ? "minimised" : "visible";
                    File.WriteAllText(Path.Combine(directory, "window-state"), nonce + "|" + Process.GetCurrentProcess().Id + "|" + (nonce == previous ? shown : state) + "|" + draft.Text);
                }
                File.WriteAllText(Path.Combine(directory, "response"), nonce);
            } catch (IOException error) {
                // A writer/reader may briefly hold this protocol file. Only
                // sharing/lock violations defer to the next normal timer tick;
                // no response is fabricated and the client deadline is unchanged.
                int code = error.HResult & 0xffff;
                if (code != 32 && code != 33) throw;
                File.AppendAllText(Path.Combine(directory, "timer-sharing-retries.log"), DateTime.UtcNow.ToString("O") + " " + error.Message + Environment.NewLine);
            }
        };
        form.Shown += delegate { File.WriteAllText(Path.Combine(directory, "ready"), Process.GetCurrentProcess().Id.ToString()); timer.Start(); };
        form.FormClosing += delegate(object sender, FormClosingEventArgs close) {
            File.WriteAllText(Path.Combine(directory, "closed-pid"), Process.GetCurrentProcess().Id.ToString());
            File.WriteAllText(Path.Combine(directory, "polite-quit"), DateTime.UtcNow.ToString("O"));
            if (args.Length > 2 && args[2] == "stubborn") close.Cancel = true;
        };
        Application.Run(form);
    }
}
