#[cfg(feature = "airplay")]
use crate::airplay::AirPlayReceiverInput;
use log::info;
use myekraken_core::RealtimeAudioHub;
use std::path::PathBuf;
use std::sync::Arc;

/// Pluggable audio source interface for Android TV.
///
/// Implementations feed stereo PCM into `RealtimeAudioHub` (and optionally AAudio speaker output)
/// while exposing a human-readable status label for the TV HUD.
pub trait TvAudioInput: Send {
    fn source_label(&self) -> String;
    fn is_streaming(&self) -> bool;
    fn is_muted(&self) -> bool;
    fn set_muted(&self, muted: bool);
    fn set_paused(&self, paused: bool);
    fn stop(&mut self);
}

#[cfg(not(feature = "airplay"))]
struct IdleAudioInput {
    muted: std::sync::atomic::AtomicBool,
}

#[cfg(not(feature = "airplay"))]
impl TvAudioInput for IdleAudioInput {
    fn source_label(&self) -> String {
        "No Audio Input Enabled".to_string()
    }

    fn is_streaming(&self) -> bool {
        false
    }

    fn is_muted(&self) -> bool {
        self.muted.load(std::sync::atomic::Ordering::Acquire)
    }

    fn set_muted(&self, muted: bool) {
        self.muted
            .store(muted, std::sync::atomic::Ordering::Release);
    }

    fn set_paused(&self, _paused: bool) {}

    fn stop(&mut self) {}
}

/// Manages the active pluggable TV audio input and tracks streaming state transitions.
pub struct TvAudioRouter {
    input: Box<dyn TvAudioInput>,
    last_streaming: bool,
}

impl TvAudioRouter {
    pub fn start(hub: Arc<RealtimeAudioHub>, data_dir: PathBuf) -> Self {
        #[cfg(feature = "airplay")]
        let input: Box<dyn TvAudioInput> = Box::new(AirPlayReceiverInput::start(hub, data_dir));

        #[cfg(not(feature = "airplay"))]
        let input: Box<dyn TvAudioInput> = {
            let _ = (hub, data_dir);
            Box::new(IdleAudioInput {
                muted: std::sync::atomic::AtomicBool::new(false),
            })
        };

        Self {
            input,
            last_streaming: false,
        }
    }

    pub fn sync_routing(&mut self) -> bool {
        let streaming = self.input.is_streaming();
        let changed = streaming != self.last_streaming;
        if changed {
            self.last_streaming = streaming;
            info!("Audio input state changed -> {}", self.input.source_label());
        }
        changed
    }

    pub fn is_muted(&self) -> bool {
        self.input.is_muted()
    }

    pub fn set_muted(&mut self, muted: bool) {
        self.input.set_muted(muted);
    }

    pub fn set_app_paused(&mut self, paused: bool) {
        self.input.set_paused(paused);
    }

    pub fn source_label(&self) -> String {
        self.input.source_label()
    }

    pub fn stop(&mut self) {
        self.input.stop();
    }
}

impl Drop for TvAudioRouter {
    fn drop(&mut self) {
        self.stop();
    }
}
