//! The click-through dictation HUD.
//!
//! It lives in its own transparent popup window so it can stay above the target
//! application without taking focus. The main window owns the state; this view
//! draws the real microphone history, the take length, and, when live preview is
//! on, the newest words that were heard.
//!
//! The meter is the same data as the window's input band, sampled coarser. It
//! rests on a row of dots when there is no sound and only rises on real input.
//! Nothing else is drawn: no title, no hint, no key cap.
//!
//! Motion: the pill is one object. It fades and rises in on show, fades and
//! sinks out on hide, morphs its width when the preview or the tone changes,
//! and fades its content in behind that morph. Exit keeps rendering the last
//! snapshot until the window hides ([`EXIT_MS`]), so the out-animation is
//! actually seen. With reduced motion every step is instant, exactly as
//! before. GPUI only asks for frames while an animation runs, so a settled
//! HUD still costs nothing.

use std::time::{Duration, Instant};

use gpui::{Animation, AnimationExt, Context, IntoElement, Render, Window, div, prelude::*, px};

use crate::theme;

/// Sixteen 3 px bars with 3 px gutters fill the meter.
const METER_BARS: usize = 16;
const BAR_WIDTH: f32 = 3.0;
const METER_WIDTH: f32 = 93.0;
const METER_HEIGHT: f32 = 24.0;
/// Newest characters of a rolling preview that fit the preview pill.
const PREVIEW_CHARS: usize = 46;

/// How long the pill takes to leave. The app hides the HUD window when this
/// elapses, so the two numbers must stay the same story.
pub const EXIT_MS: u64 = 150;
const ENTER_MS: u64 = 190;
const WIDTH_MS: u64 = 240;
const CONTENT_MS: u64 = 160;
const PREVIEW_MS: u64 = 180;

const WIDTH_LISTENING: f32 = 214.0;
const WIDTH_PREVIEW: f32 = 420.0;
const WIDTH_WORKING: f32 = 156.0;

fn ease_out_quint(progress: f32) -> f32 {
    1.0 - (1.0 - progress).powi(5)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HudTone {
    Listening,
    Working,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HudSnapshot {
    /// The label shown while the model works.
    pub title: String,
    /// The newest preview pass, when there is one. Never the final text.
    pub partial: Option<String>,
    /// Amplitude history, oldest first, 0..1. Empty when the microphone is off.
    pub bars: Vec<f32>,
    /// The length of the take in progress, when there is one.
    pub elapsed: Option<String>,
    pub tone: HudTone,
    /// Continuous 0..3 phase while the model works, so the activity dots
    /// crossfade instead of snapping one at a time.
    pub beat: f32,
    pub palette: theme::Palette,
    /// Whether the system allows animation. False makes every HUD motion
    /// instant, matching the main window's reduced-motion behaviour.
    pub animate: bool,
}

impl HudSnapshot {
    pub fn listening(
        partial: Option<String>,
        bars: Vec<f32>,
        elapsed: Option<String>,
        palette: theme::Palette,
        animate: bool,
    ) -> Self {
        Self {
            title: "Listening".to_owned(),
            partial,
            bars,
            elapsed,
            tone: HudTone::Listening,
            beat: 0.0,
            palette,
            animate,
        }
    }

    pub fn transcribing(beat: f32, palette: theme::Palette, animate: bool) -> Self {
        Self {
            title: "Transcribing".to_owned(),
            partial: None,
            bars: Vec::new(),
            elapsed: None,
            tone: HudTone::Working,
            beat,
            palette,
            animate,
        }
    }
}

fn target_width(snapshot: &HudSnapshot) -> f32 {
    let has_preview = snapshot
        .partial
        .as_deref()
        .is_some_and(|text| !text.trim().is_empty());
    match (snapshot.tone, has_preview) {
        (HudTone::Listening, true) => WIDTH_PREVIEW,
        (HudTone::Listening, false) => WIDTH_LISTENING,
        (HudTone::Working, _) => WIDTH_WORKING,
    }
}

pub struct DraftHud {
    /// The last snapshot drawn. Kept while exiting so the pill can leave
    /// with its content still on it.
    snapshot: Option<HudSnapshot>,
    /// The window is logically on screen (shown or on its way out).
    shown: bool,
    exiting: bool,
    /// Whether motion is allowed, from the most recent snapshot.
    animate: bool,
    visibility_serial: u64,
    content_serial: u64,
    preview_serial: u64,
    width_serial: u64,
    width_from: f32,
    width_to: f32,
    width_started: Instant,
    has_preview: bool,
    /// Bar heights as last drawn, eased toward the newest sample in `set`
    /// so the meter glides instead of stepping at the poll rate.
    displayed_bars: Vec<f32>,
}

impl DraftHud {
    pub fn new() -> Self {
        Self {
            snapshot: None,
            shown: false,
            exiting: false,
            animate: false,
            visibility_serial: 0,
            content_serial: 0,
            preview_serial: 0,
            width_serial: 0,
            width_from: WIDTH_LISTENING,
            width_to: WIDTH_LISTENING,
            width_started: Instant::now(),
            has_preview: false,
            displayed_bars: Vec::new(),
        }
    }

    /// The width the pill is showing right now, mid-morph included. A new
    /// morph starts from here, so reversing direction never snaps.
    fn displayed_width(&self) -> f32 {
        if !self.animate {
            return self.width_to;
        }
        let progress =
            (self.width_started.elapsed().as_secs_f32() / (WIDTH_MS as f32 / 1000.0)).min(1.0);
        self.width_from + (self.width_to - self.width_from) * ease_out_quint(progress)
    }

    pub fn set(&mut self, snapshot: Option<HudSnapshot>, cx: &mut Context<Self>) {
        match snapshot {
            Some(next) => {
                self.animate = next.animate;
                let was_shown = self.shown;
                let was_exiting = self.exiting;
                let previous_tone = self.snapshot.as_ref().map(|s| s.tone);
                let previous_preview = self.has_preview;

                let next_preview = next
                    .partial
                    .as_deref()
                    .is_some_and(|text| !text.trim().is_empty());
                if next_preview != previous_preview {
                    self.preview_serial = self.preview_serial.wrapping_add(1);
                    self.has_preview = next_preview;
                }
                if previous_tone.is_some_and(|tone| tone != next.tone) {
                    self.content_serial = self.content_serial.wrapping_add(1);
                }

                let width = target_width(&next);
                if was_shown && (width - self.width_to).abs() > f32::EPSILON {
                    self.width_from = self.displayed_width();
                    self.width_to = width;
                    self.width_started = Instant::now();
                    self.width_serial = self.width_serial.wrapping_add(1);
                } else if !was_shown {
                    // First frame: no morph, the entrance carries it.
                    self.width_from = width;
                    self.width_to = width;
                    self.width_started = Instant::now();
                }

                if next.tone == HudTone::Listening {
                    if self.displayed_bars.len() != next.bars.len() {
                        self.displayed_bars = next.bars.clone();
                    } else {
                        for (displayed, target) in self.displayed_bars.iter_mut().zip(&next.bars) {
                            *displayed += (*target - *displayed) * 0.35;
                        }
                    }
                } else {
                    self.displayed_bars.clear();
                }

                let changed = self.snapshot.as_ref() != Some(&next) || was_exiting || !was_shown;
                self.snapshot = Some(next);
                self.shown = true;
                self.exiting = false;
                if (!was_shown || was_exiting) && self.animate {
                    self.visibility_serial = self.visibility_serial.wrapping_add(1);
                }
                if changed {
                    cx.notify();
                }
            }
            None => {
                if self.exiting {
                    // The app has hidden the window; forget the snapshot.
                    self.snapshot = None;
                    self.shown = false;
                    self.exiting = false;
                    self.has_preview = false;
                    cx.notify();
                } else if self.shown && self.animate {
                    // Keep the snapshot: the pill leaves with its content.
                    self.exiting = true;
                    self.visibility_serial = self.visibility_serial.wrapping_add(1);
                    cx.notify();
                } else if self.shown {
                    self.snapshot = None;
                    self.shown = false;
                    self.has_preview = false;
                    cx.notify();
                }
            }
        }
    }
}

impl Render for DraftHud {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let Some(snapshot) = &self.snapshot else {
            return div().size_full().into_any_element();
        };

        let palette = snapshot.palette;
        let listening = snapshot.tone == HudTone::Listening;
        let animate = self.animate;

        // A quiet take shows a resting row of dots. Bars only appear when the
        // meter has something real to show, so the HUD never animates on
        // silence. Bars grow from the centre line so the meter reads as a
        // waveform rather than a bar chart. Heights are the smoothed copy,
        // so a step in the sampled envelope reads as a glide.
        let bars: &[f32] = if self.displayed_bars.len() == METER_BARS {
            &self.displayed_bars
        } else {
            &snapshot.bars
        };
        let quiet = bars.iter().all(|bar| *bar < 0.04);
        let meter = if quiet {
            div()
                .w(px(METER_WIDTH))
                .h(px(METER_HEIGHT))
                .flex()
                .items_center()
                .justify_between()
                .children((0..METER_BARS).map(|_| {
                    div()
                        .w(px(BAR_WIDTH))
                        .h(px(BAR_WIDTH))
                        .rounded_full()
                        .bg(palette.track)
                }))
                .into_any_element()
        } else {
            div()
                .w(px(METER_WIDTH))
                .h(px(METER_HEIGHT))
                .flex()
                .items_center()
                .justify_between()
                .children(bars.iter().map(|bar| {
                    let weight = bar.clamp(0.0, 1.0);
                    div()
                        .w(px(BAR_WIDTH))
                        .h(px(4.0 + weight * (METER_HEIGHT - 4.0)))
                        .rounded_full()
                        .bg(theme::mix(palette.track, palette.accent, weight.powf(0.6)))
                }))
                .into_any_element()
        };

        let preview = snapshot
            .partial
            .as_deref()
            .filter(|text| !text.trim().is_empty())
            .map(|text| clip_tail(text, PREVIEW_CHARS));

        let timer = div()
            .w(px(46.0))
            .flex()
            .justify_end()
            .font_family(theme::text_font())
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_size(px(theme::type_size::SMALL))
            .line_height(px(theme::line::SMALL))
            .text_color(palette.secondary)
            .child(
                snapshot
                    .elapsed
                    .clone()
                    .unwrap_or_else(|| "0:00.0".to_owned()),
            );

        // Listening: a status dot, the meter, the take length. The words only
        // appear, and the pill only widens, when live preview has something
        // to say. Working: three quiet dots and the one word for what is
        // happening. The width itself is animated in the pill below; this is
        // only the destination it morphs toward.
        let content = if listening {
            let mut row = div()
                .flex()
                .items_center()
                .gap(px(12.0))
                .child(
                    div()
                        .w(px(8.0))
                        .h(px(8.0))
                        .rounded_full()
                        .bg(palette.accent),
                )
                .child(meter);
            if let Some(text) = preview {
                let preview_text = div()
                    .flex_1()
                    .min_w(px(0.0))
                    .h(px(17.0))
                    .overflow_hidden()
                    .text_size(px(theme::type_size::SMALL))
                    .line_height(px(theme::line::SMALL))
                    .text_color(palette.text)
                    .child(text);
                row = row.child(if animate {
                    preview_text
                        .with_animation(
                            ("hud-preview", self.preview_serial as usize),
                            Animation::new(Duration::from_millis(PREVIEW_MS))
                                .with_easing(gpui::ease_out_quint()),
                            |element, progress| element.opacity(progress),
                        )
                        .into_any_element()
                } else {
                    preview_text.into_any_element()
                });
            }
            row.child(timer).into_any_element()
        } else {
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .children((0..3).map(|index| {
                            // Triangular glow around the continuous phase, so
                            // the lit dot hands over instead of jumping.
                            let distance = (snapshot.beat - index as f32).abs();
                            let distance = distance.min(3.0 - distance);
                            let glow = (1.0 - distance).clamp(0.0, 1.0);
                            div().w(px(6.0)).h(px(6.0)).rounded_full().bg(theme::mix(
                                palette.track,
                                palette.accent,
                                glow,
                            ))
                        })),
                )
                .child(
                    div()
                        .text_size(px(theme::type_size::SMALL))
                        .line_height(px(theme::line::SMALL))
                        .text_color(palette.secondary)
                        .child(snapshot.title.clone()),
                )
                .into_any_element()
        };

        // The content fades in behind a tone change while the pill width is
        // still travelling: one morphing object, not two animations racing.
        let content = if animate {
            div()
                .child(content)
                .with_animation(
                    ("hud-content", self.content_serial as usize),
                    Animation::new(Duration::from_millis(CONTENT_MS))
                        .with_easing(gpui::ease_out_quint()),
                    |element, progress| element.opacity(progress).mt(px((1.0 - progress) * 3.0)),
                )
                .into_any_element()
        } else {
            content
        };

        let (width_from, width_to) = (self.width_from, self.width_to);
        let pill = div()
            .flex()
            .items_center()
            .justify_center()
            .w(px(width_to))
            .h(px(44.0))
            .px(px(18.0))
            .rounded_full()
            .bg(palette.surface)
            .border_1()
            .border_color(palette.hairline_strong)
            .child(content);
        let pill = if animate {
            pill.with_animation(
                ("hud-width", self.width_serial as usize),
                Animation::new(Duration::from_millis(WIDTH_MS)).with_easing(gpui::ease_out_quint()),
                move |element, progress| {
                    element.w(px(width_from + (width_to - width_from) * progress))
                },
            )
            .into_any_element()
        } else {
            pill.into_any_element()
        };

        let shell = div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .p(px(6.0));
        if animate {
            let exiting = self.exiting;
            let duration = if exiting { EXIT_MS } else { ENTER_MS };
            let shell = shell.child(pill).with_animation(
                ("hud-visibility", self.visibility_serial as usize),
                Animation::new(Duration::from_millis(duration)).with_easing(gpui::ease_out_quint()),
                move |element, progress| {
                    let shown = if exiting { 1.0 - progress } else { progress };
                    element.opacity(shown).mt(px((1.0 - shown) * 8.0))
                },
            );
            shell.into_any_element()
        } else {
            shell.child(pill).into_any_element()
        }
    }
}

/// Keep the newest words. While someone is still talking, the end of the
/// rolling preview is what matters, not the start of the window.
fn clip_tail(text: &str, max: usize) -> String {
    let normalized = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let chars = normalized.chars().collect::<Vec<_>>();
    if chars.len() <= max {
        normalized
    } else {
        format!("…{}", chars[chars.len() - max..].iter().collect::<String>())
    }
}
