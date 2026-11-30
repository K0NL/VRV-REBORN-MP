; Updates started from VRV (Settings > Updates, src/update.rs) run this
; installer silently with /WAITPID=<pid> /LAUNCH=1:
;   /WAITPID  waits (up to 30 s) for that VRV to close before files are
;             replaced (CloseApplications closes it if it is still open);
;   /LAUNCH=1 starts VRV again afterwards (a [Run] entry with
;             Check: LaunchAfterUpdate; silent installs skip the usual one).
; Included by vrv.iss.

[Code]
function OpenProcess(dwDesiredAccess: Cardinal; bInheritHandle: BOOL; dwProcessId: Cardinal): THandle;
  external 'OpenProcess@kernel32.dll stdcall';
function WaitForSingleObject(hHandle: THandle; dwMilliseconds: Cardinal): Cardinal;
  external 'WaitForSingleObject@kernel32.dll stdcall';
function CloseHandle(hObject: THandle): BOOL;
  external 'CloseHandle@kernel32.dll stdcall';

function InitializeSetup(): Boolean;
var
  Pid: Integer;
  Process: THandle;
begin
  Pid := StrToIntDef(ExpandConstant('{param:WAITPID|0}'), 0);
  if Pid > 0 then
  begin
    { SYNCHRONIZE: enough to wait on it }
    Process := OpenProcess($00100000, False, Pid);
    if Process <> 0 then
    begin
      WaitForSingleObject(Process, 30000);
      CloseHandle(Process);
    end;
  end;
  Result := True;
end;

function LaunchAfterUpdate(): Boolean;
begin
  Result := ExpandConstant('{param:LAUNCH|0}') = '1';
end;
