# Arch Linux 构建与同步

Liao-Ke/niri 的 main 直接包含三项[桌面扩展](shorin.md)。在 Actions 的 Arch Linux 构建记录中下载 niri-lsk-git，解压后用 pacman -U 安装其中的 pkg.tar.zst。包适用于 x86_64，与 niri-shorin-fork-git 互斥。安装后重新登录生效。回滚时用 pacman -U 安装保存的旧包。

## 构建

在安装了 base-devel 的 Arch Linux 上，将 PKGBUILD 复制到空目录，以普通用户运行 makepkg -s --check。默认从 Fork 的 main 获取源码。工作流把 NIRI_SOURCE 指向本次运行的 Git 副本，构建时按提交总数与短哈希生成版本，二进制的 --version 包含完整提交号。

构建容器只读挂载仓库，单独写入产物目录。包版本取自 Cargo 工作区版本、提交总数和短哈希，产物名包含实际构建的完整提交号。

## 测试与同步

Fork 启用 Arch Linux package 和 CI，停用 Prepare release。CI 在推送、拉取请求、手动触发和每月 1 日执行常规测试及随机慢测。

main 收到推送时构建。每周一北京时间 04:17（周日 20:17 UTC）检查 SHORiN-KiWATA/niri 的 main。手动运行默认重建当前版本，勾选 sync 可以立即同步。定时检查在没有新提交时跳过构建。

自动合并保留 Fork 的工作流定义。遇到源码冲突时，在本地合并上游并解决冲突，检查通过再推送。上游对工作流的修改需单独审阅。候选提交在 Arch 容器内通过库测试、默认配置与命令行检查，上传软件包后才会尝试快进更新 main。实际桌面的渲染、输入和捕获仍需在登录后验证。
