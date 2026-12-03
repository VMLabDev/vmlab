# The program of apps_windows: a window of one known colour with a text box
# and a large button. What is typed into the box goes to typed.txt, a click
# on the button writes clicked.txt and shows a second window of another
# colour, and the program exits 7 once quit.txt appears. A right click on
# the form's background opens a yellow context menu whose one item writes
# picked.txt, and every size the form takes is written to size.txt as
# `<client width>x<client height>` (apps console P2: popups and host
# resize). All the files are in the directory given, which the scenario
# reads through the agent.
param([string]$Dir = 'C:\Users\Public\e2e', [switch]$PopupEdge)
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
[System.Windows.Forms.Application]::EnableVisualStyles()

$form = New-Object System.Windows.Forms.Form
$form.Text = 'vmlab-e2e-console'
$form.ClientSize = New-Object System.Drawing.Size(640, 480)
$form.BackColor = [System.Drawing.Color]::FromArgb(255, 0, 255)
$form.StartPosition = 'Manual'
$form.Location = New-Object System.Drawing.Point(80, 80)

$box = New-Object System.Windows.Forms.TextBox
$box.Dock = 'Top'
$box.Font = New-Object System.Drawing.Font('Segoe UI', 14)
$box.TabIndex = 0
$box.Add_TextChanged({ [IO.File]::WriteAllText("$Dir\typed.txt", $box.Text) })

$second = New-Object System.Windows.Forms.Form
$second.Text = 'vmlab-e2e-second'
$second.ClientSize = New-Object System.Drawing.Size(320, 240)
$second.BackColor = [System.Drawing.Color]::FromArgb(0, 255, 255)
$second.StartPosition = 'Manual'
$second.Location = New-Object System.Drawing.Point(800, 80)

$button = New-Object System.Windows.Forms.Button
$button.Text = 'Open'
$button.Dock = 'Bottom'
$button.Height = 200
$button.TabIndex = 1
if ($PopupEdge) {
    # Leave the bottom-right corner of the form available for its context menu.
    $button.Dock = 'None'
    $button.Location = New-Object System.Drawing.Point(20, 80)
}
$button.Add_Click({
    [IO.File]::WriteAllText("$Dir\clicked.txt", 'clicked')
    $second.Show()
})

# A popup with a parent (P2): one tall yellow item, no image margin, drawn
# by the system renderer, so that the item's right end is yellow.
$menu = New-Object System.Windows.Forms.ContextMenuStrip
$menu.ShowImageMargin = $false
$menu.RenderMode = 'System'
$menu.BackColor = [System.Drawing.Color]::FromArgb(255, 255, 0)
$item = New-Object System.Windows.Forms.ToolStripMenuItem
$item.Text = 'Pick'
$item.AutoSize = $false
$item.Size = New-Object System.Drawing.Size(120, 48)
$item.BackColor = [System.Drawing.Color]::FromArgb(255, 255, 0)
$item.Add_Click({ [IO.File]::WriteAllText("$Dir\picked.txt", 'picked') })
[void]$menu.Items.Add($item)
$form.ContextMenuStrip = $menu
$writeSize = {
    $size = $form.ClientSize
    [IO.File]::WriteAllText("$Dir\size.txt", "$($size.Width)x$($size.Height)")
}
$form.Add_Shown($writeSize)
$form.Add_Resize($writeSize)

$form.Controls.Add($button)
$form.Controls.Add($box)

$timer = New-Object System.Windows.Forms.Timer
$timer.Interval = 250
$timer.Add_Tick({ if (Test-Path "$Dir\quit.txt") { $timer.Stop(); $form.Close() } })
$timer.Start()

[System.Windows.Forms.Application]::Run($form)
exit 7
