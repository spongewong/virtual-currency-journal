use std::thread;

fn sanitize(input: &str) -> String {
    input
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(180)
        .collect()
}

/// Fire a non-blocking native OS desktop notification (with optional chime)
/// when an entry opportunity is detected. Zero external crate dependencies.
pub fn send(title: &str, subtitle: &str, body: &str, sound: bool) {
    let title = sanitize(title);
    let subtitle = sanitize(subtitle);
    let body = sanitize(body);
    thread::spawn(move || {
        send_platform(&title, &subtitle, &body, sound);
    });
}

#[cfg(target_os = "macos")]
fn send_platform(title: &str, subtitle: &str, body: &str, sound: bool) {
    let script = if sound {
        r#"on run argv
display notification (item 3 of argv) with title (item 1 of argv) subtitle (item 2 of argv) sound name "Glass"
end run"#
    } else {
        r#"on run argv
display notification (item 3 of argv) with title (item 1 of argv) subtitle (item 2 of argv)
end run"#
    };
    let _ = std::process::Command::new("/usr/bin/osascript")
        .arg("-e")
        .arg(script)
        .arg(title)
        .arg(subtitle)
        .arg(body)
        .status();
}

#[cfg(target_os = "windows")]
fn send_platform(title: &str, subtitle: &str, body: &str, sound: bool) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let esc = |s: &str| s.replace('\'', "''");
    let head = if subtitle.is_empty() {
        esc(title)
    } else {
        format!("{} · {}", esc(title), esc(subtitle))
    };
    let msg = esc(body);
    let chime = if sound {
        "[System.Media.SystemSounds]::Exclamation.Play();"
    } else {
        ""
    };
    let ps = format!(
        "Add-Type -AssemblyName System.Windows.Forms; Add-Type -AssemblyName System.Drawing; \
         {chime} \
         $n = New-Object System.Windows.Forms.NotifyIcon; \
         $n.Icon = [System.Drawing.SystemIcons]::Information; \
         $n.BalloonTipTitle = '{head}'; \
         $n.BalloonTipText = '{msg}'; \
         $n.Visible = $true; \
         $n.ShowBalloonTip(5000); \
         Start-Sleep -Milliseconds 5200; \
         $n.Dispose()"
    );
    let _ = std::process::Command::new("powershell")
        .creation_flags(CREATE_NO_WINDOW)
        .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &ps])
        .status();
}

#[cfg(target_os = "linux")]
fn send_platform(title: &str, subtitle: &str, body: &str, _sound: bool) {
    let summary = if subtitle.is_empty() {
        title.to_owned()
    } else {
        format!("{title} · {subtitle}")
    };
    let _ = std::process::Command::new("notify-send")
        .arg(&summary)
        .arg(body)
        .status();
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
fn send_platform(_title: &str, _subtitle: &str, _body: &str, _sound: bool) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_control_characters_and_truncates() {
        let cleaned = sanitize("BTC\n4H\t好机会\r测试");
        assert!(!cleaned.contains('\n'));
        assert!(!cleaned.contains('\t'));
        assert!(cleaned.contains("BTC"));
        assert!(sanitize(&"a".repeat(300)).chars().count() <= 180);
    }
}
