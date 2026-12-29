//! Shared OpenAI transport details: endpoints, timeouts and user-facing error messages.
//! Server-provided error bodies are never shown or stored; they can echo request details.
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Service {
    Transcription,
    Speech,
    Questions,
}

impl Service {
    /// C# timeouts: Audio requests 60 s, questions 45 s.
    pub(crate) fn timeout(self) -> Duration {
        #[cfg(test)]
        if let Some(value) = mock::timeout() {
            return value;
        }
        match self {
            Self::Transcription | Self::Speech => Duration::from_secs(60),
            Self::Questions => Duration::from_secs(45),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Transcription => "OpenAI Audio",
            Self::Speech => "OpenAI speech",
            Self::Questions => "OpenAI",
        }
    }
}

pub(crate) fn url(path: &str) -> String {
    #[cfg(test)]
    if let Some(base) = mock::base() {
        return format!("{base}{path}");
    }
    format!("https://api.openai.com{path}")
}

/// Clear messages for HTTP failures (C# OpenAiQuestions / OpenAiTranscriber / OpenAiSpeechOutput).
pub(crate) fn status_error(service: Service, code: u16, model: &str) -> String {
    let name = service.name();
    match code {
        401 | 403 => match service {
            Service::Questions => "OpenAI rejected the key or model access.".into(),
            Service::Transcription => {
                "OpenAI Audio rejected the API key or model access.".into()
            }
            Service::Speech => "OpenAI rejected the speech API key or model access.".into(),
        },
        404 => format!("{model} is unavailable for this API project."),
        429 => format!("{name} rate limit or quota reached. Check API billing."),
        500..=599 => format!("{name} is temporarily unavailable (HTTP {code}). Try again later."),
        _ => format!("{name} request failed (HTTP {code})."),
    }
}

/// Messages for transport failures; timeouts are reported as such.
pub(crate) fn transport_error(service: Service, error: &reqwest::Error) -> String {
    if error.is_timeout() {
        return match service {
            Service::Questions => "OpenAI did not answer in time.".into(),
            Service::Transcription => "OpenAI Audio timed out.".into(),
            Service::Speech => "OpenAI speech request timed out.".into(),
        };
    }
    match service {
        Service::Questions => "Could not reach OpenAI questions.".into(),
        Service::Transcription => "Could not reach OpenAI transcription.".into(),
        Service::Speech => "Could not reach OpenAI speech.".into(),
    }
}

#[cfg(test)]
pub(crate) mod mock {
    //! A one-shot local HTTP server for OpenAI client tests. No request leaves the machine.
    use std::{cell::RefCell, time::Duration};
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    thread_local! {
        static BASE: RefCell<Option<String>> = const { RefCell::new(None) };
        static TIMEOUT: RefCell<Option<Duration>> = const { RefCell::new(None) };
    }

    pub(crate) fn base() -> Option<String> {
        BASE.with(|value| value.borrow().clone())
    }

    pub(crate) fn timeout() -> Option<Duration> {
        TIMEOUT.with(|value| *value.borrow())
    }

    pub(crate) fn set_timeout(value: Option<Duration>) {
        TIMEOUT.with(|slot| *slot.borrow_mut() = value);
    }

    /// Serves one response (or none when `response` is `None`, to simulate a stalled server) and
    /// returns the raw request it received. Tests must use a current-thread runtime.
    pub(crate) async fn serve(
        response: Option<String>,
    ) -> tokio::task::JoinHandle<String> {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        BASE.with(|value| *value.borrow_mut() = Some(format!("http://{address}")));
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let mut buffer = [0u8; 8192];
            loop {
                let read = socket.read(&mut buffer).await.unwrap_or(0);
                if read == 0 {
                    break;
                }
                request.extend_from_slice(&buffer[..read]);
                if complete(&request) {
                    break;
                }
            }
            match response {
                Some(response) => {
                    let _ = socket.write_all(response.as_bytes()).await;
                    let _ = socket.shutdown().await;
                }
                None => tokio::time::sleep(Duration::from_secs(30)).await,
            }
            String::from_utf8_lossy(&request).into_owned()
        })
    }

    fn complete(request: &[u8]) -> bool {
        let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") else {
            return false;
        };
        let head = String::from_utf8_lossy(&request[..end]).to_ascii_lowercase();
        let body = request.len() - end - 4;
        if let Some(length) = head
            .lines()
            .find_map(|line| line.strip_prefix("content-length:"))
            .and_then(|value| value.trim().parse::<usize>().ok())
        {
            return body >= length;
        }
        if head.contains("transfer-encoding: chunked") {
            return request.ends_with(b"0\r\n\r\n");
        }
        true
    }

    pub(crate) fn reply(status: &str, content_type: &str, body: &str) -> Option<String> {
        Some(format!(
            "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn statuses_map_to_clear_messages() {
        assert_eq!(
            status_error(Service::Questions, 401, "gpt-6-luna"),
            "OpenAI rejected the key or model access."
        );
        assert_eq!(
            status_error(Service::Transcription, 403, "whisper-1"),
            "OpenAI Audio rejected the API key or model access."
        );
        assert_eq!(
            status_error(Service::Questions, 404, "gpt-6-luna"),
            "gpt-6-luna is unavailable for this API project."
        );
        assert!(status_error(Service::Speech, 429, "tts-1").contains("quota"));
        assert!(status_error(Service::Speech, 503, "tts-1").contains("temporarily unavailable"));
        assert!(status_error(Service::Speech, 418, "tts-1").contains("HTTP 418"));
        assert_eq!(Service::Questions.timeout(), Duration::from_secs(45));
        assert_eq!(Service::Speech.timeout(), Duration::from_secs(60));
    }
}
