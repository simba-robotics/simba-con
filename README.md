# Simba Connect

通过局域网或 USB，在电脑上登录 Linux 机器人的图形桌面。机器人不用接显示器，你可以用电脑的键盘和鼠标打开终端、调试程序，或查看相机预览和 RViz 画面。

![客户端发现了一台名为 Bench Robot 的机器人。绿色线路指向 LAN，设备旁有 Connect 按钮。](docs/images/device-browser.png)

## 第一次连接

在机器人上安装服务端并配置远程桌面，在电脑上安装客户端。全新的 Ubuntu 24.04 机器人可以自动配置 Xfce，已有桌面的机器人按现有环境配置。当前仓库提供源码和本地打包脚本。[首次安装](packaging/INSTALL.md#首次安装) · [已有桌面的配置](crates/session/README.md)

在电脑上打开 **Simba Connect**。

| 连接条件 | 怎么连接 |
| --- | --- |
| 电脑和机器人在同一局域网 | 在列表中找到机器人，点 **Connect**。首次看到指纹提示时，在机器人上运行 `sudo journalctl -u simba-server -b`，核对日志中的 SHA-256 指纹。两边一致再点 **Trust and connect**。 |
| 机器人有支持 USB 设备模式的数据口 | 配置服务端时启用 USB 直连，再用数据线接到这个口。只发现一台专用直连机器人时，客户端会自动打开登录界面。 |
| 两端都只有 USB 主机口 | 优先用局域网。需要有线直连时，两端须支持雷电或 USB4 联网，或使用能在两端识别为网卡的主动桥接线。普通 USB 数据线无法连接两个主机口。[USB 硬件与配置](packaging/INSTALL.md#usb) |

在登录界面输入机器人上已有的 Linux 用户名和密码。

## 常见问题

**列表里找不到机器人，怎么连接？** 在 **Manual connection** 输入机器人的 IP 地址或主机名，按 Enter。如果仍然连不上，在机器人上运行 `systemctl status simba-server` 检查服务。用 USB 时，运行 `simba doctor` 检查数据口；能连上但看不到登录界面时，运行 `simba-session doctor` 检查远程桌面。

**断开后，机器人上的程序会继续运行吗？** 要保留正在运行的程序，在查看器工具栏点 **Disconnect**，下次用同一账号登录。机器人桌面里的「注销」会结束会话。

**怎么复制文字或传文件？** 文字可以直接在两端复制粘贴。传文件时，先打开 **Session settings**，在 **Shared folder** 填入电脑上的目录，再连接。这个目录会出现在远程桌面里。Flatpak 用户需要先允许应用访问该目录。[Flatpak 目录授权](packaging/INSTALL.md#flatpak-客户端)

**怎么看相机或 RViz 的连续画面？** 在机器人桌面打开相机预览或 RViz，再在同一桌面的终端运行 `simba-media share`。如果弹出屏幕选择器，选要分享的画面。在内嵌查看器点摄像机图标，把一次性授权码填入 **Video ticket**，再点 **Start video**。共享目录和动态分辨率会启用外部查看器；需要摄像机按钮时，先关闭这两项再连接。

**怎么切换机器人外接的显示器？** 在远程桌面的终端运行 `simba-seat grant`，点查看器工具栏的 **Displays**，输入一次性授权码后选择输出。可选操作取决于机器人的桌面环境。[显示器配置](crates/session/README.md#固定分辨率和热切换)

## 实测范围

| 环境 | 测试结果 |
| --- | --- |
| Linux 电脑 | 在隔离局域网中发现了测试机器人。Ubuntu 客户端完成了键鼠操作、双向文本剪贴板、共享目录读写和视频切换。x86_64 Flatpak 在本机沙盒中安装、启动，并显示了 1024 × 768 的测试桌面。 |
| Linux 虚拟机中的 USB 直连 | 模拟数据线在开机前接入和运行中拔插，两种情况下都能发现设备、完成配对并双向传输数据。实体板卡、端口和双主机线材仍需分别测试。 |
| 虚拟机中的桌面登录与重连 | 在 Ubuntu 24.04 的 Plasma 5.27 X11 和 Arch Linux 的 GNOME 51 Wayland 上，断开再登录都能找回原终端。另一次 Plasma 6.8 嵌套 Wayland 测试中，虚拟机缺少图形驱动支持，桌面未能启动。 |
| Windows x64、macOS Apple Silicon | Windows 包在 Wine 中验证了组件加载、登录启动和网络收发。macOS arm64 通过了编译检查。两个平台都还需要原生系统上的安装和连接测试。 |

机器人实际能达到的视频帧率、输入延迟和板载硬件编码效果，需用目标板卡和实际负载测量。[桌面测试记录](crates/session/README.md#验证记录) · [USB 与性能测试方法](benchmarks/README.md)

## 构建与贡献

[本地构建](CONTRIBUTING.md#本地构建) · [组件与源码入口](CONTRIBUTING.md#软件架构) · [集成测试](CONTRIBUTING.md#集成测试) · [各平台打包](packaging/INSTALL.md)

源码采用 **GPL-2.0-only**。[许可证全文](LICENSE)
