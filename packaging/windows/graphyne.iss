; Graphyne's Windows installer (Inno Setup 6). Built by packaging\package-windows.ps1 from the
; unpacked package:
;   ISCC.exe /DAppVersion=0.1.0 /DNumericVersion=0.1.0.0 /DSourceDir=<package folder> /DOutputDir=<dist> graphyne.iss
; Installs for the current user (no administrator rights, %LOCALAPPDATA%\Programs\Graphyne) or,
; when chosen, for everyone (Program Files); the folder can be changed. Start menu entry,
; optional desktop shortcut, Graphyne on PATH, "Open with Graphyne" for folders, an uninstaller.
; The language page runs `graphyne --install-tools <languages>` afterwards: compilers through
; winget, Graphyne's debuggers and language servers.
; Graphyne's own update (Update in its card) runs this setup silently with
;   /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /UPDATE=1 /WAITPID=<pid> /RELAUNCH=1
; which waits for that Graphyne to quit, skips the language tools and starts Graphyne again.

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef NumericVersion
  #define NumericVersion "0.0.0.0"
#endif
; x64 (the default) or x86 (32-bit Windows; also runs on 64-bit Windows).
#ifndef Arch
  #define Arch "x64"
#endif
#ifndef SourceDir
  #error SourceDir (the unpacked package) is required
#endif
#ifndef OutputDir
  #define OutputDir "."
#endif

[Setup]
AppId={{2687A74A-0E4A-41C1-B15D-80D239D453E9}
AppName=Graphyne
AppVersion={#AppVersion}
AppVerName=Graphyne {#AppVersion}
AppPublisher=Graphyne
AppPublisherURL=https://github.com/mrsmirkk/graphyne
AppSupportURL=https://github.com/mrsmirkk/graphyne/issues
AppUpdatesURL=https://github.com/mrsmirkk/graphyne/releases
VersionInfoVersion={#NumericVersion}
VersionInfoProductVersion={#NumericVersion}
VersionInfoProductTextVersion={#AppVersion}
DefaultDirName={autopf}\Graphyne
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog commandline
#if Arch == "x64"
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
#endif
MinVersion=10.0.17763
OutputDir={#OutputDir}
OutputBaseFilename=Graphyne-{#AppVersion}-windows-{#Arch}-setup
SetupIconFile=..\..\crates\graphyne\graphyne.ico
UninstallDisplayIcon={app}\graphyne.exe
UninstallDisplayName=Graphyne
LicenseFile=..\..\LICENSE
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
; Room for the language page: its explanation and all 13 languages without scrolling.
WizardSizePercent=120,130
ChangesEnvironment=yes
ChangesAssociations=yes
CloseApplications=yes
RestartApplications=no

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "ru"; MessagesFile: "compiler:Languages\Russian.isl"

[CustomMessages]
en.AddToPath=Add Graphyne to PATH (run "graphyne <folder>" in a terminal)
ru.AddToPath=Добавить Graphyne в PATH (команда «graphyne <папка>» в терминале)
en.ContextMenu=Add "Open with Graphyne" to the folder menu in Explorer
ru.ContextMenu=Добавить «Открыть в Graphyne» в меню папок Проводника
en.OpenWithGraphyne=Open with Graphyne
ru.OpenWithGraphyne=Открыть в Graphyne
en.SystemGroup=Integration:
ru.SystemGroup=Интеграция с системой:
en.LangsGroup=Languages to get ready
ru.LangsGroup=Подготовить языки
en.TypeCustom=Languages of your choice
ru.TypeCustom=Выбранные языки
en.LangsHint=For each language you tick, Setup installs what is missing: the compiler or runtime (through winget, Windows' package manager; some ask for administrator rights), the debugger and the language server. What is already installed is kept. You can come back for more languages by running Setup again.
ru.LangsHint=Для отмеченных языков установщик поставит то, чего не хватает: компилятор или среду (через winget, менеджер пакетов Windows; некоторые попросят права администратора), отладчик и языковой сервер. Уже установленное не трогается. Добавить языки можно позже, запустив установщик снова.
en.InstallingTools=Getting the languages ready (a console window shows the progress)…
ru.InstallingTools=Подготовка языков (ход установки — в окне консоли)…
en.LangPython=Python: Python 3.14, debugpy, basedpyright
ru.LangPython=Python: Python 3.14, отладчик debugpy, basedpyright
en.LangJavaScript=JavaScript / TypeScript: Node.js LTS, js-debug, TypeScript
ru.LangJavaScript=JavaScript / TypeScript: Node.js LTS, отладчик js-debug, TypeScript
en.LangGo=Go: Go, Delve, gopls
ru.LangGo=Go: Go, отладчик Delve, gopls
en.LangRust=Rust: rustup and Rust, CodeLLDB, rust-analyzer
ru.LangRust=Rust: rustup и Rust, отладчик CodeLLDB, rust-analyzer
en.LangCpp=C / C++: GCC and GDB (MinGW-w64), clangd (LLVM)
ru.LangCpp=C / C++: GCC и GDB (MinGW-w64), clangd (LLVM)
en.LangCSharp=C#: .NET SDK 10, netcoredbg, csharp-ls
ru.LangCSharp=C#: .NET SDK 10, отладчик netcoredbg, csharp-ls
en.LangJava=Java: JDK 21 (Eclipse Temurin), Eclipse JDT LS
ru.LangJava=Java: JDK 21 (Eclipse Temurin), Eclipse JDT LS
en.LangKotlin=Kotlin: JDK 21, Kotlin compiler, Kotlin LSP (1.2 GB)
ru.LangKotlin=Kotlin: JDK 21, компилятор Kotlin, Kotlin LSP (1,2 ГБ)
en.LangScala=Scala: JDK 21, Scala CLI, Metals
ru.LangScala=Scala: JDK 21, Scala CLI, Metals
en.LangPhp=PHP: PHP 8.4, Xdebug, Node.js and intelephense
ru.LangPhp=PHP: PHP 8.4, отладчик Xdebug, Node.js и intelephense
en.LangRuby=Ruby: Ruby 3.4 with DevKit, Ruby LSP
ru.LangRuby=Ruby: Ruby 3.4 с DevKit, Ruby LSP
en.LangDart=Dart: Dart SDK
ru.LangDart=Dart: Dart SDK
en.LangLua=Lua: lua-debug, lua-language-server
ru.LangLua=Lua: отладчик lua-debug, lua-language-server

[Types]
Name: "custom"; Description: "{cm:TypeCustom}"; Flags: iscustom

[Components]
Name: "langs"; Description: "{cm:LangsGroup}"; Flags: dontinheritcheck
Name: "langs\python"; Description: "{cm:LangPython}"; Flags: dontinheritcheck
Name: "langs\javascript"; Description: "{cm:LangJavaScript}"; Flags: dontinheritcheck
Name: "langs\go"; Description: "{cm:LangGo}"; Flags: dontinheritcheck
Name: "langs\rust"; Description: "{cm:LangRust}"; Flags: dontinheritcheck
Name: "langs\cpp"; Description: "{cm:LangCpp}"; Flags: dontinheritcheck
Name: "langs\csharp"; Description: "{cm:LangCSharp}"; Flags: dontinheritcheck
Name: "langs\java"; Description: "{cm:LangJava}"; Flags: dontinheritcheck
Name: "langs\kotlin"; Description: "{cm:LangKotlin}"; Flags: dontinheritcheck
Name: "langs\scala"; Description: "{cm:LangScala}"; Flags: dontinheritcheck
Name: "langs\php"; Description: "{cm:LangPhp}"; Flags: dontinheritcheck
Name: "langs\ruby"; Description: "{cm:LangRuby}"; Flags: dontinheritcheck
Name: "langs\dart"; Description: "{cm:LangDart}"; Flags: dontinheritcheck
Name: "langs\lua"; Description: "{cm:LangLua}"; Flags: dontinheritcheck

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "addtopath"; Description: "{cm:AddToPath}"; GroupDescription: "{cm:SystemGroup}"
Name: "contextmenu"; Description: "{cm:ContextMenu}"; GroupDescription: "{cm:SystemGroup}"

[Files]
Source: "{#SourceDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\Graphyne"; Filename: "{app}\graphyne.exe"
Name: "{autodesktop}\Graphyne"; Filename: "{app}\graphyne.exe"; Tasks: desktopicon

[Registry]
; Win+R "graphyne".
Root: HKA; Subkey: "Software\Microsoft\Windows\CurrentVersion\App Paths\graphyne.exe"; ValueType: string; ValueName: ""; ValueData: "{app}\graphyne.exe"; Flags: uninsdeletekey
; Explorer: a folder's menu, and the menu of a folder's background.
Root: HKA; Subkey: "Software\Classes\Directory\shell\Graphyne"; ValueType: string; ValueName: ""; ValueData: "{cm:OpenWithGraphyne}"; Tasks: contextmenu; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\Directory\shell\Graphyne"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\graphyne.exe"""; Tasks: contextmenu
Root: HKA; Subkey: "Software\Classes\Directory\shell\Graphyne\command"; ValueType: string; ValueName: ""; ValueData: """{app}\graphyne.exe"" ""%V"""; Tasks: contextmenu
Root: HKA; Subkey: "Software\Classes\Directory\Background\shell\Graphyne"; ValueType: string; ValueName: ""; ValueData: "{cm:OpenWithGraphyne}"; Tasks: contextmenu; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\Directory\Background\shell\Graphyne"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\graphyne.exe"""; Tasks: contextmenu
Root: HKA; Subkey: "Software\Classes\Directory\Background\shell\Graphyne\command"; ValueType: string; ValueName: ""; ValueData: """{app}\graphyne.exe"" ""%V"""; Tasks: contextmenu

[Run]
; The language page: as the user who started Setup (their tools folder, their winget), not
; as the administrator an all-users install elevated to.
Filename: "{app}\graphyne.exe"; Parameters: "--install-tools {code:SelectedLangs}{code:NoWaitArg}"; StatusMsg: "{cm:InstallingTools}"; Flags: runasoriginaluser waituntilterminated; Check: ToolsWanted
Filename: "{app}\graphyne.exe"; Description: "{cm:LaunchProgram,Graphyne}"; Flags: nowait postinstall skipifsilent runasoriginaluser
; After an update started from Graphyne: Graphyne again, with the projects that were open.
Filename: "{app}\graphyne.exe"; Parameters: "--reopen-session"; Flags: nowait runasoriginaluser; Check: RelaunchWanted

[Code]
const
  SYNCHRONIZE = $00100000;
  LangIds = 'python,javascript,go,rust,cpp,csharp,java,kotlin,scala,php,ruby,dart,lua';

function OpenProcess(Access: Cardinal; Inherit: Boolean; Pid: Cardinal): THandle;
  external 'OpenProcess@kernel32.dll stdcall';
function WaitForSingleObject(Handle: THandle; Milliseconds: Cardinal): Cardinal;
  external 'WaitForSingleObject@kernel32.dll stdcall';
function CloseHandle(Handle: THandle): Boolean;
  external 'CloseHandle@kernel32.dll stdcall';

function IsUpdate: Boolean;
begin
  Result := ExpandConstant('{param:UPDATE|0}') = '1';
end;

function RelaunchWanted: Boolean;
begin
  Result := ExpandConstant('{param:RELAUNCH|0}') = '1';
end;

function SelectedLangs(Param: String): String;
var
  Rest, Id: String;
  P: Integer;
begin
  Result := '';
  Rest := LangIds + ',';
  while Rest <> '' do
  begin
    P := Pos(',', Rest);
    Id := Copy(Rest, 1, P - 1);
    Delete(Rest, 1, P);
    if WizardIsComponentSelected('langs\' + Id) then
    begin
      if Result <> '' then Result := Result + ',';
      Result := Result + Id;
    end;
  end;
end;

{ A silent install: the tools' console window doesn't wait for Enter after a failure. }
function NoWaitArg(Param: String): String;
begin
  if WizardSilent then Result := ' --no-wait' else Result := '';
end;

function ToolsWanted: Boolean;
begin
  Result := (not IsUpdate) and (SelectedLangs('') <> '');
end;

{ Graphyne's update: wait for the copy that started Setup to quit before its files are replaced. }
function InitializeSetup: Boolean;
var
  Pid: Integer;
  Handle: THandle;
begin
  Pid := StrToIntDef(ExpandConstant('{param:WAITPID|0}'), 0);
  if Pid > 0 then
  begin
    Handle := OpenProcess(SYNCHRONIZE, False, Pid);
    if Handle <> 0 then
    begin
      WaitForSingleObject(Handle, 60000);
      CloseHandle(Handle);
    end;
  end;
  Result := True;
end;

{ The language page: the explanation, all of it, above the list. }
procedure InitializeWizard;
var
  Grown: Integer;
begin
  WizardForm.SelectComponentsLabel.Caption := CustomMessage('LangsHint');
  Grown := WizardForm.AdjustLabelHeight(WizardForm.SelectComponentsLabel);
  WizardForm.TypesCombo.Top := WizardForm.TypesCombo.Top + Grown;
  WizardForm.ComponentsList.Top := WizardForm.ComponentsList.Top + Grown;
  WizardForm.ComponentsList.Height := WizardForm.ComponentsList.Height - Grown;
end;

{ PATH: the user's for a per-user install, the machine's for everyone. }
function EnvRoot: Integer;
begin
  if IsAdminInstallMode then Result := HKEY_LOCAL_MACHINE else Result := HKEY_CURRENT_USER;
end;

function EnvKey: String;
begin
  if IsAdminInstallMode then
    Result := 'SYSTEM\CurrentControlSet\Control\Session Manager\Environment'
  else
    Result := 'Environment';
end;

function SamePath(A, B: String): Boolean;
begin
  Result := CompareText(RemoveBackslashUnlessRoot(Trim(A)), RemoveBackslashUnlessRoot(Trim(B))) = 0;
end;

procedure AddToPath(Dir: String);
var
  Path, Rest, Item: String;
  P: Integer;
begin
  if not RegQueryStringValue(EnvRoot, EnvKey, 'Path', Path) then Path := '';
  Rest := Path + ';';
  while Rest <> '' do
  begin
    P := Pos(';', Rest);
    Item := Copy(Rest, 1, P - 1);
    Delete(Rest, 1, P);
    if SamePath(Item, Dir) then Exit;
  end;
  if (Path <> '') and (Copy(Path, Length(Path), 1) <> ';') then Path := Path + ';';
  RegWriteExpandStringValue(EnvRoot, EnvKey, 'Path', Path + Dir);
end;

{ Drop `Dir` from PATH, and (Under <> '') every entry inside the folder Under. }
procedure RemoveFromPath(Root: Integer; Key, Dir, Under: String);
var
  Path, Rest, Item, Kept: String;
  P: Integer;
  Changed: Boolean;
begin
  if not RegQueryStringValue(Root, Key, 'Path', Path) then Exit;
  Rest := Path + ';';
  Kept := '';
  Changed := False;
  while Rest <> '' do
  begin
    P := Pos(';', Rest);
    Item := Copy(Rest, 1, P - 1);
    Delete(Rest, 1, P);
    if (Item = '') then Continue;
    if SamePath(Item, Dir) or ((Under <> '') and (Pos(Uppercase(AddBackslash(Under)), Uppercase(AddBackslash(Item))) = 1)) then
      Changed := True
    else
    begin
      if Kept <> '' then Kept := Kept + ';';
      Kept := Kept + Item;
    end;
  end;
  if Changed then RegWriteExpandStringValue(Root, Key, 'Path', Kept);
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then
  begin
    if WizardIsTaskSelected('addtopath') then
      AddToPath(ExpandConstant('{app}'))
    else
      RemoveFromPath(EnvRoot, EnvKey, ExpandConstant('{app}'), '');
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then
  begin
    RemoveFromPath(EnvRoot, EnvKey, ExpandConstant('{app}'), '');
    { kotlinc, which --install-tools put on the user's PATH from Graphyne's tools folder. }
    RemoveFromPath(HKEY_CURRENT_USER, 'Environment', '', ExpandConstant('{userappdata}\Graphyne\tools'));
  end;
end;
