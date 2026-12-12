use std::{path::Path, process::Stdio, time::Duration};
use tokio::{io::AsyncWriteExt, process::Command, sync::watch};

fn hidden(command: &mut Command) {
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    command.kill_on_drop(true);
}

async fn run(
    mut command: Command,
    input: Option<Vec<u8>>,
    cancel: &mut watch::Receiver<bool>,
) -> Result<String, String> {
    if *cancel.borrow() {
        return Err("Audio operation cancelled".into());
    }
    hidden(&mut command);
    command.stdin(if input.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    });
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command
        .spawn()
        .map_err(|e| format!("Cannot start audio process: {e}"))?;
    if let Some(bytes) = input {
        let mut stdin = child
            .stdin
            .take()
            .ok_or("Audio process stdin unavailable")?;
        stdin.write_all(&bytes).await.map_err(|e| e.to_string())?;
        stdin.shutdown().await.map_err(|e| e.to_string())?;
    }
    let output = tokio::select! {
        output = child.wait_with_output() => output.map_err(|e| e.to_string())?,
        _ = wait_cancel(cancel) => return Err("Audio operation cancelled".into()),
        _ = tokio::time::sleep(Duration::from_secs(600)) => return Err("Audio operation timed out after 10 minutes".into()),
    };
    if !output.status.success() {
        let reason = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "Audio process exited with {}: {}",
            output.status,
            reason.chars().take(2000).collect::<String>()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

async fn wait_cancel(cancel: &mut watch::Receiver<bool>) {
    loop {
        if *cancel.borrow() {
            return;
        }
        if cancel.changed().await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}

pub async fn transcribe_with_hints(
    executable: &Path,
    model: &Path,
    audio: &Path,
    language: &str,
    hints: &str,
    cancel: &mut watch::Receiver<bool>,
) -> Result<String, String> {
    transcribe_file(executable, model, audio, language, hints, None, cancel).await
}

pub async fn transcribe_file(
    executable: &Path,
    model: &Path,
    audio: &Path,
    language: &str,
    hints: &str,
    subtitles: Option<&Path>,
    cancel: &mut watch::Receiver<bool>,
) -> Result<String, String> {
    let hints = crate::voice_preferences::normalize_hints(hints)?;
    for (path, label) in [
        (executable, "Whisper executable"),
        (model, "Whisper model"),
        (audio, "Audio file"),
    ] {
        if !path.is_absolute() || !path.is_file() {
            return Err(format!("{label} must be an existing absolute file path"));
        }
    }
    crate::whisper_models::verify_before_use(model, cancel.clone()).await?;
    if !valid_language(language) {
        return Err("Choose auto or a two-letter Whisper language code".into());
    }
    let mut command = Command::new(executable);
    command
        .arg("-m")
        .arg(model)
        .arg("-f")
        .arg(audio)
        .arg("-l")
        .arg(language)
        .arg("-np");
    if let Some(path) = subtitles {
        command.args(["-osrt", "-otxt", "-of"]).arg(path);
    } else {
        command.arg("-nt");
    }
    if !hints.is_empty() {
        command
            .arg("--prompt")
            .arg(hints.lines().collect::<Vec<_>>().join(", "));
    }
    run(command, None, cancel).await
}

fn valid_language(language: &str) -> bool {
    language == "auto"
        || (language.len() == 2 && language.bytes().all(|value| value.is_ascii_lowercase()))
}

pub async fn speak_windows(
    text: &str,
    rate: i32,
    cancel: &mut watch::Receiver<bool>,
) -> Result<(), String> {
    if text.trim().is_empty() {
        return Err("Enter text to read".into());
    }
    if text.len() > 120_000 {
        return Err("Speech text exceeds 120,000 bytes".into());
    }
    if !(-10..=10).contains(&rate) {
        return Err("Speech rate must be between -10 and 10".into());
    }
    #[cfg(not(windows))]
    {
        let _ = cancel;
        return Err("Windows speech is available on Windows".into());
    }
    #[cfg(windows)]
    {
        let system_root =
            std::env::var_os("SystemRoot").ok_or("Windows system directory is unavailable")?;
        let powershell = std::path::PathBuf::from(system_root)
            .join("System32/WindowsPowerShell/v1.0/powershell.exe");
        let script = format!(
            "$ErrorActionPreference='Stop';[Console]::InputEncoding=[Text.UTF8Encoding]::new($false);$text=[Console]::In.ReadToEnd();Add-Type -AssemblyName System.Speech;$voice=[System.Speech.Synthesis.SpeechSynthesizer]::new();try{{$voice.Rate={rate};$voice.Speak($text)}}finally{{$voice.Dispose()}}"
        );
        let mut command = Command::new(powershell);
        command
            .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command"])
            .arg(script);
        run(command, Some(text.as_bytes().to_vec()), cancel).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn language_is_a_value_not_command_input() {
        assert!(valid_language("auto"));
        assert!(valid_language("uk"));
        assert!(!valid_language("en -f other.wav"));
        assert!(!valid_language(""));
    }
}

#[cfg(test)]
mod hint_tests {
    use super::*;
    #[tokio::test]
    async fn invalid_hints_fail_without_starting_any_process() {
        let (_tx, mut cancel) = watch::channel(false);
        let result = transcribe_with_hints(
            Path::new("missing"),
            Path::new("missing"),
            Path::new("missing"),
            "auto",
            &"x".repeat(501),
            &mut cancel,
        )
        .await;
        assert!(result.unwrap_err().contains("Whisper hints"));
    }
    #[test]
    fn hints_are_one_separate_prompt_argument() {
        let prompt =
            crate::voice_preferences::normalize_hints("Codex\nMCP\nCODEX\n$(not-a-shell)").unwrap();
        let mut command = Command::new("not-launched");
        command
            .arg("--prompt")
            .arg(prompt.lines().collect::<Vec<_>>().join(", "));
        let args = command
            .as_std()
            .get_args()
            .map(|v| v.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert_eq!(args, vec!["--prompt", "Codex, MCP, $(not-a-shell)"]);
    }
}
