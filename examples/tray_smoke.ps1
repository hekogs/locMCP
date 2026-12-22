$ErrorActionPreference = 'Stop'
Add-Type @'
using System;
using System.Text;
using System.Runtime.InteropServices;
public static class TraySmoke {
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr l);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint p);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetClassName(IntPtr h, StringBuilder b, int n);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, StringBuilder b, int n);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint msg, IntPtr w, IntPtr l);
  public static IntPtr Find(uint pid,string cls,string title) {
    IntPtr found=IntPtr.Zero;
    EnumWindows((h,l)=>{uint p; GetWindowThreadProcessId(h,out p); if(p!=pid)return true;
      var b=new StringBuilder(256); GetClassName(h,b,256); if(!String.IsNullOrEmpty(cls) && b.ToString()!=cls)return true; if(cls=="#32768" && !IsWindowVisible(h))return true;
      b.Clear();GetWindowText(h,b,256);if(!String.IsNullOrEmpty(title) && b.ToString()!=title)return true;
      found=h;return false;},IntPtr.Zero);
    return found;
  }
}
'@
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes
function Wait-Check([scriptblock]$condition,[string]$message) {
  for($i=0;$i -lt 100;$i++){if(& $condition){return};Start-Sleep -Milliseconds 100}
  throw $message
}
$root=Split-Path -Parent $PSScriptRoot
$exe=Join-Path $root 'ui\target\debug\locmcp.exe'
$fixture=Join-Path ([IO.Path]::GetTempPath()) ('locmcp-tray-test-'+[guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $fixture | Out-Null
$old=$env:LOCALAPPDATA
$p=$null
try {
  $fixtureExe=Join-Path $fixture 'locmcp.exe'
  Copy-Item -LiteralPath $exe -Destination $fixtureExe
  $env:LOCALAPPDATA=$fixture
  $p=Start-Process -FilePath $fixtureExe -WorkingDirectory $fixture -RedirectStandardError (Join-Path $fixture 'stderr.txt') -RedirectStandardOutput (Join-Path $fixture 'stdout.txt') -PassThru
  $env:LOCALAPPDATA=$old
  Wait-Check { !($p.HasExited) -and [TraySmoke]::Find($p.Id,'locMCP.Tray.1',$null) -ne [IntPtr]::Zero -and [TraySmoke]::Find($p.Id,$null,'locMCP') -ne [IntPtr]::Zero } 'Main or tray window missing'
  $main=[TraySmoke]::Find($p.Id,$null,'locMCP')
  $tray=[TraySmoke]::Find($p.Id,'locMCP.Tray.1',$null)
  Wait-Check {[TraySmoke]::IsWindowVisible($main)} 'Initial window not visible'
  [TraySmoke]::PostMessage($main,0x10,[IntPtr]::Zero,[IntPtr]::Zero) | Out-Null
  Wait-Check {!$p.HasExited -and ![TraySmoke]::IsWindowVisible($main)} 'X did not hide window'
  Write-Output 'X hid the main window; original process and tray window remain.'
  [TraySmoke]::PostMessage($tray,0x8029,[IntPtr]::Zero,[IntPtr]0x202) | Out-Null
  Wait-Check {[TraySmoke]::IsWindowVisible($main)} 'Tray left-click callback did not restore window'
  Write-Output 'Left-click callback restored the original window.'
  [TraySmoke]::PostMessage($main,0x10,[IntPtr]::Zero,[IntPtr]::Zero) | Out-Null
  Wait-Check {![TraySmoke]::IsWindowVisible($main)} 'Second hide failed'
  [TraySmoke]::PostMessage($tray,0x8029,[IntPtr]::Zero,[IntPtr]0x7B) | Out-Null
  Wait-Check {[TraySmoke]::Find($p.Id,'#32768',$null) -ne [IntPtr]::Zero} 'Native popup menu missing'
  $menu=[TraySmoke]::Find($p.Id,'#32768',$null)
  $element=[Windows.Automation.AutomationElement]::FromHandle($menu)
  $findItem={param($name) $element.FindFirst([Windows.Automation.TreeScope]::Descendants,(New-Object Windows.Automation.PropertyCondition([Windows.Automation.AutomationElement]::NameProperty,$name)))}
  $open=& $findItem 'Open'
  $workspace=& $findItem 'Workspace'
  $logs=& $findItem 'Open logs'
  $close=& $findItem 'Close app'
  if(!$open -or !$workspace -or !$logs -or !$close){
    Write-Output "Menu root: $($element.Current.Name) / $($element.Current.ClassName)"
    $element.FindAll([Windows.Automation.TreeScope]::Descendants,[Windows.Automation.Condition]::TrueCondition) | ForEach-Object {Write-Output "Menu element: $($_.Current.Name) $($_.Current.ControlType.ProgrammaticName)"}
    throw 'Native popup menu labels missing'
  }
  if(!$workspace.Current.IsEnabled -or !$logs.Current.IsEnabled){throw 'Folder actions must be enabled without a tunnel'}
  Write-Output 'Native popup has Open, Workspace, Open logs, and Close app; both folder actions are enabled.'
  $invoke=$close.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern)
  $invoke.Invoke()
  Wait-Check {$p.HasExited} 'Close app did not exit'
  Write-Output "Close app terminated only the test instance (exit $($p.ExitCode))."
  if($p.ExitCode -ne 0){throw 'Nonzero application exit'}
} catch {
  if($p){Write-Output "Fixture PID=$($p.Id) exited=$($p.HasExited) main=$([TraySmoke]::Find($p.Id,$null,'locMCP')) tray=$([TraySmoke]::Find($p.Id,'locMCP.Tray.1',$null))"}
  foreach($f in @('stderr.txt','stdout.txt')){if(Test-Path (Join-Path $fixture $f)){Get-Content (Join-Path $fixture $f) -Tail 30}}
  throw
} finally {
  $env:LOCALAPPDATA=$old
  if($p -and !$p.HasExited){$p.Kill();$p.WaitForExit()}
  Remove-Item -LiteralPath $fixture -Recurse -Force -ErrorAction SilentlyContinue
}
