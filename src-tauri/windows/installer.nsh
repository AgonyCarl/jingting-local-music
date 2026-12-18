; 静听（LocalMusicPlayer）NSIS 安装钩子 —— PRD P0-17。
;
; 作用：
;   1. 资源管理器里选中音频文件 → 右键「用静听打开」；
;   2. 选中文件夹 / 在文件夹空白处右键 → 「用静听打开文件夹」。
;
; 生效条件：必须在 tauri.windows.conf.json 的 bundle.windows.nsis.installerHooks
; 里引用本文件；只放在 src-tauri/windows/ 目录下不会自动加载。
;
; 为什么用 SystemFileAssociations 而不是直接写 .mp3：
;   直接写 HKCU\Software\Classes\.mp3 会把静听变成默认播放器，挤掉用户原有的关联；
;   SystemFileAssociations 只是在「打开方式」之外多加一个动词，不改默认项。
;   默认关联由 tauri.conf.json 的 bundle.fileAssociations 负责（5 种 P0 格式）。
;
; 全部写 HKCU（当前用户），与 installMode = currentUser 一致，不需要管理员权限。

!define LMP_EXE "$INSTDIR\LocalMusicPlayer.exe"
!define LMP_CLASSES "Software\Classes"

; ---- 单个扩展名的「用静听打开」动词 ----
!macro LMP_RegisterExt EXT
  WriteRegStr HKCU "${LMP_CLASSES}\SystemFileAssociations\.${EXT}\shell\静听" "" "用静听打开"
  WriteRegStr HKCU "${LMP_CLASSES}\SystemFileAssociations\.${EXT}\shell\静听" "Icon" "${LMP_EXE},0"
  WriteRegStr HKCU "${LMP_CLASSES}\SystemFileAssociations\.${EXT}\shell\静听\command" "" "$\"${LMP_EXE}$\" $\"%1$\""
!macroend

!macro LMP_UnregisterExt EXT
  DeleteRegKey HKCU "${LMP_CLASSES}\SystemFileAssociations\.${EXT}\shell\静听"
!macroend

; ---- 安装完成后写右键菜单 ----
!macro NSIS_HOOK_POSTINSTALL
  !insertmacro LMP_RegisterExt mp3
  !insertmacro LMP_RegisterExt flac
  !insertmacro LMP_RegisterExt wav
  !insertmacro LMP_RegisterExt ogg
  !insertmacro LMP_RegisterExt m4a

  ; 选中文件夹后右键
  WriteRegStr HKCU "${LMP_CLASSES}\Directory\shell\静听" "" "用静听打开文件夹"
  WriteRegStr HKCU "${LMP_CLASSES}\Directory\shell\静听" "Icon" "${LMP_EXE},0"
  WriteRegStr HKCU "${LMP_CLASSES}\Directory\shell\静听\command" "" "$\"${LMP_EXE}$\" $\"%1$\""

  ; 在文件夹空白处右键（%V = 当前目录）
  WriteRegStr HKCU "${LMP_CLASSES}\Directory\Background\shell\静听" "" "用静听打开此文件夹"
  WriteRegStr HKCU "${LMP_CLASSES}\Directory\Background\shell\静听" "Icon" "${LMP_EXE},0"
  WriteRegStr HKCU "${LMP_CLASSES}\Directory\Background\shell\静听\command" "" "$\"${LMP_EXE}$\" $\"%V$\""
!macroend

; ---- 卸载后清理右键菜单 ----
!macro NSIS_HOOK_POSTUNINSTALL
  !insertmacro LMP_UnregisterExt mp3
  !insertmacro LMP_UnregisterExt flac
  !insertmacro LMP_UnregisterExt wav
  !insertmacro LMP_UnregisterExt ogg
  !insertmacro LMP_UnregisterExt m4a

  DeleteRegKey HKCU "${LMP_CLASSES}\Directory\shell\静听"
  DeleteRegKey HKCU "${LMP_CLASSES}\Directory\Background\shell\静听"
!macroend
