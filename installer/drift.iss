#ifndef AppVersion
  #error AppVersion must be passed by package-installer-windows.ps1
#endif

#define AppName "Drift"
#define AppExeName "drift.exe"

[Setup]
AppId={{8A6C893D-7135-4E8F-8AAB-57B960BB8F5A}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher=Drift
DefaultDirName={localappdata}\Programs\Drift
DefaultGroupName=Drift
DisableProgramGroupPage=yes
; Tells Explorer to refresh its icon cache, so a changed app icon shows after reinstall.
ChangesAssociations=yes
UninstallDisplayIcon={app}\{#AppExeName}
SetupIconFile=..\assets\drift.ico
OutputBaseFilename=drift-v{#AppVersion}-windows-x64-setup
PrivilegesRequired=lowest
ArchitecturesAllowed=x64os
ArchitecturesInstallIn64BitMode=x64os
; "force" asks for a graceful close first and then forces any Drift that is still
; running. With "yes" the graceful request fails and the install stops, asking the
; user to close Drift by hand.
CloseApplications=force
CloseApplicationsFilter={#AppExeName}
RestartApplications=no
Compression=lzma2
SolidCompression=yes
WizardStyle=modern

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; GroupDescription: "Additional shortcuts:"; Flags: unchecked
Name: "shellwine"; Description: "Use Drift for Win+E and the File Explorer button"; GroupDescription: "Windows integration (all off unless you tick them):"; Flags: unchecked
Name: "shellfolders"; Description: "Open folders in Drift instead of File Explorer or another file manager"; GroupDescription: "Windows integration (all off unless you tick them):"; Flags: unchecked
Name: "shellmenu"; Description: "Add 'Open in Drift' to folder right-click menus"; GroupDescription: "Windows integration (all off unless you tick them):"; Flags: unchecked
Name: "shellpath"; Description: "Add Drift to PATH so you can run drift from a terminal"; GroupDescription: "Windows integration (all off unless you tick them):"; Flags: unchecked

[Files]
Source: "..\target\release\{#AppExeName}"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\Drift"; Filename: "{app}\{#AppExeName}"
Name: "{autodesktop}\Drift"; Filename: "{app}\{#AppExeName}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#AppExeName}"; Parameters: "--installer-enable-path"; StatusMsg: "Adding Drift to PATH..."; Tasks: shellpath; Flags: runhidden waituntilterminated
Filename: "{app}\{#AppExeName}"; Parameters: "--installer-enable-win-e"; StatusMsg: "Using Drift for Win+E and File Explorer..."; Tasks: shellwine; Flags: runhidden waituntilterminated
Filename: "{app}\{#AppExeName}"; Parameters: "--installer-enable-open-folders"; StatusMsg: "Opening folders in Drift..."; Tasks: shellfolders; Flags: runhidden waituntilterminated
Filename: "{app}\{#AppExeName}"; Parameters: "--installer-enable-context-menu"; StatusMsg: "Adding folder menu entry..."; Tasks: shellmenu; Flags: runhidden waituntilterminated
Filename: "{app}\{#AppExeName}"; Description: "Launch Drift"; Flags: postinstall nowait skipifsilent

[Code]
function InitializeUninstall: Boolean;
var
  ResultCode: Integer;
  ExePath: String;
begin
  ExePath := ExpandConstant('{app}\{#AppExeName}');
  if not FileExists(ExePath) then
  begin
    SuppressibleMsgBox(
      'Drift could not restore its Windows shell hooks because drift.exe is missing. Restore the executable and run the uninstaller again.',
      mbError, MB_OK, IDOK);
    Result := False;
    Exit;
  end;

  if not Exec(ExePath, '--installer-cleanup-shell', '', SW_HIDE,
              ewWaitUntilTerminated, ResultCode) then
  begin
    SuppressibleMsgBox(
      'Drift could not start its shell-hook cleanup. Close Drift if it is running, then run the uninstaller again.',
      mbError, MB_OK, IDOK);
    Result := False;
    Exit;
  end;

  if ResultCode <> 0 then
  begin
    SuppressibleMsgBox(
      'Drift could not restore all of its Windows shell hooks. The uninstallation was stopped so Drift can retry the cleanup.',
      mbError, MB_OK, IDOK);
    Result := False;
    Exit;
  end;

  Result := True;
end;
