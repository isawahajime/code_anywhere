// anywhere.exe - console entry point for the MSIX package (AppExecutionAlias).
// Forwards all arguments to anywhere.ps1 next to this exe, so `anywhere on`
// works in any terminal once the Store app is installed.
using System;
using System.Diagnostics;
using System.IO;
using System.Text;

static class AnywhereCli
{
    static int Main(string[] args)
    {
        string baseDir = AppDomain.CurrentDomain.BaseDirectory;
        string script = Path.Combine(baseDir, "anywhere.ps1");

        var sb = new StringBuilder();
        sb.Append("-NoProfile -ExecutionPolicy Bypass -File \"").Append(script).Append('"');
        foreach (string a in args)
        {
            sb.Append(" \"").Append(a.Replace("\"", "\\\"")).Append('"');
        }

        var psi = new ProcessStartInfo
        {
            FileName = Path.Combine(Environment.SystemDirectory, @"WindowsPowerShell\v1.0\powershell.exe"),
            Arguments = sb.ToString(),
            UseShellExecute = false
        };
        using (var p = Process.Start(psi))
        {
            p.WaitForExit();
            return p.ExitCode;
        }
    }
}
