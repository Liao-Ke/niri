# SHORiN 桌面扩展

首次集成基于 SHORiN-KiWATA/niri 的 769f2f83。功能直接维护在源码中。

## scrolling-view

通过 WindowLayout.scrolling_view 提供滚动序号和目标列，供视差插件判断实际横移。

来自 dms-niri-parallax，可运行 `cargo test --locked -p niri --lib layout::tests::scrolling_view` 验证。

## workspace-background

为工作区提供 background_namespace，按命名空间筛选背景层，隔离模糊及截图缓存。

来自 dms-niri-parallax，可运行 `cargo test --locked -p niri --lib workspace_background_rendering_and_cache_lifecycle` 验证。

## always-on-top

提供 always-on-top 规则与 toggle-window-always-on-top 动作，同步调整绘制、命中和捕获顺序。

来自 niri-always-on-top，可运行 `cargo test --locked -p niri --lib layout::tests::always_on_top` 验证。
