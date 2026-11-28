Unicode True

!include "MUI2.nsh"

!ifndef VERSION
  !define VERSION "0.0.0"
!endif

!ifndef OUTFILE
  !define OUTFILE "..\..\dist\MdView-${VERSION}-x64-setup.exe"
!endif

!define APP_NAME "MdView"
!define EXE_NAME "mdview.exe"
!define PROG_ID "MdView.Markdown"
!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_NAME}"

Name "${APP_NAME} ${VERSION}"
OutFile "${OUTFILE}"
InstallDir "$LOCALAPPDATA\Programs\${APP_NAME}"
InstallDirRegKey HKCU "${UNINST_KEY}" "InstallLocation"
RequestExecutionLevel user
SetCompressor /SOLID lzma

!define MUI_ICON "..\..\assets\icon.ico"
!define MUI_UNICON "..\..\assets\icon.ico"
!define MUI_ABORTWARNING

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "Japanese"
!insertmacro MUI_LANGUAGE "English"

Section "Install"
  SetOutPath "$INSTDIR"
  File "..\..\target\release\${EXE_NAME}"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  ; スタートメニューショートカット（ユーザー単位）
  CreateDirectory "$SMPROGRAMS\${APP_NAME}"
  CreateShortcut "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk" "$INSTDIR\${EXE_NAME}" "" "$INSTDIR\${EXE_NAME}" 0
  CreateShortcut "$SMPROGRAMS\${APP_NAME}\Uninstall ${APP_NAME}.lnk" "$INSTDIR\uninstall.exe"

  ; アプリと機能への登録（HKCU）
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayName" "${APP_NAME}"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINST_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayIcon" "$INSTDIR\${EXE_NAME},0"
  WriteRegStr HKCU "${UNINST_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoRepair" 1

  ; .md / .markdown ファイル関連付け（HKCU）
  WriteRegStr HKCU "Software\Classes\${PROG_ID}" "" "Markdown Document"
  WriteRegStr HKCU "Software\Classes\${PROG_ID}\DefaultIcon" "" "$INSTDIR\${EXE_NAME},0"
  WriteRegStr HKCU "Software\Classes\${PROG_ID}\shell\open\command" "" '"$INSTDIR\${EXE_NAME}" "%1"'
  WriteRegStr HKCU "Software\Classes\.md\OpenWithProgids" "${PROG_ID}" ""
  WriteRegStr HKCU "Software\Classes\.markdown\OpenWithProgids" "${PROG_ID}" ""
  System::Call 'Shell32::SHChangeNotify(i 0x8000000, i 0, i 0, i 0)'

  ; ユーザー環境変数 PATH へ追加
  nsExec::ExecToLog "powershell.exe -NoProfile -Command $\"$$p=[Environment]::GetEnvironmentVariable('Path','User');if(-not $$p){$$p=''};if(($$p -split ';') -notcontains '$INSTDIR'){[Environment]::SetEnvironmentVariable('Path',($$p+';$INSTDIR').TrimStart(';'),'User')}$\""
  SendMessage 0xFFFF 0x001A 0 "STR:Environment" /TIMEOUT=5000
SectionEnd

Section "Uninstall"
  ; ユーザー環境変数 PATH から削除
  nsExec::ExecToLog "powershell.exe -NoProfile -Command $\"$$p=[Environment]::GetEnvironmentVariable('Path','User');if($$p){$$n=($$p -split ';'|Where-Object{$$_ -ne '$INSTDIR'})-join ';';[Environment]::SetEnvironmentVariable('Path',$$n,'User')}$\""
  SendMessage 0xFFFF 0x001A 0 "STR:Environment" /TIMEOUT=5000

  ; ファイル関連付けの削除
  DeleteRegValue HKCU "Software\Classes\.md\OpenWithProgids" "${PROG_ID}"
  DeleteRegValue HKCU "Software\Classes\.markdown\OpenWithProgids" "${PROG_ID}"
  DeleteRegKey HKCU "Software\Classes\${PROG_ID}"
  System::Call 'Shell32::SHChangeNotify(i 0x8000000, i 0, i 0, i 0)'

  ; アンインストール登録・ショートカット・実行ファイルの削除
  DeleteRegKey HKCU "${UNINST_KEY}"
  Delete "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk"
  Delete "$SMPROGRAMS\${APP_NAME}\Uninstall ${APP_NAME}.lnk"
  RMDir "$SMPROGRAMS\${APP_NAME}"

  Delete "$INSTDIR\${EXE_NAME}"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
SectionEnd
