#[cfg(feature = "airplay")]
mod aaudio_out;
#[cfg(feature = "airplay")]
mod airplay;
mod audio;
mod hud;
mod renderer;

use android_activity::input::{InputEvent, KeyAction, Keycode};
use android_activity::{AndroidApp, InputStatus, MainEvent, PollEvent, WindowManagerFlags};
use audio::TvAudioRouter;
use hud::{DiagnosticsHud, HudSnapshot, OverlayMode};
use log::{LevelFilter, error, info};
use myekraken_core::{
    AudioAnalyzer, FeedbackEffect, Palette, PresetRandomizer, RealtimeAudioHub,
    RenderConfiguration, SplitMix64, TranslationMap, VisualPreset, WaveEffect,
};
use renderer::{AndroidGpuState, ResolutionMode};
use std::ptr::NonNull;
use std::sync::Arc;
use std::time::{Duration, Instant};

struct TvAppState {
    preset: VisualPreset,
    cached_config: Option<(VisualPreset, RenderConfiguration)>,
    rng: SplitMix64,
    res_mode: ResolutionMode,
    gpu: Option<AndroidGpuState>,
    hud: DiagnosticsHud,
    overlay_mode: OverlayMode,
    hud_dirty: bool,
    last_hud_update: Instant,
    center_long_pressed: bool,
    should_quit: bool,
    last_frame: Instant,
    last_stats_log: Instant,
    last_auto_cycle: Instant,
    auto_cycle_enabled: bool,
    frames_since_log: u32,
    latest_wall_fps: f64,
}

impl TvAppState {
    fn new() -> Self {
        let mut preset = VisualPreset::fallback();
        preset.wave_effect = WaveEffect::Lissajous;
        preset.feedback_effect = FeedbackEffect::FlameUp;
        preset.translation_map = TranslationMap::Swirl;
        preset.palette = Palette::BlueFire;
        preset.retro_grid = false;

        let now = Instant::now();
        Self {
            preset,
            cached_config: None,
            rng: SplitMix64::from_entropy(),
            res_mode: ResolutionMode::P540,
            gpu: None,
            hud: DiagnosticsHud::new(),
            overlay_mode: OverlayMode::Help,
            hud_dirty: true,
            last_hud_update: now,
            center_long_pressed: false,
            should_quit: false,
            last_frame: now,
            last_stats_log: now,
            last_auto_cycle: now,
            auto_cycle_enabled: true,
            frames_since_log: 0,
            latest_wall_fps: 0.0,
        }
    }

    fn set_overlay_mode(&mut self, mode: OverlayMode, source: &str) {
        self.overlay_mode = mode;
        self.hud_dirty = true;
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.set_hud_visible(mode.is_visible());
        }
        info!("[{source}] Overlay -> {:?}", self.overlay_mode);
    }

    fn toggle_overlay_target(&mut self, target: OverlayMode, source: &str) {
        let next = if self.overlay_mode == target {
            OverlayMode::Hidden
        } else {
            target
        };
        self.set_overlay_mode(next, source);
    }

    fn log_preset(&self, reason: &str) {
        info!(
            "[{}] Wave={} | Feedback={} | Map={} | Display={} | Palette={} | Res={}",
            reason,
            self.preset.wave_effect.label(),
            self.preset.feedback_effect.label(),
            self.preset.translation_map.label(),
            self.preset.display_transform.label(),
            self.preset.palette.label(),
            self.res_mode.label(),
        );
    }

    pub fn handle_key(
        &mut self,
        key: Keycode,
        action: KeyAction,
        repeat_count: i32,
        audio_router: &mut TvAudioRouter,
    ) -> bool {
        // Tap Center/Enter randomizes; Hold Center/Enter (~0.5s) cycles Hidden -> Help -> Diagnostics -> Hidden.
        if matches!(key, Keycode::DpadCenter | Keycode::Enter) {
            match action {
                KeyAction::Down => {
                    if repeat_count == 0 {
                        self.center_long_pressed = false;
                    } else if repeat_count == 1 && !self.center_long_pressed {
                        self.center_long_pressed = true;
                        let next = self.overlay_mode.next_cycle();
                        self.set_overlay_mode(next, "REMOTE:HOLD_CENTER");
                    }
                    return true;
                }
                KeyAction::Up => {
                    if !self.center_long_pressed {
                        let seed = self.rng.next_u64();
                        self.preset = PresetRandomizer::mutate(&self.preset, seed);
                        self.hud_dirty = true;
                        self.log_preset("REMOTE:RANDOMIZE");
                    }
                    self.center_long_pressed = false;
                    return true;
                }
                _ => return false,
            }
        }

        if action != KeyAction::Down {
            return false;
        }

        match key {
            Keycode::DpadRight => {
                self.auto_cycle_enabled = false;
                self.preset.wave_effect = self.preset.wave_effect.next();
                self.hud_dirty = true;
                self.log_preset("REMOTE:DPAD_RIGHT");
                true
            }
            Keycode::DpadLeft => {
                self.auto_cycle_enabled = false;
                self.preset.feedback_effect = self.preset.feedback_effect.next();
                self.hud_dirty = true;
                self.log_preset("REMOTE:DPAD_LEFT");
                true
            }
            Keycode::DpadUp => {
                self.auto_cycle_enabled = false;
                self.preset.palette = self.preset.palette.next();
                self.hud_dirty = true;
                self.log_preset("REMOTE:DPAD_UP");
                true
            }
            Keycode::DpadDown => {
                self.auto_cycle_enabled = false;
                self.preset.translation_map = self.preset.translation_map.next();
                self.hud_dirty = true;
                self.log_preset("REMOTE:DPAD_DOWN");
                true
            }
            Keycode::Space => {
                let seed = self.rng.next_u64();
                self.preset = PresetRandomizer::mutate(&self.preset, seed);
                self.hud_dirty = true;
                self.log_preset("REMOTE:RANDOMIZE");
                true
            }
            Keycode::Help
            | Keycode::Menu
            | Keycode::Guide
            | Keycode::ProgYellow
            | Keycode::H
            | Keycode::Keycode9 => {
                self.toggle_overlay_target(OverlayMode::Help, "REMOTE:HELP_KEY");
                true
            }
            Keycode::Info
            | Keycode::ProgBlue
            | Keycode::Bookmark
            | Keycode::D
            | Keycode::Keycode0 => {
                self.toggle_overlay_target(OverlayMode::Diagnostics, "REMOTE:DIAG_KEY");
                true
            }
            Keycode::MediaPlayPause
            | Keycode::ProgGreen
            | Keycode::ButtonY
            | Keycode::Keycode1 => {
                self.res_mode = self.res_mode.next();
                if let Some(gpu) = self.gpu.as_mut() {
                    gpu.set_resolution_mode(self.res_mode);
                }
                self.hud_dirty = true;
                self.log_preset("REMOTE:RES_MODE");
                true
            }
            Keycode::ChannelUp | Keycode::MediaNext => {
                self.auto_cycle_enabled = false;
                self.preset.display_transform = self.preset.display_transform.next();
                self.hud_dirty = true;
                self.log_preset("REMOTE:DISPLAY_TRANSFORM");
                true
            }
            Keycode::ChannelDown | Keycode::MediaPrevious => {
                self.auto_cycle_enabled = !self.auto_cycle_enabled;
                self.hud_dirty = true;
                info!("Auto-cycle presets: {}", self.auto_cycle_enabled);
                true
            }
            Keycode::ProgRed | Keycode::M | Keycode::Keycode2 => {
                let next_muted = !audio_router.is_muted();
                audio_router.set_muted(next_muted);
                self.hud_dirty = true;
                info!("Speaker audio muted -> {next_muted}");
                true
            }
            Keycode::Back => {
                if self.overlay_mode.is_visible() {
                    self.set_overlay_mode(OverlayMode::Hidden, "REMOTE:BACK_HIDE_OVERLAY");
                } else {
                    info!("REMOTE:BACK -> exiting MyeKraken TV");
                    self.should_quit = true;
                }
                true
            }
            other => {
                info!("Unhandled remote keycode: {other:?}");
                false
            }
        }
    }
}

#[unsafe(no_mangle)]
pub extern "Rust" fn android_main(app: AndroidApp) {
    android_logger::init_once(
        android_logger::Config::default()
            .with_max_level(LevelFilter::Info)
            .with_tag("MyeKrakenTV"),
    );

    info!("=== MyeKraken TV (Phase 1 Vulkan + Help & Diagnostics HUD) starting ===");
    app.set_window_flags(
        WindowManagerFlags::KEEP_SCREEN_ON | WindowManagerFlags::FULLSCREEN,
        WindowManagerFlags::empty(),
    );

    let data_dir = app
        .internal_data_path()
        .unwrap_or_else(|| std::path::PathBuf::from("/data/local/tmp"));
    let audio_hub = Arc::new(RealtimeAudioHub::default_hub());
    let analyzer = AudioAnalyzer::new(Some(Arc::clone(&audio_hub) as _));
    analyzer.start();
    let mut audio_router = TvAudioRouter::start(Arc::clone(&audio_hub), data_dir);
    info!("Audio router started: {}", audio_router.source_label());

    let mut state = TvAppState::new();
    state.log_preset("INIT");

    while !state.should_quit {
        let timeout = if state.gpu.is_some() {
            Some(Duration::ZERO)
        } else {
            Some(Duration::from_millis(50))
        };

        app.poll_events(timeout, |event| match event {
            PollEvent::Main(MainEvent::InitWindow { .. }) => {
                audio_router.set_app_paused(false);
                if let Some(window) = app.native_window() {
                    let w = window.width().max(1) as u32;
                    let h = window.height().max(1) as u32;
                    info!("InitWindow: {}x{}", w, h);
                    if let Some(ptr) = NonNull::new(window.ptr().as_ptr().cast()) {
                        match AndroidGpuState::new(
                            ptr,
                            w,
                            h,
                            state.res_mode,
                            state.overlay_mode.is_visible(),
                        ) {
                            Ok(gpu) => {
                                info!("Vulkan renderer ready on {}", gpu.gpu_summary());
                                state.gpu = Some(gpu);
                                state.hud_dirty = true;
                                state.last_frame = Instant::now();
                                state.last_stats_log = Instant::now();
                                state.frames_since_log = 0;
                            }
                            Err(err) => {
                                error!("Failed to initialize Vulkan renderer: {err}");
                            }
                        }
                    }
                }
            }
            PollEvent::Main(MainEvent::TerminateWindow { .. }) => {
                info!("TerminateWindow: releasing Vulkan surface and pausing speaker output");
                audio_router.set_app_paused(true);
                state.gpu = None;
            }
            PollEvent::Main(MainEvent::Pause) => {
                audio_router.set_app_paused(true);
            }
            PollEvent::Main(MainEvent::Resume { .. }) => {
                audio_router.set_app_paused(false);
            }
            PollEvent::Main(MainEvent::WindowResized { .. }) => {
                if let (Some(window), Some(gpu)) = (app.native_window(), state.gpu.as_mut()) {
                    let w = window.width().max(1) as u32;
                    let h = window.height().max(1) as u32;
                    info!("WindowResized: {}x{}", w, h);
                    gpu.resize(w, h);
                    state.hud_dirty = true;
                }
            }
            PollEvent::Main(MainEvent::Destroy) => {
                info!("MainEvent::Destroy");
                state.should_quit = true;
            }
            _ => {}
        });

        if let Ok(mut iter) = app.input_events_iter() {
            while iter.next(|event| match event {
                InputEvent::KeyEvent(key_ev) => {
                    if state.handle_key(
                        key_ev.key_code(),
                        key_ev.action(),
                        key_ev.repeat_count(),
                        &mut audio_router,
                    ) {
                        InputStatus::Handled
                    } else {
                        InputStatus::Unhandled
                    }
                }
                _ => InputStatus::Unhandled,
            }) {}
        }

        if state.should_quit {
            break;
        }

        if state.auto_cycle_enabled && state.last_auto_cycle.elapsed() >= Duration::from_secs(15) {
            let seed = state.rng.next_u64();
            state.preset = PresetRandomizer::mutate(&state.preset, seed);
            state.last_auto_cycle = Instant::now();
            state.hud_dirty = true;
            state.log_preset("AUTO_CYCLE");
        }

        if audio_router.sync_routing() {
            state.hud_dirty = true;
        }

        if state.gpu.is_some() {
            let now = Instant::now();
            let dt = (now - state.last_frame)
                .as_secs_f32()
                .clamp(1.0 / 240.0, 0.1);
            state.last_frame = now;

            let features = analyzer.snapshots.copy();
            let waveform = audio_hub.waveforms.copy();

            // Diagnostics refreshes at ~15 Hz for smooth meters; Help only redraws when state changes.
            let periodic_refresh = state.overlay_mode == OverlayMode::Diagnostics
                && state.last_hud_update.elapsed() >= Duration::from_millis(66);
            if state.overlay_mode.is_visible() && (state.hud_dirty || periodic_refresh) {
                if let Some(gpu) = state.gpu.as_ref() {
                    let m = gpu.metrics();
                    let am = analyzer.latest_metrics();
                    let src_label = audio_router.source_label();
                    let snap = HudSnapshot {
                        wall_fps: state.latest_wall_fps,
                        ema_fps: m.fps,
                        gpu_name: gpu.gpu_short_name(),
                        surface_size: gpu.surface_size(),
                        drawable_size: (m.drawable_width, m.drawable_height),
                        sim_size: (m.sim_width, m.sim_height),
                        res_label: gpu.resolution_mode().label(),
                        frame: m.frame,
                        wave_label: state.preset.wave_effect.label(),
                        feedback_label: state.preset.feedback_effect.label(),
                        map_label: state.preset.translation_map.label(),
                        display_label: state.preset.display_transform.label(),
                        palette_label: state.preset.palette.label(),
                        auto_cycle: state.auto_cycle_enabled,
                        audio_source: &src_label,
                        audio_muted: audio_router.is_muted(),
                        sample_rate_hz: am.sample_rate,
                        latency_ms: am.latency_seconds * 1000.0,
                        dropped_samples: am.dropped_samples,
                        backlog_samples: am.backlog_samples,
                        features,
                    };
                    state.hud.render(state.overlay_mode, &snap);
                    gpu.upload_hud_pixels(state.hud.pixels());
                    state.hud_dirty = false;
                    state.last_hud_update = now;
                }
            }

            // Borrow cached RenderConfiguration without cloning 5 KB per frame.
            if state.cached_config.as_ref().map(|(p, _)| p) != Some(&state.preset) {
                state.cached_config = Some((
                    state.preset.clone(),
                    state.preset.render_configuration(),
                ));
            }
            if let (Some(gpu), Some((_, config))) =
                (state.gpu.as_mut(), state.cached_config.as_ref())
            {
                gpu.render_frame(config, &features, &waveform, dt);
                state.frames_since_log += 1;

                let stats_elapsed = state.last_stats_log.elapsed();
                if stats_elapsed >= Duration::from_secs(2) {
                    let wall_fps = (state.frames_since_log as f64) / stats_elapsed.as_secs_f64();
                    state.latest_wall_fps = wall_fps;
                    let m = gpu.metrics();
                    info!(
                        "STATS: wall_fps={:.1} | ema_fps={:.1} | sim={}x{} | mode={} | overlay={:?} | rms={:.3} bass={:.2} trans={:.2} | wave={} pal={}",
                        wall_fps,
                        m.fps,
                        m.sim_width,
                        m.sim_height,
                        gpu.resolution_mode().label(),
                        state.overlay_mode,
                        features.rms,
                        features.bass,
                        features.transient,
                        state.preset.wave_effect.label(),
                        state.preset.palette.label(),
                    );
                    state.last_stats_log = Instant::now();
                    state.frames_since_log = 0;
                }
            }
        }
    }

    state.gpu = None;
    audio_router.stop();
    analyzer.stop();
    info!("=== MyeKraken TV exited cleanly ===");
}
