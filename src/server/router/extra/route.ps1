$ErrorActionPreference='Stop'
$target=Get-Process -Id PID_VALUE
$labels=@($target.ProcessName,$target.MainWindowTitle,$target.MainModule.FileVersionInfo.FileDescription,$target.MainModule.FileVersionInfo.ProductName) | Where-Object {$_ -and $_.Length -gt 1}
if (@(Get-Process -Name $target.ProcessName).Count -gt 1 -and !$target.MainWindowTitle) {throw 'Ambiguous application'}
$name=[Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('ENDPOINT_BASE64'))
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes
$ae=[System.Windows.Automation.AutomationElement]
$scope=[System.Windows.Automation.TreeScope]::Descendants
function Controls($root,$kind){
    $cond=[System.Windows.Automation.PropertyCondition]::new($ae::ControlTypeProperty,$kind)
    $root.FindAll($scope,$cond)
}
function Outputs($group){
    Controls $group ([System.Windows.Automation.ControlType]::ComboBox) | Where-Object {
        $_.Current.Name -match '^(Output device|Устройство вывода)(\s|$)' -or $_.Current.AutomationId -match 'OutputDevice|RenderDevice'
    }
}
Start-Process 'ms-settings:apps-volume'
$until=[DateTime]::UtcNow.AddSeconds(7)
do{
    Start-Sleep -Milliseconds 350
    $settings=Get-Process -Name SystemSettings -ErrorAction SilentlyContinue | Where-Object {$_.MainWindowHandle -ne 0 -and $_.Path -eq "$env:SystemRoot\ImmersiveControlPanel\SystemSettings.exe"}
    if(!$settings -or @($settings).Count -ne 1){continue}
    $root=$ae::FromHandle($settings.MainWindowHandle)
    $items=@(Controls $root ([System.Windows.Automation.ControlType]::ListItem) | Where-Object {$labels -contains $_.Current.Name})
    if($items.Count -eq 1){break}
}while([DateTime]::UtcNow -lt $until)
if($items.Count -ne 1){throw 'No unique application'}
$item=$items[0]
$output=@(Outputs $item)
if(!$output.Count){
    $expand=@(Controls $item ([System.Windows.Automation.ControlType]::Button) | Where-Object {$_.Current.AutomationId -match 'Expand' -or $_.Current.Name -match '^(Expand|Развернуть)'})
    if($expand.Count -ne 1){throw 'No unique expander'}
    $expand[0].GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
    Start-Sleep -Milliseconds 350
    $output=@(Outputs $item)
}
if($output.Count -ne 1 -or $target.HasExited){throw 'No unique output'}
$box=$output[0]
$pattern=$box.GetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern)
$pattern.Expand()
try{
    Start-Sleep -Milliseconds 250
    $options=@(Controls $box ([System.Windows.Automation.ControlType]::ListItem) | Where-Object {$_.Current.Name -eq $name})
    if($options.Count -ne 1 -or $target.HasExited){throw 'No unique endpoint'}
    $choice=$options[0].GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern)
    $choice.Select()
    $selected=$choice.Current.IsSelected
    [pscustomobject]@{verified=$selected;pid=$target.Id}|ConvertTo-Json -Compress
}finally{try{$pattern.Collapse()}catch{}}

