use niri_config::PresetSize;
use niri_ipc::ScrollingView;

use super::*;

fn layout_with_columns(count: usize, width: i32, scale: f64) -> Layout<TestWindow> {
    let options = Options {
        layout: niri_config::Layout {
            gaps: 0.,
            default_column_width: Some(PresetSize::Fixed(width)),
            ..Default::default()
        },
        ..Default::default()
    };
    let mut ops = vec![Op::AddScaledOutput {
        id: 1,
        scale,
        layout_config: None,
    }];
    for id in 1..=count {
        let mut params = TestWindowParams::new(id);
        params.bbox.size.w = width;
        ops.push(Op::AddWindow { params });
        ops.push(Op::Communicate(id));
    }
    ops.extend([Op::FocusColumn(1), Op::CompleteAnimations]);
    check_ops_with_options(options, ops)
}

fn shared_scrolling_view(layout: &Layout<TestWindow>) -> Option<ScrollingView> {
    let workspace = layout.active_workspace().unwrap();
    let mut layouts = workspace.scrolling().tiles_with_ipc_layouts();
    let marker = layouts.next().unwrap().1.scrolling_view;
    assert!(layouts.all(|(_, layout)| layout.scrolling_view == marker));
    marker
}

#[test]
fn first_tiled_snapshot_reports_revision_zero_and_active_column() {
    let mut layout = layout_with_columns(2, 400, 1.);
    assert_eq!(
        shared_scrolling_view(&layout),
        Some(ScrollingView {
            revision: 0,
            target_column: 1,
        })
    );

    Op::FocusColumn(2).apply(&mut layout);
    assert_eq!(
        shared_scrolling_view(&layout),
        Some(ScrollingView {
            revision: 0,
            target_column: 2,
        })
    );
}

#[test]
fn first_scrolling_focus_changes_revision_zero_to_one() {
    let mut layout = layout_with_columns(1, 700, 1.);
    let mut params = TestWindowParams::new(2);
    params.bbox.size.w = 700;
    layout.add_window(
        TestWindow::new(params),
        AddWindowTarget::NextTo(&1),
        None,
        None,
        false,
        false,
        ActivateWindow::No,
    );
    check_ops_on_layout(&mut layout, [Op::Communicate(2), Op::CompleteAnimations]);
    assert_eq!(
        shared_scrolling_view(&layout),
        Some(ScrollingView {
            revision: 0,
            target_column: 1,
        })
    );

    Op::FocusColumn(2).apply(&mut layout);

    assert_eq!(
        shared_scrolling_view(&layout),
        Some(ScrollingView {
            revision: 1,
            target_column: 2,
        })
    );
}

#[test]
fn focus_inside_view_does_not_change_revision() {
    let mut layout = layout_with_columns(2, 400, 1.);
    let before = shared_scrolling_view(&layout);
    let view_before = layout
        .active_workspace()
        .unwrap()
        .scrolling()
        .target_view_pos();

    check_ops_on_layout(&mut layout, [Op::FocusColumnRight, Op::FocusColumnLeft]);

    assert_eq!(shared_scrolling_view(&layout), before);
    assert_eq!(
        layout
            .active_workspace()
            .unwrap()
            .scrolling()
            .target_view_pos(),
        view_before
    );
}

#[test]
fn real_scroll_changes_revision_and_target_once() {
    let mut layout = layout_with_columns(3, 700, 1.);
    let before = shared_scrolling_view(&layout).unwrap();

    Op::FocusColumn(3).apply(&mut layout);

    let after = shared_scrolling_view(&layout).unwrap();
    assert_eq!(after.revision, before.revision + 1);
    assert_eq!(after.target_column, 3);
    assert!(
        layout
            .active_workspace()
            .unwrap()
            .scrolling()
            .target_view_pos()
            >= 1.
    );

    check_ops_on_layout(
        &mut layout,
        [
            Op::AdvanceAnimations { msec_delta: 16 },
            Op::AdvanceAnimations { msec_delta: 16 },
            Op::CompleteAnimations,
            Op::FocusColumn(3),
        ],
    );
    assert_eq!(shared_scrolling_view(&layout), Some(after));
}

#[test]
fn column_origin_change_is_not_a_scroll() {
    let mut layout = layout_with_columns(2, 400, 1.);
    let scrolling = layout.active_workspace().unwrap().scrolling();
    let view_before = scrolling.target_view_pos();
    let offset_before = scrolling.view_offset().target();
    let marker_before = shared_scrolling_view(&layout);

    Op::FocusColumn(2).apply(&mut layout);

    let scrolling = layout.active_workspace().unwrap().scrolling();
    assert!((scrolling.view_offset().target() - offset_before).abs() >= 1.);
    assert_eq!(scrolling.target_view_pos(), view_before);
    assert_eq!(
        shared_scrolling_view(&layout).unwrap().revision,
        marker_before.unwrap().revision
    );
}

#[test]
fn real_scroll_in_same_column_changes_revision() {
    let mut layout = layout_with_columns(2, 400, 1.);
    let before = shared_scrolling_view(&layout);

    Op::CenterColumn.apply(&mut layout);

    let after = shared_scrolling_view(&layout).unwrap();
    assert_eq!(after.revision, before.unwrap().revision + 1);
    assert_eq!(after.target_column, 1);
    assert_eq!(
        layout
            .active_workspace()
            .unwrap()
            .scrolling()
            .active_column_idx(),
        0
    );
    Op::CenterColumn.apply(&mut layout);
    assert_eq!(shared_scrolling_view(&layout), Some(after));
}

#[test]
fn scrolling_revision_uses_physical_pixel_threshold() {
    for scale in [1., 2.] {
        let mut layout = layout_with_columns(1, 200, scale);
        check_ops_on_layout(&mut layout, [Op::CenterColumn, Op::CompleteAnimations]);
        let before = shared_scrolling_view(&layout).unwrap();
        let view_before = layout
            .active_workspace()
            .unwrap()
            .scrolling()
            .target_view_pos();

        check_ops_on_layout(
            &mut layout,
            [
                Op::SetColumnWidth(SizeChange::SetFixed(201)),
                Op::Refresh { is_active: true },
                Op::Communicate(1),
                Op::CenterColumn,
            ],
        );

        let after = shared_scrolling_view(&layout).unwrap();
        let scrolling = layout.active_workspace().unwrap().scrolling();
        assert_eq!((scrolling.target_view_pos() - view_before).abs(), 0.5);
        assert_eq!(after.target_column, 1);
        if scale == 1. {
            assert_eq!(after.revision, before.revision);
        } else {
            assert_eq!(after.revision, before.revision + 1);
        }
    }
}

#[test]
fn gesture_landing_on_snap_records_target_without_per_frame_revisions() {
    let mut layout = layout_with_columns(3, 700, 1.);
    let before = shared_scrolling_view(&layout).unwrap();
    check_ops_on_layout(
        &mut layout,
        [
            Op::ViewOffsetGestureBegin {
                output_idx: 1,
                workspace_idx: None,
                is_touchpad: false,
            },
            Op::ViewOffsetGestureUpdate {
                delta: 700.,
                timestamp: Duration::from_millis(10),
                is_touchpad: false,
            },
            Op::AdvanceAnimations { msec_delta: 1000 },
        ],
    );
    assert_eq!(shared_scrolling_view(&layout), Some(before));
    assert_eq!(
        layout.active_workspace().unwrap().scrolling().view_pos(),
        700.
    );

    Op::ViewOffsetGestureEnd {
        is_touchpad: Some(false),
    }
    .apply(&mut layout);

    let after = shared_scrolling_view(&layout).unwrap();
    assert_eq!(after.revision, before.revision + 1);
    assert_eq!(after.target_column, 2);
    let scrolling = layout.active_workspace().unwrap().scrolling();
    assert_eq!(scrolling.active_column_idx(), 1);
    assert_eq!(scrolling.target_view_pos(), 700.);
}

#[test]
fn stationary_gesture_does_not_change_revision() {
    let mut layout = layout_with_columns(3, 700, 1.);
    let before = shared_scrolling_view(&layout);
    check_ops_on_layout(
        &mut layout,
        [
            Op::ViewOffsetGestureBegin {
                output_idx: 1,
                workspace_idx: None,
                is_touchpad: false,
            },
            Op::ViewOffsetGestureEnd {
                is_touchpad: Some(false),
            },
        ],
    );
    assert_eq!(shared_scrolling_view(&layout), before);
}

#[test]
fn gesture_end_does_not_duplicate_recorded_scroll() {
    let mut layout = layout_with_columns(3, 700, 1.);
    let before = shared_scrolling_view(&layout).unwrap();
    check_ops_on_layout(
        &mut layout,
        [
            Op::ViewOffsetGestureBegin {
                output_idx: 1,
                workspace_idx: None,
                is_touchpad: false,
            },
            Op::ViewOffsetGestureUpdate {
                delta: 100.,
                timestamp: Duration::from_millis(10),
                is_touchpad: false,
            },
            Op::FocusColumn(2),
        ],
    );
    let after_focus = shared_scrolling_view(&layout).unwrap();
    assert_eq!(after_focus.revision, before.revision + 1);
    assert_eq!(after_focus.target_column, 2);

    Op::ViewOffsetGestureEnd {
        is_touchpad: Some(false),
    }
    .apply(&mut layout);

    assert_eq!(shared_scrolling_view(&layout), Some(after_focus));
}

#[test]
fn oversized_column_gesture_records_only_the_final_snap() {
    let column_width = 1700;
    for target_column in [1, 2] {
        let mut layout = layout_with_columns(2, column_width, 1.);
        let before = shared_scrolling_view(&layout).unwrap();
        let scrolling = layout.active_workspace().unwrap().scrolling();
        let start = scrolling.target_view_pos();
        let column_width = f64::from(column_width);
        let edge_snap = column_width * target_column as f64 - scrolling.view_size().w;
        assert!(edge_snap > start);

        check_ops_on_layout(
            &mut layout,
            [
                Op::ViewOffsetGestureBegin {
                    output_idx: 1,
                    workspace_idx: None,
                    is_touchpad: false,
                },
                Op::ViewOffsetGestureUpdate {
                    delta: edge_snap - start,
                    timestamp: Duration::from_millis(10),
                    is_touchpad: false,
                },
                Op::AdvanceAnimations { msec_delta: 1000 },
            ],
        );
        assert_eq!(scrolling_absolute_positions(&layout).0, edge_snap);
        assert_eq!(shared_scrolling_view(&layout), Some(before));

        check_ops_on_layout(
            &mut layout,
            [
                Op::ViewOffsetGestureEnd {
                    is_touchpad: Some(false),
                },
                Op::CompleteAnimations,
            ],
        );
        let final_position = start + column_width * (target_column - 1) as f64;
        assert_eq!(
            scrolling_absolute_positions(&layout),
            (final_position, final_position)
        );
        assert_eq!(
            layout.focus().map(|window| *window.id()),
            Some(target_column)
        );
        let expected = if target_column == 1 {
            before
        } else {
            ScrollingView {
                revision: before.revision + 1,
                target_column,
            }
        };
        assert_eq!(
            shared_scrolling_view(&layout),
            Some(expected),
            "target column {target_column}"
        );
    }
}

#[test]
fn scroll_target_uses_public_column_number_after_minimization() {
    let mut layout = layout_with_columns(3, 700, 1.);
    check_ops_on_layout(&mut layout, [Op::MinimizeWindow(1), Op::CompleteAnimations]);
    let before = shared_scrolling_view(&layout).unwrap();

    Op::FocusColumn(2).apply(&mut layout);

    let after = shared_scrolling_view(&layout).unwrap();
    assert_eq!(after.revision, before.revision + 1);
    assert_eq!(after.target_column, 2);
    let workspace = layout.active_workspace().unwrap();
    let target_layout = workspace
        .scrolling()
        .tiles_with_ipc_layouts()
        .find_map(|(tile, layout)| (tile.window().id() == &3).then_some(layout))
        .unwrap();
    assert_eq!(target_layout.pos_in_scrolling_layout, Some((2, 1)));
}

#[test]
fn floating_window_has_no_scrolling_view() {
    let mut layout = layout_with_columns(3, 700, 1.);
    assert!(shared_scrolling_view(&layout).is_some());
    let mut params = TestWindowParams::new(4);
    params.is_floating = true;
    Op::AddWindow { params }.apply(&mut layout);

    let mut floating_layout = None;
    layout.with_windows(|window, _, _, window_layout| {
        if window.id() == &4 {
            floating_layout = Some(window_layout);
        }
    });
    assert_eq!(floating_layout.unwrap().scrolling_view, None);
}

fn scrolling_absolute_positions(layout: &Layout<TestWindow>) -> (f64, f64) {
    let scrolling = layout.active_workspace().unwrap().scrolling();
    (scrolling.view_pos(), scrolling.target_view_pos())
}

#[test]
fn grid_offscreen_confirm_and_close_record_exactly_one_scroll() {
    for confirm in [true, false] {
        for (initial_column, target_column) in [(1, 3), (3, 1)] {
            let mut direct = layout_with_columns(3, 700, 1.);
            check_ops_on_layout(
                &mut direct,
                [
                    Op::FocusColumn(initial_column),
                    Op::CompleteAnimations,
                    Op::FocusColumn(target_column),
                    Op::CompleteAnimations,
                ],
            );
            let expected_positions = scrolling_absolute_positions(&direct);

            let mut layout = layout_with_columns(3, 700, 1.);
            check_ops_on_layout(
                &mut layout,
                [Op::FocusColumn(initial_column), Op::CompleteAnimations],
            );
            let before = shared_scrolling_view(&layout).unwrap();
            let positions_before = scrolling_absolute_positions(&layout);
            let displacement = expected_positions.1 - positions_before.1;
            if target_column > initial_column {
                assert!(displacement >= 1.);
            } else {
                assert!(displacement <= -1.);
            }

            assert!(layout.open_grid_overview());
            assert!(layout.focus_grid_cell_for_window(&target_column));
            layout.verify_invariants();
            assert_eq!(layout.grid_focused_window_id(), Some(target_column));
            assert_eq!(scrolling_absolute_positions(&layout), positions_before);
            assert_eq!(shared_scrolling_view(&layout), Some(before));

            if confirm {
                assert!(layout.confirm_grid_selection_for_window(&target_column));
            } else {
                assert!(layout.close_grid_overview());
            }
            layout.verify_invariants();
            assert!(!layout.is_grid_overview_open());
            assert_eq!(
                layout.focus().map(|window| *window.id()),
                Some(target_column)
            );
            assert_eq!(scrolling_absolute_positions(&layout), expected_positions);
            let after = shared_scrolling_view(&layout).unwrap();
            assert_eq!(
                after.revision,
                before.revision + 1,
                "confirm={confirm}, {initial_column}->{target_column}"
            );
            assert_eq!(after.target_column, target_column);

            check_ops_on_layout(&mut layout, [Op::CompleteAnimations]);
            assert!(!layout.close_grid_overview());
            assert_eq!(scrolling_absolute_positions(&layout), expected_positions);
            assert_eq!(shared_scrolling_view(&layout), Some(after));
        }
    }
}

#[test]
fn grid_visible_and_same_column_confirmation_do_not_record_scroll() {
    for confirm in [true, false] {
        for target_column in [1, 2] {
            let mut layout = layout_with_columns(2, 400, 1.);
            check_ops_on_layout(&mut layout, [Op::CenterColumn, Op::CompleteAnimations]);
            let positions_before = scrolling_absolute_positions(&layout);
            let before = shared_scrolling_view(&layout).unwrap();
            assert!(before.revision > 0);

            assert!(layout.open_grid_overview());
            assert!(layout.focus_grid_cell_for_window(&target_column));
            layout.verify_invariants();
            assert_eq!(shared_scrolling_view(&layout), Some(before));
            assert_eq!(scrolling_absolute_positions(&layout), positions_before);
            if confirm {
                assert!(layout.confirm_grid_selection_for_window(&target_column));
            } else {
                assert!(layout.close_grid_overview());
            }
            layout.verify_invariants();
            assert!(!layout.is_grid_overview_open());
            assert_eq!(
                layout.focus().map(|window| *window.id()),
                Some(target_column)
            );
            assert_eq!(scrolling_absolute_positions(&layout), positions_before);
            assert_eq!(shared_scrolling_view(&layout), Some(before));

            check_ops_on_layout(&mut layout, [Op::CompleteAnimations]);
            assert_eq!(scrolling_absolute_positions(&layout), positions_before);
            assert_eq!(shared_scrolling_view(&layout), Some(before));
        }
    }
}

#[test]
fn grid_confirmation_uses_physical_pixel_threshold() {
    // 两个输出的逻辑宽度不同，第二列宽度分别构造半个逻辑像素的位移。
    for (scale, second_width, revision_increment) in [(1., 540, 0), (2., 220, 1)] {
        let mut layout = layout_with_columns(2, 201, scale);
        check_ops_on_layout(
            &mut layout,
            [
                Op::FocusColumn(2),
                Op::SetColumnWidth(SizeChange::SetFixed(second_width)),
                Op::Refresh { is_active: true },
                Op::Communicate(2),
                Op::FocusColumn(1),
                Op::CenterColumn,
                Op::CompleteAnimations,
            ],
        );
        let before = shared_scrolling_view(&layout).unwrap();
        let positions_before = scrolling_absolute_positions(&layout);
        assert_eq!(positions_before.0, positions_before.1);
        let expected_position = positions_before.1 + 0.5;

        assert!(layout.open_grid_overview());
        assert!(layout.focus_grid_cell_for_window(&2));
        layout.verify_invariants();
        assert_eq!(scrolling_absolute_positions(&layout), positions_before);
        assert_eq!(shared_scrolling_view(&layout), Some(before));

        assert!(layout.confirm_grid_selection_for_window(&2));
        layout.verify_invariants();
        assert!(!layout.is_grid_overview_open());
        assert_eq!(layout.focus().map(|window| *window.id()), Some(2));
        assert_eq!(
            scrolling_absolute_positions(&layout),
            (expected_position, expected_position),
            "scale={scale}"
        );
        let after = shared_scrolling_view(&layout).unwrap();
        assert_eq!(
            after.revision,
            before.revision + revision_increment,
            "scale={scale}"
        );
        assert_eq!(
            after.target_column,
            if revision_increment == 0 {
                before.target_column
            } else {
                2
            }
        );

        check_ops_on_layout(&mut layout, [Op::CompleteAnimations]);
        assert_eq!(
            scrolling_absolute_positions(&layout),
            (expected_position, expected_position)
        );
        assert_eq!(shared_scrolling_view(&layout), Some(after));
    }
}

#[test]
fn grid_confirmation_records_one_physical_pixel_at_fractional_scale() {
    let scale = 1.25;
    let mut layout = layout_with_columns(2, 200, scale);
    // 125% 缩放时，第二列取整后的右边缘距离居中视口恰好一个物理像素。
    let second_window_width = 413;
    check_ops_on_layout(
        &mut layout,
        [
            Op::FocusColumn(2),
            Op::SetColumnWidth(SizeChange::SetFixed(second_window_width)),
            Op::Refresh { is_active: true },
            Op::Communicate(2),
            Op::FocusColumn(1),
            Op::CenterColumn,
            Op::CompleteAnimations,
        ],
    );
    let before = shared_scrolling_view(&layout).unwrap();
    let initial_pos = scrolling_absolute_positions(&layout).1;

    assert!(layout.open_grid_overview());
    assert!(layout.confirm_grid_selection_for_window(&2));

    let final_pos = scrolling_absolute_positions(&layout).1;
    assert_eq!(
        (final_pos * scale).round() - (initial_pos * scale).round(),
        1.
    );
    assert!(((final_pos - initial_pos) * scale - 1.).abs() < 1e-10);
    assert_eq!(
        shared_scrolling_view(&layout),
        Some(ScrollingView {
            revision: before.revision + 1,
            target_column: 2,
        })
    );
}

#[test]
fn grid_confirmation_compares_against_the_stationary_view_during_horizontal_swipe() {
    // 选择原列会回原位，选择已滑入视口的屏外列则会保留真实位移。
    for (delta, target_column) in [(150., 1), (900., 3)] {
        let mut layout = layout_with_columns(3, 700, 1.);
        let initial_position = scrolling_absolute_positions(&layout).1;
        let before = shared_scrolling_view(&layout).unwrap();
        check_ops_on_layout(
            &mut layout,
            [
                Op::ViewOffsetGestureBegin {
                    output_idx: 1,
                    workspace_idx: None,
                    is_touchpad: true,
                },
                Op::ViewOffsetGestureUpdate {
                    delta,
                    timestamp: Duration::from_millis(10),
                    is_touchpad: true,
                },
            ],
        );
        let dragged_position = scrolling_absolute_positions(&layout).0;
        assert!(dragged_position > initial_position);
        assert!(layout.open_grid_overview());
        assert!(layout.confirm_grid_selection_for_window(&target_column));
        check_ops_on_layout(
            &mut layout,
            [
                Op::ViewOffsetGestureEnd {
                    is_touchpad: Some(true),
                },
                Op::CompleteAnimations,
            ],
        );
        let (expected_pos, expected) = if target_column == 1 {
            (initial_position, before)
        } else {
            (
                dragged_position,
                ScrollingView {
                    revision: before.revision + 1,
                    target_column,
                },
            )
        };
        assert_eq!(
            scrolling_absolute_positions(&layout),
            (expected_pos, expected_pos)
        );
        assert_eq!(
            shared_scrolling_view(&layout),
            Some(expected),
            "target column {target_column}"
        );
    }
}

#[test]
fn grid_close_swipe_records_only_when_the_grid_stays_closed() {
    for (delta, closes, confirmed_column) in [(-30., false, 1), (-30., false, 3), (-250., true, 3)]
    {
        let mut layout = layout_with_columns(3, 700, 1.);
        let before = shared_scrolling_view(&layout).unwrap();
        let initial_position = scrolling_absolute_positions(&layout).1;
        assert!(layout.open_grid_overview());
        assert!(layout.focus_grid_cell_for_window(&3));
        check_ops_on_layout(&mut layout, [Op::CompleteAnimations]);
        check_ops_on_layout(
            &mut layout,
            [
                Op::GridGestureBegin,
                Op::GridGestureUpdate {
                    delta,
                    timestamp: Duration::from_millis(10),
                },
                Op::AdvanceAnimations { msec_delta: 1000 },
            ],
        );
        assert!(scrolling_absolute_positions(&layout).1 > initial_position);
        assert_eq!(
            shared_scrolling_view(&layout),
            Some(before),
            "delta {delta}"
        );
        check_ops_on_layout(&mut layout, [Op::GridGestureEnd, Op::CompleteAnimations]);
        assert_eq!(layout.is_grid_overview_open(), !closes);
        let expected = if closes {
            ScrollingView {
                revision: before.revision + 1,
                target_column: 3,
            }
        } else {
            before
        };
        assert_eq!(shared_scrolling_view(&layout), Some(expected));

        if !closes {
            assert!(layout.confirm_grid_selection_for_window(&confirmed_column));
            let confirmed = if confirmed_column == 1 {
                before
            } else {
                ScrollingView {
                    revision: before.revision + 1,
                    target_column: confirmed_column,
                }
            };
            assert_eq!(shared_scrolling_view(&layout), Some(confirmed));
        }
    }
}

#[test]
fn repeated_cancelled_grid_swipes_preserve_the_original_scroll_baseline() {
    let mut layout = layout_with_columns(3, 700, 1.);
    let before = shared_scrolling_view(&layout).unwrap();
    assert!(layout.open_grid_overview());
    assert!(layout.focus_grid_cell_for_window(&3));
    check_ops_on_layout(&mut layout, [Op::CompleteAnimations]);

    for _ in 0..2 {
        let timestamp = layout.clock.now_unadjusted() + Duration::from_millis(10);
        check_ops_on_layout(
            &mut layout,
            [
                Op::GridGestureBegin,
                Op::GridGestureUpdate {
                    delta: -30.,
                    timestamp,
                },
                Op::AdvanceAnimations { msec_delta: 1000 },
                Op::GridGestureEnd,
                Op::CompleteAnimations,
            ],
        );
        assert!(layout.is_grid_overview_open());
        assert_eq!(shared_scrolling_view(&layout), Some(before));
    }

    assert!(layout.close_grid_overview());
    assert_eq!(
        shared_scrolling_view(&layout),
        Some(ScrollingView {
            revision: before.revision + 1,
            target_column: 3,
        })
    );
}

#[test]
fn grid_swipe_preserves_independent_focus_scrolls() {
    for delta in [-30., -250.] {
        let mut layout = layout_with_columns(3, 700, 1.);
        let before = shared_scrolling_view(&layout).unwrap();
        assert!(layout.open_grid_overview());
        assert!(layout.focus_grid_cell_for_window(&3));
        check_ops_on_layout(&mut layout, [Op::CompleteAnimations]);
        check_ops_on_layout(
            &mut layout,
            [
                Op::GridGestureBegin,
                Op::GridGestureUpdate {
                    delta,
                    timestamp: Duration::from_millis(10),
                },
                Op::FocusColumn(1),
                Op::AdvanceAnimations { msec_delta: 1000 },
            ],
        );
        let focused = shared_scrolling_view(&layout).unwrap();
        assert_eq!(
            focused,
            ScrollingView {
                revision: before.revision + 1,
                target_column: 1,
            }
        );
        check_ops_on_layout(&mut layout, [Op::GridGestureEnd, Op::CompleteAnimations]);
        assert_eq!(shared_scrolling_view(&layout), Some(focused));
        if layout.is_grid_overview_open() {
            assert!(layout.confirm_grid_selection_for_window(&1));
            assert_eq!(shared_scrolling_view(&layout), Some(focused));
        }
    }
}

#[test]
fn grid_close_swipe_accounts_for_each_output_independently() {
    for delta in [-30., -250.] {
        let mut layout = layout_with_columns(3, 700, 1.);
        let first_before = shared_scrolling_view(&layout).unwrap();
        check_ops_on_layout(
            &mut layout,
            [
                Op::AddOutput(2),
                Op::FocusOutput(2),
                Op::SetGridAllMonitors(true),
            ],
        );
        for id in 4..=6 {
            let mut params = TestWindowParams::new(id);
            params.bbox.size.w = 700;
            check_ops_on_layout(&mut layout, [Op::AddWindow { params }, Op::Communicate(id)]);
        }
        check_ops_on_layout(&mut layout, [Op::FocusColumn(1), Op::CompleteAnimations]);
        let second_before = shared_scrolling_view(&layout).unwrap();
        assert!(layout.open_grid_overview());
        assert!(layout.focus_grid_cell_for_window(&3));
        assert!(layout.focus_grid_cell_for_window(&6));
        check_ops_on_layout(&mut layout, [Op::CompleteAnimations]);
        check_ops_on_layout(
            &mut layout,
            [
                Op::GridGestureBegin,
                Op::GridGestureUpdate {
                    delta,
                    timestamp: Duration::from_millis(10),
                },
                Op::AdvanceAnimations { msec_delta: 1000 },
            ],
        );
        assert_eq!(shared_scrolling_view(&layout), Some(second_before));
        check_ops_on_layout(&mut layout, [Op::FocusOutput(1)]);
        assert_eq!(shared_scrolling_view(&layout), Some(first_before));
        check_ops_on_layout(&mut layout, [Op::GridGestureEnd, Op::CompleteAnimations]);
        if layout.is_grid_overview_open() {
            assert_eq!(shared_scrolling_view(&layout), Some(first_before));
            assert!(layout.confirm_grid_selection_for_window(&6));
        }
        for (output, before) in [(1, first_before), (2, second_before)] {
            check_ops_on_layout(&mut layout, [Op::FocusOutput(output)]);
            assert_eq!(
                shared_scrolling_view(&layout),
                Some(ScrollingView {
                    revision: before.revision + 1,
                    target_column: 3,
                })
            );
        }
    }
}

#[test]
fn grid_confirmation_uses_public_column_numbers_with_minimized_placeholders() {
    let mut layout = layout_with_columns(4, 700, 1.);
    check_ops_on_layout(
        &mut layout,
        [
            Op::MinimizeWindow(1),
            Op::FocusColumn(1),
            Op::CompleteAnimations,
        ],
    );
    let before = shared_scrolling_view(&layout).unwrap();
    assert!(layout.open_grid_overview());
    assert!(layout.confirm_grid_selection_for_window(&4));
    assert_eq!(
        shared_scrolling_view(&layout),
        Some(ScrollingView {
            revision: before.revision + 1,
            target_column: 3,
        })
    );
}

#[test]
fn cancelled_grid_close_keeps_pending_scroll_on_the_previous_output() {
    let mut layout = layout_with_columns(3, 700, 1.);
    check_ops_on_layout(
        &mut layout,
        [
            Op::AddOutput(2),
            Op::SetGridAllMonitors(false),
            Op::FocusOutput(1),
        ],
    );
    let before = shared_scrolling_view(&layout).unwrap();
    let initial_position = scrolling_absolute_positions(&layout).1;
    assert!(layout.open_grid_overview());
    assert!(layout.focus_grid_cell_for_window(&3));
    check_ops_on_layout(
        &mut layout,
        [
            Op::CompleteAnimations,
            Op::GridGestureBegin,
            Op::GridGestureUpdate {
                delta: -30.,
                timestamp: Duration::from_millis(10),
            },
            Op::AdvanceAnimations { msec_delta: 1000 },
            Op::FocusOutput(2),
            Op::GridGestureEnd,
        ],
    );
    assert!(layout.grid_overview_open_in_scope());
    check_ops_on_layout(&mut layout, [Op::FocusOutput(1)]);
    assert!(!layout.active_workspace().unwrap().is_grid_overview_open());
    assert!(scrolling_absolute_positions(&layout).1 > initial_position);
    assert_eq!(shared_scrolling_view(&layout), Some(before));

    assert!(layout.open_grid_overview());
    assert!(layout.confirm_grid_selection_for_window(&3));
    check_ops_on_layout(&mut layout, [Op::CompleteAnimations]);
    assert_eq!(
        shared_scrolling_view(&layout),
        Some(ScrollingView {
            revision: before.revision + 1,
            target_column: 3,
        })
    );
}

#[test]
fn cancelled_grid_scroll_survives_grid_animation_cleanup() {
    for complete_animations in [false, true] {
        let mut layout = layout_with_columns(3, 700, 1.);
        check_ops_on_layout(
            &mut layout,
            [
                Op::AddOutput(2),
                Op::SetGridAllMonitors(false),
                Op::FocusOutput(1),
            ],
        );
        let before = shared_scrolling_view(&layout).unwrap();
        assert!(layout.open_grid_overview());
        assert!(layout.focus_grid_cell_for_window(&3));
        check_ops_on_layout(
            &mut layout,
            [
                Op::CompleteAnimations,
                Op::GridGestureBegin,
                Op::GridGestureUpdate {
                    delta: -30.,
                    timestamp: Duration::from_millis(10),
                },
                Op::AdvanceAnimations { msec_delta: 1000 },
                Op::GridGestureEnd,
                Op::MoveWorkspaceToOutput(2),
            ],
        );
        assert!(!layout.active_workspace().unwrap().is_grid_overview_open());
        assert_eq!(shared_scrolling_view(&layout), Some(before));
        if complete_animations {
            check_ops_on_layout(&mut layout, [Op::CompleteAnimations]);
            assert!(layout.active_workspace().unwrap().grid_overview().is_none());
        }

        assert!(layout.open_grid_overview());
        assert!(layout.confirm_grid_selection_for_window(&3));
        assert_eq!(
            shared_scrolling_view(&layout),
            Some(ScrollingView {
                revision: before.revision + 1,
                target_column: 3,
            }),
            "complete animations: {complete_animations}"
        );
    }
}

#[test]
fn cancelled_grid_scroll_keeps_its_baseline_after_removing_a_left_column() {
    let mut layout = layout_with_columns(3, 700, 1.);
    let mut options = Options::clone(&layout.options);
    options.layout.center_focused_column = niri_config::CenterFocusedColumn::Always;
    layout.update_options(options);
    check_ops_on_layout(&mut layout, [Op::FocusColumn(2), Op::CompleteAnimations]);
    let before = shared_scrolling_view(&layout).unwrap();
    assert!(layout.open_grid_overview());
    assert!(layout.focus_grid_cell_for_window(&3));
    check_ops_on_layout(
        &mut layout,
        [
            Op::CompleteAnimations,
            Op::GridGestureBegin,
            Op::GridGestureUpdate {
                delta: -30.,
                timestamp: Duration::from_millis(10),
            },
            Op::AdvanceAnimations { msec_delta: 1000 },
            Op::GridGestureEnd,
            Op::CloseWindow(1),
            Op::CompleteAnimations,
        ],
    );
    assert!(layout.is_grid_overview_open());
    assert_eq!(shared_scrolling_view(&layout), Some(before));
    assert!(layout.confirm_grid_selection_for_window(&3));
    assert_eq!(
        shared_scrolling_view(&layout),
        Some(ScrollingView {
            revision: before.revision + 1,
            target_column: 2,
        })
    );
}

#[test]
fn grid_close_swipe_keeps_pending_scroll_when_workspace_moves_to_an_open_grid() {
    let mut layout = layout_with_columns(3, 700, 1.);
    check_ops_on_layout(
        &mut layout,
        [
            Op::AddOutput(2),
            Op::SetGridAllMonitors(false),
            Op::FocusOutput(2),
            Op::OpenGridOverview,
            Op::FocusOutput(1),
        ],
    );
    let before = shared_scrolling_view(&layout).unwrap();
    assert!(layout.open_grid_overview());
    assert!(layout.focus_grid_cell_for_window(&3));
    check_ops_on_layout(
        &mut layout,
        [
            Op::CompleteAnimations,
            Op::GridGestureBegin,
            Op::GridGestureUpdate {
                delta: -250.,
                timestamp: Duration::from_millis(10),
            },
            Op::AdvanceAnimations { msec_delta: 1000 },
            Op::MoveWorkspaceToOutput(2),
        ],
    );
    assert!(layout.active_workspace().unwrap().is_grid_overview_open());
    assert_eq!(shared_scrolling_view(&layout), Some(before));
    check_ops_on_layout(
        &mut layout,
        [
            Op::FocusOutput(1),
            Op::GridGestureEnd,
            Op::FocusOutput(2),
            Op::CompleteAnimations,
        ],
    );
    assert!(layout.active_workspace().unwrap().is_grid_overview_open());
    assert_eq!(shared_scrolling_view(&layout), Some(before));
    assert!(layout.confirm_grid_selection_for_window(&3));
    assert_eq!(
        shared_scrolling_view(&layout),
        Some(ScrollingView {
            revision: before.revision + 1,
            target_column: 3,
        })
    );
}

#[test]
fn cancelled_grid_scroll_is_not_reused_after_all_columns_are_replaced() {
    let mut layout = layout_with_columns(2, 700, 1.);
    let mut options = Options::clone(&layout.options);
    options.layout.center_focused_column = niri_config::CenterFocusedColumn::Always;
    layout.update_options(options);
    check_ops_on_layout(
        &mut layout,
        [
            Op::SetWorkspaceName {
                new_ws_name: 1,
                ws_name: None,
            },
            Op::AddOutput(2),
            Op::SetGridAllMonitors(false),
            Op::FocusOutput(1),
            Op::FocusColumn(2),
            Op::CompleteAnimations,
        ],
    );
    let workspace_id = layout.active_workspace().unwrap().id();
    let before = shared_scrolling_view(&layout).unwrap();
    assert!(layout.open_grid_overview());
    assert!(layout.focus_grid_cell_for_window(&1));
    check_ops_on_layout(
        &mut layout,
        [
            Op::CompleteAnimations,
            Op::GridGestureBegin,
            Op::GridGestureUpdate {
                delta: -30.,
                timestamp: Duration::from_millis(10),
            },
            Op::AdvanceAnimations { msec_delta: 1000 },
            Op::FocusOutput(2),
            Op::GridGestureEnd,
            Op::FocusOutput(1),
            Op::CloseWindow(2),
            Op::CloseWindow(1),
            Op::CompleteAnimations,
        ],
    );
    assert_eq!(layout.active_workspace().unwrap().id(), workspace_id);
    assert!(layout.focus().is_none());
    let mut params = TestWindowParams::new(3);
    params.bbox.size.w = 700;
    check_ops_on_layout(
        &mut layout,
        [
            Op::AddWindow { params },
            Op::Communicate(3),
            Op::CompleteAnimations,
        ],
    );
    assert_eq!(shared_scrolling_view(&layout), Some(before));
    let position = scrolling_absolute_positions(&layout);
    assert!(layout.open_grid_overview());
    assert!(layout.confirm_grid_selection_for_window(&3));
    assert_eq!(scrolling_absolute_positions(&layout), position);
    assert_eq!(shared_scrolling_view(&layout), Some(before));
}

#[test]
fn removing_a_left_grid_column_does_not_count_an_origin_change_as_scroll() {
    let mut layout = layout_with_columns(3, 400, 1.);
    let mut options = Options::clone(&layout.options);
    options.layout.center_focused_column = niri_config::CenterFocusedColumn::Always;
    layout.update_options(options);
    check_ops_on_layout(&mut layout, [Op::FocusColumn(2), Op::CompleteAnimations]);
    let before = shared_scrolling_view(&layout).unwrap();
    let absolute_position = scrolling_absolute_positions(&layout).1;
    let window_position = layout
        .active_workspace()
        .unwrap()
        .scrolling()
        .tiles_with_render_positions()
        .find_map(|(tile, position, _)| (tile.window().id() == &2).then_some(position))
        .unwrap();
    assert!(layout.open_grid_overview());
    assert!(layout.focus_grid_cell_for_window(&1));
    check_ops_on_layout(&mut layout, [Op::CloseWindow(1), Op::CompleteAnimations]);
    assert_eq!(layout.focus().map(|window| *window.id()), Some(2));
    assert_ne!(scrolling_absolute_positions(&layout).1, absolute_position);
    let final_window_position = layout
        .active_workspace()
        .unwrap()
        .scrolling()
        .tiles_with_render_positions()
        .find_map(|(tile, position, _)| (tile.window().id() == &2).then_some(position))
        .unwrap();
    assert_eq!(final_window_position, window_position);
    assert_eq!(shared_scrolling_view(&layout), Some(before));
}

#[test]
fn removing_the_last_grid_window_does_not_publish_an_invalid_target() {
    let mut layout = layout_with_columns(1, 700, 1.);
    assert!(layout.open_grid_overview());
    check_ops_on_layout(
        &mut layout,
        [
            Op::CloseWindow(1),
            Op::CompleteAnimations,
            Op::CloseGridOverview,
        ],
    );
    assert!(layout.focus().is_none());
}

#[test]
fn grid_move_column_to_another_output_records_source_final_column() {
    let options = Options {
        layout: niri_config::Layout {
            gaps: 0.,
            center_focused_column: niri_config::CenterFocusedColumn::OnOverflow,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut layout = check_ops_with_options(
        options,
        [Op::AddOutput(1), Op::AddOutput(2), Op::FocusOutput(1)],
    );
    // 移走中间列后，按当前视口两侧的可见宽度选择左邻列。
    for (id, width) in [(1, 100), (2, 800), (3, 650)] {
        let mut params = TestWindowParams::new(id);
        params.bbox.size.w = width;
        layout.add_window(
            TestWindow::new(params),
            AddWindowTarget::Auto,
            Some(PresetSize::Fixed(width)),
            None,
            false,
            false,
            ActivateWindow::Yes,
        );
        check_ops_on_layout(&mut layout, [Op::Communicate(id)]);
    }
    check_ops_on_layout(&mut layout, [Op::FocusColumn(3), Op::CompleteAnimations]);
    let initial_position = scrolling_absolute_positions(&layout).1;
    let before = shared_scrolling_view(&layout).unwrap();
    assert!(layout.open_grid_overview());
    assert!(layout.focus_grid_cell_for_window(&2));

    check_ops_on_layout(
        &mut layout,
        [
            Op::MoveColumnToOutput {
                output_id: 2,
                target_ws_idx: None,
                activate: false,
            },
            Op::CompleteAnimations,
        ],
    );

    let workspace = layout.active_workspace().unwrap();
    assert_eq!(
        workspace.active_window().map(|window| *window.id()),
        Some(1)
    );
    assert!(!workspace.has_window(&2));
    assert!((scrolling_absolute_positions(&layout).1 - initial_position).abs() >= 1.);
    assert_eq!(
        shared_scrolling_view(&layout),
        Some(ScrollingView {
            revision: before.revision + 1,
            target_column: 1,
        })
    );
}

#[test]
fn closing_offscreen_grid_preselection_that_returns_view_does_not_record_scroll() {
    let mut layout = layout_with_columns(3, 700, 1.);
    check_ops_on_layout(&mut layout, [Op::FocusColumn(2), Op::CompleteAnimations]);
    let positions = scrolling_absolute_positions(&layout);
    let before = shared_scrolling_view(&layout);
    assert!(layout.open_grid_overview());
    assert!(layout.focus_grid_cell_for_window(&3));
    check_ops_on_layout(&mut layout, [Op::CloseWindow(3), Op::CompleteAnimations]);
    assert!(layout.is_grid_overview_open());
    assert_eq!(layout.focus().map(|window| *window.id()), Some(2));
    assert_eq!(scrolling_absolute_positions(&layout), positions);
    assert_eq!(shared_scrolling_view(&layout), before);
}

#[test]
fn grid_closed_without_confirmation_on_output_move_does_not_record_scroll() {
    let mut layout = layout_with_columns(3, 700, 1.);
    check_ops_on_layout(
        &mut layout,
        [
            Op::AddOutput(2),
            Op::SetGridAllMonitors(false),
            Op::FocusOutput(1),
            Op::CompleteAnimations,
        ],
    );
    let before = shared_scrolling_view(&layout);
    let positions_before = scrolling_absolute_positions(&layout);

    assert!(layout.open_grid_overview());
    assert!(layout.focus_grid_cell_for_window(&3));
    layout.verify_invariants();
    assert_eq!(layout.grid_focused_window_id(), Some(3));
    assert_eq!(
        layout
            .active_workspace()
            .unwrap()
            .active_window()
            .map(|window| *window.id()),
        Some(1)
    );
    assert_eq!(scrolling_absolute_positions(&layout), positions_before);
    assert_eq!(shared_scrolling_view(&layout), before);

    check_ops_on_layout(
        &mut layout,
        [Op::MoveWorkspaceToOutput(2), Op::CompleteAnimations],
    );
    assert!(!layout.is_grid_overview_open());
    assert!(!layout.active_workspace().unwrap().is_grid_overview_open());
    assert_eq!(layout.focus().map(|window| *window.id()), Some(1));
    assert_eq!(scrolling_absolute_positions(&layout), positions_before);
    assert_eq!(shared_scrolling_view(&layout), before);
}
