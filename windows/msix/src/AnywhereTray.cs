// AnywhereTray.exe - windowless entry point for the MSIX package.
// Launched from the Start menu tile; starts the PowerShell tray app without
// flashing a console window (MSIX counterpart of tray/anywhere-tray.vbs).
using System;
using System.Diagnostics;
using System.IO;

static class AnywhereTrayHost
{
    static void Main()
    {
        string baseDir = AppDomain.CurrentDomain.BaseDirectory;
        string script = Path.Combine(baseDir, "tray", "anywhere-tray.ps1");

        var psi = new ProcessStartInfo
        {
            FileName = Path.Combine(Environment.SystemDirectory, @"WindowsPowerShell\v1.0\powershell.exe"),
            Arguments = "-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File \"" + script + "\"",
            UseShellExecute = false,
            CreateNoWindow = true
        };
        Process.Start(psi);
    }
}
