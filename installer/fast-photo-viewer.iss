; Fast Photo Viewer Windows setup (Inno Setup 6). Per user, no administrator rights, with an uninstaller.
;
;   iscc installer\fast-photo-viewer.iss
;
; The same file updates: run over an existing install it finds the previous folder by itself (same AppId +
; UsePreviousAppDir) and replaces the program. The app's own updater (src/update.rs) runs it as
;   ...-setup.exe /SILENT /SUPPRESSMSGBOXES /NORESTART /LAUNCH=1 /DIR=<folder> /OPEN=<picture>

#ifndef AppVersion
  ; scripts\bump-version.ps1 keeps this in sync with Cargo.toml
  #define AppVersion "1.1.0"
#endif
#define Name "Fast Photo Viewer"
#define ExeName "fast-photo-viewer.exe"
#define Key "Software\Akulav\Fast Photo Viewer"
#define ProgId "Akulav.FastPhotoViewer"
; the list in src\decode.rs (a test compares them)
#define Extensions "jpg,jpeg,jpe,jfif,png,apng,webp,gif,bmp,dib,avif,heic,heif,hif,jxl,tif,tiff,svg,svgz,ico,tga,dds,psd,qoi,hdr,exr,pbm,pgm,ppm,pnm,pam,ff,jxr,wdp,dng,cr2,cr3,nef,arw,orf,rw2,raf,pef,srw"

[Setup]
; never change the AppId: it is how an update or the uninstaller finds this install
AppId={{7C0D5E1B-3A94-4F2E-9B67-D1A8F04C52E3}
AppName={#Name}
AppVersion={#AppVersion}
AppVerName={#Name} {#AppVersion}
AppPublisher=Akulav
AppCopyright=Made by Akulav
AppPublisherURL=https://github.com/Akulav/fast-photo-viewer
AppSupportURL=https://github.com/Akulav/fast-photo-viewer/issues
AppUpdatesURL=https://github.com/Akulav/fast-photo-viewer/releases
VersionInfoCompany=Akulav
VersionInfoCopyright=Made by Akulav
VersionInfoProductName={#Name}
VersionInfoDescription={#Name} Setup
VersionInfoVersion={#AppVersion}
DefaultDirName={localappdata}\{#Name}
DisableWelcomePage=no
DisableDirPage=no
UsePreviousAppDir=yes
DisableProgramGroupPage=yes
DirExistsWarning=no
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
LicenseFile=..\LICENSE
OutputDir=Output
OutputBaseFilename=FastPhotoViewer-setup
SetupIconFile=..\assets\icon.ico
UninstallDisplayIcon={app}\{#ExeName}
UninstallDisplayName={#Name}
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes
CloseApplications=force
RestartApplications=no
ChangesAssociations=yes

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "..\target\release\{#ExeName}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#Name}"; Filename: "{app}\{#ExeName}"
Name: "{autodesktop}\{#Name}"; Filename: "{app}\{#ExeName}"; Tasks: desktopicon

; "Open with" and Settings > Default apps. Windows lets only the user choose the default.
[Registry]
Root: HKCU; Subkey: "Software\Akulav"; Flags: uninsdeletekeyifempty
Root: HKCU; Subkey: "{#Key}"; Flags: uninsdeletekey
Root: HKCU; Subkey: "{#Key}\Capabilities"; ValueType: string; ValueName: "ApplicationName"; ValueData: "{#Name}"
Root: HKCU; Subkey: "{#Key}\Capabilities"; ValueType: string; ValueName: "ApplicationDescription"; ValueData: "A fast photo viewer, made by Akulav"
Root: HKCU; Subkey: "Software\RegisteredApplications"; ValueType: string; ValueName: "{#Name}"; ValueData: "{#Key}\Capabilities"; Flags: uninsdeletevalue
Root: HKCU; Subkey: "Software\Classes\{#ProgId}"; ValueType: string; ValueData: "Picture"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\{#ProgId}\DefaultIcon"; ValueType: string; ValueData: "{app}\{#ExeName},0"
Root: HKCU; Subkey: "Software\Classes\{#ProgId}\shell\open\command"; ValueType: string; ValueData: """{app}\{#ExeName}"" ""%1"""
#define Rest Extensions + ","
#define Ext ""
#sub Associate
  #expr Ext = Copy(Rest, 1, Pos(",", Rest) - 1)
  #expr Rest = Copy(Rest, Pos(",", Rest) + 1)
Root: HKCU; Subkey: "{#Key}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".{#Ext}"; ValueData: "{#ProgId}"
Root: HKCU; Subkey: "Software\Classes\.{#Ext}\OpenWithProgids"; ValueType: string; ValueName: "{#ProgId}"; ValueData: ""; Flags: uninsdeletevalue
#endsub
#for {0; Len(Rest) > 0; 0} Associate

[Run]
Filename: "{app}\{#ExeName}"; Description: "{cm:LaunchProgram,{#Name}}"; Flags: nowait postinstall skipifsilent unchecked
Filename: "ms-settings:defaultapps?registeredAppUser=Fast%20Photo%20Viewer"; Description: "Choose which pictures open with {#Name}"; Flags: shellexec nowait postinstall skipifsilent
; an update started by the app: open the new version with the same picture
Filename: "{app}\{#ExeName}"; Parameters: """{param:OPEN|}"""; Flags: nowait; Check: LaunchAfterUpdate

[Code]
function LaunchAfterUpdate(): Boolean;
begin
  Result := WizardSilent and (ExpandConstant('{param:LAUNCH|0}') = '1');
end;
