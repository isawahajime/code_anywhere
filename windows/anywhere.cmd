@echo off
rem anywhere - thin launcher so `anywhere on` works from cmd.exe / PowerShell
rem when this folder is on PATH.
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0anywhere.ps1" %*
