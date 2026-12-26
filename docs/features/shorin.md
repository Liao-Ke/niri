# SHORiN 桌面扩展

首次集成基于 SHORiN-KiWATA/niri 的 769f2f83。功能直接维护在源码中。

## scrolling-view

通过 WindowLayout.scrolling_view 提供滚动序号和目标列，供视差插件判断实际横移。

来自 dms-niri-parallax，可运行 `cargo test --locked -p niri --lib layout::tests::scrolling_view` 验证。
