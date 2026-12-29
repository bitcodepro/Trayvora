//! Pure voice intent lifecycle. Callers own explicit capture authorization and hardware.
//! Route generations are native routing fingerprints, not unrelated session revisions.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use uuid::Uuid;

pub const MAX_TEXT_BYTES: usize = 120_000;
pub const REVIEW_TTL_MS: u64 = 120_000;
const MAX_REVIEWS: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    Dictate,
    Anywhere,
    DesktopDictation,
    AutoSend,
    Review,
    Quick,
    Deep,
    System,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Source {
    Microphone,
    SystemLoopback,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Route {
    pub room: String,
    pub recipient: String,
    pub generation: String,
    #[serde(default)]
    pub delivery: crate::collaboration::Delivery,
    /// Process-local UI revision. A committed queue item no longer follows focus.
    #[serde(skip)]
    pub selection: u64,
}
impl Route {
    pub fn validate(&self) -> Result<(), String> {
        for (label, value, max) in [
            ("room", self.room.as_str(), 256),
            ("generation", self.generation.as_str(), 16_384),
        ] {
            if value.is_empty() || value.len() > max || value.chars().any(char::is_control) {
                return Err(format!("Invalid voice route {label}."));
            }
        }
        if !matches!(self.recipient.as_str(), "codex" | "claude" | "both") {
            return Err("Choose Codex, Claude, or both for the voice route.".into());
        }
        Ok(())
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum StartAction {
    Started { capture_id: String },
    StopRequested { capture_id: String },
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Completion {
    Composer {
        text: String,
    },
    External {
        text: String,
        codex_only: bool,
    },
    Send {
        text: String,
        route: Route,
    },
    Review {
        token: String,
        text: String,
        route: Route,
        expires_at: u64,
    },
    Quick {
        text: String,
    },
    Deep {
        text: String,
    },
    /// Silence or an empty transcript: a normal outcome, nothing is sent (C# "No speech detected").
    NoSpeech,
    /// The discussion or recipient changed while recording: the transcript is kept as a draft.
    Draft {
        text: String,
    },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Recording,
    Processing,
}
#[derive(Debug, Clone)]
struct Capture {
    id: String,
    mode: Mode,
    source: Source,
    route: Option<Route>,
    phase: Phase,
}
#[derive(Debug, Clone)]
struct Review {
    capture_id: String,
    text: String,
    route: Route,
    expires_at: u64,
}
#[derive(Default)]
pub struct VoiceRoutes {
    active: Option<Capture>,
    reviews: BTreeMap<String, Review>,
}
impl VoiceRoutes {
    /// An explicit repeat of the recording shortcut stops that same recording.
    /// Processing is busy: repeating a shortcut cannot start a second action.
    pub fn start(
        &mut self,
        mode: Mode,
        source: Source,
        route: Option<Route>,
        now_ms: u64,
    ) -> Result<StartAction, String> {
        self.expire(now_ms);
        if let Some(active) = self.active.as_mut() {
            if active.mode == mode && active.source == source && active.phase == Phase::Recording {
                active.phase = Phase::Processing;
                return Ok(StartAction::StopRequested {
                    capture_id: active.id.clone(),
                });
            }
            return Err("A voice action is already running. Stop or cancel it first.".into());
        }
        if let Some(route) = &route {
            route.validate()?;
        }
        if matches!(mode, Mode::AutoSend | Mode::Review) && route.is_none() {
            return Err("Choose a discussion and recipient before recording.".into());
        }
        if (mode == Mode::System) != (source == Source::SystemLoopback) {
            return Err("System mode requires the explicit system-audio source.".into());
        }
        let capture_id = Uuid::new_v4().to_string();
        self.active = Some(Capture {
            id: capture_id.clone(),
            mode,
            source,
            route,
            phase: Phase::Recording,
        });
        Ok(StartAction::Started { capture_id })
    }
    pub fn review_payload(&mut self, token: &str, now_ms: u64) -> Option<Completion> {
        self.expire(now_ms);
        self.reviews.get(token).map(|review| Completion::Review {
            token: token.into(),
            text: review.text.clone(),
            route: review.route.clone(),
            expires_at: review.expires_at,
        })
    }
    pub fn captured_route(&self, id: &str) -> Option<Route> {
        self.active
            .as_ref()
            .filter(|c| c.id == id)
            .and_then(|c| c.route.clone())
    }
    pub fn active_id(&self) -> Option<&str> {
        self.active.as_ref().map(|capture| capture.id.as_str())
    }
    /// Called after hardware stop; capture ownership remains until transcription completes.
    pub fn request_stop(&mut self, capture_id: &str) -> Result<(), String> {
        let capture = self
            .active
            .as_mut()
            .filter(|capture| capture.id == capture_id)
            .ok_or("This voice capture is no longer active.")?;
        capture.phase = Phase::Processing;
        Ok(())
    }
    /// No sending occurs here. Current route must come from authoritative native state.
    pub fn complete(
        &mut self,
        capture_id: &str,
        text: &str,
        current_route: Option<&Route>,
        now_ms: u64,
    ) -> Result<Completion, String> {
        self.expire(now_ms);
        if self
            .active
            .as_ref()
            .is_none_or(|capture| capture.id != capture_id)
        {
            return Err("This voice capture is no longer active.".into());
        }
        let capture = self.active.take().expect("capture identity checked");
        if text.trim().is_empty() {
            return Ok(Completion::NoSpeech);
        }
        if text.len() > MAX_TEXT_BYTES || text.contains('\0') {
            return Err("The recognized text exceeds the voice limit.".into());
        }
        match capture.mode {
            Mode::Dictate => {
                if capture.route.as_ref() != current_route {
                    return Err("The dictation target changed during recording.".into());
                }
                Ok(Completion::Composer { text: text.into() })
            }
            Mode::Anywhere | Mode::DesktopDictation => Ok(Completion::External {
                text: text.into(),
                codex_only: capture.mode == Mode::DesktopDictation,
            }),
            Mode::Quick | Mode::System => Ok(Completion::Quick { text: text.into() }),
            Mode::Deep => Ok(Completion::Deep { text: text.into() }),
            Mode::AutoSend | Mode::Review => {
                let route = capture
                    .route
                    .ok_or("The captured voice route is missing.")?;
                if validate_current(&route, current_route).is_err() {
                    return Ok(Completion::Draft { text: text.into() });
                }
                if capture.mode == Mode::AutoSend {
                    return Ok(Completion::Send {
                        text: text.into(),
                        route,
                    });
                }
                if self.reviews.len() >= MAX_REVIEWS {
                    return Err("Dismiss an older voice review before creating another.".into());
                }
                let token = Uuid::new_v4().to_string();
                let expires_at = now_ms.saturating_add(REVIEW_TTL_MS);
                self.reviews.insert(
                    token.clone(),
                    Review {
                        capture_id: capture.id,
                        text: text.into(),
                        route: route.clone(),
                        expires_at,
                    },
                );
                Ok(Completion::Review {
                    token,
                    text: text.into(),
                    route,
                    expires_at,
                })
            }
        }
    }
    /// The user may edit the transcript within the captured route. Valid sends are one-shot;
    /// stale routes revoke the review, while a blank or oversized edit remains correctable.
    pub fn commit_review<T>(
        &mut self,
        token: &str,
        text: &str,
        current_route: &Route,
        now_ms: u64,
        send: impl FnOnce(Route, String) -> Result<T, String>,
    ) -> Result<T, String> {
        self.expire(now_ms);
        let route = self
            .reviews
            .get(token)
            .ok_or("The voice review expired or was already dismissed.")?
            .route
            .clone();
        if let Err(error) = validate_current(&route, Some(current_route)) {
            self.reviews.remove(token);
            return Err(error);
        }
        if text.trim().is_empty() || text.len() > MAX_TEXT_BYTES || text.contains('\0') {
            return Err("Enter a non-empty review within the voice text limit.".into());
        }
        let result = send(route, text.trim().into())?;
        self.reviews.remove(token);
        Ok(result)
    }
    #[cfg(test)]
    fn take_review(
        &mut self,
        token: &str,
        text: &str,
        current_route: &Route,
        now_ms: u64,
    ) -> Result<Completion, String> {
        self.commit_review(token, text, current_route, now_ms, |route, text| {
            Ok(Completion::Send { text, route })
        })
    }
    /// Cancel exactly the identified capture, including a review it produced.
    pub fn cancel(&mut self, capture_id: &str) -> bool {
        let active = self
            .active
            .as_ref()
            .is_some_and(|capture| capture.id == capture_id);
        if active {
            self.active = None;
        }
        let previous = self.reviews.len();
        self.reviews
            .retain(|_, review| review.capture_id != capture_id);
        active || self.reviews.len() != previous
    }
    pub fn dismiss_review(&mut self, token: &str) -> bool {
        self.reviews.remove(token).is_some()
    }
    /// Invalidate a dismissed/changed turn's exact captured routing generation.
    pub fn invalidate_room(&mut self, room: &str, generation: &str) {
        if self
            .active
            .as_ref()
            .and_then(|capture| capture.route.as_ref())
            .is_some_and(|route| route.room == room && route.generation == generation)
        {
            self.active = None;
        }
        self.reviews
            .retain(|_, review| review.route.room != room || review.route.generation != generation);
    }
    pub fn expire(&mut self, now_ms: u64) {
        self.reviews.retain(|_, review| now_ms < review.expires_at);
    }
    pub fn cancel_all(&mut self) {
        self.active = None;
        self.reviews.clear();
    }
    /// Permission rejection revokes pending intents; it never changes global permissions.
    pub fn authorization_rejected(&mut self) {
        self.cancel_all();
    }
}
fn validate_current(captured: &Route, current: Option<&Route>) -> Result<(), String> {
    captured.validate()?;
    let current = current.ok_or("The voice discussion is no longer selected.")?;
    current.validate()?;
    if captured != current {
        return Err(
            "The discussion, recipient, workspace or delivery plan changed during recording."
                .into(),
        );
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    fn route() -> Route {
        Route {
            room: "room-a".into(),
            recipient: "codex".into(),
            generation: "binding-a/thread-a".into(),
            delivery: Default::default(),
            selection: 1,
        }
    }
    fn begin(state: &mut VoiceRoutes, mode: Mode) -> String {
        match state
            .start(mode, Source::Microphone, Some(route()), 0)
            .unwrap()
        {
            StartAction::Started { capture_id } => capture_id,
            _ => panic!(),
        }
    }
    fn review(state: &mut VoiceRoutes) -> (String, String) {
        let capture = begin(state, Mode::Review);
        match state
            .complete(&capture, "hello", Some(&route()), 0)
            .unwrap()
        {
            Completion::Review { token, .. } => (capture, token),
            _ => panic!(),
        }
    }
    #[test]
    fn repeated_explicit_shortcut_stops_only_same_recording() {
        let mut state = VoiceRoutes::default();
        let capture = begin(&mut state, Mode::AutoSend);
        assert!(state
            .start(Mode::Review, Source::Microphone, Some(route()), 0)
            .is_err());
        assert_eq!(
            state
                .start(Mode::AutoSend, Source::Microphone, None, 0)
                .unwrap(),
            StartAction::StopRequested {
                capture_id: capture.clone()
            }
        );
        assert!(state
            .start(Mode::AutoSend, Source::Microphone, Some(route()), 0)
            .is_err());
        assert_eq!(
            state
                .complete(&capture, "hello", Some(&route()), 0)
                .unwrap(),
            Completion::Send {
                text: "hello".into(),
                route: route()
            }
        );
    }
    #[test]
    fn stale_generation_or_recipient_never_sends_and_keeps_a_draft() {
        for mode in [Mode::AutoSend, Mode::Review] {
            for mutate in [0, 1, 2, 3] {
                let mut state = VoiceRoutes::default();
                let capture = begin(&mut state, mode);
                let mut changed = route();
                match mutate {
                    0 => changed.room = "room-b".into(),
                    1 => changed.generation = "new-thread".into(),
                    2 => changed.recipient = "claude".into(),
                    _ => {}
                }
                let current = (mutate != 3).then_some(&changed);
                assert_eq!(
                    state.complete(&capture, "hello", current, 0).unwrap(),
                    Completion::Draft {
                        text: "hello".into()
                    }
                );
                assert!(state.active_id().is_none());
                assert!(state.reviews.is_empty());
            }
        }
    }
    #[test]
    fn silence_is_a_normal_outcome_for_every_mode() {
        for mode in [Mode::Dictate, Mode::AutoSend, Mode::Review, Mode::Quick, Mode::Deep] {
            let mut state = VoiceRoutes::default();
            let capture = begin(&mut state, mode);
            assert_eq!(
                state.complete(&capture, " \n ", Some(&route()), 0).unwrap(),
                Completion::NoSpeech
            );
            assert!(state.active_id().is_none());
        }
    }
    #[test]
    fn a_plan_change_or_switch_away_and_back_never_retargets_speech() {
        for mode in [Mode::AutoSend, Mode::Review, Mode::Dictate] {
            for change in [0, 1, 2] {
                let mut state = VoiceRoutes::default();
                let capture = begin(&mut state, mode);
                let mut changed = route();
                match change {
                    0 => changed.selection += 1,
                    1 => changed.delivery.pause_before_handoff = true,
                    _ => changed.delivery.next = crate::collaboration::Next::Discuss,
                }
                assert_eq!(state.captured_route(&capture), Some(route()));
                let result = state.complete(&capture, "preserve text", Some(&changed), 0);
                if mode == Mode::Dictate {
                    assert!(result.is_err());
                } else {
                    assert_eq!(result.unwrap(), Completion::Draft { text: "preserve text".into() });
                }
                assert!(state.active_id().is_none());
            }
        }
        let mut state = VoiceRoutes::default();
        let StartAction::Started { capture_id } = state
            .start(Mode::Dictate, Source::Microphone, None, 0)
            .unwrap()
        else {
            panic!()
        };
        assert!(state
            .complete(&capture_id, "text", Some(&route()), 0)
            .is_err());
    }

    #[test]
    fn review_is_editable_expiring_and_one_shot() {
        let mut state = VoiceRoutes::default();
        let (_, token) = review(&mut state);
        assert_eq!(
            state
                .take_review(&token, " corrected text ", &route(), 1)
                .unwrap(),
            Completion::Send {
                text: "corrected text".into(),
                route: route()
            }
        );
        assert!(state
            .take_review(&token, "corrected text", &route(), 2)
            .is_err());
        let (_, token) = review(&mut state);
        for invalid in [
            "".into(),
            " \n\t ".into(),
            "bad\0text".into(),
            "a".repeat(MAX_TEXT_BYTES + 1),
        ] {
            assert!(state.take_review(&token, &invalid, &route(), 1).is_err());
            assert!(state.review_payload(&token, 1).is_some());
        }
        assert!(matches!(
            state.take_review(&token, "fixed", &route(), 1),
            Ok(Completion::Send { .. })
        ));
        let (_, token) = review(&mut state);
        assert!(state
            .take_review(&token, "hello", &route(), REVIEW_TTL_MS)
            .is_err());
        assert!(state.review_payload(&token, REVIEW_TTL_MS).is_none());
    }
    #[test]
    fn failed_queue_commit_preserves_review_for_retry() {
        let mut state = VoiceRoutes::default();
        let (_, token) = review(&mut state);
        assert!(state
            .commit_review::<()>(
                &token,
                "edited",
                &route(),
                1,
                |_, _| Err("disk busy".into())
            )
            .is_err());
        assert!(state.review_payload(&token, 2).is_some());
        assert!(state.take_review(&token, "edited", &route(), 2).is_ok());
        assert!(state.review_payload(&token, 3).is_none());
    }
    #[test]
    fn review_rejects_and_revokes_changed_route() {
        for mutate in [0, 1, 2] {
            let mut state = VoiceRoutes::default();
            let (_, token) = review(&mut state);
            let mut changed = route();
            match mutate {
                0 => changed.room = "other".into(),
                1 => changed.recipient = "claude".into(),
                _ => changed.generation = "new-profile".into(),
            }
            assert!(state.take_review(&token, "edited", &changed, 1).is_err());
            assert!(state.take_review(&token, "edited", &route(), 1).is_err());
        }
    }
    #[test]
    fn stopping_keeps_ownership_and_wrong_capture_cannot_stop_it() {
        let mut state = VoiceRoutes::default();
        let capture = begin(&mut state, Mode::Dictate);
        assert!(state.request_stop("not-this-capture").is_err());
        assert_eq!(state.active_id(), Some(capture.as_str()));
        state.request_stop(&capture).unwrap();
        assert!(state
            .start(Mode::Dictate, Source::Microphone, None, 0)
            .is_err());
        assert!(state
            .start(Mode::Deep, Source::Microphone, None, 0)
            .is_err());
        state.request_stop(&capture).unwrap();
        assert!(matches!(
            state.complete(&capture, "transcript", Some(&route()), 0),
            Ok(Completion::Composer { .. })
        ));
        assert!(state.active_id().is_none());
        assert!(state
            .complete(&capture, "late transcript", None, 0)
            .is_err());
    }
    #[test]
    fn late_result_cancel_and_dismiss_do_not_touch_new_capture() {
        let mut state = VoiceRoutes::default();
        let old = begin(&mut state, Mode::Dictate);
        assert!(state.cancel(&old));
        let new = begin(&mut state, Mode::Dictate);
        assert!(state.complete(&old, "old", None, 0).is_err());
        assert_eq!(state.active_id(), Some(new.as_str()));
        state.cancel(&new);
        let (capture, token) = review(&mut state);
        assert!(state.cancel(&capture));
        assert!(!state.dismiss_review(&token));
    }
    #[test]
    fn exact_invalidation_and_global_authorization_rejection() {
        let mut state = VoiceRoutes::default();
        let (_, token) = review(&mut state);
        state.invalidate_room("room-a", "different");
        assert!(state.dismiss_review(&token));
        let (_, token) = review(&mut state);
        state.invalidate_room("room-a", &route().generation);
        assert!(!state.dismiss_review(&token));
        let (_, token) = review(&mut state);
        state.authorization_rejected();
        assert!(!state.dismiss_review(&token));
        assert!(state.active_id().is_none());
    }
    #[test]
    fn system_audio_produces_a_short_question_instead_of_a_draft() {
        let mut state = VoiceRoutes::default();
        assert!(state
            .start(Mode::System, Source::Microphone, None, 0)
            .is_err());
        let StartAction::Started { capture_id } = state
            .start(Mode::System, Source::SystemLoopback, None, 0)
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(
            state.complete(&capture_id, "heard", None, 0).unwrap(),
            Completion::Quick {
                text: "heard".into()
            }
        );
    }
    #[test]
    fn validation_limits_and_pending_review_cap() {
        let mut state = VoiceRoutes::default();
        let mut wrong = route();
        wrong.recipient = "unknown".into();
        assert!(state
            .start(Mode::AutoSend, Source::Microphone, Some(wrong), 0)
            .is_err());
        let capture = begin(&mut state, Mode::Dictate);
        assert!(state
            .complete(&capture, &"a".repeat(MAX_TEXT_BYTES + 1), None, 0)
            .is_err());
        for _ in 0..MAX_REVIEWS {
            review(&mut state);
        }
        let capture = begin(&mut state, Mode::Review);
        assert!(state
            .complete(&capture, "hello", Some(&route()), 0)
            .is_err());
    }
}
