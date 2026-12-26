use insta::assert_snapshot;
use niri_config::Config;
use smithay::backend::input::{InputEvent, InputTime, KeyState};
use smithay::reexports::wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::Layer;
use smithay::reexports::wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::{
    Anchor, KeyboardInteractivity,
};

use super::*;
use crate::tests::client::{LayerConfigureProps, LayerMargin};
use crate::tests::test_input_backend::{TestInputBackend, TestKeyboardKeyEvent};

#[test]
fn output_removal_releases_registered_layers() {
    use smithay::desktop::layer_map_for_output;

    let mut fixture = Fixture::new();
    fixture.add_output(1, (128, 128));
    fixture.add_output(2, (128, 128));
    let remaining = fixture.niri_output(1);
    let removed = fixture.niri_output(2);
    let client = fixture.add_client();
    fixture.double_roundtrip(client);

    let surfaces = [
        (&remaining, "dms-niri-parallax", true),
        (&removed, "dms-niri-parallax-workspace-1", true),
        (&removed, "dms-niri-parallax-workspace-2", false),
    ]
    .map(|(output, namespace, mapped)| {
        let client_output = fixture.client(client).output(&output.name());
        let layer =
            fixture
                .client(client)
                .create_layer(Some(&client_output), Layer::Background, namespace);
        let surface = layer.surface.clone();
        layer.set_configure_props(LayerConfigureProps {
            anchor: Some(Anchor::Left | Anchor::Right | Anchor::Top | Anchor::Bottom),
            exclusive_zone: Some(-1),
            size: Some((0, 0)),
            ..Default::default()
        });
        layer.commit();
        fixture.double_roundtrip(client);
        if mapped {
            let layer = fixture.client(client).layer(&surface);
            layer.attach_new_buffer();
            layer.set_size(128, 128);
            layer.ack_last_and_commit();
            fixture.double_roundtrip(client);
        }
        surface
    });

    let remaining_layer = layer_map_for_output(&remaining)
        .layers()
        .next()
        .unwrap()
        .clone();
    let counts = |fixture: &mut Fixture| {
        let niri = fixture.niri();
        (
            niri.mapped_layer_surfaces.len(),
            niri.unmapped_layer_surfaces.len(),
        )
    };
    assert_eq!(counts(&mut fixture), (2, 1));
    fixture.niri().remove_output(&removed);
    // 先验证移除输出时已清理，再验证迟到的销毁请求不会留下登记。
    let after_removal = counts(&mut fixture);

    fixture.double_roundtrip(client);
    for surface in &surfaces[1..] {
        let layer = fixture.client(client).layer(surface);
        assert!(layer.close_requested);
        layer.layer_surface.destroy();
        layer.surface.destroy();
    }
    fixture.double_roundtrip(client);

    assert_eq!(
        (after_removal, counts(&mut fixture)),
        ((1, 0), (1, 0)),
        "输出移除及迟到的图层销毁后应只保留另一输出的登记"
    );
    assert!(fixture
        .niri()
        .mapped_layer_surfaces
        .contains_key(&remaining_layer));
    assert!(!fixture.client(client).layer(&surfaces[0]).close_requested);
}

#[test]
fn unmap_snapshot_uses_current_wallpaper_protection_for_closing_frames() {
    for protect_after_unmap in [false, true] {
        check_unmap_snapshot_capture(protect_after_unmap);
    }
}

fn check_unmap_snapshot_capture(protect_after_unmap: bool) {
    use niri_config::appearance::BackgroundEffectRule;
    use niri_config::layer_rule::Match;
    use niri_config::window_rule::WindowRule;
    use niri_config::{BlockOutFrom, BlockOutTarget, Config, LayerRule};
    use smithay::backend::allocator::Fourcc;
    use smithay::utils::Transform;

    use crate::render_helpers::{render_to_vec, RenderCtx, RenderIntent, RenderTarget};

    let mut config = Config::default();
    config.hotkey_overlay.skip_at_startup = true;
    config.debug.disable_transactions = true;
    config.layout.focus_ring.off = true;
    config.layout.border.off = true;
    config.layout.background_color = niri_config::Color::from_array_unpremul([0., 0., 0., 1.]);
    config.overview.backdrop_color = config.layout.background_color;
    config.blur.noise = 0.;
    config.window_rules.push(WindowRule {
        background_effect: BackgroundEffectRule {
            xray: Some(true),
            blur: Some(true),
            ..Default::default()
        },
        ..Default::default()
    });
    let mut fixture = Fixture::with_config(config);
    fixture.add_output(1, (128, 128));
    fixture
        .niri_state()
        .backend
        .headless()
        .add_renderer()
        .unwrap();
    let output = fixture.niri_output(1);
    let workspace = fixture.niri().layout.active_workspace().unwrap().id().get();
    let namespace = format!("dms-niri-parallax-workspace-{workspace}");
    let client = fixture.add_client();

    let wallpaper = fixture
        .client(client)
        .create_layer(None, Layer::Background, &namespace);
    let wallpaper_surface = wallpaper.surface.clone();
    wallpaper.set_configure_props(LayerConfigureProps {
        anchor: Some(Anchor::Left | Anchor::Right | Anchor::Top | Anchor::Bottom),
        exclusive_zone: Some(-1),
        size: Some((0, 0)),
        ..Default::default()
    });
    wallpaper.commit();
    fixture.roundtrip(client);
    let wallpaper = fixture.client(client).layer(&wallpaper_surface);
    let buffer = wallpaper
        .spbm
        .create_u32_rgba_buffer(u32::MAX, 0, 0, u32::MAX, &wallpaper.qh, ());
    wallpaper.surface.attach(Some(&buffer), 0, 0);
    wallpaper.set_size(128, 128);
    wallpaper.ack_last_and_commit();

    let map_window = |fixture: &mut Fixture| {
        let window = fixture.client(client).create_window();
        let surface = window.surface.clone();
        window.commit();
        fixture.roundtrip(client);
        let window = fixture.client(client).window(&surface);
        let half = u32::MAX / 2;
        let buffer = window
            .spbm
            .create_u32_rgba_buffer(0, half, 0, half, &window.qh, ());
        window.surface.attach(Some(&buffer), 0, 0);
        window.set_size(96, 96);
        window.ack_last_and_commit();
        fixture.double_roundtrip(client);
        fixture.niri_complete_animations();
        surface
    };
    let window_surface = map_window(&mut fixture);
    fixture.niri().clock.set_rate(0.);

    let pixel = |fixture: &mut Fixture, target| {
        let state = fixture.niri_state();
        state.niri.update_render_elements(Some(&output));
        state
            .backend
            .with_primary_renderer(|renderer| {
                let elements = state.niri.render_to_vec(
                    RenderCtx {
                        renderer,
                        target,
                        intent: RenderIntent::Normal,
                        xray: None,
                    },
                    &output,
                    false,
                );
                let pixels = render_to_vec(
                    renderer,
                    (128, 128).into(),
                    1.0.into(),
                    Transform::Normal,
                    Fourcc::Abgr8888,
                    elements.into_iter().rev(),
                )
                .unwrap();
                let offset = (64 * 128 + 64) * 4;
                <[u8; 4]>::try_from(&pixels[offset..offset + 4]).unwrap()
            })
            .unwrap()
    };
    let unprotected = [127, 128, 0, 255];
    let without_window = [0, 0, 0, 255];
    assert_eq!(pixel(&mut fixture, RenderTarget::Output), unprotected);
    assert_eq!(pixel(&mut fixture, RenderTarget::Screencast), unprotected);

    let window = fixture.niri().layout.focus().unwrap().window.clone();
    fixture
        .niri_state()
        .store_unmap_snapshot(&window, Some(&output));
    let protect_wallpaper = |fixture: &mut Fixture| {
        fixture
            .niri()
            .config
            .borrow_mut()
            .layer_rules
            .push(LayerRule {
                matches: vec![Match {
                    layer: Some(niri_ipc::Layer::Background),
                    ..Default::default()
                }],
                block_out_from: Some(BlockOutFrom {
                    target: BlockOutTarget::ScreenCapture,
                    kind: Default::default(),
                }),
                ..Default::default()
            });
        fixture.niri().recompute_layer_rules();
    };
    if !protect_after_unmap {
        protect_wallpaper(&mut fixture);
        assert_eq!(
            pixel(&mut fixture, RenderTarget::ScreenCapture),
            [0, 128, 0, 255]
        );
    }

    let unmap_window = |fixture: &mut Fixture, surface| {
        let window = fixture.client(client).window(surface);
        window.attach_null();
        window.commit();
        fixture.double_roundtrip(client);
    };
    unmap_window(&mut fixture, &window_surface);
    if protect_after_unmap {
        assert_eq!(
            pixel(&mut fixture, RenderTarget::ScreenCapture),
            unprotected
        );
        protect_wallpaper(&mut fixture);
    }

    assert_eq!(pixel(&mut fixture, RenderTarget::Output), unprotected);
    assert_eq!(
        pixel(&mut fixture, RenderTarget::Screencast),
        without_window
    );
    assert_eq!(
        pixel(&mut fixture, RenderTarget::ScreenCapture),
        without_window
    );

    fixture.niri_complete_animations();
    let next_surface = map_window(&mut fixture);
    unmap_window(&mut fixture, &next_surface);
    assert_eq!(pixel(&mut fixture, RenderTarget::Output), unprotected);
    assert_eq!(
        pixel(&mut fixture, RenderTarget::Screencast),
        [0, 128, 0, 255]
    );
    assert_eq!(
        pixel(&mut fixture, RenderTarget::ScreenCapture),
        [0, 128, 0, 255]
    );

    if !protect_after_unmap {
        fixture.niri_complete_animations();
        let window_surface = map_window(&mut fixture);
        let window = fixture.niri().layout.focus().unwrap().window.clone();
        fixture
            .niri_state()
            .store_unmap_snapshot(&window, Some(&output));
        fixture.niri().config.borrow_mut().window_rules[0].block_out_from = Some(BlockOutFrom {
            target: BlockOutTarget::Screencast,
            kind: Default::default(),
        });
        fixture.niri().recompute_window_rules();
        assert_eq!(
            pixel(&mut fixture, RenderTarget::Screencast),
            without_window
        );

        unmap_window(&mut fixture, &window_surface);
        assert_eq!(pixel(&mut fixture, RenderTarget::Output), unprotected);
        assert_eq!(
            pixel(&mut fixture, RenderTarget::Screencast),
            without_window
        );
        assert_eq!(
            pixel(&mut fixture, RenderTarget::ScreenCapture),
            [0, 128, 0, 255]
        );
    }
}

#[test]
fn workspace_background_rendering_and_cache_lifecycle() {
    use std::rc::Rc;

    use niri_config::workspace::WorkspaceName;
    use niri_config::{Config, Workspace};
    use smithay::backend::allocator::Fourcc;
    use smithay::utils::{Rectangle, Transform};

    use crate::render_helpers::{render_to_vec, RenderCtx, RenderIntent, RenderTarget};

    let mut config = Config::default();
    config.hotkey_overlay.skip_at_startup = true;
    config.layout.fullscreen_backdrop_color = niri_config::Color::from_array_unpremul([0.; 4]);
    config.workspaces = ["first", "second"]
        .map(|name| Workspace {
            name: WorkspaceName(name.into()),
            open_on_output: vec![],
            layout: None,
        })
        .to_vec();
    let mut fixture = Fixture::with_config(config);
    fixture.add_output(1, (128, 128));
    fixture
        .niri_state()
        .backend
        .headless()
        .add_renderer()
        .unwrap();
    let output = fixture.niri_output(1);
    let workspaces: Vec<_> = fixture
        .niri()
        .layout
        .workspaces()
        .map(|(_, _, workspace)| workspace.id().get())
        .collect();
    let client = fixture.add_client();
    let namespaces = [
        format!("dms-niri-parallax-workspace-{}", workspaces[0]),
        format!("dms-niri-parallax-workspace-{}", workspaces[1]),
        "dms-niri-parallax-workspace-invalid".into(),
        "shared-wallpaper".into(),
    ];
    let mut surfaces = Vec::new();
    for (namespace, color) in namespaces.iter().zip([
        [u32::MAX, 0, 0, u32::MAX],
        [0, u32::MAX, 0, u32::MAX],
        [u32::MAX, u32::MAX, u32::MAX, u32::MAX],
        [0, 0, u32::MAX, u32::MAX],
    ]) {
        let layer = fixture
            .client(client)
            .create_layer(None, Layer::Background, namespace);
        let surface = layer.surface.clone();
        layer.set_configure_props(LayerConfigureProps {
            anchor: Some(Anchor::Left | Anchor::Right | Anchor::Top | Anchor::Bottom),
            exclusive_zone: Some(-1),
            size: Some((0, 0)),
            ..Default::default()
        });
        layer.commit();
        fixture.roundtrip(client);
        let layer = fixture.client(client).layer(&surface);
        let buffer = layer.spbm.create_u32_rgba_buffer(
            color[0],
            color[1],
            color[2],
            color[3],
            &layer.qh,
            (),
        );
        layer.surface.attach(Some(&buffer), 0, 0);
        layer.set_size(128, 128);
        layer.ack_last_and_commit();
        fixture.double_roundtrip(client);
        surfaces.push(surface);
    }

    let render = |fixture: &mut Fixture| {
        fixture.niri_complete_animations();
        let state = fixture.niri_state();
        state.niri.update_render_elements(Some(&output));
        state
            .backend
            .with_primary_renderer(|renderer| {
                let elements = state.niri.render_to_vec(
                    RenderCtx {
                        renderer,
                        target: RenderTarget::Output,
                        intent: RenderIntent::Normal,
                        xray: None,
                    },
                    &output,
                    false,
                );
                render_to_vec(
                    renderer,
                    (128, 128).into(),
                    1.0.into(),
                    Transform::Normal,
                    Fourcc::Abgr8888,
                    elements.into_iter().rev(),
                )
                .unwrap()
            })
            .unwrap()
    };
    let pixel = |pixels: &[u8], column: usize, row: usize| {
        let offset = (row * 128 + column) * 4;
        <[u8; 4]>::try_from(&pixels[offset..offset + 4]).unwrap()
    };
    assert_eq!(pixel(&render(&mut fixture), 64, 64), [255, 0, 0, 255]);
    assert_eq!(
        fixture.niri().output_state[&output]
            .xray
            .workspace_backgrounds
            .len(),
        1
    );

    fixture.niri().layout.switch_workspace(1, false);
    assert_eq!(pixel(&render(&mut fixture), 64, 64), [0, 255, 0, 255]);
    assert!(!fixture.niri().output_state[&output]
        .xray
        .workspace_backgrounds
        .contains_key(&workspaces[0]));

    fixture.niri().layout.toggle_overview();
    let pixels = render(&mut fixture);
    let monitor = fixture.niri().layout.monitor_for_output(&output).unwrap();
    for (workspace, geometry) in monitor.workspaces_with_render_geo() {
        let crop = geometry
            .intersection(Rectangle::from_size((128., 128.).into()))
            .unwrap();
        let column = (crop.loc.x + crop.size.w / 2.) as usize;
        let row = (crop.loc.y + crop.size.h / 2.) as usize;
        if workspace.id().get() == workspaces[0] {
            assert_eq!(pixel(&pixels, column, row), [255, 0, 0, 255]);
        } else if workspace.id().get() == workspaces[1] {
            assert_eq!(pixel(&pixels, column, row), [0, 255, 0, 255]);
        }
    }
    fixture.niri().layout.toggle_overview();
    fixture.niri_complete_animations();

    let window = fixture.client(client).create_window();
    let window_surface = window.surface.clone();
    window.set_fullscreen(None);
    window.commit();
    fixture.roundtrip(client);
    let window = fixture.client(client).window(&window_surface);
    window.attach_new_buffer();
    window.set_size(128, 128);
    window.ack_last_and_commit();
    fixture.double_roundtrip(client);
    fixture.niri_complete_animations();
    assert!(fixture
        .niri()
        .layout
        .monitor_for_output(&output)
        .unwrap()
        .render_above_top_layer());
    assert_eq!(pixel(&render(&mut fixture), 64, 64), [0, 255, 0, 255]);

    let buffers: Vec<_> = fixture.niri().output_state[&output]
        .xray
        .workspace_backgrounds
        .values()
        .flatten()
        .map(Rc::downgrade)
        .collect();
    for surface in &surfaces[..3] {
        let layer = fixture.client(client).layer(surface);
        layer.attach_null();
        layer.commit();
    }
    fixture.double_roundtrip(client);
    assert_eq!(pixel(&render(&mut fixture), 64, 64), [0, 0, 255, 255]);
    assert!(buffers.iter().all(|buffer| buffer.upgrade().is_none()));
    assert_eq!(
        fixture.niri().output_state[&output]
            .xray
            .workspace_backgrounds
            .capacity(),
        0
    );
}

#[test]
fn simple_top_anchor() {
    let mut f = Fixture::new();
    f.add_output(1, (1920, 1080));
    let id = f.add_client();

    let layer = f.client(id).create_layer(None, Layer::Top, "");
    let surface = layer.surface.clone();
    layer.set_configure_props(LayerConfigureProps {
        anchor: Some(Anchor::Left | Anchor::Right | Anchor::Top),
        size: Some((0, 50)),
        ..Default::default()
    });
    layer.commit();
    f.roundtrip(id);

    let layer = f.client(id).layer(&surface);
    layer.attach_new_buffer();
    layer.set_size(100, 100);
    layer.ack_last_and_commit();
    f.double_roundtrip(id);

    let layer = f.client(id).layer(&surface);
    assert_snapshot!(layer.format_recent_configures(), @"size: 1920 × 50");
}

#[test]
fn margin_overflow() {
    let mut f = Fixture::new();
    f.add_output(1, (1920, 1080));
    let id = f.add_client();

    let layer = f.client(id).create_layer(None, Layer::Top, "");
    let surface = layer.surface.clone();
    layer.set_configure_props(LayerConfigureProps {
        anchor: Some(Anchor::Left | Anchor::Right | Anchor::Top | Anchor::Bottom),
        margin: Some(LayerMargin {
            top: i32::MAX,
            right: i32::MAX,
            bottom: i32::MAX,
            left: i32::MAX,
        }),
        exclusive_zone: Some(i32::MAX),
        ..Default::default()
    });
    layer.commit();
    f.roundtrip(id);

    let layer = f.client(id).layer(&surface);
    layer.attach_new_buffer();
    layer.set_size(100, 100);
    layer.ack_last_and_commit();
    f.double_roundtrip(id);

    let layer = f.client(id).layer(&surface);
    assert_snapshot!(layer.format_recent_configures(), @"size: 0 × 0");

    // Add a second one for good measure.
    let layer = f.client(id).create_layer(None, Layer::Top, "");
    let surface = layer.surface.clone();
    layer.set_configure_props(LayerConfigureProps {
        anchor: Some(Anchor::Left | Anchor::Right | Anchor::Top | Anchor::Bottom),
        margin: Some(LayerMargin {
            top: i32::MAX,
            right: i32::MAX,
            bottom: i32::MAX,
            left: i32::MAX,
        }),
        exclusive_zone: Some(i32::MAX),
        ..Default::default()
    });
    layer.commit();
    f.roundtrip(id);

    let layer = f.client(id).layer(&surface);
    layer.attach_new_buffer();
    layer.set_size(100, 100);
    layer.ack_last_and_commit();
    f.double_roundtrip(id);

    let layer = f.client(id).layer(&surface);
    assert_snapshot!(layer.format_recent_configures(), @"size: 0 × 0");
}

#[test]
fn unmap_through_null_buffer() {
    let mut f = Fixture::new();
    f.add_output(1, (1920, 1080));
    let id = f.add_client();

    let layer = f.client(id).create_layer(None, Layer::Top, "");
    let surface = layer.surface.clone();
    layer.set_configure_props(LayerConfigureProps {
        anchor: Some(Anchor::Left | Anchor::Right | Anchor::Top),
        size: Some((0, 50)),
        ..Default::default()
    });
    layer.commit();
    f.double_roundtrip(id);

    let layer = f.client(id).layer(&surface);
    assert_snapshot!(layer.format_recent_configures(), @"size: 1920 × 50");

    layer.attach_new_buffer();
    layer.set_size(100, 100);
    layer.ack_last_and_commit();
    f.double_roundtrip(id);

    let layer = f.client(id).layer(&surface);
    // No new configure since nothing changed.
    assert_snapshot!(layer.format_recent_configures(), @"");

    // Unmap by attaching a null buffer. This moves the surface back to pre-initial-commit stage.
    layer.attach_null();
    layer.commit();
    f.double_roundtrip(id);

    let layer = f.client(id).layer(&surface);
    // Configures must be empty because we haven't done an initial commit yet.
    assert_snapshot!(layer.format_recent_configures(), @"");

    // Do the initial commit again.
    layer.set_configure_props(LayerConfigureProps {
        anchor: Some(Anchor::Left | Anchor::Right | Anchor::Top),
        size: Some((0, 100)),
        ..Default::default()
    });
    layer.commit();
    f.double_roundtrip(id);

    let layer = f.client(id).layer(&surface);
    // This is the new initial configure.
    assert_snapshot!(layer.format_recent_configures(), @"size: 1920 × 100");

    layer.attach_new_buffer();
    layer.set_size(100, 100);
    layer.ack_last_and_commit();
    f.double_roundtrip(id);

    let layer = f.client(id).layer(&surface);
    assert_snapshot!(layer.format_recent_configures(), @"");
}

#[test]
fn multiple_commits_before_mapping() {
    let mut f = Fixture::new();
    f.add_output(1, (1920, 1080));
    let id = f.add_client();

    let layer = f.client(id).create_layer(None, Layer::Top, "");
    let surface = layer.surface.clone();
    layer.set_configure_props(LayerConfigureProps {
        anchor: Some(Anchor::Left | Anchor::Right | Anchor::Top),
        size: Some((0, 50)),
        ..Default::default()
    });
    layer.commit();
    f.double_roundtrip(id);

    let layer = f.client(id).layer(&surface);
    assert_snapshot!(layer.format_recent_configures(), @"size: 1920 × 50");

    // Change something that won't cause a configure.
    layer.set_configure_props(LayerConfigureProps {
        anchor: Some(Anchor::Left | Anchor::Right | Anchor::Top),
        size: Some((0, 50)),
        kb_interactivity: Some(KeyboardInteractivity::OnDemand),
        ..Default::default()
    });
    layer.ack_last_and_commit();
    f.double_roundtrip(id);

    let layer = f.client(id).layer(&surface);
    // No new configure since the size hasn't changed.
    assert_snapshot!(layer.format_recent_configures(), @"");

    // Change something that will cause a configure.
    layer.set_configure_props(LayerConfigureProps {
        anchor: Some(Anchor::Left | Anchor::Right | Anchor::Top),
        size: Some((0, 100)),
        ..Default::default()
    });
    layer.commit();
    f.double_roundtrip(id);

    let layer = f.client(id).layer(&surface);
    // Configure with new size.
    assert_snapshot!(layer.format_recent_configures(), @"size: 1920 × 100");

    // Map.
    layer.attach_new_buffer();
    layer.set_size(100, 100);
    layer.ack_last_and_commit();
    f.double_roundtrip(id);

    let layer = f.client(id).layer(&surface);
    // No new configure since nothing changed.
    assert_snapshot!(layer.format_recent_configures(), @"");

    // Unmap by attaching a null buffer. This moves the surface back to pre-initial-commit stage.
    layer.attach_null();
    layer.commit();
    f.double_roundtrip(id);

    let layer = f.client(id).layer(&surface);
    // Configures must be empty because we haven't done an initial commit yet.
    assert_snapshot!(layer.format_recent_configures(), @"");

    // Same configure props as before, but since we unmapped, we should get a new initial
    // configure (that will happen to match the previous configure we had got while mapped).
    let surface = layer.surface.clone();
    layer.set_configure_props(LayerConfigureProps {
        anchor: Some(Anchor::Left | Anchor::Right | Anchor::Top),
        size: Some((0, 100)),
        ..Default::default()
    });
    layer.commit();
    f.double_roundtrip(id);

    let layer = f.client(id).layer(&surface);
    assert_snapshot!(layer.format_recent_configures(), @"size: 1920 × 100");

    // Change something that won't cause a configure.
    layer.set_configure_props(LayerConfigureProps {
        anchor: Some(Anchor::Left | Anchor::Right | Anchor::Top),
        size: Some((0, 100)),
        kb_interactivity: Some(KeyboardInteractivity::OnDemand),
        ..Default::default()
    });
    layer.ack_last_and_commit();
    f.double_roundtrip(id);

    let layer = f.client(id).layer(&surface);
    // No new configure since the size hasn't changed.
    assert_snapshot!(layer.format_recent_configures(), @"");

    // Change something that will cause a configure.
    layer.set_configure_props(LayerConfigureProps {
        anchor: Some(Anchor::Left | Anchor::Right | Anchor::Top),
        size: Some((0, 50)),
        ..Default::default()
    });
    layer.commit();
    f.double_roundtrip(id);

    let layer = f.client(id).layer(&surface);
    // Configure with new size.
    assert_snapshot!(layer.format_recent_configures(), @"size: 1920 × 50");
}

#[test]
fn keyboard_interactivity_none_then_on_demand() {
    let mut f = Fixture::new();
    f.add_output(1, (1920, 1080));
    let id = f.add_client();

    let layer = f.client(id).create_layer(None, Layer::Overlay, "");
    let surface = layer.surface.clone();
    layer.set_configure_props(LayerConfigureProps {
        size: Some((100, 100)),
        kb_interactivity: Some(KeyboardInteractivity::None),
        ..Default::default()
    });
    layer.commit();
    f.roundtrip(id);

    // Start with None; switch to OnDemand immediately after mapping.
    let layer = f.client(id).layer(&surface);
    layer.attach_new_buffer();
    layer.set_size(100, 100);
    layer.ack_last_and_commit();

    layer.set_configure_props(LayerConfigureProps {
        kb_interactivity: Some(KeyboardInteractivity::OnDemand),
        ..Default::default()
    });
    layer.commit();

    f.double_roundtrip(id);

    assert_snapshot!(f.client(id).state.format_recent_keyboard_events(&surface), @"");
}

#[test]
fn keyboard_interactivity_on_demand_to_none_then_on_demand() {
    let mut f = Fixture::new();
    f.add_output(1, (1920, 1080));
    let id = f.add_client();

    let layer = f.client(id).create_layer(None, Layer::Overlay, "");
    let surface = layer.surface.clone();
    layer.set_configure_props(LayerConfigureProps {
        size: Some((100, 100)),
        kb_interactivity: Some(KeyboardInteractivity::OnDemand),
        ..Default::default()
    });
    layer.commit();
    f.roundtrip(id);

    let layer = f.client(id).layer(&surface);
    layer.attach_new_buffer();
    layer.set_size(100, 100);
    layer.ack_last_and_commit();
    f.double_roundtrip(id);

    assert_snapshot!(f.client(id).state.format_recent_keyboard_events(&surface), @"
    enter: []
    modifiers: depressed=0, latched=0, locked=0, group=0
    ");

    // Set to None and back to OnDemand within one compositor event loop iteration.
    let layer = f.client(id).layer(&surface);
    layer.set_configure_props(LayerConfigureProps {
        kb_interactivity: Some(KeyboardInteractivity::None),
        ..Default::default()
    });
    layer.commit();
    layer.set_configure_props(LayerConfigureProps {
        kb_interactivity: Some(KeyboardInteractivity::OnDemand),
        ..Default::default()
    });
    layer.commit();
    f.double_roundtrip(id);

    assert_snapshot!(f.client(id).state.format_recent_keyboard_events(&surface), @"leave");
}

#[test]
fn keyboard_interactivity_exclusive_to_on_demand() {
    let mut f = Fixture::new();
    f.add_output(1, (1920, 1080));
    let id = f.add_client();

    let layer = f.client(id).create_layer(None, Layer::Overlay, "");
    let surface = layer.surface.clone();
    layer.set_configure_props(LayerConfigureProps {
        size: Some((100, 100)),
        kb_interactivity: Some(KeyboardInteractivity::Exclusive),
        ..Default::default()
    });
    layer.commit();
    f.roundtrip(id);

    let layer = f.client(id).layer(&surface);
    layer.attach_new_buffer();
    layer.set_size(100, 100);
    layer.ack_last_and_commit();
    f.double_roundtrip(id);

    assert_snapshot!(f.client(id).state.format_recent_keyboard_events(&surface), @"
    enter: []
    modifiers: depressed=0, latched=0, locked=0, group=0
    ");

    let layer = f.client(id).layer(&surface);
    layer.set_configure_props(LayerConfigureProps {
        kb_interactivity: Some(KeyboardInteractivity::OnDemand),
        ..Default::default()
    });
    layer.commit();
    f.double_roundtrip(id);

    assert_snapshot!(f.client(id).state.format_recent_keyboard_events(&surface), @"leave");
}

#[test]
fn focus_on_type_in_overview() {
    let config = r#"
    input {
        keyboard {
            xkb {
                layout "us,ru"
                options "grp:lalt_toggle"
            }
        }
    }

    layer-rule {
        focus-on-type-in-overview true
    }
    "#;
    let config = Config::parse_mem(config).unwrap();
    let mut f = Fixture::with_config(config);
    f.add_output(1, (1920, 1080));
    let id = f.add_client();

    // Open the overview.
    f.niri().layout.toggle_overview();

    // Spawn a None->OnDemand layer surface (no automatic keyboard focus).
    let layer = f.client(id).create_layer(None, Layer::Overlay, "");
    let surface = layer.surface.clone();
    layer.set_configure_props(LayerConfigureProps {
        size: Some((100, 100)),
        kb_interactivity: Some(KeyboardInteractivity::None),
        ..Default::default()
    });
    layer.commit();
    f.roundtrip(id);

    let layer = f.client(id).layer(&surface);
    layer.attach_new_buffer();
    layer.set_size(100, 100);
    layer.ack_last_and_commit();

    layer.set_configure_props(LayerConfigureProps {
        kb_interactivity: Some(KeyboardInteractivity::OnDemand),
        ..Default::default()
    });
    layer.commit();

    f.double_roundtrip(id);

    assert_snapshot!(f.client(id).state.format_recent_keyboard_events(&surface), @"");

    let event = |f: &mut Fixture, key: &str, down: bool| {
        let state = f.niri_state();

        let keyboard = state.niri.seat.get_keyboard().unwrap();
        let code = keyboard.with_xkb_state(state, |xkb| {
            let xkb = xkb.xkb().lock().unwrap();
            let keymap = unsafe { xkb.keymap() };
            keymap.key_by_name(key).expect("unknown key")
        });

        let key_state = if down {
            KeyState::Pressed
        } else {
            KeyState::Released
        };

        state.process_input_event(InputEvent::<TestInputBackend>::Keyboard {
            event: TestKeyboardKeyEvent {
                time: InputTime::from_micros(0),
                code,
                state: key_state,
                count: 1, // niri doesn't use this
            },
        });
    };

    // Hardcoded overview binds don't put focus on the layer surface.
    event(&mut f, "LEFT", true);
    event(&mut f, "LEFT", false);
    f.roundtrip(id);

    assert_snapshot!(f.client(id).state.format_recent_keyboard_events(&surface), @"");

    // Other non-typing keys don't put focus on the layer surface.
    event(&mut f, "BKSP", true);
    event(&mut f, "BKSP", false);
    f.roundtrip(id);

    assert_snapshot!(f.client(id).state.format_recent_keyboard_events(&surface), @"");

    // Typing keys do.
    event(&mut f, "LatQ", true);
    event(&mut f, "LatQ", false);
    f.roundtrip(id);

    assert_snapshot!(f.client(id).state.format_recent_keyboard_events(&surface), @"
    enter: []
    modifiers: depressed=0, latched=0, locked=0, group=0
    key pressed: 16
    key released: 16
    ");

    // Drop keyboard focus.
    let layer = f.client(id).layer(&surface);
    layer.set_configure_props(LayerConfigureProps {
        kb_interactivity: Some(KeyboardInteractivity::None),
        ..Default::default()
    });
    layer.commit();
    layer.set_configure_props(LayerConfigureProps {
        kb_interactivity: Some(KeyboardInteractivity::OnDemand),
        ..Default::default()
    });
    layer.commit();
    f.double_roundtrip(id);
    assert_snapshot!(f.client(id).state.format_recent_keyboard_events(&surface), @"leave");

    // Hit Shift first. By itself, it shouldn't focus the surface, but the letter should,
    // with correct modifiers.
    event(&mut f, "LFSH", true);
    event(&mut f, "LatQ", true);
    event(&mut f, "LatQ", false);
    event(&mut f, "LFSH", false);
    f.roundtrip(id);

    assert_snapshot!(f.client(id).state.format_recent_keyboard_events(&surface), @"
    enter: [42]
    modifiers: depressed=1, latched=0, locked=0, group=0
    key pressed: 16
    key released: 16
    key released: 42
    modifiers: depressed=0, latched=0, locked=0, group=0
    ");

    // Drop keyboard focus.
    let layer = f.client(id).layer(&surface);
    layer.set_configure_props(LayerConfigureProps {
        kb_interactivity: Some(KeyboardInteractivity::None),
        ..Default::default()
    });
    layer.commit();
    layer.set_configure_props(LayerConfigureProps {
        kb_interactivity: Some(KeyboardInteractivity::OnDemand),
        ..Default::default()
    });
    layer.commit();
    f.double_roundtrip(id);
    assert_snapshot!(f.client(id).state.format_recent_keyboard_events(&surface), @"leave");

    // Switch layout and try with a non-ASCII typing character.
    event(&mut f, "LALT", true);
    event(&mut f, "LALT", false);
    event(&mut f, "LatQ", true);
    event(&mut f, "LatQ", false);
    f.roundtrip(id);

    assert_snapshot!(f.client(id).state.format_recent_keyboard_events(&surface), @"
    enter: []
    modifiers: depressed=0, latched=0, locked=0, group=1
    key pressed: 16
    key released: 16
    ");
}
