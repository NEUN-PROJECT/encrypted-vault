; Inno Setup 6. Dipanggil oleh scripts/build-windows.ps1:
;   iscc /DAppVersion=0.2.0 /DSourceExe=..\..\target\release\neun-vault.exe packaging\windows\neun-vault.iss
#ifndef AppVersion
  #define AppVersion "0.2.0"
#endif
#ifndef SourceExe
  #define SourceExe "..\..\target\release\neun-vault.exe"
#endif

[Setup]
AppId={{6F1B2E0A-4C7D-4E55-9A3B-5E0D7A1C2B90}
AppName=NEUN Vault
AppVersion={#AppVersion}
AppPublisher=NEUN Vault
DefaultDirName={autopf}\NEUN Vault
DefaultGroupName=NEUN Vault
DisableProgramGroupPage=yes
OutputDir=..\..\dist
OutputBaseFilename=neun-vault-setup-{#AppVersion}
SetupIconFile=..\..\assets\icon.ico
UninstallDisplayIcon={app}\neun-vault.exe
Compression=lzma2
SolidCompression=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequiredOverridesAllowed=dialog
WizardStyle=modern

[Languages]
Name: "indonesian"; MessagesFile: "compiler:Languages\Indonesian.isl"

[Tasks]
Name: "desktopicon"; Description: "Buat pintasan di Desktop"; GroupDescription: "Pintasan:"; Flags: unchecked

[Files]
Source: "{#SourceExe}"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\NEUN Vault"; Filename: "{app}\neun-vault.exe"
Name: "{autodesktop}\NEUN Vault"; Filename: "{app}\neun-vault.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\neun-vault.exe"; Description: "Jalankan NEUN Vault"; Flags: nowait postinstall skipifsilent
; Catatan: data lokal (setelan, ID perangkat, file sementara) ada di %LOCALAPPDATA%\NeunVault dan TIDAK dihapus saat uninstall.
