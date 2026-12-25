use std::{
    io,
    path::Path,
    process::{Command, Stdio},
};

pub(super) fn allowed_url(raw: &str) -> Option<url::Url> {
    let url = url::Url::parse(raw).ok()?;
    let path = url.path();
    (url.scheme() == "https"
        && url.host_str() == Some("github.com")
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && (matches!(
            path,
            "/wenxingyu/ai-cli-notify"
                | "/wenxingyu/ai-cli-notify/releases"
                | "/8liang"
                | "/8liang/herdr-ai-notify"
        ) || path.starts_with("/wenxingyu/ai-cli-notify/releases/tag/")))
    .then_some(url)
}

fn spawn_open(mut cmd: Command) -> io::Result<()> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

pub(super) fn open_file(path: &Path, text: bool) -> io::Result<()> {
    let mut cmd;
    #[cfg(windows)]
    {
        cmd = Command::new(if text { "notepad.exe" } else { "explorer.exe" });
    }
    #[cfg(target_os = "macos")]
    {
        cmd = Command::new("/usr/bin/open");
        if text {
            cmd.arg("-t");
        }
        cmd.arg("--");
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = text;
        cmd = Command::new("xdg-open");
    }
    cmd.arg(path);
    spawn_open(cmd)
}

pub(super) fn open_link(link: &str) -> io::Result<()> {
    let mut cmd;
    #[cfg(windows)]
    {
        cmd = Command::new("rundll32.exe");
        cmd.arg("url.dll,FileProtocolHandler");
    }
    #[cfg(target_os = "macos")]
    {
        cmd = Command::new("/usr/bin/open");
        cmd.arg("--");
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        cmd = Command::new("xdg-open");
    }
    cmd.arg(link);
    spawn_open(cmd)
}
