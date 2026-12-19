use std::path::PathBuf;
use std::time::Duration;

use knuffel::errors::DecodeError;

use crate::utils::{Flag, FloatOrInt, MergeWith};

#[derive(Debug, Default, PartialEq)]
pub struct Debug {
    pub preview_render: Option<PreviewRender>,
    pub dbus_interfaces_in_non_session_instances: bool,
    pub wait_for_frame_completion_before_queueing: bool,
    pub enable_overlay_planes: bool,
    pub disable_cursor_plane: bool,
    pub disable_direct_scanout: bool,
    pub restrict_primary_scanout_to_matching_format: bool,
    pub force_disable_connectors_on_resume: bool,
    pub render_drm_device: Option<PathBuf>,
    pub ignored_drm_devices: Vec<PathBuf>,
    pub force_pipewire_invalid_modifier: bool,
    pub disable_pipewire_dmabuf: bool,
    pub emulate_zero_presentation_time: bool,
    pub disable_resize_throttling: bool,
    pub disable_transactions: bool,
    pub keep_laptop_panel_on_when_lid_is_closed: bool,
    pub disable_monitor_names: bool,
    pub strict_new_window_focus_policy: bool,
    pub honor_xdg_activation_with_invalid_serial: bool,
    pub deactivate_unfocused_windows: bool,
    pub skip_cursor_only_updates_during_vrr: bool,
    pub disable_10bit_output: bool,
    pub nested_show_host_cursor: bool,
    pub max_render_time: MaxRenderTime,
    pub max_render_time_headroom: MaxRenderTimeHeadroom,
    /// `None` for `MaxRenderTimeHeadroom::DEFAULT_VRR`, see `max_render_time_headroom_vrr()`.
    pub max_render_time_headroom_vrr: Option<MaxRenderTimeHeadroom>,
}

#[derive(knuffel::Decode, Debug, Default, PartialEq)]
pub struct DebugPart {
    #[knuffel(child, unwrap(argument))]
    pub preview_render: Option<PreviewRender>,
    #[knuffel(child)]
    pub dbus_interfaces_in_non_session_instances: Option<Flag>,
    #[knuffel(child)]
    pub wait_for_frame_completion_before_queueing: Option<Flag>,
    #[knuffel(child)]
    pub enable_overlay_planes: Option<Flag>,
    #[knuffel(child)]
    pub disable_cursor_plane: Option<Flag>,
    #[knuffel(child)]
    pub disable_direct_scanout: Option<Flag>,
    #[knuffel(child)]
    pub restrict_primary_scanout_to_matching_format: Option<Flag>,
    #[knuffel(child)]
    pub force_disable_connectors_on_resume: Option<Flag>,
    #[knuffel(child, unwrap(argument))]
    pub render_drm_device: Option<PathBuf>,
    #[knuffel(children(name = "ignore-drm-device"), unwrap(argument))]
    pub ignored_drm_devices: Vec<PathBuf>,
    #[knuffel(child)]
    pub force_pipewire_invalid_modifier: Option<Flag>,
    #[knuffel(child)]
    pub disable_pipewire_dmabuf: Option<Flag>,
    #[knuffel(child)]
    pub emulate_zero_presentation_time: Option<Flag>,
    #[knuffel(child)]
    pub disable_resize_throttling: Option<Flag>,
    #[knuffel(child)]
    pub disable_transactions: Option<Flag>,
    #[knuffel(child)]
    pub keep_laptop_panel_on_when_lid_is_closed: Option<Flag>,
    #[knuffel(child)]
    pub disable_monitor_names: Option<Flag>,
    #[knuffel(child)]
    pub strict_new_window_focus_policy: Option<Flag>,
    #[knuffel(child)]
    pub honor_xdg_activation_with_invalid_serial: Option<Flag>,
    #[knuffel(child)]
    pub deactivate_unfocused_windows: Option<Flag>,
    #[knuffel(child)]
    pub skip_cursor_only_updates_during_vrr: Option<Flag>,
    #[knuffel(child)]
    pub disable_10bit_output: Option<Flag>,
    #[knuffel(child)]
    pub nested_show_host_cursor: Option<Flag>,
    #[knuffel(child, unwrap(argument))]
    pub max_render_time: Option<MaxRenderTime>,
    #[knuffel(child, unwrap(argument))]
    pub max_render_time_headroom: Option<MaxRenderTimeHeadroom>,
    #[knuffel(child, unwrap(argument))]
    pub max_render_time_headroom_vrr: Option<MaxRenderTimeHeadroom>,
}

impl MergeWith<DebugPart> for Debug {
    fn merge_with(&mut self, part: &DebugPart) {
        merge!(
            (self, part),
            dbus_interfaces_in_non_session_instances,
            wait_for_frame_completion_before_queueing,
            enable_overlay_planes,
            disable_cursor_plane,
            disable_direct_scanout,
            restrict_primary_scanout_to_matching_format,
            force_disable_connectors_on_resume,
            force_pipewire_invalid_modifier,
            disable_pipewire_dmabuf,
            emulate_zero_presentation_time,
            disable_resize_throttling,
            disable_transactions,
            keep_laptop_panel_on_when_lid_is_closed,
            disable_monitor_names,
            strict_new_window_focus_policy,
            honor_xdg_activation_with_invalid_serial,
            deactivate_unfocused_windows,
            skip_cursor_only_updates_during_vrr,
            disable_10bit_output,
            nested_show_host_cursor,
        );

        merge_clone!((self, part), max_render_time, max_render_time_headroom);

        merge_clone_opt!(
            (self, part),
            preview_render,
            render_drm_device,
            max_render_time_headroom_vrr,
        );

        self.ignored_drm_devices
            .extend(part.ignored_drm_devices.iter().cloned());
    }
}

#[derive(knuffel::DecodeScalar, Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewRender {
    Screencast,
    ScreenCapture,
}

/// How long before a VBlank niri starts to composite.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MaxRenderTime {
    /// Measure the render time and learn the margin from missed VBlanks.
    Adaptive,
    /// A fixed number of milliseconds before frames are due: the start of the vertical blank
    /// without VRR, the VBlank with it. 0 turns the render delay off.
    Ms(f64),
}

impl Default for MaxRenderTime {
    fn default() -> Self {
        Self::Ms(0.)
    }
}

impl MaxRenderTime {
    pub fn is_adaptive(self) -> bool {
        self == Self::Adaptive
    }

    /// Whether niri delays the redraw, so that render times are measured against the VBlank.
    pub fn is_on(self) -> bool {
        self.is_adaptive() || self.fixed().is_some()
    }

    /// The fixed max render time, or `None` when adaptive or off.
    pub fn fixed(self) -> Option<Duration> {
        match self {
            Self::Ms(ms) if ms > 0. => Some(Duration::from_secs_f64(ms / 1000.)),
            _ => None,
        }
    }
}

impl Debug {
    /// The headroom while VRR lets the display wait for a late frame.
    pub fn max_render_time_headroom_vrr(&self) -> MaxRenderTimeHeadroom {
        self.max_render_time_headroom_vrr
            .unwrap_or(MaxRenderTimeHeadroom::DEFAULT_VRR)
    }
}

/// With `max-render-time "adaptive"`, the lowest margin kept for what niri cannot measure after
/// it queues a frame: the driver's commit and its programming of the flip.
///
/// `max-render-time-headroom-vrr` sets it for while VRR lets the display wait for a late frame,
/// with enough range below the refresh rate. A late frame then shows only as much later as it was
/// late, instead of a refresh later, so less headroom is worth it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MaxRenderTimeHeadroom {
    /// Learn it from missed VBlanks.
    Adaptive,
    /// A fixed number of milliseconds.
    Ms(f64),
}

impl Default for MaxRenderTimeHeadroom {
    /// Like Mutter's fixed margin for the KMS commit.
    fn default() -> Self {
        Self::Ms(0.8)
    }
}

impl MaxRenderTimeHeadroom {
    /// With VRR, the headroom saves at most itself on the frames that would be late, and costs
    /// itself on every frame. A little covers the noise of VBlank timestamps.
    pub const DEFAULT_VRR: Self = Self::Ms(0.2);

    /// The fixed headroom, or `None` when adaptive.
    pub fn fixed(self) -> Option<Duration> {
        match self {
            Self::Adaptive => None,
            Self::Ms(ms) => Some(Duration::from_secs_f64(ms / 1000.)),
        }
    }
}

/// Decodes `"adaptive"` as `None`, or a number of milliseconds.
fn decode_adaptive_or_ms<S: knuffel::traits::ErrorSpan>(
    val: &knuffel::span::Spanned<knuffel::ast::Literal, S>,
    ctx: &mut knuffel::decode::Context<S>,
) -> Result<Option<f64>, DecodeError<S>> {
    match &**val {
        knuffel::ast::Literal::String(ref s) if &**s == "adaptive" => Ok(None),
        knuffel::ast::Literal::String(_) => Err(DecodeError::conversion(
            val,
            "expected \"adaptive\" or a number of milliseconds",
        )),
        _ => <FloatOrInt<0, 1000> as knuffel::DecodeScalar<S>>::raw_decode(val, ctx)
            .map(|ms| Some(ms.0)),
    }
}

impl<S: knuffel::traits::ErrorSpan> knuffel::DecodeScalar<S> for MaxRenderTime {
    fn type_check(
        type_name: &Option<knuffel::span::Spanned<knuffel::ast::TypeName, S>>,
        ctx: &mut knuffel::decode::Context<S>,
    ) {
        <FloatOrInt<0, 1000> as knuffel::DecodeScalar<S>>::type_check(type_name, ctx);
    }

    fn raw_decode(
        val: &knuffel::span::Spanned<knuffel::ast::Literal, S>,
        ctx: &mut knuffel::decode::Context<S>,
    ) -> Result<Self, DecodeError<S>> {
        decode_adaptive_or_ms(val, ctx).map(|ms| ms.map_or(Self::Adaptive, Self::Ms))
    }
}

impl<S: knuffel::traits::ErrorSpan> knuffel::DecodeScalar<S> for MaxRenderTimeHeadroom {
    fn type_check(
        type_name: &Option<knuffel::span::Spanned<knuffel::ast::TypeName, S>>,
        ctx: &mut knuffel::decode::Context<S>,
    ) {
        <FloatOrInt<0, 1000> as knuffel::DecodeScalar<S>>::type_check(type_name, ctx);
    }

    fn raw_decode(
        val: &knuffel::span::Spanned<knuffel::ast::Literal, S>,
        ctx: &mut knuffel::decode::Context<S>,
    ) -> Result<Self, DecodeError<S>> {
        decode_adaptive_or_ms(val, ctx).map(|ms| ms.map_or(Self::Adaptive, Self::Ms))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Config;

    fn parse(value: &str) -> Option<MaxRenderTime> {
        let text = format!("debug {{\n    max-render-time {value}\n}}");
        Config::parse_mem(&text)
            .ok()
            .map(|c| c.debug.max_render_time)
    }

    #[test]
    fn parse_max_render_time() {
        assert_eq!(parse("\"adaptive\""), Some(MaxRenderTime::Adaptive));
        assert_eq!(parse("4.5"), Some(MaxRenderTime::Ms(4.5)));
        assert_eq!(parse("3"), Some(MaxRenderTime::Ms(3.)));
        assert_eq!(parse("0"), Some(MaxRenderTime::Ms(0.)));
        assert_eq!(parse("\"auto\""), None);
        assert_eq!(parse("2000"), None);
        assert_eq!(Config::default().debug.max_render_time, MaxRenderTime::Ms(0.));
    }

    #[test]
    fn parse_max_render_time_headroom() {
        let parse = |value: &str| {
            let text = format!("debug {{\n    max-render-time-headroom {value}\n}}");
            Config::parse_mem(&text)
                .ok()
                .map(|c| c.debug.max_render_time_headroom)
        };
        assert_eq!(parse("\"adaptive\""), Some(MaxRenderTimeHeadroom::Adaptive));
        assert_eq!(parse("0.5"), Some(MaxRenderTimeHeadroom::Ms(0.5)));
        assert_eq!(parse("1"), Some(MaxRenderTimeHeadroom::Ms(1.)));
        assert_eq!(parse("\"auto\""), None);
        assert_eq!(
            Config::default().debug.max_render_time_headroom,
            MaxRenderTimeHeadroom::Ms(0.8)
        );

        let text = "debug {\n    max-render-time-headroom-vrr 0\n}";
        let config = Config::parse_mem(text).unwrap();
        assert_eq!(
            config.debug.max_render_time_headroom_vrr(),
            MaxRenderTimeHeadroom::Ms(0.)
        );
        assert_eq!(
            Config::default().debug.max_render_time_headroom_vrr(),
            MaxRenderTimeHeadroom::Ms(0.2)
        );
    }
}
