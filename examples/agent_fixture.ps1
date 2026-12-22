param([string]$Title='locMCP action fixture 6852')
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms
$form=New-Object Windows.Forms.Form
$form.Text=$Title
$form.Width=380
$form.Height=260
$button=New-Object Windows.Forms.Button
$button.Text='Fixture invoke'
$button.SetBounds(20,20,240,36)
$button.Add_Click({$button.Text='Fixture invoked'})
$check=New-Object Windows.Forms.CheckBox
$check.Text='Fixture check'
$check.SetBounds(20,70,240,32)
$check.Add_CheckedChanged({if($check.Checked){$check.Text='Fixture checked'}else{$check.Text='Fixture check'}})
$edit=New-Object Windows.Forms.TextBox
$edit.AccessibleName='Fixture edit'
$edit.SetBounds(20,110,240,28)
$label=New-Object Windows.Forms.Label
$label.Text='Fixture empty'
$label.SetBounds(20,150,300,24)
$edit.Add_TextChanged({$label.Text='Fixture text: '+$edit.Text})
$secret=New-Object Windows.Forms.TextBox
$secret.AccessibleName='Fixture secret'
$secret.UseSystemPasswordChar=$true
$secret.SetBounds(20,184,240,28)
$form.Controls.AddRange(@($button,$check,$edit,$label,$secret))
$timer=New-Object Windows.Forms.Timer
$timer.Interval=60000
$timer.Add_Tick({$form.Close()})
$timer.Start()
try{$form.ShowDialog()|Out-Null}finally{$timer.Dispose();$form.Dispose()}
