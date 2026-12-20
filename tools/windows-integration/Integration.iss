[Tasks]
Name: "explorer"; Description: "Add Open with Imaging workstation to Explorer"; Flags: unchecked
Name: "automation"; Description: "Enable NxView.Application for local automation"; Flags: unchecked; Check: CanRegisterWorkstation

[Registry]
Root: HKCU; Subkey: "Software\Classes\Directory\shell\ZnshWorkstation"; ValueType: string; ValueData: "Open in Imaging workstation"; Tasks: explorer; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\Directory\shell\ZnshWorkstation\command"; ValueType: string; ValueData: """{app}\Imaging workstation.exe"" --znsh-open ""%1"""; Tasks: explorer
Root: HKCU; Subkey: "Software\Classes\SystemFileAssociations\image\shell\ZnshWorkstation"; ValueType: string; ValueData: "Open in Imaging workstation"; Tasks: explorer; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\SystemFileAssociations\image\shell\ZnshWorkstation\command"; ValueType: string; ValueData: """{app}\Imaging workstation.exe"" --znsh-open ""%1"""; Tasks: explorer

[Code]
const
  WorkstationId = '{2f84405b-c124-4414-8e96-e9f214099701}';
  WorkstationClass = 'CLSID\{2f84405b-c124-4414-8e96-e9f214099701}';
  WorkstationName = 'NxView.Application';
  Classes = 'Software\Classes\';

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
  if CurUninstallStep = usUninstall then RemoveWorkstationAutomation;
end;
