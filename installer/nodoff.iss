; Copyright (C) 2026 Dan1el0sky
; SPDX-License-Identifier: GPL-3.0-only

; Installs Nodoff for the current user only, so it needs no administrator rights.
; Build with build.ps1, which passes the version in.
#ifndef Version
  #define Version "0.0.0"
#endif

[Setup]
AppId={{9E0B6B4A-3C7D-4E51-9C1F-6A2D8B7F5E20}
AppName=Nodoff
AppVersion={#Version}
AppVerName=Nodoff {#Version}
AppPublisher=Nodoff
DefaultDirName={autopf}\Nodoff
PrivilegesRequired=lowest
DisableProgramGroupPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.17763
OutputDir=..\release
OutputBaseFilename=Nodoff-Setup-{#Version}
SetupIconFile=..\assets\nodoff.ico
UninstallDisplayIcon={app}\nodoff.exe
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
; The running copy is asked to quit below; Windows need not be asked to close anything.
CloseApplications=no

[Files]
Source: "..\target\release\nodoff.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\release\nodoff-camera.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\release\nodoff-panel.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\release\nodoff-camera-test.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Nodoff"; Filename: "{app}\nodoff.exe"

[Registry]
; The app itself decides about starting at sign-in; uninstalling only takes the entry away.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: none; ValueName: "Nodoff"; Flags: dontcreatekey uninsdeletevalue

[Run]
Filename: "{app}\nodoff.exe"; Description: "Start Nodoff (its icon is by the clock)"; Flags: nowait postinstall skipifsilent

[UninstallRun]
Filename: "{app}\nodoff.exe"; Parameters: "--quit"; Flags: runhidden waituntilterminated; RunOnceId: "QuitNodoff"

[UninstallDelete]
; Settings and logs.
Type: filesandordirs; Name: "{localappdata}\Nodoff"

[Code]
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Code: Integer;
begin
  if FileExists(ExpandConstant('{app}\nodoff.exe')) then
    Exec(ExpandConstant('{app}\nodoff.exe'), '--quit', '', SW_HIDE, ewWaitUntilTerminated, Code);
  Result := '';
end;
