; The Windows installer for 6529 AI, for Inno Setup 6. package-windows.sh
; compiles it with ISCC from the folder it lays out:
;   SRC\bin\, SRC\engines\cpu\, SRC\engines\vulkan\, SRC\kubo\,
;   SRC\licenses\, SRC\config\, SRC\share\service.ps1,
;   SRC\share\sessions.ps1
; and passes /DVERSION=, /DSRC=, /DOUT= and /DICONS=, the folder
; deploy\release\icons with the icon and the wizard's pictures that
; icons\make_icons.py draws. For a signed installer it also
; passes /DSIGNED_UNINSTALLER_DIR=: ISCC then writes the uninstaller there
; and stops until it carries a signature, and uses the signed copy from
; then on. The installer itself is signed after ISCC is done.
;
; It installs into Program Files, asks the question of the specification's
; section 1.1 (alone, or beside a validator) and where the models run,
; lists both answers on the Ready to Install page, and runs
; service.ps1, which writes the config, registers the scheduled
; tasks that run the service, the updater (docs/updates.md, section 8.2)
; and the tray icon, bin\6529-ai-tray.exe, and lets Kubo through Windows
; Defender Firewall for IPFS. Uninstall takes all of it down. The Start
; menu's 6529 AI runs 6529-ai-tray.exe open: it opens the page signed in,
; and shows the tray icon when it doesn't show, as after Quit menu.
;
; Setup runs its own copy of service.ps1, extracted into its temporary
; folder, never the copy in the install folder, which may be an earlier
; release's. Programs run from the install folder as an administrator and
; as SYSTEM, so before Setup changes anything, service.ps1 -Action check
; must find that only SYSTEM, the administrators and TrustedInstaller can
; change the folder, what it holds and the folders above it. Program
; Files passes. Setup refuses a folder that fails: at the folder page,
; where you can choose another, and for a silent install before it
; begins, which exits with code 7. The folder page shows on an upgrade
; too, so an install in such a folder can move.
;
; A silent install takes /PLACEMENT=alone|validator and
; /ENGINES=auto|vulkan|cpu; unless given, an upgrade keeps the answers of
; the install before it, and a first install takes alone and auto.
; /NOSTART=1 keeps the service stopped: the updater passes it when you had
; stopped the service.
;
; When a standard account starts Setup and an administrator approves it at
; Windows' prompt, Setup runs as that administrator. Setup asks Windows,
; through ExecAsOriginalUser, which account started it, and passes it to
; service.ps1, so the service, the icon and the data folder are that
; account's, not the administrator's.
;
; The task "sessions", unticked unless an install before ticked it, turns
; on Windows Hypervisor Platform, through which OpenVMM runs each session's
; VM, with share\sessions.ps1, and Setup then asks for a restart; a silent
; install with /NORESTART /RESTARTEXITCODE=3010 exits with 3010 instead.
; A silent install does it only with /SESSIONS=1, never from an earlier
; install's answer, so the updater never turns on a Windows feature or
; needs a restart for it. Uninstall leaves the feature on: other programs use it
; too.
;
; auto, the page's preselection, is Vulkan only when Windows lists a GPU
; with its maker's driver and the Vulkan loader, vulkan-1.dll, is in
; System32. Windows Server ships vulkan-1.dll with no GPU at all, beside
; Microsoft's Basic Display Adapter. The install log names each display
; adapter WMI lists and whether it counts.

#ifndef VERSION
  #error pass /DVERSION=
#endif
#ifndef ICONS
  #error pass /DICONS=, the folder deploy\release\icons
#endif

[Setup]
AppId={{8F1C2B74-6529-4A1E-9C3D-6529A1000001}
AppName=6529 AI
AppVersion={#VERSION}
AppVerName=6529 AI {#VERSION}
AppPublisher=The 6529 AI Authors
DefaultDirName={autopf}\6529 AI
DisableDirPage=no
DefaultGroupName=6529 AI
DisableProgramGroupPage=yes
PrivilegesRequired=admin
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.17763
OutputDir={#OUT}
OutputBaseFilename=6529-ai-{#VERSION}-windows-x64-setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
; 6529's glyph in place of Inno Setup's pictures. Setup takes the picture
; that best fits the screen's scaling, 100% to 250%.
SetupIconFile={#ICONS}\6529-ai.ico
WizardImageFile={#ICONS}\wizard-164x314.png,{#ICONS}\wizard-246x471.png,{#ICONS}\wizard-328x628.png,{#ICONS}\wizard-410x785.png
WizardSmallImageFile={#ICONS}\wizard-small-55.png,{#ICONS}\wizard-small-83.png,{#ICONS}\wizard-small-110.png,{#ICONS}\wizard-small-138.png
UninstallDisplayIcon={app}\share\6529-ai.ico
UninstallDisplayName=6529 AI {#VERSION}
CloseApplications=no
#ifdef SIGNED_UNINSTALLER_DIR
SignedUninstaller=yes
SignedUninstallerDir={#SIGNED_UNINSTALLER_DIR}
#endif

[Files]
Source: "{#SRC}\bin\*"; DestDir: "{app}\bin"; Flags: ignoreversion
Source: "{#SRC}\engines\*"; DestDir: "{app}\engines"; Flags: ignoreversion recursesubdirs
Source: "{#SRC}\kubo\*"; DestDir: "{app}\kubo"; Flags: ignoreversion
Source: "{#SRC}\licenses\*"; DestDir: "{app}\licenses"; Flags: ignoreversion recursesubdirs
Source: "{#SRC}\config\*"; DestDir: "{app}\config"; Flags: ignoreversion
Source: "{#SRC}\share\*"; DestDir: "{app}\share"; Flags: ignoreversion
Source: "{#ICONS}\6529-ai.ico"; DestDir: "{app}\share"; Flags: ignoreversion
Source: "{#SRC}\build-info\*"; DestDir: "{app}\build-info"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\6529 AI"; Filename: "{app}\bin\6529-ai-tray.exe"; Parameters: "open"; \
  WorkingDir: "{app}"; Comment: "Opens the 6529 AI page, signed in, and shows the 6529 AI icon"; \
  IconFilename: "{app}\share\6529-ai.ico"

[Tasks]
Name: "sessions"; Description: "Turn on Windows Hypervisor Platform, so 6529 AI can run sessions, each in a Linux VM of its own. Windows restarts to finish."; Flags: unchecked

[Run]
Filename: "{app}\bin\6529-ai-cli.exe"; Parameters: "open"; Description: "Open the 6529 AI page"; \
  Check: ServiceConfigured; Flags: postinstall nowait runasoriginaluser runminimized skipifsilent

; The uninstaller has no copy of its own: it runs the install folder's,
; in a folder that passed the check when it was installed.
[UninstallRun]
Filename: "{sys}\WindowsPowerShell\v1.0\powershell.exe"; \
  Parameters: "-NoProfile -ExecutionPolicy Bypass -File ""{app}\share\service.ps1"" -Action uninstall"; \
  Flags: runhidden waituntilterminated; RunOnceId: "RemoveTask"

[UninstallDelete]
Type: files; Name: "{app}\6529-ai.toml"

[Code]
var
  PlacementPage: TInputOptionWizardPage;
  EnginePage: TInputOptionWizardPage;
  SessionsRestart: Boolean;
  RegistrationComplete: Boolean;
  OriginalUser: TArrayOfString;
  OriginalUserAsked: Boolean;
  UninstallData: String;

// The account that started Setup, before Windows' prompt for an
// administrator: its SID and its LOCALAPPDATA, in that order, or nothing
// when Windows didn't say. ExecAsOriginalUser runs PowerShell as that
// account, which writes them to a file in ProgramData, where any account
// may make a file, under a name drawn here. That account could write
// anything there, so service.ps1 takes the account's name from the SID
// and keeps the data folder within that SID's profile.
procedure AskOriginalUser;
var
  F, Cmd: String;
  Code: Integer;
  Lines: TArrayOfString;
begin
  if OriginalUserAsked then
    Exit;
  OriginalUserAsked := True;
  SetArrayLength(OriginalUser, 0);
  F := ExpandConstant('{commonappdata}\6529-ai-setup-') + IntToStr(Random(2000000000)) + '.txt';
  Cmd := '-NoProfile -NonInteractive -Command "Set-Content -Encoding UTF8 -LiteralPath ''' + F + ''' -Value @(' +
    '[Security.Principal.WindowsIdentity]::GetCurrent().User.Value, $env:LOCALAPPDATA)"';
  if ExecAsOriginalUser(ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe'), Cmd, '', SW_HIDE,
     ewWaitUntilTerminated, Code) and (Code = 0) and LoadStringsFromFile(F, Lines) and (GetArrayLength(Lines) >= 2) then
  begin
    OriginalUser := Lines;
    Log('Setup was started by ' + Lines[0] + ', whose LOCALAPPDATA is ' + Lines[1]);
  end
  else
    Log('Windows didn''t say which account started Setup; the service is the account Setup runs as');
  DeleteFile(F);
end;

function OriginalUserPart(N: Integer): String;
begin
  AskOriginalUser;
  if GetArrayLength(OriginalUser) > N then
    Result := Trim(OriginalUser[N])
  else
    Result := '';
end;

function ForSid(Param: String): String;
begin
  Result := OriginalUserPart(0);
end;

function ForData(Param: String): String;
begin
  Result := OriginalUserPart(1);
end;

function PowerShell: String;
begin
  Result := ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe');
end;

// Setup's own copy of service.ps1, in its temporary folder, which only
// the account Setup runs as can change. Setup never runs the copy an
// install folder holds.
function SetupScript(Param: String): String;
begin
  Result := ExpandConstant('{tmp}\service.ps1');
  if not FileExists(Result) then
    ExtractTemporaryFile('service.ps1');
end;

// A folder as one argument: a trailing \ would escape the closing quote.
function Quoted(Dir: String): String;
begin
  if (Dir <> '') and (Dir[Length(Dir)] = '\') then
    Dir := Dir + '.';
  Result := '"' + Dir + '"';
end;

// '' when service.ps1 -Action check finds that only SYSTEM, the
// administrators and TrustedInstaller can change Dir, what it holds and
// the folders above it; else the message that says why not.
function FolderFault(Dir: String): String;
var
  Code, I: Integer;
  Report: String;
  Lines: TArrayOfString;
begin
  Result := '';
  Report := ExpandConstant('{tmp}\folder-check.txt');
  DeleteFile(Report);
  if not Exec(PowerShell, '-NoProfile -NonInteractive -ExecutionPolicy Bypass -File ' + Quoted(SetupScript('')) +
     ' -Action check -App ' + Quoted(Dir) + ' -Report ' + Quoted(Report), '', SW_HIDE, ewWaitUntilTerminated, Code) then
    Code := -1;
  if Code = 0 then
  begin
    Log('The install folder check passed ' + Dir);
    Exit;
  end;
  if LoadStringsFromFile(Report, Lines) then
    for I := 0 to GetArrayLength(Lines) - 1 do
      if Trim(Lines[I]) <> '' then
        Result := Result + #13#10 + '- ' + Trim(Lines[I]);
  if Result = '' then
    Result := #13#10 + '- the check didn''t run to its end (code ' + IntToStr(Code) + ')';
  Result := Dir + ' can''t hold 6529 AI. Its programs run as an administrator and as SYSTEM, and accounts other ' +
    'than the administrators could change them there:' + Result + #13#10#13#10 +
    'Choose a folder in Program Files, or one that only the administrators can change.';
  Log('The install folder check refused ' + Dir + ': ' + Result);
end;

// The folder page: a folder that fails the check is refused there, where
// another can be chosen. A silent install is checked in PrepareToInstall.
function NextButtonClick(CurPageID: Integer): Boolean;
var
  Fault: String;
begin
  Result := True;
  if (CurPageID = wpSelectDir) and not WizardSilent then
  begin
    Fault := FolderFault(WizardDirValue);
    if Fault <> '' then
    begin
      MsgBox(Fault, mbError, MB_OK);
      Result := False;
    end;
  end;
end;

// Turns Windows Hypervisor Platform on with sessions.ps1, which exits 3010
// when Windows must restart to finish. It runs at ssInstall, from Setup's
// temporary folder, before the files go in: Inno Setup asks NeedRestart
// before ssPostInstall, so a restart found there would go unasked.
procedure TurnOnSessions;
var
  Code: Integer;
begin
  ExtractTemporaryFile('sessions.ps1');
  if not Exec(PowerShell, '-NoProfile -ExecutionPolicy Bypass -File "' +
    ExpandConstant('{tmp}\sessions.ps1') + '" -Action enable', '', SW_HIDE, ewWaitUntilTerminated, Code) then
  begin
    Log('sessions.ps1 could not run');
    Exit;
  end;
  Log(Format('sessions.ps1 -Action enable ended with %d', [Code]));
  if Code = 3010 then
    SessionsRestart := True
  else if Code <> 0 then
    SuppressibleMsgBox('Windows Hypervisor Platform couldn''t be turned on, so sessions can''t run on this ' +
      'computer. It needs a processor with hardware virtualization, turned on in the firmware settings. ' +
      'Everything else in 6529 AI works.', mbError, MB_OK, IDOK);
end;

function NeedRestart(): Boolean;
begin
  Result := SessionsRestart;
end;

// A display adapter Vulkan can run the models on: a working device
// (ConfigManagerErrorCode 0) on the PCI bus, with its maker's driver.
// Microsoft's own display drivers have no Vulkan driver beside them: the
// Basic Display Adapter, which Windows Server uses when no maker's driver
// is installed, the Basic Render Driver, Hyper-V's video and the Remote
// Display Adapter of a remote session.
function IsVulkanGpu(Name, Maker, PnpId: String; ErrorCode: Integer): Boolean;
var
  N: String;
begin
  N := Lowercase(Name);
  Result := (Pos('PCI\', Uppercase(PnpId)) = 1) and (ErrorCode = 0) and
    (Maker <> '') and (Maker <> '(Standard display types)') and (Pos('microsoft', Lowercase(Maker)) <> 1) and
    (Pos('basic display', N) = 0) and (Pos('basic render', N) = 0) and
    (Pos('remote display', N) = 0) and (Pos('hyper-v', N) = 0);
end;

// A WMI property as text: empty when WMI gives none.
function WmiText(V: Variant): String;
begin
  if VarIsEmpty(V) or VarIsNull(V) then
    Result := ''
  else
    Result := V;
end;

// The name of the first GPU for Vulkan that WMI lists, or '' for none.
// Raises an exception when WMI can't be asked.
function FindVulkanGpu: String;
var
  Locator, Service, Adapters, Adapter: Variant;
  I, ErrorCode: Integer;
  Name, Maker, PnpId: String;
  Counts: Boolean;
begin
  Result := '';
  Locator := CreateOleObject('WbemScripting.SWbemLocator');
  Service := Locator.ConnectServer('.', 'root\CIMV2');
  Adapters := Service.ExecQuery('SELECT Name, AdapterCompatibility, PNPDeviceID, ConfigManagerErrorCode FROM Win32_VideoController');
  Log(Format('WMI lists %d display adapter(s)', [Integer(Adapters.Count)]));
  for I := 0 to Adapters.Count - 1 do
  begin
    Adapter := Adapters.ItemIndex(I);
    Name := WmiText(Adapter.Name);
    Maker := WmiText(Adapter.AdapterCompatibility);
    PnpId := WmiText(Adapter.PNPDeviceID);
    if VarIsEmpty(Adapter.ConfigManagerErrorCode) or VarIsNull(Adapter.ConfigManagerErrorCode) then
      ErrorCode := -1
    else
      ErrorCode := Adapter.ConfigManagerErrorCode;
    Counts := IsVulkanGpu(Name, Maker, PnpId, ErrorCode);
    if Counts then
      Log(Format('Display adapter "%s", driver from "%s", device %s, error code %d: a GPU for Vulkan', [Name, Maker, PnpId, ErrorCode]))
    else
      Log(Format('Display adapter "%s", driver from "%s", device %s, error code %d: not a GPU for Vulkan', [Name, Maker, PnpId, ErrorCode]));
    if Counts and (Result = '') then
      Result := Name;
  end;
end;

// What the engine page preselects when /ENGINES is auto: Vulkan when a
// GPU for Vulkan and the Vulkan loader are both there. Note says why, for
// the page.
function VulkanByDefault(var Note: String): Boolean;
var
  Gpu: String;
  Loader: Boolean;
begin
  Loader := FileExists(ExpandConstant('{sys}\vulkan-1.dll'));
  Log(Format('The Vulkan loader %s is there: %d', [ExpandConstant('{sys}\vulkan-1.dll'), Ord(Loader)]));
  try
    Gpu := FindVulkanGpu;
  except
    Log('WMI could not list the display adapters: ' + GetExceptionMessage + '; the choice goes by the Vulkan loader alone');
    Note := '';
    Result := Loader;
    Exit;
  end;
  Result := Loader and (Gpu <> '');
  if Result then
    Note := 'This computer has a GPU for Vulkan: ' + Gpu + '.'
  else if Gpu <> '' then
    Note := 'This computer has a GPU, ' + Gpu + ', but no Vulkan driver, so the CPU is selected.'
  else
    Note := 'This computer has no GPU with its maker''s driver, so the CPU is selected.';
end;

procedure InitializeWizard;
var
  Asked, Note: String;
  Vulkan: Boolean;
begin
  PlacementPage := CreateInputOptionPage(wpSelectDir,
    'How this computer is used', 'Does a 6529 validator run on this computer too?',
    'We recommend a separate computer for the validator. On one computer, a flaw in an engine ' +
    'that an attacker exploits can reach the validator''s keys, and a busy model can slow the ' +
    'validator''s votes. Others can also link your validator to your 6529 AI by when the ' +
    'computer is on. Run 6529 AI on the computer with the GPU and the validator on another.',
    True, False);
  PlacementPage.Add('No: 6529 AI alone on this computer');
  PlacementPage.Add('Yes: 6529 AI beside a validator, below normal priority so the validator goes first');
  if ExpandConstant('{param:PLACEMENT|' + GetPreviousData('Placement', 'alone') + '}') = 'validator' then
    PlacementPage.SelectedValueIndex := 1
  else
    PlacementPage.SelectedValueIndex := 0;

  Asked := Lowercase(ExpandConstant('{param:ENGINES|' + GetPreviousData('Engines', 'auto') + '}'));
  Note := '';
  if Asked = 'vulkan' then
    Vulkan := True
  else if Asked = 'cpu' then
    Vulkan := False
  else
    Vulkan := VulkanByDefault(Note);
  if Vulkan then
    Log('/ENGINES=' + Asked + ': the engine page selects Vulkan')
  else
    Log('/ENGINES=' + Asked + ': the engine page selects the CPU');
  if Note <> '' then
    Note := #13#10#13#10 + Note;
  EnginePage := CreateInputOptionPage(PlacementPage.ID,
    'Where the models run', 'Run the models on the GPU or on the CPU?',
    'Vulkan runs the models on an NVIDIA, AMD or Intel GPU, and needs the GPU maker''s driver. ' +
    'The CPU engines run on any computer, more slowly.' + Note,
    True, False);
  EnginePage.Add('On the GPU, through Vulkan');
  EnginePage.Add('On the CPU only');
  if Vulkan then
    EnginePage.SelectedValueIndex := 0
  else
    EnginePage.SelectedValueIndex := 1;
end;

// The Ready to Install page: Inno Setup's own lines, then both answers.
function UpdateReadyMemo(Space, NewLine, MemoUserInfoInfo, MemoDirInfo, MemoTypeInfo,
  MemoComponentsInfo, MemoGroupInfo, MemoTasksInfo: String): String;
var
  S: String;
begin
  S := '';
  if MemoDirInfo <> '' then
    S := S + MemoDirInfo + NewLine + NewLine;
  if MemoGroupInfo <> '' then
    S := S + MemoGroupInfo + NewLine + NewLine;
  if MemoTasksInfo <> '' then
    S := S + MemoTasksInfo + NewLine + NewLine;
  S := S + 'How this computer is used:' + NewLine + Space +
    PlacementPage.CheckListBox.ItemCaption[PlacementPage.SelectedValueIndex] + NewLine + NewLine;
  S := S + 'Where the models run:' + NewLine + Space +
    EnginePage.CheckListBox.ItemCaption[EnginePage.SelectedValueIndex];
  Result := S;
end;

function Placement(Param: String): String;
begin
  if PlacementPage.SelectedValueIndex = 1 then Result := 'validator' else Result := 'alone';
end;

function Engines(Param: String): String;
begin
  if EnginePage.SelectedValueIndex = 1 then Result := 'cpu' else Result := 'vulkan';
end;

// Inno's [Run] waits for a process but does not fail Setup on a nonzero
// result. A failed registration needs repair even when all files copied.
function ServiceConfigured: Boolean;
begin
  Result := RegistrationComplete;
end;

procedure InstallService;
var
  Args, NoStart: String;
  Code: Integer;
begin
  WizardForm.StatusLabel.Caption := 'Setting up the 6529 AI service...';
  NoStart := ExpandConstant('{param:NOSTART|0}');
  if NoStart <> '0' then NoStart := '1';
  Args := '-NoProfile -NonInteractive -ExecutionPolicy Bypass -File ' + Quoted(SetupScript('')) +
    ' -Action install -App ' + Quoted(ExpandConstant('{app}')) +
    ' -Placement ' + Placement('') + ' -Engines ' + Engines('') + ' -NoStart ' + NoStart +
    ' -ForSid ' + Quoted(ForSid('')) + ' -ForData ' + Quoted(ForData(''));
  if not ExecAndLogOutput(PowerShell, Args, '', SW_HIDE, ewWaitUntilTerminated, Code, nil) then
    Log(Format('Could not run service.ps1 (Windows error %d)', [Code]))
  else
  begin
    Log(Format('service.ps1 -Action install ended with %d', [Code]));
    RegistrationComplete := Code = 0;
  end;
  if not RegistrationComplete then
    SuppressibleMsgBox('Setup copied the files but could not register the service or updater. ' +
      'Check Task Scheduler and run Setup again as an administrator. Use /LOG for details.',
      mbError, MB_OK, IDOK);
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssInstall then
  begin
    if ((not WizardSilent) and WizardIsTaskSelected('sessions')) or
       (ExpandConstant('{param:SESSIONS|0}') = '1') then
      TurnOnSessions;
  end
  else if CurStep = ssPostInstall then
    InstallService;
end;

function GetCustomSetupExitCode: Integer;
begin
  if RegistrationComplete then Result := 0 else Result := 20;
end;

// The answers of the install before this one, for an upgrade.
procedure RegisterPreviousData(PreviousDataKey: Integer);
begin
  SetPreviousData(PreviousDataKey, 'Placement', Placement(''));
  SetPreviousData(PreviousDataKey, 'Engines', Engines(''));
end;

// Before anything changes: the folder check, then the service of an
// earlier install stopped, so its files can change, by Setup's own copy
// of service.ps1. An install that moves stops the old folder's programs
// too. A refused folder ends a silent install with code 7.
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Code: Integer;
  Prev: String;
begin
  Result := FolderFault(ExpandConstant('{app}'));
  if Result <> '' then
    Exit;
  Exec(PowerShell, '-NoProfile -NonInteractive -ExecutionPolicy Bypass -File ' + Quoted(SetupScript('')) +
    ' -Action stop -App ' + Quoted(ExpandConstant('{app}')), '', SW_HIDE, ewWaitUntilTerminated, Code);
  Prev := WizardForm.PrevAppDir;
  if (Prev <> '') and (CompareText(Prev, ExpandConstant('{app}')) <> 0) and DirExists(Prev) then
    Exec(PowerShell, '-NoProfile -NonInteractive -ExecutionPolicy Bypass -File ' + Quoted(SetupScript('')) +
      ' -Action stop -App ' + Quoted(Prev), '', SW_HIDE, ewWaitUntilTerminated, Code);
end;

// The data folder install.json names: the account whose service this
// is, which may not be the administrator who uninstalls. Read before
// service.ps1 removes the file.
function RecordedDataDir: String;
var
  Json: AnsiString;
  S: String;
  I: Integer;
begin
  Result := '';
  if not LoadStringFromFile(ExpandConstant('{commonappdata}\6529-ai-updater\install.json'), Json) then
    Exit;
  S := String(Json);
  I := Pos('"data_dir":"', S);
  if I = 0 then
    Exit;
  S := Copy(S, I + Length('"data_dir":"'), Length(S));
  I := Pos('"', S);
  if I = 0 then
    Exit;
  S := Copy(S, 1, I - 1);
  StringChangeEx(S, '\\', '\', True);
  Result := S;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Data: String;
begin
  if CurUninstallStep = usUninstall then
    UninstallData := RecordedDataDir;
  if CurUninstallStep = usPostUninstall then
  begin
    Data := UninstallData;
    if Data = '' then
      Data := ExpandConstant('{localappdata}\6529-ai');
    if DirExists(Data) and not UninstallSilent then
      if MsgBox('Delete the data folder too?' + #13#10 + Data + #13#10#13#10 +
         'It holds your models, your keys and your settings. This can''t be undone.',
         mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES then
        DelTree(Data, True, True, True);
  end;
end;
