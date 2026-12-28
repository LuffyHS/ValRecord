; Instalador do ValRecord: um arquivo só, para o usuário atual, sem senha de administrador.
;
;   makensis -DPACOTE=<pasta> instalador\ValRecord.nsi
;
; <pasta> (caminho inteiro, ou a partir daqui) tem ValRecord.exe, ffmpeg.exe,
; ffmpeg-LICENSE.txt, ffmpeg-captura.patch, supressor-LICENSE.txt e README.md.
; Aqui ficam as telas, os arquivos e o registro do Windows. O que depende de conhecer o app é
; pedido ao próprio ValRecord.exe (src\instalar.rs).
Unicode true
ManifestDPIAware true
RequestExecutionLevel user
SetCompressor /SOLID lzma

!include MUI2.nsh
!include LogicLib.nsh
!include FileFunc.nsh
!include WordFunc.nsh

!searchparse /file ..\Cargo.toml 'version = "' VERSAO '"'
!define /ifndef PACOTE ..\pacote
!define /ifndef SAIDA ValRecord-Instalador.exe
!define WINDOWS "Software\Microsoft\Windows\CurrentVersion"
!define PROGRAMAS "${WINDOWS}\Uninstall\ValRecord"
!define BRANCO FFFFFF
!define TEXTO 202020
!define SUAVE 5C5C5C

Name ValRecord
Caption "Instalar o ValRecord"
UninstallCaption "Remover o ValRecord"
OutFile "${SAIDA}"
InstallDir "$LOCALAPPDATA\Programs\ValRecord"
InstallDirRegKey HKCU "${PROGRAMAS}" InstallLocation
SetFont "Segoe UI" 9
BrandingText " "
ShowInstDetails nevershow
ShowUninstDetails nevershow

Var Anterior ; a versão que já está instalada, se houver
Var Antigas ; quantas pastas têm uma versão antiga, da época em que não havia instalador
Var Atalho
Var Ligar
Var Apagar
Var Imagem
Var Caixa1
Var Caixa2
Var Caixa3
Var Tudo

ReserveFile "${PACOTE}\ValRecord.exe" ; o primeiro a ser usado: assim a janela abre na hora
!define MUI_ICON ..\icones\app.ico
!define MUI_UNICON ..\icones\app.ico
!define MUI_WELCOMEFINISHPAGE_BITMAP lado-100.bmp
!define MUI_CUSTOMFUNCTION_GUIINIT Aparencia

Page custom Inicio InicioSair
!insertmacro MUI_PAGE_INSTFILES
!define MUI_PAGE_CUSTOMFUNCTION_SHOW Pronto
!define MUI_FINISHPAGE_TITLE "O ValRecord ${VERSAO} está instalado"
!define MUI_FINISHPAGE_TEXT "Ele fica no menu Iniciar. Depois de aberto, também ao lado do relógio, mesmo com a janela fechada.$\r$\n$\r$\nPara remover, procure o ValRecord nos aplicativos instalados, nas configurações do Windows."
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_TEXT "Abrir o ValRecord agora"
!define MUI_FINISHPAGE_RUN_FUNCTION Abrir
!define MUI_FINISHPAGE_NOREBOOTSUPPORT
!insertmacro MUI_PAGE_FINISH

UninstPage custom un.Inicio un.InicioSair
!define MUI_INSTFILESPAGE_FINISHHEADER_TEXT "O ValRecord foi removido"
!define MUI_INSTFILESPAGE_FINISHHEADER_SUBTEXT "Os seus vídeos continuam na pasta deles."
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE PortugueseBR

VIProductVersion "${VERSAO}.0"
VIAddVersionKey ProductName ValRecord
VIAddVersionKey FileDescription "Instalador do ValRecord"
VIAddVersionKey FileVersion "${VERSAO}"
VIAddVersionKey ProductVersion "${VERSAO}"
VIAddVersionKey LegalCopyright "ValRecord"

Function .onInit
  ; Dois cliques seguidos: o segundo só mostra o primeiro.
  System::Call 'kernel32::CreateMutex(p 0, i 0, t "ValRecordInstalador") p .r1 ?e'
  Pop $0
  ${If} $0 = 183
    FindWindow $0 "#32770" "Instalar o ValRecord"
    ${If} $0 = 0
      FindWindow $0 "#32770" "Instalar o ValRecord " ; durante a cópia, o título ganha um espaço
    ${EndIf}
    System::Call 'user32::ShowWindow(p r0, i 9)' ; se estava minimizado, volta
    System::Call 'user32::SetForegroundWindow(p r0)'
    Abort
  ${EndIf}

  InitPluginsDir
  File "/oname=$PLUGINSDIR\ValRecord.exe" "${PACOTE}\ValRecord.exe"
  ExecWait '"$PLUGINSDIR\ValRecord.exe" --situacao "$PLUGINSDIR\situacao.ini" "$INSTDIR\ValRecord.exe"'
  ReadINIStr $Antigas "$PLUGINSDIR\situacao.ini" v antigas
  ReadINIStr $Ligar "$PLUGINSDIR\situacao.ini" v ligar
  StrCpy $Apagar 1
  StrCpy $Atalho 1

  ${If} ${FileExists} "$INSTDIR\ValRecord.exe"
    ReadRegStr $Anterior HKCU "${PROGRAMAS}" DisplayVersion
    ${IfNot} ${FileExists} "$DESKTOP\ValRecord.lnk"
      StrCpy $Atalho 0
    ${EndIf}
  ${EndIf}
  ${If} $Anterior != ""
    ${VersionCompare} $Anterior "${VERSAO}" $0
    ${If} $0 = 1
      MessageBox MB_YESNO|MB_ICONQUESTION|MB_DEFBUTTON2 "O ValRecord $Anterior, mais novo que este, já está instalado.$\r$\n$\r$\nQuer voltar para a versão ${VERSAO}?" /SD IDNO IDYES voltar
      Abort
      voltar:
    ${EndIf}
  ${EndIf}
FunctionEnd

; A imagem lateral no tamanho certo para a escala da tela.
Function Aparencia
  System::Call 'user32::GetDC(p 0) p .r0'
  System::Call 'gdi32::GetDeviceCaps(p r0, i 88) i .r1'
  System::Call 'user32::ReleaseDC(p 0, p r0)'
  ${If} $1 > 160
    File "/oname=$PLUGINSDIR\modern-wizard.bmp" lado-200.bmp
  ${ElseIf} $1 > 100
    File "/oname=$PLUGINSDIR\modern-wizard.bmp" lado-150.bmp
  ${EndIf}
FunctionEnd

!macro Caixa variavel y texto valor
  ${NSD_CreateCheckbox} 120u ${y}u 202u 11u "${texto}"
  Pop ${variavel}
  SetCtlColors ${variavel} "${TEXTO}" "${BRANCO}"
  ${NSD_SetState} ${variavel} ${valor}
!macroend

Function Inicio
  nsDialogs::Create 1044
  Pop $0
  SetCtlColors $0 "" "${BRANCO}"
  ${NSD_CreateBitmap} 0 0 109u 193u ""
  Pop $0
  ${NSD_SetStretchedImage} $0 "$PLUGINSDIR\modern-wizard.bmp" $Imagem

  ${If} $Anterior == ""
    StrCpy $1 "Instalar o ValRecord ${VERSAO}"
    StrCpy $2 "Grava as suas partidas de Valorant. Quando elas terminam, o vídeo com as suas kills já está pronto."
    ${If} $Antigas > 0
      StrCpy $2 "Ele passa a ser um programa do Windows, com lugar no menu Iniciar. Os seus vídeos e ajustes continuam os mesmos."
    ${EndIf}
  ${ElseIf} $Anterior == "${VERSAO}"
    StrCpy $1 "Instalar de novo o ValRecord ${VERSAO}"
    StrCpy $2 "Esta versão já está instalada. Os arquivos do programa serão trocados, e os seus vídeos e ajustes continuam os mesmos."
  ${Else}
    StrCpy $1 "Atualizar o ValRecord para a ${VERSAO}"
    SendMessage $mui.Button.Next ${WM_SETTEXT} 0 "STR:&Atualizar"
    StrCpy $2 "Hoje você tem a $Anterior. Os seus vídeos e ajustes continuam os mesmos."
  ${EndIf}
  ${NSD_CreateLabel} 120u 10u 202u 28u "$1"
  Pop $0
  SetCtlColors $0 "${TEXTO}" "${BRANCO}"
  CreateFont $3 "$(^Font)" 12 700
  SendMessage $0 ${WM_SETFONT} $3 1
  ${NSD_CreateLabel} 120u 45u 202u 30u "$2"
  Pop $0
  SetCtlColors $0 "${TEXTO}" "${BRANCO}"

  !insertmacro Caixa $Caixa1 84 "Atalho na área de trabalho" $Atalho
  !insertmacro Caixa $Caixa2 100 "Iniciar com o Windows, só no ícone ao lado do relógio" $Ligar
  ${If} $Antigas > 0
    StrCpy $3 "Apagar a versão antiga, que está nesta pasta:"
    ${If} $Antigas > 1
      StrCpy $3 "Apagar as $Antigas versões antigas, que estão nestas pastas:"
    ${EndIf}
    !insertmacro Caixa $Caixa3 116 $3 $Apagar
    ; Até três linhas: a última resume o que não coube.
    ${For} $4 1 3
      ${If} $4 <= $Antigas
        ReadINIStr $1 "$PLUGINSDIR\situacao.ini" v $4
        ${If} $4 = 3
        ${AndIf} $Antigas > 3
          IntOp $5 $Antigas - 2
          StrCpy $1 "e mais $5"
        ${EndIf}
        IntOp $5 $4 * 10
        IntOp $5 $5 + 118
        ${NSD_CreateLabel} 131u $5u 191u 10u $1
        Pop $0
        SetCtlColors $0 "${SUAVE}" "${BRANCO}"
        ${NSD_AddStyle} $0 0x8000 ; um caminho comprido é encurtado no meio
      ${EndIf}
    ${Next}
  ${EndIf}

  ${If} $Anterior != ""
  ${OrIf} $Antigas > 0
    ${NSD_CreateLabel} 120u 166u 202u 20u "Se o ValRecord estiver aberto, ele será encerrado para a troca."
    Pop $0
    SetCtlColors $0 "${SUAVE}" "${BRANCO}"
  ${EndIf}

  Call muiPageLoadFullWindow
  nsDialogs::Show
  Call muiPageUnloadFullWindow
  ${NSD_FreeImage} $Imagem
FunctionEnd

Function InicioSair
  ${NSD_GetState} $Caixa1 $Atalho
  ${NSD_GetState} $Caixa2 $Ligar
  ${If} $Antigas > 0
    ${NSD_GetState} $Caixa3 $Apagar
  ${EndIf}
FunctionEnd

; Na última tela, só o botão que serve para alguma coisa.
Function Pronto
  ShowWindow $mui.Button.Back ${SW_HIDE}
  ShowWindow $mui.Button.Cancel ${SW_HIDE}
FunctionEnd

; O que está acontecendo, sem o passo a passo do instalador.
!macro Dizer texto
  SetDetailsPrint textonly
  DetailPrint "${texto}"
  SetDetailsPrint none
!macroend

; Encerra o ValRecord que estiver aberto, ou desiste sem mudar nada.
!macro Encerrar un pasta
Function ${un}Encerrar
  de_novo:
  StrCpy $0 0
  ClearErrors
  ExecWait '"${pasta}\ValRecord.exe" --encerrar' $0
  ${If} $0 = 1
    MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "O ValRecord está gravando uma partida agora.$\r$\n$\r$\nEspere ela terminar e tente de novo." /SD IDCANCEL IDRETRY de_novo
    SetDetailsPrint textonly
    Abort "Nada foi mudado."
  ${ElseIf} $0 = 2
    MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "O ValRecord que está aberto não encerrou.$\r$\n$\r$\nEncerre-o no Gerenciador de Tarefas e tente de novo." /SD IDCANCEL IDRETRY de_novo
    SetDetailsPrint textonly
    Abort "Nada foi mudado."
  ${EndIf}
FunctionEnd
!macroend
!insertmacro Encerrar "" $PLUGINSDIR
!insertmacro Encerrar "un." $INSTDIR

; Logo depois de encerrar, o antivírus ainda pode estar com o arquivo aberto.
!macro Soltar arquivo
  ${If} ${FileExists} "${arquivo}"
    ${For} $1 1 20
      ClearErrors
      FileOpen $0 "${arquivo}" a
      ${IfNot} ${Errors}
        FileClose $0
        ${Break}
      ${EndIf}
      Sleep 250
    ${Next}
  ${EndIf}
!macroend

Section
  ShowWindow $mui.Button.Back ${SW_HIDE}
  !insertmacro Dizer "Encerrando o ValRecord, se ele estiver aberto..."
  Call Encerrar

  !insertmacro Dizer "Copiando os arquivos..."
  SetOutPath $INSTDIR
  !insertmacro Soltar "$INSTDIR\ffmpeg.exe"
  !insertmacro Soltar "$INSTDIR\ValRecord.exe"
  File "${PACOTE}\ffmpeg.exe"
  File "${PACOTE}\ffmpeg-LICENSE.txt"
  File "${PACOTE}\ffmpeg-captura.patch"
  File "${PACOTE}\supressor-LICENSE.txt"
  File "${PACOTE}\README.md"
  File "${PACOTE}\ValRecord.exe"
  WriteUninstaller "$INSTDIR\Desinstalar.exe"

  CreateShortcut "$SMPROGRAMS\ValRecord.lnk" "$INSTDIR\ValRecord.exe" "" "$INSTDIR\ValRecord.exe" 0 SW_SHOWNORMAL "" "Grava as suas partidas de Valorant"
  ExecWait '"$INSTDIR\ValRecord.exe" --atalho "$SMPROGRAMS\ValRecord.lnk"'
  ${If} $Atalho = 1
    CreateShortcut "$DESKTOP\ValRecord.lnk" "$INSTDIR\ValRecord.exe"
    ExecWait '"$INSTDIR\ValRecord.exe" --atalho "$DESKTOP\ValRecord.lnk"'
  ${ElseIf} $Anterior != ""
    Delete "$DESKTOP\ValRecord.lnk"
  ${EndIf}

  ; O que aparece nos aplicativos instalados do Windows.
  WriteRegStr HKCU "${PROGRAMAS}" DisplayName ValRecord
  WriteRegStr HKCU "${PROGRAMAS}" DisplayVersion "${VERSAO}"
  WriteRegStr HKCU "${PROGRAMAS}" DisplayIcon "$INSTDIR\ValRecord.exe"
  WriteRegStr HKCU "${PROGRAMAS}" Publisher ValRecord
  WriteRegStr HKCU "${PROGRAMAS}" InstallLocation "$INSTDIR"
  WriteRegStr HKCU "${PROGRAMAS}" UninstallString '"$INSTDIR\Desinstalar.exe"'
  WriteRegStr HKCU "${PROGRAMAS}" QuietUninstallString '"$INSTDIR\Desinstalar.exe" /S'
  WriteRegDWORD HKCU "${PROGRAMAS}" NoModify 1
  WriteRegDWORD HKCU "${PROGRAMAS}" NoRepair 1
  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  WriteRegDWORD HKCU "${PROGRAMAS}" EstimatedSize $0

  ; Por último: só agora as versões antigas podem sair.
  StrCpy $0 ""
  ${If} $Apagar = 1
    StrCpy $0 "$PLUGINSDIR\situacao.ini"
  ${EndIf}
  StrCpy $1 nao
  ${If} $Ligar = 1
    StrCpy $1 sim
  ${EndIf}
  ExecWait '"$INSTDIR\ValRecord.exe" --instalado $1 "$0"'
SectionEnd

Function Abrir
  ; A janela do app deve abrir na frente desta.
  System::Call 'user32::AllowSetForegroundWindow(i -1)'
  UserInfo::GetAccountType
  Pop $0
  ${If} $0 == Admin
    Exec '"$WINDIR\explorer.exe" "$INSTDIR\ValRecord.exe"' ; o app não herda os poderes de administrador
  ${Else}
    Exec '"$INSTDIR\ValRecord.exe"'
  ${EndIf}
FunctionEnd

Function un.Inicio
  !insertmacro MUI_HEADER_TEXT "Remover o ValRecord" "Os seus vídeos não são apagados."
  nsDialogs::Create 1018
  Pop $0
  ${NSD_CreateLabel} 0 4u 100% 20u "O programa será encerrado e sairá deste PC. Os vídeos que ele gravou continuam na pasta deles."
  Pop $0
  ${NSD_CreateCheckbox} 0 34u 100% 11u "Apagar também os ajustes e as marcações das kills"
  Pop $Caixa1
  ${NSD_CreateLabel} 11u 47u 280u 20u "Se você instalar de novo, ele começa do zero e mostra os vídeos sem os rounds e as kills."
  Pop $0
  nsDialogs::Show
FunctionEnd

Function un.InicioSair
  ${NSD_GetState} $Caixa1 $Tudo
FunctionEnd

Section Uninstall
  ShowWindow $mui.Button.Back ${SW_HIDE}
  !insertmacro Dizer "Encerrando o ValRecord, se ele estiver aberto..."
  Call un.Encerrar

  !insertmacro Dizer "Removendo..."
  SetOutPath $TEMP ; uma pasta em uso não pode ser apagada
  StrCpy $1 nao
  ${If} $Tudo = 1
    StrCpy $1 sim
  ${EndIf}
  ExecWait '"$INSTDIR\ValRecord.exe" --limpar $1'

  Delete "$SMPROGRAMS\ValRecord.lnk"
  Delete "$DESKTOP\ValRecord.lnk"
  DeleteRegValue HKCU "${WINDOWS}\Run" ValRecord
  DeleteRegValue HKCU "${WINDOWS}\Explorer\StartupApproved\Run" ValRecord
  DeleteRegKey HKCU "${PROGRAMAS}"

  !insertmacro Soltar "$INSTDIR\ffmpeg.exe"
  !insertmacro Soltar "$INSTDIR\ValRecord.exe"
  Delete "$INSTDIR\ffmpeg.exe"
  Delete "$INSTDIR\ffmpeg-LICENSE.txt"
  Delete "$INSTDIR\ffmpeg-captura.patch"
  Delete "$INSTDIR\supressor-LICENSE.txt"
  Delete "$INSTDIR\README.md"
  Delete "$INSTDIR\ValRecord.exe"
  Delete "$INSTDIR\*.novo"
  Delete "$INSTDIR\*.velho"
  Delete "$INSTDIR\Desinstalar.exe"
  RMDir "$INSTDIR"
  !insertmacro Dizer "Pronto."
SectionEnd
