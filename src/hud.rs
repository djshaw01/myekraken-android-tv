use myekraken_core::AudioFeatureFrame;

pub const HUD_WIDTH: u32 = 580;
pub const HUD_HEIGHT: u32 = 424;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverlayMode {
    Hidden,
    Help,
    Diagnostics,
}

impl OverlayMode {
    pub fn next_cycle(self) -> Self {
        match self {
            Self::Hidden => Self::Help,
            Self::Help => Self::Diagnostics,
            Self::Diagnostics => Self::Hidden,
        }
    }

    pub fn is_visible(self) -> bool {
        self != Self::Hidden
    }
}

pub struct HudSnapshot<'a> {
    pub wall_fps: f64,
    pub ema_fps: f64,
    pub gpu_name: &'a str,
    pub surface_size: (u32, u32),
    pub drawable_size: (u32, u32),
    pub sim_size: (u32, u32),
    pub res_label: &'a str,
    pub frame: u64,
    pub wave_label: &'a str,
    pub feedback_label: &'a str,
    pub map_label: &'a str,
    pub display_label: &'a str,
    pub palette_label: &'a str,
    pub auto_cycle: bool,
    pub audio_source: &'a str,
    pub audio_muted: bool,
    pub sample_rate_hz: f64,
    pub latency_ms: f64,
    pub dropped_samples: u64,
    pub backlog_samples: usize,
    pub features: AudioFeatureFrame,
}

pub struct DiagnosticsHud {
    pixels: Vec<u8>,
}

impl DiagnosticsHud {
    pub fn new() -> Self {
        Self {
            pixels: vec![0u8; (HUD_WIDTH * HUD_HEIGHT * 4) as usize],
        }
    }

    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    pub fn render(&mut self, mode: OverlayMode, s: &HudSnapshot<'_>) {
        match mode {
            OverlayMode::Help => self.render_help(s),
            OverlayMode::Diagnostics => self.render_diagnostics(s),
            OverlayMode::Hidden => {}
        }
    }

    fn draw_frame(&mut self, title: &str, badge: &str, badge_col: [u8; 4]) {
        let bg = [10u8, 14, 24, 222];
        let border = [48u8, 185, 255, 235];
        let cyan = [88u8, 214, 255, 255];

        self.fill_rect(0, 0, HUD_WIDTH, HUD_HEIGHT, bg);
        self.fill_rect(0, 0, HUD_WIDTH, 2, border);
        self.fill_rect(0, HUD_HEIGHT - 2, HUD_WIDTH, 2, border);
        self.fill_rect(0, 0, 2, HUD_HEIGHT, border);
        self.fill_rect(HUD_WIDTH - 2, 0, 2, HUD_HEIGHT, border);

        self.fill_rect(2, 2, HUD_WIDTH - 4, 34, [18, 34, 58, 235]);
        self.draw_text(14, 11, title, 2, cyan);
        let badge_w = (badge.chars().count() as u32) * 12;
        self.draw_text(HUD_WIDTH.saturating_sub(badge_w + 14), 11, badge, 2, badge_col);
    }

    fn render_help(&mut self, s: &HudSnapshot<'_>) {
        let cyan = [88u8, 214, 255, 255];
        let white = [240u8, 246, 255, 255];
        let muted = [148u8, 168, 198, 255];
        let amber = [255u8, 206, 84, 255];
        let pill_bg = [24u8, 44, 72, 235];
        let pill_border = [56u8, 165, 235, 165];
        let divider = [48u8, 185, 255, 85];

        self.draw_frame("MYEKRAKEN TV  REMOTE HELP", "HOLD OK", amber);

        let rows: [(&str, &str); 12] = [
            ("OK (TAP)", "Randomize visual preset"),
            ("OK (HOLD)", "Cycle Help / Diag / Hide"),
            ("RIGHT", "Next Wave effect (12)"),
            ("LEFT", "Next Feedback effect (10)"),
            ("UP", "Next Color Palette (12)"),
            ("DOWN", "Next Translation Map (7)"),
            ("PLAY / GRN", "Cycle Resolution (540p-Retro)"),
            ("CH+ / NEXT", "Next Display Transform (9)"),
            ("CH- / PREV", "Toggle 15s Auto-Cycle"),
            ("INFO / BLU", "Toggle Diagnostics HUD"),
            ("MENU / YEL", "Toggle Help  (RED: Mute)"),
            ("BACK", "Hide overlay (again: Exit)"),
        ];

        let mut y = 44;
        for (key_label, desc) in rows {
            // Key pill badge
            let px = 14;
            let pw = 144;
            let ph = 22;
            self.fill_rect(px, y, pw, ph, pill_bg);
            self.fill_rect(px, y, pw, 1, pill_border);
            self.fill_rect(px, y + ph - 1, pw, 1, pill_border);
            self.fill_rect(px, y, 1, ph, pill_border);
            self.fill_rect(px + pw - 1, y, 1, ph, pill_border);

            self.draw_text(px + 8, y + 4, key_label, 2, cyan);
            self.draw_text(px + pw + 14, y + 4, desc, 2, white);
            y += 28;
        }

        self.fill_rect(12, y + 2, HUD_WIDTH - 24, 1, divider);
        let status_line = format!(
            "NOW: {} | {} | {}",
            s.wave_label,
            s.palette_label,
            s.res_label.split(' ').next().unwrap_or(s.res_label)
        );
        self.draw_text(14, y + 10, &truncate(&status_line, 46), 2, muted);
    }

    fn render_diagnostics(&mut self, s: &HudSnapshot<'_>) {
        let divider = [48u8, 185, 255, 85];
        let cyan = [88u8, 214, 255, 255];
        let white = [238u8, 244, 255, 255];
        let muted = [148u8, 168, 198, 255];
        let green = [78u8, 236, 140, 255];
        let amber = [255u8, 198, 72, 255];
        let red = [255u8, 92, 92, 255];

        let badge = if s.auto_cycle { "[AUTO]" } else { "[HOLD]" };
        let badge_col = if s.auto_cycle { green } else { amber };
        self.draw_frame("MYEKRAKEN TV DIAGNOSTICS", badge, badge_col);

        let mut y = 46;
        let fps = if s.wall_fps > 0.1 { s.wall_fps } else { s.ema_fps };
        let ms = if fps > 0.1 { 1000.0 / fps } else { 0.0 };
        let fps_col = if fps >= 54.0 {
            green
        } else if fps >= 27.0 {
            amber
        } else {
            red
        };

        self.draw_text(14, y, "FPS", 2, muted);
        self.draw_text(
            82,
            y,
            &format!("{fps:5.1} ({ms:4.1}ms)  #{}", s.frame),
            2,
            fps_col,
        );
        y += 20;

        self.draw_text(14, y, "GPU", 2, muted);
        self.draw_text(82, y, &truncate(s.gpu_name, 39), 2, white);
        y += 20;

        self.draw_text(14, y, "RES", 2, muted);
        self.draw_text(
            82,
            y,
            &format!(
                "{} -> {}x{}",
                s.res_label, s.surface_size.0, s.surface_size.1
            ),
            2,
            white,
        );
        y += 20;

        self.draw_text(14, y, "SIM", 2, muted);
        self.draw_text(
            82,
            y,
            &format!(
                "{}x{}  DRAW {}x{}",
                s.sim_size.0, s.sim_size.1, s.drawable_size.0, s.drawable_size.1
            ),
            2,
            white,
        );
        y += 22;

        self.fill_rect(12, y, HUD_WIDTH - 24, 1, divider);
        y += 10;

        self.draw_text(14, y, "WAVE", 2, muted);
        self.draw_text(82, y, &truncate(s.wave_label, 16), 2, cyan);
        self.draw_text(300, y, "FDBK", 2, muted);
        self.draw_text(364, y, &truncate(s.feedback_label, 16), 2, white);
        y += 20;

        self.draw_text(14, y, "MAP", 2, muted);
        self.draw_text(82, y, &truncate(s.map_label, 16), 2, white);
        self.draw_text(300, y, "DISP", 2, muted);
        self.draw_text(364, y, &truncate(s.display_label, 16), 2, white);
        y += 20;

        self.draw_text(14, y, "PAL", 2, muted);
        self.draw_text(82, y, &truncate(s.palette_label, 28), 2, amber);
        y += 22;

        self.fill_rect(12, y, HUD_WIDTH - 24, 1, divider);
        y += 10;

        self.draw_text(14, y, "SRC", 2, muted);
        let src_tag = if s.audio_muted { "MUTED" } else { "SPKR" };
        self.draw_text(
            82,
            y,
            &truncate(
                &format!(
                    "{} ({:.0}kHz {})",
                    s.audio_source,
                    s.sample_rate_hz / 1000.0,
                    src_tag
                ),
                39,
            ),
            2,
            if s.audio_muted { amber } else { white },
        );
        y += 20;

        self.draw_text(14, y, "DSP", 2, muted);
        self.draw_text(
            82,
            y,
            &format!(
                "LAT {:4.0}ms  DROP {}  BUF {}",
                s.latency_ms, s.dropped_samples, s.backlog_samples
            ),
            2,
            muted,
        );
        y += 20;

        self.draw_meter(14, y, "RMS ", s.features.rms, [72, 224, 168, 255]);
        self.draw_meter(300, y, "TRNS", s.features.transient, [255, 110, 180, 255]);
        y += 18;
        self.draw_meter(14, y, "BASS", s.features.bass, [255, 130, 64, 255]);
        self.draw_meter(300, y, "MID ", s.features.mid, [255, 214, 72, 255]);
        y += 18;
        self.draw_meter(14, y, "TREB", s.features.treble, [88, 214, 255, 255]);
        self.draw_meter(300, y, "FLUX", s.features.flux, [168, 128, 255, 255]);
        y += 22;

        // 32-band FFT live spectrum graph
        let spec_x = 14;
        let spec_w = HUD_WIDTH - 28;
        let spec_h = 46;
        self.fill_rect(spec_x, y, spec_w, spec_h, [6, 10, 18, 220]);
        let bar_step = spec_w / 32;
        let bar_w = bar_step.saturating_sub(3).max(2);
        for (i, &mag) in s.features.bands.iter().enumerate() {
            let level = mag.clamp(0.0, 1.0);
            let h = ((level * (spec_h - 4) as f32).round() as u32).max(1);
            let bx = spec_x + 2 + (i as u32) * bar_step;
            let by = y + spec_h - 2 - h;
            let t = i as f32 / 31.0;
            let col = [
                (64.0 + 190.0 * t) as u8,
                (220.0 - 95.0 * t) as u8,
                (255.0 - 40.0 * (1.0 - t)) as u8,
                255,
            ];
            self.fill_rect(bx, by, bar_w, h, col);
        }
        y += spec_h + 10;

        self.fill_rect(12, y, HUD_WIDTH - 24, 1, divider);
        y += 8;

        self.draw_text(
            14,
            y,
            "HOLD OK: Cycle Help/Diag/Hide   MENU/YEL: Help   BACK: Hide",
            1,
            cyan,
        );
    }

    fn draw_meter(&mut self, x: u32, y: u32, label: &str, value: f32, col: [u8; 4]) {
        self.draw_text(x, y + 1, label, 2, [148, 168, 198, 255]);
        let bx = x + 56;
        let bw = 144;
        let bh = 12;
        self.fill_rect(bx, y + 2, bw, bh, [22, 30, 46, 230]);
        let fill_w = (value.clamp(0.0, 1.0) * (bw as f32)).round() as u32;
        if fill_w > 0 {
            self.fill_rect(bx, y + 2, fill_w, bh, col);
        }
        self.draw_text(
            bx + bw + 8,
            y + 1,
            &format!("{:4.2}", value.clamp(0.0, 9.99)),
            2,
            [220, 232, 248, 255],
        );
    }

    fn fill_rect(&mut self, x: u32, y: u32, w: u32, h: u32, rgba: [u8; 4]) {
        let x_end = (x + w).min(HUD_WIDTH);
        let y_end = (y + h).min(HUD_HEIGHT);
        for py in y..y_end {
            let row = (py * HUD_WIDTH) as usize;
            for px in x..x_end {
                let idx = (row + px as usize) * 4;
                self.pixels[idx..idx + 4].copy_from_slice(&rgba);
            }
        }
    }

    fn draw_text(&mut self, x: u32, y: u32, text: &str, scale: u32, rgba: [u8; 4]) {
        let mut cursor_x = x;
        let advance = 6 * scale;
        for ch in text.chars() {
            let glyph = glyph_5x7(ch);
            for (row_idx, &bits) in glyph.iter().enumerate() {
                for col_idx in 0..5u32 {
                    if (bits & (1 << (4 - col_idx))) != 0 {
                        self.fill_rect(
                            cursor_x + col_idx * scale,
                            y + (row_idx as u32) * scale,
                            scale,
                            scale,
                            rgba,
                        );
                    }
                }
            }
            cursor_x = cursor_x.saturating_add(advance);
            if cursor_x + advance > HUD_WIDTH - 4 {
                break;
            }
        }
    }
}

fn truncate(s: &str, max_chars: usize) -> String {
    let mut out: String = s.chars().take(max_chars).collect();
    if s.chars().count() > max_chars && max_chars > 2 {
        out.truncate(
            out.char_indices()
                .nth(max_chars - 1)
                .map(|(i, _)| i)
                .unwrap_or(out.len()),
        );
        out.push('.');
    }
    out
}

/// Crisp 5x7 pixel font for printable ASCII.
/// Each byte encodes a 5-pixel row in bits 4..=0 (bit 4 = leftmost pixel).
fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch {
        ' ' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
        '!' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x00, 0x04],
        '"' => [0x0A, 0x0A, 0x00, 0x00, 0x00, 0x00, 0x00],
        '#' => [0x0A, 0x1F, 0x0A, 0x0A, 0x1F, 0x0A, 0x00],
        '$' => [0x04, 0x0F, 0x14, 0x0E, 0x05, 0x1E, 0x04],
        '%' => [0x19, 0x19, 0x02, 0x04, 0x08, 0x13, 0x13],
        '&' => [0x0C, 0x12, 0x14, 0x08, 0x15, 0x12, 0x0D],
        '\'' => [0x04, 0x04, 0x00, 0x00, 0x00, 0x00, 0x00],
        '(' => [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02],
        ')' => [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08],
        '*' => [0x00, 0x0A, 0x04, 0x1F, 0x04, 0x0A, 0x00],
        '+' => [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00],
        ',' => [0x00, 0x00, 0x00, 0x00, 0x04, 0x04, 0x08],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x0C],
        '/' => [0x01, 0x02, 0x02, 0x04, 0x08, 0x08, 0x10],
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F],
        '3' => [0x1F, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        ':' => [0x00, 0x0C, 0x0C, 0x00, 0x0C, 0x0C, 0x00],
        ';' => [0x00, 0x04, 0x04, 0x00, 0x04, 0x04, 0x08],
        '<' => [0x02, 0x04, 0x08, 0x10, 0x08, 0x04, 0x02],
        '=' => [0x00, 0x00, 0x1F, 0x00, 0x1F, 0x00, 0x00],
        '>' => [0x08, 0x04, 0x02, 0x01, 0x02, 0x04, 0x08],
        '?' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x00, 0x04],
        '@' => [0x0E, 0x11, 0x17, 0x15, 0x17, 0x10, 0x0E],
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x12, 0x12, 0x0C],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        '[' => [0x0E, 0x08, 0x08, 0x08, 0x08, 0x08, 0x0E],
        '\\' => [0x10, 0x08, 0x08, 0x04, 0x02, 0x02, 0x01],
        ']' => [0x0E, 0x02, 0x02, 0x02, 0x02, 0x02, 0x0E],
        '^' => [0x04, 0x0A, 0x11, 0x00, 0x00, 0x00, 0x00],
        '_' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1F],
        '`' => [0x08, 0x04, 0x00, 0x00, 0x00, 0x00, 0x00],
        'a' => [0x00, 0x00, 0x0E, 0x01, 0x0F, 0x11, 0x0F],
        'b' => [0x10, 0x10, 0x1E, 0x11, 0x11, 0x11, 0x1E],
        'c' => [0x00, 0x00, 0x0E, 0x10, 0x10, 0x10, 0x0E],
        'd' => [0x01, 0x01, 0x0F, 0x11, 0x11, 0x11, 0x0F],
        'e' => [0x00, 0x00, 0x0E, 0x11, 0x1F, 0x10, 0x0E],
        'f' => [0x06, 0x08, 0x1C, 0x08, 0x08, 0x08, 0x08],
        'g' => [0x00, 0x00, 0x0F, 0x11, 0x0F, 0x01, 0x0E],
        'h' => [0x10, 0x10, 0x1E, 0x11, 0x11, 0x11, 0x11],
        'i' => [0x04, 0x00, 0x0C, 0x04, 0x04, 0x04, 0x0E],
        'j' => [0x02, 0x00, 0x06, 0x02, 0x02, 0x12, 0x0C],
        'k' => [0x10, 0x10, 0x12, 0x14, 0x18, 0x14, 0x12],
        'l' => [0x0C, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'm' => [0x00, 0x00, 0x1A, 0x15, 0x15, 0x11, 0x11],
        'n' => [0x00, 0x00, 0x1E, 0x11, 0x11, 0x11, 0x11],
        'o' => [0x00, 0x00, 0x0E, 0x11, 0x11, 0x11, 0x0E],
        'p' => [0x00, 0x00, 0x1E, 0x11, 0x1E, 0x10, 0x10],
        'q' => [0x00, 0x00, 0x0F, 0x11, 0x0F, 0x01, 0x01],
        'r' => [0x00, 0x00, 0x16, 0x18, 0x10, 0x10, 0x10],
        's' => [0x00, 0x00, 0x0F, 0x10, 0x0E, 0x01, 0x1E],
        't' => [0x08, 0x08, 0x1C, 0x08, 0x08, 0x09, 0x06],
        'u' => [0x00, 0x00, 0x11, 0x11, 0x11, 0x13, 0x0D],
        'v' => [0x00, 0x00, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'w' => [0x00, 0x00, 0x11, 0x11, 0x15, 0x15, 0x0A],
        'x' => [0x00, 0x00, 0x11, 0x0A, 0x04, 0x0A, 0x11],
        'y' => [0x00, 0x00, 0x11, 0x11, 0x0F, 0x01, 0x0E],
        'z' => [0x00, 0x00, 0x1F, 0x02, 0x04, 0x08, 0x1F],
        '{' => [0x02, 0x04, 0x04, 0x08, 0x04, 0x04, 0x02],
        '|' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        '}' => [0x08, 0x04, 0x04, 0x02, 0x04, 0x04, 0x08],
        '~' => [0x00, 0x08, 0x15, 0x02, 0x00, 0x00, 0x00],
        '°' => [0x06, 0x09, 0x06, 0x00, 0x00, 0x00, 0x00],
        _ => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x00, 0x04],
    }
}
