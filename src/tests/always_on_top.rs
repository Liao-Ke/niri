use niri_config::{Action, Config};
use niri_ipc::PositionChange;
use smithay::backend::allocator::Fourcc;
use smithay::backend::input::InputTime;
use smithay::desktop::Window;
use smithay::utils::{Point, Transform};
use wayland_client::protocol::wl_surface::WlSurface;

use super::client::ClientId;
use super::Fixture;
use crate::layout::LayoutElement;
use crate::render_helpers::{render_to_vec, RenderCtx, RenderIntent, RenderTarget};

fn config(always_on_top: bool) -> Config {
    Config::parse_mem(&format!(
        r#"
        animations {{ off; }}
        hotkey-overlay {{ skip-at-startup; }}
        layout {{
            gaps 0
            border {{ off; }}
            focus-ring {{ off; }}
            focused-window-above-floating
        }}
        window-rule {{
            match title="^pin$"
            open-floating true
            always-on-top {always_on_top}
        }}
        "#
    ))
    .unwrap()
}

fn add_window(
    fixture: &mut Fixture,
    client: ClientId,
    title: &str,
    color: [u32; 4],
) -> (Window, WlSurface) {
    let window = fixture.client(client).create_window();
    window.set_title(title);
    let surface = window.surface.clone();
    window.commit();
    fixture.roundtrip(client);
    let window = fixture.client(client).window(&surface);
    let buffer =
        window
            .spbm
            .create_u32_rgba_buffer(color[0], color[1], color[2], color[3], &window.qh, ());
    window.surface.attach(Some(&buffer), 0, 0);
    window.set_size(200, 200);
    window.ack_last_and_commit();
    fixture.double_roundtrip(client);
    let mapped = fixture.niri().layout.focus().unwrap();
    (mapped.window.clone(), surface)
}

fn state(fixture: &mut Fixture, window: &Window) -> (u64, bool, bool) {
    let mapped = fixture
        .niri()
        .layout
        .windows()
        .find(|(_, mapped)| &mapped.window == window)
        .unwrap()
        .1;
    (
        mapped.id().get(),
        mapped.is_always_on_top(),
        mapped.is_floating(),
    )
}

#[test]
fn always_on_top_override_survives_reload_and_resets_on_remap() {
    let mut fixture = Fixture::with_config(config(true));
    fixture.add_output(1, (800, 600));
    let client = fixture.add_client();
    let (first, surface) = add_window(&mut fixture, client, "pin", [u32::MAX; 4]);
    let first_id = state(&mut fixture, &first).0;
    assert_eq!(state(&mut fixture, &first), (first_id, true, true));

    fixture
        .niri_state()
        .do_action(Action::ToggleWindowAlwaysOnTop, false, InputTime::now());
    fixture.double_roundtrip(client);
    assert_eq!(state(&mut fixture, &first), (first_id, false, true));
    let (second, _) = add_window(&mut fixture, client, "pin", [u32::MAX; 4]);

    for rule in [false, true] {
        fixture.niri_state().reload_config(Ok(config(rule)));
        fixture.double_roundtrip(client);
        assert_eq!(state(&mut fixture, &first), (first_id, false, true));
        assert_eq!(state(&mut fixture, &second).1, rule);
    }

    fixture.niri_state().do_action(
        Action::ToggleWindowAlwaysOnTopById(first_id),
        false,
        InputTime::now(),
    );
    fixture.double_roundtrip(client);
    assert_eq!(state(&mut fixture, &first), (first_id, true, true));
    assert_eq!(fixture.niri().layout.focus().unwrap().window, second);
    fixture.niri_state().do_action(
        Action::ToggleWindowAlwaysOnTopById(u64::MAX),
        false,
        InputTime::now(),
    );
    assert_eq!(fixture.niri().layout.focus().unwrap().window, second);

    fixture.niri_state().do_action(
        Action::ToggleWindowAlwaysOnTopById(first_id),
        false,
        InputTime::now(),
    );
    let window = fixture.client(client).window(&surface);
    window.attach_null();
    window.commit();
    fixture.double_roundtrip(client);
    assert!(!fixture
        .niri()
        .layout
        .windows()
        .any(|(_, mapped)| mapped.id().get() == first_id));

    let window = fixture.client(client).window(&surface);
    // xdg-shell 在取消映射时清空标题；再次映射需像新窗口一样重新声明匹配属性。
    window.set_title("pin");
    window.commit();
    fixture.roundtrip(client);
    let window = fixture.client(client).window(&surface);
    window.attach_new_buffer();
    window.set_size(200, 200);
    window.ack_last_and_commit();
    fixture.double_roundtrip(client);
    let mapped = fixture.niri().layout.focus().unwrap();
    assert_ne!(mapped.id().get(), first_id);
    assert!(mapped.is_always_on_top());
}

fn render_target_pixel(
    fixture: &mut Fixture,
    point: Point<i32, smithay::utils::Logical>,
    target: RenderTarget,
) -> [u8; 4] {
    fixture.niri_complete_animations();
    render_current_pixel(fixture, point, target)
}

fn render_current_pixel(
    fixture: &mut Fixture,
    point: Point<i32, smithay::utils::Logical>,
    target: RenderTarget,
) -> [u8; 4] {
    let output = fixture.niri_output(1);
    let server = fixture.niri_state();
    server.niri.update_render_elements(Some(&output));
    let pixels = server
        .backend
        .with_primary_renderer(|renderer| {
            let elements = server.niri.render_to_vec(
                RenderCtx {
                    renderer,
                    target,
                    intent: RenderIntent::Normal,
                    xray: None,
                },
                &output,
                false,
            );
            render_to_vec(
                renderer,
                (400, 400).into(),
                1.0.into(),
                Transform::Normal,
                Fourcc::Abgr8888,
                elements.into_iter().rev(),
            )
            .unwrap()
        })
        .unwrap();
    let offset = (point.y as usize * 400 + point.x as usize) * 4;
    pixels[offset..offset + 4].try_into().unwrap()
}

fn render_pixel(fixture: &mut Fixture, point: Point<i32, smithay::utils::Logical>) -> [u8; 4] {
    render_target_pixel(fixture, point, RenderTarget::Output)
}

#[test]
fn always_on_top_pixels_and_hits_agree_over_fullscreen_and_minimize() {
    let mut fixture = Fixture::with_config(config(true));
    fixture.add_output(1, (400, 400));
    fixture
        .niri_state()
        .backend
        .headless()
        .add_renderer()
        .unwrap();
    let client = fixture.add_client();
    let (tiled, tiled_surface) =
        add_window(&mut fixture, client, "ordinary", [u32::MAX, 0, 0, u32::MAX]);
    let (pinned, _) = add_window(&mut fixture, client, "pin", [0, u32::MAX, 0, u32::MAX]);
    fixture.niri().layout.move_floating_window(
        Some(&pinned),
        PositionChange::SetFixed(0.),
        PositionChange::SetFixed(0.),
        false,
    );
    fixture.niri().layout.activate_window(&tiled);
    fixture.double_roundtrip(client);
    let point = Point::from((50, 50));
    assert_eq!(render_pixel(&mut fixture, point), [0, 255, 0, 255]);
    assert_eq!(
        fixture
            .niri()
            .layout
            .active_workspace()
            .unwrap()
            .window_under(point.to_f64())
            .unwrap()
            .0
            .window,
        pinned
    );
    assert_eq!(
        fixture.niri().window_under(point.to_f64()).unwrap().window,
        pinned
    );
    assert_eq!(
        fixture
            .niri()
            .contents_under(point.to_f64())
            .window
            .unwrap()
            .0,
        pinned
    );

    fixture.niri().layout.set_fullscreen(&tiled, true);
    fixture.roundtrip(client);
    let window = fixture.client(client).window(&tiled_surface);
    window.set_size(400, 400);
    window.ack_last_and_commit();
    fixture.double_roundtrip(client);
    assert!(fixture
        .niri()
        .layout
        .focus()
        .unwrap()
        .sizing_mode()
        .is_fullscreen());
    assert_eq!(render_pixel(&mut fixture, point), [0, 255, 0, 255]);
    assert_eq!(
        fixture
            .niri()
            .layout
            .active_workspace()
            .unwrap()
            .window_under(point.to_f64())
            .unwrap()
            .0
            .window,
        pinned
    );

    fixture.niri().layout.set_window_minimized(&pinned, true);
    fixture.double_roundtrip(client);
    assert_eq!(render_pixel(&mut fixture, point), [255, 0, 0, 255]);
    assert_eq!(
        fixture
            .niri()
            .layout
            .active_workspace()
            .unwrap()
            .window_under(point.to_f64())
            .unwrap()
            .0
            .window,
        tiled
    );
    fixture.niri().layout.unminimize_window(&pinned, false);
    fixture.double_roundtrip(client);
    assert_eq!(render_pixel(&mut fixture, point), [0, 255, 0, 255]);
    assert!(state(&mut fixture, &pinned).1);

    // 捕获遮挡仍经由原窗口渲染路径，置顶不得让私密内容进入截图或录屏。
    let mut private_config = config(true);
    private_config.window_rules[0].block_out_from = Some(niri_config::BlockOutFrom {
        target: niri_config::BlockOutTarget::ScreenCapture,
        kind: Default::default(),
    });
    fixture.niri_state().reload_config(Ok(private_config));
    fixture.double_roundtrip(client);
    assert_eq!(render_pixel(&mut fixture, point), [0, 255, 0, 255]);
    for target in [RenderTarget::ScreenCapture, RenderTarget::Screencast] {
        assert_eq!(
            render_target_pixel(&mut fixture, point, target),
            [0, 0, 0, 255]
        );
    }

    // 桌面覆盖层仍优先于应用窗口，点击同样不能穿透到置顶窗。
    use smithay::reexports::wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::Layer;
    use smithay::reexports::wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::Anchor;

    use super::client::LayerConfigureProps;

    let layer = fixture
        .client(client)
        .create_layer(None, Layer::Overlay, "pin-test-overlay");
    let overlay_surface = layer.surface.clone();
    layer.set_configure_props(LayerConfigureProps {
        anchor: Some(Anchor::Left | Anchor::Top),
        size: Some((100, 100)),
        exclusive_zone: Some(-1),
        ..Default::default()
    });
    layer.commit();
    fixture.roundtrip(client);
    let layer = fixture.client(client).layer(&overlay_surface);
    let buffer = layer
        .spbm
        .create_u32_rgba_buffer(0, 0, u32::MAX, u32::MAX, &layer.qh, ());
    layer.surface.attach(Some(&buffer), 0, 0);
    layer.set_size(100, 100);
    layer.ack_last_and_commit();
    fixture.double_roundtrip(client);
    assert_eq!(render_pixel(&mut fixture, point), [0, 0, 255, 255]);
    assert!(fixture.niri().window_under(point.to_f64()).is_none());
    assert!(fixture
        .niri()
        .contents_under(point.to_f64())
        .layer
        .is_some());
    let layer = fixture.client(client).layer(&overlay_surface);
    layer.attach_null();
    layer.commit();
    fixture.double_roundtrip(client);

    let pinned_id = state(&mut fixture, &pinned).0;
    fixture.niri_state().do_action(
        Action::ToggleWindowAlwaysOnTopById(pinned_id),
        false,
        InputTime::now(),
    );
    fixture.double_roundtrip(client);
    assert_eq!(render_pixel(&mut fixture, point), [255, 0, 0, 255]);
    assert_eq!(fixture.niri().layout.focus().unwrap().window, tiled);
}

#[test]
fn always_on_top_close_animation_keeps_its_group_over_fullscreen() {
    for always_on_top in [false, true] {
        let mut config = config(always_on_top);
        config.animations.off = false;
        config.debug.disable_transactions = true;
        let mut fixture = Fixture::with_config(config);
        fixture.add_output(1, (400, 400));
        fixture
            .niri_state()
            .backend
            .headless()
            .add_renderer()
            .unwrap();
        let client = fixture.add_client();
        let (tiled, tiled_surface) =
            add_window(&mut fixture, client, "ordinary", [u32::MAX, 0, 0, u32::MAX]);
        let (floating, floating_surface) =
            add_window(&mut fixture, client, "pin", [0, u32::MAX, 0, u32::MAX]);
        fixture.niri().layout.move_floating_window(
            Some(&floating),
            PositionChange::SetFixed(0.),
            PositionChange::SetFixed(0.),
            false,
        );
        fixture.niri().layout.activate_window(&tiled);
        fixture.niri().layout.set_fullscreen(&tiled, true);
        fixture.roundtrip(client);
        let window = fixture.client(client).window(&tiled_surface);
        window.set_size(400, 400);
        window.ack_last_and_commit();
        fixture.double_roundtrip(client);
        fixture.niri_complete_animations();
        fixture.niri().clock.set_rate(0.);
        let window = fixture.client(client).window(&floating_surface);
        window.attach_null();
        window.commit();
        fixture.double_roundtrip(client);
        assert_eq!(
            fixture
                .niri()
                .layout
                .active_workspace()
                .unwrap()
                .floating()
                .closing_windows()
                .count(),
            1
        );
        let point = Point::from((50, 50));
        let expected = if always_on_top {
            [0, 255, 0, 255]
        } else {
            [255, 0, 0, 255]
        };
        assert_eq!(
            render_current_pixel(&mut fixture, point, RenderTarget::Output),
            expected
        );
        assert_eq!(
            fixture.niri().window_under(point.to_f64()).unwrap().window,
            tiled
        );
    }
}

#[test]
fn floating_dialog_paints_and_receives_input_above_pinned_parent() {
    let mut fixture = Fixture::with_config(config(true));
    fixture.add_output(1, (400, 400));
    fixture
        .niri_state()
        .backend
        .headless()
        .add_renderer()
        .unwrap();
    let client = fixture.add_client();
    let (parent, parent_surface) =
        add_window(&mut fixture, client, "pin", [0, u32::MAX, 0, u32::MAX]);
    let (_, parent_is_pinned, parent_is_floating) = state(&mut fixture, &parent);
    assert!(parent_is_pinned && parent_is_floating);
    fixture.niri().layout.move_floating_window(
        Some(&parent),
        PositionChange::SetFixed(0.),
        PositionChange::SetFixed(0.),
        false,
    );
    let overlap = Point::from((100, 100));
    assert_eq!(render_pixel(&mut fixture, overlap), [0, 255, 0, 255]);

    // 子窗口通过 Wayland 声明父子关系，标题不匹配父窗口的置顶规则。
    let parent_toplevel = fixture
        .client(client)
        .window(&parent_surface)
        .xdg_toplevel
        .clone();
    let dialog = fixture.client(client).create_window();
    dialog.set_title("dialog");
    dialog.set_parent(Some(&parent_toplevel));
    let dialog_surface = dialog.surface.clone();
    dialog.commit();
    fixture.double_roundtrip(client);
    let dialog = fixture.client(client).window(&dialog_surface);
    let buffer = dialog
        .spbm
        .create_u32_rgba_buffer(0, 0, u32::MAX, u32::MAX, &dialog.qh, ());
    dialog.surface.attach(Some(&buffer), 0, 0);
    dialog.set_size(100, 100);
    dialog.ack_last_and_commit();
    fixture.double_roundtrip(client);
    let dialog = fixture.niri().layout.focus().unwrap().window.clone();
    assert_ne!(dialog, parent);
    assert!(state(&mut fixture, &dialog).2);

    // 中心点原先属于父窗，较小的对话框打开后应接管该点的绘制和输入。
    assert_eq!(render_pixel(&mut fixture, overlap), [0, 0, 255, 255]);
    assert_eq!(
        fixture
            .niri()
            .window_under(overlap.to_f64())
            .unwrap()
            .window,
        dialog
    );
    assert_eq!(
        fixture
            .niri()
            .contents_under(overlap.to_f64())
            .surface
            .unwrap()
            .0,
        *dialog.toplevel().unwrap().wl_surface()
    );
}

#[test]
fn closing_a_settled_minimized_pinned_window_does_not_flash_over_fullscreen() {
    for destroy in [false, true] {
        let mut config = config(true);
        config.animations.off = false;
        config.debug.disable_transactions = true;
        let mut fixture = Fixture::with_config(config);
        fixture.add_output(1, (400, 400));
        fixture
            .niri_state()
            .backend
            .headless()
            .add_renderer()
            .unwrap();
        let client = fixture.add_client();
        let (tiled, tiled_surface) =
            add_window(&mut fixture, client, "ordinary", [u32::MAX, 0, 0, u32::MAX]);
        let (pinned, pinned_surface) =
            add_window(&mut fixture, client, "pin", [0, u32::MAX, 0, u32::MAX]);
        fixture.niri().layout.move_floating_window(
            Some(&pinned),
            PositionChange::SetFixed(0.),
            PositionChange::SetFixed(0.),
            false,
        );
        fixture.niri().layout.activate_window(&tiled);
        fixture.niri().layout.set_fullscreen(&tiled, true);
        fixture.double_roundtrip(client);
        let window = fixture.client(client).window(&tiled_surface);
        window.set_size(400, 400);
        window.ack_last_and_commit();
        fixture.double_roundtrip(client);
        let point = Point::from((50, 50));
        assert_eq!(render_pixel(&mut fixture, point), [0, 255, 0, 255]);

        let pinned_id = state(&mut fixture, &pinned).0;
        fixture.niri_state().do_action(
            Action::MinimizeWindowById(pinned_id),
            false,
            InputTime::now(),
        );
        fixture.double_roundtrip(client);
        assert!(fixture.niri().layout.is_window_minimized(&pinned));
        assert_eq!(render_pixel(&mut fixture, point), [255, 0, 0, 255]);

        // 最小化动画结束后冻结时钟，避免关闭动画的首帧在采样前被推进。
        fixture.niri().clock.set_rate(0.);
        let window = fixture.client(client).window(&pinned_surface);
        if destroy {
            window.xdg_toplevel.destroy();
            window.xdg_surface.destroy();
            window.viewport.destroy();
            window.surface.destroy();
        } else {
            window.attach_null();
            window.commit();
        }
        fixture.double_roundtrip(client);
        assert!(!fixture.niri().layout.has_window(&pinned));
        let closing_count = fixture
            .niri()
            .layout
            .active_workspace()
            .unwrap()
            .floating()
            .closing_windows()
            .count();
        let pixel = render_current_pixel(&mut fixture, point, RenderTarget::Output);
        assert_eq!(
            (closing_count, pixel),
            (0, [255, 0, 0, 255]),
            "直接销毁：{destroy}"
        );
    }
}
