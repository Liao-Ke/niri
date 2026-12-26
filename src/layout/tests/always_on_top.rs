use crate::layout::grid_overview::GridItem;

use super::*;

fn visible_order(workspace: &Workspace<TestWindow>) -> Vec<usize> {
    workspace
        .tiles_with_render_positions()
        .filter_map(|(tile, _, visible)| visible.then_some(*tile.window().id()))
        .collect()
}

fn focused_id(layout: &Layout<TestWindow>) -> Option<usize> {
    layout.focus().map(|window| *window.id())
}

fn always_on_top(layout: &Layout<TestWindow>, id: usize) -> bool {
    layout
        .windows()
        .find(|(_, window)| window.id() == &id)
        .unwrap()
        .1
        .is_always_on_top()
}

fn ignored_grid_floating(id: usize) -> TestWindowParams {
    TestWindowParams {
        is_floating: true,
        rules: Some(ResolvedWindowRules {
            ignore_grid_overview: Some(true),
            ..Default::default()
        }),
        ..TestWindowParams::new(id)
    }
}

#[test]
fn toggling_an_unfocused_float_changes_draw_hit_and_resize_order() {
    let mut layout = focused_window_above_floating_layout(true);
    check_ops_on_layout(&mut layout, [Op::FocusTiling, Op::CompleteAnimations]);
    let pos = tiled_and_floating_overlap(&layout);
    let floating_rect = |layout: &Layout<TestWindow>| {
        layout
            .active_workspace()
            .unwrap()
            .tiles_with_render_positions()
            .find_map(|(tile, pos, _)| {
                (tile.window().id() == &2).then(|| Rectangle::new(pos, tile.tile_size()))
            })
            .unwrap()
    };
    let original_rect = floating_rect(&layout);

    // 同一点位于浮窗中央和平铺窗上边缘，缩放方向可独立证明实际命中的层级。
    for (toggle, order, edges) in [
        (false, [1, 2], ResizeEdge::TOP | ResizeEdge::LEFT),
        (true, [2, 1], ResizeEdge::empty()),
        (true, [1, 2], ResizeEdge::TOP | ResizeEdge::LEFT),
    ] {
        if toggle {
            check_ops_on_layout(&mut layout, [Op::ToggleWindowAlwaysOnTop { id: Some(2) }]);
        }
        let workspace = layout.active_workspace().unwrap();
        assert!(workspace.is_floating(&2));
        assert_eq!(focused_id(&layout), Some(1));
        assert_eq!(visible_order(workspace), order);
        assert_eq!(window_id_under(&layout, pos), Some(order[0]));
        assert_eq!(workspace.resize_edges_under(pos), Some(edges));
        assert_eq!(floating_rect(&layout), original_rect);
    }

    assert!(!always_on_top(&layout, 2));
}

#[test]
fn pinned_group_raises_within_itself_and_stays_above_ordinary_focus() {
    let mut layout = focused_window_above_floating_layout(true);
    check_ops_on_layout(&mut layout, [Op::ToggleWindowAlwaysOnTop { id: None }]);
    for (id, rule) in [(3, Some(true)), (4, None)] {
        let mut params = TestWindowParams::new(id);
        params.is_floating = true;
        params.rules = Some(ResolvedWindowRules {
            always_on_top: rule,
            ..Default::default()
        });
        check_ops_on_layout(
            &mut layout,
            [
                Op::AddWindow { params },
                Op::Communicate(id),
                Op::MoveFloatingWindow {
                    id: Some(id),
                    x: PositionChange::SetFixed(0.),
                    y: PositionChange::SetFixed(0.),
                    animate: false,
                },
            ],
        );
    }
    check_ops_on_layout(
        &mut layout,
        [
            Op::AddWindow {
                params: TestWindowParams::new(5),
            },
            Op::Communicate(5),
            Op::FocusWindow(4),
            Op::FocusWindow(1),
            Op::CompleteAnimations,
        ],
    );
    let pos = tiled_and_floating_overlap(&layout);
    assert_eq!(
        visible_order(layout.active_workspace().unwrap()),
        [3, 2, 1, 4, 5]
    );
    assert_eq!(window_id_under(&layout, pos), Some(3));

    check_ops_on_layout(&mut layout, [Op::FocusWindow(2), Op::FocusWindow(4)]);
    assert_eq!(focused_id(&layout), Some(4));
    assert_eq!(
        visible_order(layout.active_workspace().unwrap()),
        [2, 3, 4, 1, 5]
    );
    assert_eq!(window_id_under(&layout, pos), Some(2));

    check_ops_on_layout(&mut layout, [Op::ToggleWindowAlwaysOnTop { id: Some(3) }]);
    assert!(!always_on_top(&layout, 3));
    assert_eq!(focused_id(&layout), Some(4));
    assert_eq!(
        visible_order(layout.active_workspace().unwrap()),
        [2, 4, 3, 1, 5]
    );
}

#[test]
fn rule_default_is_used_until_manually_overridden() {
    for rule in [None, Some(false), Some(true)] {
        let mut params = TestWindowParams::new(1);
        params.is_floating = true;
        params.rules = Some(ResolvedWindowRules {
            always_on_top: rule,
            ..Default::default()
        });
        let mut layout = check_ops([Op::AddOutput(1), Op::AddWindow { params }]);
        assert_eq!(always_on_top(&layout, 1), rule == Some(true));

        check_ops_on_layout(&mut layout, [Op::ToggleWindowAlwaysOnTop { id: None }]);
        assert_eq!(always_on_top(&layout, 1), rule != Some(true));
        assert!(layout.active_workspace().unwrap().is_floating(&1));

        check_ops_on_layout(&mut layout, [Op::ToggleWindowAlwaysOnTop { id: None }]);
        assert_eq!(always_on_top(&layout, 1), rule == Some(true));
        assert_eq!(focused_id(&layout), Some(1));
    }
}

#[test]
fn resize_targets_follow_pin_visibility_over_fullscreen() {
    let mut layout = focused_window_above_floating_layout(true);
    let pos = tiled_and_floating_overlap(&layout);
    check_ops_on_layout(
        &mut layout,
        [
            Op::FocusTiling,
            Op::FullscreenWindow(1),
            Op::Communicate(1),
            Op::CompleteAnimations,
        ],
    );
    assert!(layout.focus().unwrap().sizing_mode().is_fullscreen());

    let assert_resize = |layout: &Layout<TestWindow>, order: &[usize], edges| {
        let workspace = layout.active_workspace().unwrap();
        assert_eq!(visible_order(workspace).as_slice(), order);
        assert_eq!(workspace.resize_edges_under(pos), Some(edges));
        assert_eq!(focused_id(layout), Some(1));
    };
    assert_resize(&layout, &[1], ResizeEdge::TOP_LEFT);

    check_ops_on_layout(&mut layout, [Op::ToggleWindowAlwaysOnTop { id: Some(2) }]);
    assert_resize(&layout, &[2, 1], ResizeEdge::empty());

    check_ops_on_layout(&mut layout, [Op::MinimizeWindow(2), Op::CompleteAnimations]);
    assert!(layout.is_window_minimized(&2));
    assert_resize(&layout, &[1], ResizeEdge::TOP_LEFT);
    assert_eq!(window_id_under(&layout, pos), Some(1));
    assert!(always_on_top(&layout, 2));

    layout.unminimize_window(&2, false);
    check_ops_on_layout(&mut layout, [Op::CompleteAnimations]);
    assert!(!layout.is_window_minimized(&2));
    assert_resize(&layout, &[2, 1], ResizeEdge::empty());
    assert!(always_on_top(&layout, 2));
}

#[test]
fn pinned_window_can_retile_and_pin_again_without_taking_focus() {
    let mut layout = focused_window_above_floating_layout(true);
    check_ops_on_layout(&mut layout, [Op::ToggleWindowAlwaysOnTop { id: Some(1) }]);
    assert!(layout.active_workspace().unwrap().is_floating(&1));
    assert!(always_on_top(&layout, 1));
    assert_eq!(focused_id(&layout), Some(2));

    check_ops_on_layout(
        &mut layout,
        [
            Op::ToggleWindowFloating { id: Some(1) },
            Op::Communicate(1),
            Op::CompleteAnimations,
        ],
    );
    let workspace = layout.active_workspace().unwrap();
    let pos = tiled_and_floating_overlap(&layout);
    assert!(!workspace.is_floating(&1));
    assert!(always_on_top(&layout, 1));
    assert_eq!(visible_order(workspace), [2, 1]);
    assert_eq!(window_id_under(&layout, pos), Some(2));

    check_ops_on_layout(&mut layout, [Op::ToggleWindowAlwaysOnTop { id: Some(1) }]);
    assert!(layout.active_workspace().unwrap().is_floating(&1));
    assert_eq!(visible_order(layout.active_workspace().unwrap()), [1, 2]);
    assert!(always_on_top(&layout, 1));
    assert_eq!(focused_id(&layout), Some(2));
}

#[test]
fn unknown_id_and_empty_layout_leave_focus_and_order_unchanged() {
    let mut layout = Layout::default();
    for with_output in [false, true] {
        if with_output {
            check_ops_on_layout(&mut layout, [Op::AddOutput(1)]);
        }
        layout.toggle_window_always_on_top(None);
        layout.toggle_window_always_on_top(Some(&1));
        layout.verify_invariants();
        assert_eq!(focused_id(&layout), None);
    }

    let mut layout = focused_window_above_floating_layout(true);
    layout.toggle_window_always_on_top(Some(&99));
    layout.verify_invariants();
    assert_eq!(focused_id(&layout), Some(2));
    assert_eq!(visible_order(layout.active_workspace().unwrap()), [2, 1]);
    assert!(!always_on_top(&layout, 1));
    assert!(!always_on_top(&layout, 2));
}

#[test]
fn moving_by_id_without_activation_keeps_pin_and_both_workspaces_focus() {
    let mut layout = focused_window_above_floating_layout(true);
    check_ops_on_layout(
        &mut layout,
        [
            Op::FocusTiling,
            Op::ToggleWindowAlwaysOnTop { id: Some(2) },
            Op::FocusWorkspace(1),
            Op::AddWindow {
                params: TestWindowParams::new(3),
            },
            Op::FocusWorkspace(0),
            Op::AddOutput(2),
            Op::FocusOutput(2),
            Op::AddWindow {
                params: TestWindowParams::new(4),
            },
            Op::FocusOutput(1),
            Op::CompleteAnimations,
        ],
    );
    let output = layout
        .outputs()
        .find(|out| out.name() == "output2")
        .unwrap()
        .clone();
    let assert_arrival = |layout: &Layout<TestWindow>, resident| {
        let (_, _, workspace) = layout
            .workspaces()
            .find(|(_, _, workspace)| workspace.has_window(&resident))
            .unwrap();
        assert_eq!(focused_id(layout), Some(1));
        assert_eq!(
            workspace.active_window().map(|window| *window.id()),
            Some(resident)
        );
        assert!(workspace.is_floating(&2));
        assert!(always_on_top(layout, 2));
        assert_eq!(visible_order(workspace), [2, resident]);
    };

    layout.move_to_workspace(Some(&2), 1, ActivateWindow::No);
    check_ops_on_layout(&mut layout, [Op::CompleteAnimations]);
    assert_arrival(&layout, 3);

    layout.move_to_output(Some(&2), &output, None, ActivateWindow::No);
    check_ops_on_layout(&mut layout, [Op::CompleteAnimations]);
    assert_arrival(&layout, 4);
}

#[test]
fn implicit_grid_toggle_pins_the_selected_tile_and_survives_grid_exit() {
    let mut layout = two_column_grid_focused_on_second();
    check_ops_on_layout(
        &mut layout,
        [
            Op::ToggleWindowAlwaysOnTop { id: None },
            Op::Communicate(2),
            Op::CompleteAnimations,
        ],
    );
    let workspace = layout.active_workspace().unwrap();
    assert!(!workspace.is_floating(&1));
    assert!(workspace.is_floating(&2));
    assert!(always_on_top(&layout, 2));
    assert!(layout.window_is_in_open_grid_overview(&2));
    assert_eq!(layout.grid_focused_window_id(), Some(2));

    check_ops_on_layout(
        &mut layout,
        [Op::ToggleGridOverview, Op::CompleteAnimations],
    );
    assert!(!layout.is_grid_overview_open());
    assert_eq!(focused_id(&layout), Some(2));
    assert!(always_on_top(&layout, 2));
    assert!(layout.active_workspace().unwrap().is_floating(&2));
}

#[test]
fn pinning_by_id_refreshes_grid_with_an_ignored_float_focused() {
    let mut layout = three_column_grid_layout(1);
    check_ops_on_layout(
        &mut layout,
        [
            Op::AddWindow {
                params: ignored_grid_floating(4),
            },
            Op::FocusWindow(4),
            Op::ToggleGridOverview,
            Op::CompleteAnimations,
        ],
    );
    assert!(layout.window_is_in_open_grid_overview(&2));
    assert_eq!(focused_id(&layout), Some(4));

    check_ops_on_layout(&mut layout, [Op::ToggleWindowAlwaysOnTop { id: Some(2) }]);

    let workspace = layout.active_workspace().unwrap();
    assert!(workspace.is_floating(&2));
    assert!(always_on_top(&layout, 2));
    assert_eq!(focused_id(&layout), Some(4));
    let (entry, _) = workspace
        .grid_overview()
        .unwrap()
        .layout
        .entries
        .iter()
        .find(|(item, _)| item.window_id() == &2)
        .unwrap();
    assert!(matches!(entry, GridItem::Floating { .. }), "{entry:?}");
}

#[test]
fn pinning_by_id_on_another_workspace_preserves_fallback_grid_focus() {
    let mut layout = three_column_grid_layout(1);
    check_ops_on_layout(
        &mut layout,
        [
            Op::FocusWorkspace(1),
            Op::AddWindow {
                params: TestWindowParams::new(4),
            },
            Op::AddWindow {
                params: ignored_grid_floating(5),
            },
            Op::FocusWindow(5),
            Op::FocusWorkspace(0),
            Op::ToggleGridOverview,
            Op::CompleteAnimations,
        ],
    );
    assert!(layout.window_is_in_open_grid_overview(&4));
    assert_eq!(focused_id(&layout), Some(1));

    check_ops_on_layout(&mut layout, [Op::ToggleWindowAlwaysOnTop { id: Some(4) }]);
    assert!(always_on_top(&layout, 4));
    assert_eq!(focused_id(&layout), Some(1));

    check_ops_on_layout(&mut layout, [Op::FocusWorkspace(1), Op::CompleteAnimations]);
    assert_eq!(layout.grid_focused_window_id(), Some(4));
    assert_eq!(focused_id(&layout), Some(5));

    check_ops_on_layout(&mut layout, [Op::ToggleGridOverview]);
    assert_eq!(focused_id(&layout), Some(5));
}

#[test]
fn grid_resize_uses_the_ignored_float_under_a_pinned_grid_window() {
    let pinned = TestWindowParams {
        is_floating: true,
        rules: Some(ResolvedWindowRules {
            always_on_top: Some(true),
            ..Default::default()
        }),
        ..TestWindowParams::new(1)
    };
    let mut layout = check_ops([
        Op::AddOutput(1),
        Op::AddWindow { params: pinned },
        Op::AddWindow {
            params: ignored_grid_floating(2),
        },
        Op::MoveFloatingWindow {
            id: Some(1),
            x: PositionChange::SetFixed(100.),
            y: PositionChange::SetFixed(100.),
            animate: false,
        },
        Op::MoveFloatingWindow {
            id: Some(2),
            x: PositionChange::SetFixed(150.),
            y: PositionChange::SetFixed(180.),
            animate: false,
        },
        Op::CompleteAnimations,
    ]);
    let output = layout.outputs().next().unwrap().clone();
    // 此点位于置顶窗的中央区域和忽略网格浮窗的左上区域。
    let pos = Point::from((160., 200.));
    let hit_window = |layout: &Layout<TestWindow>| {
        layout
            .window_under(&output, pos)
            .map(|(window, _)| *window.id())
    };
    assert_eq!(hit_window(&layout), Some(1));

    check_ops_on_layout(
        &mut layout,
        [Op::ToggleGridOverview, Op::CompleteAnimations],
    );

    assert!(layout.window_is_in_open_grid_overview(&1));
    assert_eq!(hit_window(&layout), Some(2));
    assert_eq!(
        layout.active_workspace().unwrap().resize_edges_under(pos),
        Some(ResizeEdge::TOP_LEFT)
    );
}
