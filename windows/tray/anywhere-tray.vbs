' anywhere - launch the tray app without flashing a console window.
' Double-click this file, or put a shortcut to it in shell:startup
' to auto-start the tray at login.
Option Explicit
Dim fso, shell, dir, cmd
Set fso = CreateObject("Scripting.FileSystemObject")
Set shell = CreateObject("WScript.Shell")
dir = fso.GetParentFolderName(WScript.ScriptFullName)
cmd = "powershell.exe -NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File """ & dir & "\anywhere-tray.ps1"""
shell.Run cmd, 0, False
