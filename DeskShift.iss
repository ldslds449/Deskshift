#ifndef BinDir
  #define BinDir "target\release"
#endif

[Setup]
AppId=DeskShift
AppName=DeskShift
AppVersion={#Version}
VersionInfoVersion={#Version}.0
DefaultDirName={localappdata}\Programs\DeskShift
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
MinVersion=10.0
DisableProgramGroupPage=yes
WizardStyle=modern
SetupIconFile=assets\deskshift.ico
UninstallDisplayIcon={app}\deskshift.exe
OutputDir=target\installer
OutputBaseFilename=DeskShift-{#Version}-windows-x64-setup
Compression=lzma2
SolidCompression=yes
; Startup can also be changed in the app: show its real state, not the last choice.
UsePreviousTasks=no

[Tasks]
; The same task twice, to preselect it depending on the current state.
Name: "startup"; Description: "Start DeskShift when I sign in to Windows (needed for automatic switching)"; Check: PreselectStartup
Name: "startup"; Description: "Start DeskShift when I sign in to Windows (needed for automatic switching)"; Flags: unchecked; Check: not PreselectStartup
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

[Files]
Source: "{#BinDir}\deskshift.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#BinDir}\deskshift-cli.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\DeskShift"; Filename: "{app}\deskshift.exe"
Name: "{userprograms}\DeskShift Settings"; Filename: "{app}\deskshift.exe"; Parameters: "--settings"
Name: "{userdesktop}\DeskShift"; Filename: "{app}\deskshift.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\deskshift.exe"; Description: "Launch DeskShift"; Flags: nowait postinstall skipifsilent
Filename: "{app}\deskshift.exe"; Flags: nowait skipifnotsilent; Check: WasTrayClosed

[Code]
const
  WM_CLOSE = $0010;
  { Keep in sync with src\platform\mod.rs. }
  TrayMutex = 'Local\DeskShift.SingleInstance';
  TrayClass = 'DeskShift.Service';
  SettingsMutex = 'Local\DeskShift.Settings';
  SettingsTitle = 'DeskShift Settings';
  RunKey = 'Software\Microsoft\Windows\CurrentVersion\Run';
  { Where Windows records startup apps that the user switched off. }
  ApprovedKey = 'Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run';
  UninstallKey = 'Software\Microsoft\Windows\CurrentVersion\Uninstall\DeskShift_is1';

var
  TrayClosed, Installed: Boolean;

function SetForegroundWindow(Wnd: HWND): BOOL;
  external 'SetForegroundWindow@user32.dll stdcall';

function WasTrayClosed: Boolean;
begin
  Result := TrayClosed;
end;

{ Keep in sync with src\platform\startup_task.rs. }
function TaskEnabled: Boolean;
var
  Service: Variant;
begin
  Result := False;
  try
    Service := CreateOleObject('Schedule.Service');
    Service.Connect;
    { COM's True is -1, and `not` of a Boolean with that value is still true. }
    if Service.GetFolder('\').GetTask('DeskShift startup - ' + Service.ConnectedUser).Enabled then
      Result := True;
  except
    { There is no such task. }
  end;
end;

{ Older versions, or a PC that does not allow tasks. }
function RunEntryEnabled: Boolean;
var
  Approved: AnsiString;
begin
  Result := RegValueExists(HKCU, RunKey, 'DeskShift');
  if Result and RegQueryBinaryValue(HKCU, ApprovedKey, 'DeskShift', Approved) then
    if Length(Approved) > 0 then
      Result := Ord(Approved[1]) mod 2 = 0;
end;

function StartupEnabled: Boolean;
begin
  Result := TaskEnabled or RunEntryEnabled;
end;

{ On for a new installation; an update keeps what is set now. }
function PreselectStartup: Boolean;
begin
  Result := StartupEnabled or not RegKeyExists(HKCU, UninstallKey);
end;

{ Turning it off leaves another copy, such as a portable one, alone. }
procedure SetStartup(Value: String);
var
  Code: Integer;
begin
  if not Exec(ExpandConstant('{app}\deskshift-cli.exe'), 'startup ' + Value, '', SW_HIDE, ewWaitUntilTerminated, Code) or (Code <> 0) then
    Log('Could not turn startup ' + Value + '.');
end;

procedure ApplyStartup;
begin
  if WizardIsTaskSelected('startup') then
    SetStartup('on')
  else if StartupEnabled then
    SetStartup('off');
end;

function WaitForExit(Mutex: String; Milliseconds: Integer): Boolean;
begin
  while CheckForMutexes(Mutex) and (Milliseconds > 0) do begin
    Sleep(100);
    Milliseconds := Milliseconds - 100;
  end;
  Result := not CheckForMutexes(Mutex);
end;

{ The settings window asks about unsaved changes, so it may stay open. }
function CloseSettings: Boolean;
var
  Wnd: HWND;
begin
  Result := not CheckForMutexes(SettingsMutex);
  while not Result do begin
    Wnd := FindWindowByWindowName(SettingsTitle);
    if Wnd <> 0 then
      PostMessage(Wnd, WM_CLOSE, 0, 0);
    Result := WaitForExit(SettingsMutex, 3000);
    if not Result then begin
      if Wnd <> 0 then
        SetForegroundWindow(Wnd);
      if SuppressibleMsgBox('DeskShift Settings is still open. Save or discard your changes there, then try again.',
        mbError, MB_RETRYCANCEL, IDCANCEL) <> IDRETRY then
        Exit;
    end;
  end;
end;

function CloseTray: Boolean;
var
  Wnd: HWND;
begin
  Result := not CheckForMutexes(TrayMutex);
  while not Result do begin
    Wnd := FindWindowByClassName(TrayClass);
    if Wnd <> 0 then
      PostMessage(Wnd, WM_CLOSE, 0, 0);
    { It may be in the middle of switching displays. }
    Result := WaitForExit(TrayMutex, 10000);
    if Result then
      TrayClosed := True
    else if SuppressibleMsgBox('DeskShift is still running. Choose Exit from its tray menu, then try again.',
      mbError, MB_RETRYCANCEL, IDCANCEL) <> IDRETRY then
      Exit;
  end;
end;

{ Settings first: cancelling there leaves the tray running. }
function CloseDeskShift: Boolean;
begin
  Result := CloseSettings and CloseTray;
  if Result then
    Sleep(500); { The mutex is released just before the process ends. }
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  if not CloseDeskShift then
    Result := 'DeskShift must be closed before it can be updated.';
end;

procedure CurStepChanged(Step: TSetupStep);
begin
  if Step = ssPostInstall then begin
    Installed := True;
    ApplyStartup;
  end;
end;

{ Start the old version again if the update did not go ahead. }
procedure DeinitializeSetup;
var
  Code: Integer;
begin
  if TrayClosed and not Installed then
    Exec(ExpandConstant('{app}\deskshift.exe'), '', '', SW_SHOWNORMAL, ewNoWait, Code);
end;

procedure CurUninstallStepChanged(Step: TUninstallStep);
begin
  if Step = usAppMutexCheck then
    if not CloseDeskShift then
      Abort;
  if Step = usUninstall then
    SetStartup('off');
end;
