$ErrorActionPreference = 'Stop'
# AirArco launches this process without a console. Use only the redirected
# output pipe and keep the receiver's PIN or password off the command line.
trap { exit 2 }
function Write-AirArcoReply([string] $value) {
    $bytes = [System.Text.Encoding]::UTF8.GetBytes($value)
    $stream = [Console]::OpenStandardOutput()
    $stream.Write($bytes, 0, $bytes.Length)
    $stream.Flush()
}
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
[System.Windows.Forms.Application]::EnableVisualStyles()
$kind = $env:AIRARCO_DIALOG
if ($kind -eq 'file') {
    $picker = New-Object System.Windows.Forms.OpenFileDialog
    $picker.Filter = 'Video|*.mp4;*.mov;*.mkv;*.m4v;*.avi;*.ts;*.webm;*.m3u8|Todos|*.*'
    if ($picker.ShowDialog() -eq 'OK') { Write-AirArcoReply $picker.FileName }
    $picker.Dispose()
    exit 0
}
$window = New-Object System.Windows.Forms.Form
$window.Text = 'AirArco'
$window.StartPosition = 'CenterScreen'
$window.FormBorderStyle = 'FixedDialog'
$window.TopMost = $true
$window.MinimizeBox = $false
$window.MaximizeBox = $false
$window.ClientSize = New-Object System.Drawing.Size(400,132)
$label = New-Object System.Windows.Forms.Label
$label.SetBounds(16,14,368,24)
$label.Text = switch ($kind) {
    'pin' { 'PIN de AirPlay en la pantalla' }
    'password' { 'Clave de AirPlay de la pantalla' }
    'url' { 'Enlace directo de video (HTTP o HTTPS)' }
    default { exit 2 }
}
$entry = New-Object System.Windows.Forms.TextBox
$entry.SetBounds(16,41,368,26)
$entry.UseSystemPasswordChar = $kind -ne 'url'
$ok = New-Object System.Windows.Forms.Button
$ok.Text = 'Continuar'
$ok.SetBounds(272,85,112,30)
$ok.DialogResult = 'OK'
$cancel = New-Object System.Windows.Forms.Button
$cancel.Text = 'Cancelar'
$cancel.SetBounds(154,85,108,30)
$cancel.DialogResult = 'Cancel'
$window.AcceptButton = $ok
$window.CancelButton = $cancel
$window.Controls.AddRange(@($label,$entry,$ok,$cancel))
if ($window.ShowDialog() -eq 'OK') { Write-AirArcoReply $entry.Text }
$window.Dispose()
