# Tiny WinForms text box used as the injection target by scripts/e2e-test.ps1.
# It writes its current text to -OutFile every 300 ms so the test can read it without touching
# the clipboard or any user application.
param(
    [Parameter(Mandatory = $true)][string]$OutFile
)

Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing

$form = New-Object System.Windows.Forms.Form
$form.Text = "Hinglish E2E Target"
$form.Width = 760
$form.Height = 320
$form.StartPosition = "CenterScreen"
$form.TopMost = $true

$textBox = New-Object System.Windows.Forms.TextBox
$textBox.Multiline = $true
$textBox.Dock = "Fill"
$textBox.Font = New-Object System.Drawing.Font("Segoe UI", 14)
$form.Controls.Add($textBox)

$timer = New-Object System.Windows.Forms.Timer
$timer.Interval = 300
$timer.Add_Tick({
    try { [System.IO.File]::WriteAllText($OutFile, $textBox.Text) } catch { }
})
$timer.Start()

[void]$form.ShowDialog()
