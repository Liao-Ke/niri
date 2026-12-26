use niri_config::layer_rule::{LayerRule, Match};
use niri_config::utils::MergeWith as _;
use niri_config::{BackgroundEffect, BlockOutFrom, CornerRadius, ResolvedPopupsRules, ShadowRule};
use smithay::desktop::LayerSurface;
use smithay::wayland::shell::wlr_layer::Layer;

pub mod mapped;
pub use mapped::MappedLayer;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WorkspaceBackground {
    Shared,
    Workspace(u64),
    Invalid,
}

impl WorkspaceBackground {
    pub(crate) fn from_namespace(namespace: &str) -> Self {
        let Some(suffix) = namespace.strip_prefix("dms-niri-parallax-workspace-") else {
            return Self::Shared;
        };
        if suffix.is_empty()
            || !suffix.bytes().all(|byte| byte.is_ascii_digit())
            || (suffix.len() > 1 && suffix.starts_with('0'))
        {
            return Self::Invalid;
        }
        suffix.parse().map(Self::Workspace).unwrap_or(Self::Invalid)
    }

    pub(crate) fn visible_on(self, workspace: Option<u64>, for_backdrop: bool) -> bool {
        match self {
            Self::Shared => true,
            Self::Workspace(id) => !for_backdrop && workspace == Some(id),
            Self::Invalid => false,
        }
    }
}

/// Rules fully resolved for a layer-shell surface.
#[derive(Debug, Default, PartialEq)]
pub struct ResolvedLayerRules {
    /// Extra opacity to draw this layer surface with.
    pub opacity: Option<f32>,

    /// Whether to block out this layer surface from certain render targets.
    pub block_out_from: Option<BlockOutFrom>,

    /// Shadow overrides.
    pub shadow: ShadowRule,

    /// Corner radius to assume this layer surface has.
    pub geometry_corner_radius: Option<CornerRadius>,

    /// Whether to place this layer surface within the overview backdrop.
    pub place_within_backdrop: bool,

    /// Whether to focus this layer surface when typing in the overview.
    pub focus_on_type_in_overview: bool,

    /// Whether to bob this window up and down.
    pub baba_is_float: bool,

    /// Background effect configuration.
    pub background_effect: BackgroundEffect,

    /// Rules for this layer surface's popups.
    pub popups: ResolvedPopupsRules,
}

impl ResolvedLayerRules {
    pub fn compute(rules: &[LayerRule], surface: &LayerSurface, is_at_startup: bool) -> Self {
        let _span = tracy_client::span!("ResolvedLayerRules::compute");

        let mut resolved = ResolvedLayerRules::default();

        for rule in rules {
            let matches = |m: &Match| {
                if let Some(at_startup) = m.at_startup {
                    if at_startup != is_at_startup {
                        return false;
                    }
                }

                surface_matches(surface, m)
            };

            if !(rule.matches.is_empty() || rule.matches.iter().any(matches)) {
                continue;
            }

            if rule.excludes.iter().any(matches) {
                continue;
            }

            if let Some(x) = rule.opacity {
                resolved.opacity = Some(x);
            }
            if let Some(x) = rule.block_out_from {
                resolved.block_out_from = Some(x);
            }
            if let Some(x) = rule.geometry_corner_radius {
                resolved.geometry_corner_radius = Some(x);
            }
            if let Some(x) = rule.place_within_backdrop {
                resolved.place_within_backdrop = x;
            }
            if let Some(x) = rule.focus_on_type_in_overview {
                resolved.focus_on_type_in_overview = x;
            }
            if let Some(x) = rule.baba_is_float {
                resolved.baba_is_float = x;
            }

            resolved.shadow.merge_with(&rule.shadow);

            resolved
                .background_effect
                .merge_with(&rule.background_effect);

            resolved.popups.merge_with(&rule.popups);
        }

        resolved
    }
}

fn surface_matches(surface: &LayerSurface, m: &Match) -> bool {
    if let Some(namespace_re) = &m.namespace {
        if !namespace_re.0.is_match(surface.namespace()) {
            return false;
        }
    }

    if let Some(layer) = m.layer {
        let surface_layer = match surface.layer() {
            Layer::Background => niri_ipc::Layer::Background,
            Layer::Bottom => niri_ipc::Layer::Bottom,
            Layer::Top => niri_ipc::Layer::Top,
            Layer::Overlay => niri_ipc::Layer::Overlay,
        };
        if layer != surface_layer {
            return false;
        }
    }

    true
}

#[cfg(test)]
mod workspace_background_tests {
    use super::WorkspaceBackground;

    #[test]
    fn shared_background_keeps_all_render_paths() {
        for namespace in ["", "wallpaper", "dms-niri-parallax"] {
            let scope = WorkspaceBackground::from_namespace(namespace);
            assert_eq!(scope, WorkspaceBackground::Shared);
            for workspace in [None, Some(1), Some(2)] {
                assert!(scope.visible_on(workspace, false));
                assert!(scope.visible_on(workspace, true));
            }
        }
    }

    #[test]
    fn scoped_background_requires_matching_workspace_and_excludes_backdrop() {
        let scope = WorkspaceBackground::from_namespace("dms-niri-parallax-workspace-42");
        assert_eq!(scope, WorkspaceBackground::Workspace(42));
        assert!(scope.visible_on(Some(42), false));
        assert!(!scope.visible_on(Some(43), false));
        assert!(!scope.visible_on(None, false));
        assert!(!scope.visible_on(Some(42), true));
        assert!(!scope.visible_on(None, true));
    }

    #[test]
    fn malformed_reserved_background_never_becomes_shared() {
        for suffix in [
            "",
            "-1",
            "+1",
            "01",
            "1 ",
            "1-other",
            "18446744073709551616",
        ] {
            let namespace = format!("dms-niri-parallax-workspace-{suffix}");
            let scope = WorkspaceBackground::from_namespace(&namespace);
            assert_eq!(scope, WorkspaceBackground::Invalid);
            for workspace in [None, Some(0), Some(1), Some(42)] {
                assert!(!scope.visible_on(workspace, false));
                assert!(!scope.visible_on(workspace, true));
            }
        }
    }

    #[test]
    fn workspace_ids_are_not_workspace_indices() {
        assert_eq!(
            WorkspaceBackground::from_namespace("dms-niri-parallax-workspace-0"),
            WorkspaceBackground::Workspace(0)
        );
        assert_eq!(
            WorkspaceBackground::from_namespace("dms-niri-parallax-workspace-18446744073709551615"),
            WorkspaceBackground::Workspace(u64::MAX)
        );
    }
}
