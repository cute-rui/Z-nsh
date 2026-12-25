[Tasks]
Name: "thumbnails"; Description: "Show Nikon RAW thumbnails where no handler is registered"; Flags: unchecked
Name: "explorer"; Description: "Add Open with Imaging workstation to Explorer"; Flags: unchecked
Name: "automation"; Description: "Enable NxView.Application for local automation"; Flags: unchecked; Check: CanRegisterWorkstation

[Registry]
Root: HKCU; Subkey: "Software\Classes\Directory\shell\ZnshWorkstation"; ValueType: string; ValueData: "Open in Imaging workstation"; Tasks: explorer; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\Directory\shell\ZnshWorkstation\command"; ValueType: string; ValueData: """{app}\Imaging workstation.exe"" --znsh-open ""%1"""; Tasks: explorer
Root: HKCU; Subkey: "Software\Classes\SystemFileAssociations\image\shell\ZnshWorkstation"; ValueType: string; ValueData: "Open in Imaging workstation"; Tasks: explorer; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\SystemFileAssociations\image\shell\ZnshWorkstation\command"; ValueType: string; ValueData: """{app}\Imaging workstation.exe"" --znsh-open ""%1"""; Tasks: explorer

[Code]
const
  ThumbnailId = '{b74e9110-064b-4787-9219-5afe65fc7ba2}';
  ThumbnailServer = 'CLSID\{b74e9110-064b-4787-9219-5afe65fc7ba2}\InprocServer32';
  ThumbnailHandler = '\ShellEx\{e357fccd-a995-4576-b01f-234630154e96}';
  WorkstationId = '{2f84405b-c124-4414-8e96-e9f214099701}';
  WorkstationClass = 'CLSID\{2f84405b-c124-4414-8e96-e9f214099701}';
  WorkstationName = 'NxView.Application';
  Classes = 'Software\Classes\';

procedure NotifyFileAssociations(EventId: Longint; Flags: Cardinal; A, B: Longint);
  external 'SHChangeNotify@shell32.dll stdcall';

procedure ThumbnailAssociation(Ext: String; Enable: Boolean);
var
  Key, Id, ProgId: String;
begin
  Key := Classes + Ext + ThumbnailHandler;
  if Enable then begin
    if RegKeyExists(HKCR, Ext + ThumbnailHandler) or
       RegKeyExists(HKCR, 'SystemFileAssociations\' + Ext + ThumbnailHandler) then Exit;
    if RegQueryStringValue(HKCR, Ext, '', ProgId) and (ProgId <> '') and
       RegKeyExists(HKCR, ProgId + ThumbnailHandler) then Exit;
    if RegQueryStringValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\' +
      Ext + '\UserChoice', 'ProgId', ProgId) and (ProgId <> '') and
      RegKeyExists(HKCR, ProgId + ThumbnailHandler) then Exit;
    RegWriteStringValue(HKCU, Key, '', ThumbnailId);
  end else if RegQueryStringValue(HKCU, Key, '', Id) and (CompareText(Id, ThumbnailId) = 0) then begin
    RegDeleteValue(HKCU, Key, '');
    RegDeleteKeyIfEmpty(HKCU, Key);
    RegDeleteKeyIfEmpty(HKCU, Classes + Ext + '\ShellEx');
    RegDeleteKeyIfEmpty(HKCU, Classes + Ext);
  end;
end;

procedure ConfigureThumbnails(Enable: Boolean);
var
  Owner, LibraryPath: String;
begin
  LibraryPath := ExpandConstant('{app}\ZnshThumbnail.dll');
  if RegKeyExists(HKCR, ThumbnailServer) then begin
    if not RegQueryStringValue(HKCU, Classes + ThumbnailServer, '', Owner) then Exit;
    if CompareText(Owner, LibraryPath) <> 0 then Exit;
  end;
  if Enable then begin
    if not RegWriteStringValue(HKCU, Classes + ThumbnailServer, '', LibraryPath) then Exit;
    RegWriteStringValue(HKCU, Classes + ThumbnailServer, 'ThreadingModel', 'Apartment');
  end;
  ThumbnailAssociation('.nef', Enable);
  ThumbnailAssociation('.nrw', Enable);
  ThumbnailAssociation('.nefx', Enable);
  if not Enable then begin
    RegDeleteValue(HKCU, Classes + ThumbnailServer, 'ThreadingModel');
    RegDeleteValue(HKCU, Classes + ThumbnailServer, '');
    RegDeleteKeyIfEmpty(HKCU, Classes + ThumbnailServer);
    RegDeleteKeyIfEmpty(HKCU, Classes + 'CLSID\' + ThumbnailId);
  end;
  NotifyFileAssociations($08000000, 0, 0, 0);
end;

function CanRegisterWorkstation: Boolean;
var
  Id: String;
  Command: String;
begin
  Result := (not RegKeyExists(HKCR, WorkstationName)) and
            (not RegKeyExists(HKCR, WorkstationClass));
  if not Result then
    Result := RegQueryStringValue(HKCU, Classes + WorkstationName + '\CLSID', '', Id) and
              (CompareText(Id, WorkstationId) = 0) and
              RegQueryStringValue(HKCU, Classes + WorkstationClass + '\LocalServer32', '', Command) and
              (CompareText(Command, ExpandConstant('"{app}\NxViewBridge.exe"')) = 0);
end;

procedure RemoveWorkstationAutomation;
var
  Id: String;
  Command: String;
begin
  if RegQueryStringValue(HKCU, Classes + WorkstationClass + '\LocalServer32', '', Command) and
      (CompareText(Command, ExpandConstant('"{app}\NxViewBridge.exe"')) = 0) then begin
    if RegQueryStringValue(HKCU, Classes + WorkstationName + '\CLSID', '', Id) and
        (CompareText(Id, WorkstationId) = 0) then begin
      RegDeleteValue(HKCU, Classes + WorkstationName + '\CLSID', '');
      RegDeleteKeyIfEmpty(HKCU, Classes + WorkstationName + '\CLSID');
      RegDeleteKeyIfEmpty(HKCU, Classes + WorkstationName);
    end;
    RegDeleteKeyIncludingSubkeys(HKCU, Classes + WorkstationClass);
  end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep <> ssPostInstall then Exit;
  ConfigureThumbnails(WizardIsTaskSelected('thumbnails'));
  if not WizardIsTaskSelected('explorer') then begin
    RegDeleteKeyIncludingSubkeys(HKCU, Classes + 'Directory\shell\ZnshWorkstation');
    RegDeleteKeyIncludingSubkeys(HKCU, Classes + 'SystemFileAssociations\image\shell\ZnshWorkstation');
  end;
  if not WizardIsTaskSelected('automation') then
    RemoveWorkstationAutomation
  else if CanRegisterWorkstation then begin
    RegWriteStringValue(HKCU, Classes + WorkstationClass + '\LocalServer32', '', ExpandConstant('"{app}\NxViewBridge.exe"'));
    RegWriteStringValue(HKCU, Classes + WorkstationClass + '\ProgID', '', WorkstationName);
    RegWriteStringValue(HKCU, Classes + WorkstationName + '\CLSID', '', WorkstationId);
  end;
end;

<event('CurUninstallStepChanged')>
procedure RemoveWorkstationOnUninstall(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then begin
    ConfigureThumbnails(False);
    RemoveWorkstationAutomation;
  end;
end;
