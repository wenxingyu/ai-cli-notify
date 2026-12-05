$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Console]::InputEncoding = [Text.UTF8Encoding]::new($false)
$notice = ConvertFrom-Json -InputObject ([Console]::In.ReadToEnd())
Add-Type -AssemblyName PresentationFramework

$window = [Windows.Markup.XamlReader]::Parse($notice.layout)
$window.Title = $notice.title
$workArea = [Windows.SystemParameters]::WorkArea
$window.Width = [Math]::Min($window.Width, $workArea.Width)
$window.Left = $workArea.Right - $window.Width
$window.Add_SizeChanged({ $window.Top = $workArea.Bottom - $window.ActualHeight })

if ([Windows.SystemParameters]::HighContrast) {
    $window.Content.Effect = $null
    $palette = @{
        Surface = [Windows.SystemColors]::WindowBrush
        Outline = [Windows.SystemColors]::WindowTextBrush
        Ink = [Windows.SystemColors]::WindowTextBrush
        Muted = [Windows.SystemColors]::WindowTextBrush
        Tile = [Windows.SystemColors]::ControlBrush
        Mark = [Windows.SystemColors]::ControlTextBrush
        Action = [Windows.SystemColors]::HighlightBrush
        ActionHover = [Windows.SystemColors]::HighlightBrush
        OnAction = [Windows.SystemColors]::HighlightTextBrush
    }
    foreach ($key in $palette.Keys) { $window.Resources[$key] = $palette[$key] }
} elseif ($notice.dark) {
    $palette = @{
        Surface = '#25201D'; Outline = '#59463B'; Ink = '#FFF4EC'; Muted = '#CEB9AD'
        Tile = '#492F25'; Mark = '#FF9C78'; Action = '#F0A082'; ActionHover = '#FFB598'; OnAction = '#291A14'
    }
    $brushConverter = [Windows.Media.BrushConverter]::new()
    foreach ($key in $palette.Keys) { $window.Resources[$key] = $brushConverter.ConvertFromString($palette[$key]) }
}

$card = $notice.card
if ($notice.claudeLogo) {
    $icon = [xml]$notice.claudeLogo
    $window.FindName('ClaudeLogo').Data = [Windows.Media.Geometry]::Parse($icon.DocumentElement.path.d)
    $window.FindName('ClaudeLogo').Visibility = 'Visible'
} else {
    $stream = [IO.MemoryStream]::new([Convert]::FromBase64String($notice.appLogo))
    try {
        $bitmap = [Windows.Media.Imaging.BitmapImage]::new()
        $bitmap.BeginInit()
        $bitmap.CacheOption = 'OnLoad'
        $bitmap.StreamSource = $stream
        $bitmap.EndInit()
        $window.FindName('AppLogo').Source = $bitmap
    } finally {
        $stream.Dispose()
    }
}
$window.FindName('Heading').Text = $card.heading
$context = $window.FindName('Context')
$context.Text = $card.context
if (!$card.context) { $context.Visibility = 'Collapsed' }
$result = $window.FindName('Result')
$result.Text = $card.result
if (!$card.result) { $result.Visibility = 'Collapsed' }
$window.FindName('TaskText').Text = $card.prompt
if (!$card.prompt) { $window.FindName('TaskRow').Visibility = 'Collapsed' }
$window.FindName('TaskLabel').Text = if ($card.english) { 'Task' } else { '任务' }
if ($card.duration) {
    $elapsed = if ($card.english) { 'Duration' } else { '耗时' }
    $window.FindName('Duration').Text = "$elapsed  $($card.duration)"
}

$close = $window.FindName('Close')
$close.ToolTip = if ($card.english) { 'Close notification' } else { '关闭通知' }
[Windows.Automation.AutomationProperties]::SetName($close, $close.ToolTip)
$close.Add_Click({ $window.Close() })
$window.Add_PreviewKeyDown({
    param($sender, $event)
    if ($event.Key -eq 'Escape') {
        $event.Handled = $true
        $window.Close()
    }
})

$button = $window.FindName('Action')
$button.Content = $notice.button
$button.Add_Click({
    $window.Close()
    if ($null -eq $notice.target) { return }
    Add-Type -Name WorkspaceWindow -Namespace AiCliNotify -MemberDefinition @'
[System.Runtime.InteropServices.DllImport("user32.dll")]
public static extern uint GetWindowThreadProcessId(System.IntPtr window, out uint process);
[System.Runtime.InteropServices.DllImport("user32.dll")]
public static extern bool IsIconic(System.IntPtr window);
[System.Runtime.InteropServices.DllImport("user32.dll")]
public static extern bool ShowWindowAsync(System.IntPtr window, int command);
[System.Runtime.InteropServices.DllImport("user32.dll")]
public static extern bool SetForegroundWindow(System.IntPtr window);
'@
    $handle = [IntPtr][long]$notice.target.handle
    [uint32]$owner = 0
    $thread = [AiCliNotify.WorkspaceWindow]::GetWindowThreadProcessId($handle, [ref]$owner)
    if ($thread -ne 0 -and $owner -eq $notice.target.pid) {
        if ($notice.target.maximize) {
            [AiCliNotify.WorkspaceWindow]::ShowWindowAsync($handle, 3) | Out-Null
        } elseif ([AiCliNotify.WorkspaceWindow]::IsIconic($handle)) {
            [AiCliNotify.WorkspaceWindow]::ShowWindowAsync($handle, 9) | Out-Null
        }
        [AiCliNotify.WorkspaceWindow]::SetForegroundWindow($handle) | Out-Null
    }
})
$window.Add_ContentRendered({
    if (!$script:ready) {
        $script:ready = $true
        [Console]::Out.Write('1')
        [Console]::Out.Flush()
    }
})
$application = [Windows.Application]::new()
$application.Run($window) | Out-Null
