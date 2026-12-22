$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms
$form = New-Object Windows.Forms.Form
$form.Text = 'locMCP UIA fixture 5721'
$form.Width = 340
$form.Height = 160
$button = New-Object Windows.Forms.Button
$button.Text = 'locMCP fixture button'
$button.Width = 220
$button.Left = 24
$button.Top = 24
$form.Controls.Add($button)
$timer = New-Object Windows.Forms.Timer
$timer.Interval = 30000
$timer.Add_Tick({ $form.Close() })
$timer.Start()
try { $form.ShowDialog() | Out-Null } finally { $timer.Dispose(); $form.Dispose() }

