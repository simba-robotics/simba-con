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

## 机器人开机后要运行什么

| 需要启动的程序 | 在机器人上怎么设置 |
| --- | --- |
| Simba 网关、ROS 节点或后台驱动 | 网关可以在桌面登录前启动。用普通账号打开「Simba 机器人设置」（`simba-server-settings`），启用所需服务。自己的任务可登记为普通账号运行的可执行脚本。[开机服务](packaging/INSTALL.md#开机服务) |
| 必须在本地图形桌面里运行的程序 | 在同一工具中为专用账号启用桌面自动登录。能接触机器人屏幕和键盘的人随后可进入该账号。密钥环有独立的密码设置。[本地桌面和密钥环](packaging/INSTALL.md#本地桌面和密钥环) |

要从电脑调整开机项目，在远程桌面打开机器人设置，选定服务，点「经桌面剪贴板发送」。在查看器工具栏打开 **Startup units**，点 **Attach**。开关只更改下次启动设置，运行中的任务会继续工作。[远程管理开机服务](packaging/INSTALL.md#远程管理开机服务)

## 常见问题

**列表里找不到机器人，怎么连接？** 在 **Manual connection** 输入机器人的 IP 地址或主机名，按 Enter。如果仍然连不上，在机器人上运行 `systemctl status simba-server` 检查服务。用 USB 时，运行 `simba doctor` 检查数据口；能连上但看不到登录界面时，运行 `simba-session doctor` 检查远程桌面。

**断开后，机器人上的程序会继续运行吗？** 要保留正在运行的程序，在查看器工具栏点 **Disconnect**，下次用同一账号登录。机器人桌面里的「注销」会结束会话。

**怎么复制文字或传文件？** 文字可以直接在两端复制粘贴。传文件时，先打开 **Session settings**，在 **Shared folder** 填入电脑上的目录，再连接。这个目录会出现在远程桌面里。Flatpak 用户需要先允许应用访问该目录。[Flatpak 目录授权](packaging/INSTALL.md#flatpak-客户端)

**怎么看相机或 RViz 的连续画面？** 在机器人桌面打开相机预览或 RViz，再在同一桌面的终端运行 `simba-media share`。如果弹出屏幕选择器，选要分享的画面。在内嵌查看器点摄像机图标，把一次性授权码填入 **Video ticket**，再点 **Start video**。共享目录和动态分辨率会启用外部查看器；需要摄像机按钮时，先关闭这两项再连接。

**怎么切换机器人外接的显示器？** 在远程桌面的终端运行 `simba-seat grant`，点查看器工具栏的 **Displays**，输入一次性授权码后选择输出。可选操作取决于机器人的桌面环境。[显示器配置](crates/session/README.md#固定分辨率和热切换)

## 实测范围

| 环境 | 测试结果 |
| --- | --- |
| Linux 客户端 | 局域网发现、键鼠、双向剪贴板、共享目录和视频切换通过。x86_64 Flatpak 在沙盒中显示了 1024 × 768 的测试桌面。 |
| Ubuntu、Arch Linux 虚拟机 | 图形桌面登录前，网关已就绪。Ubuntu 冷启动后以普通账号运行了登记的脚本。Arch 上远程切换开机设置时服务进程保持运行，撤销授权后无法再更改设置。 |
| 虚拟机中的 USB 与桌面 | 模拟 USB 开机接线、运行中拔插均可配对和传输。Ubuntu 的 Plasma 5.27 X11、Arch 的 GNOME 51 Wayland 均可重连原终端。Plasma 6.8 嵌套 Wayland 在软件图形来宾上因缺少驱动支持未能启动。 |
| 本地桌面与密钥环 | Arch 的 GDM 51 冷启动后自动进入专用账号的 Wayland 桌面，撤销后再开机回到登录界面。GNOME 免密密钥环在第二个隔离会话中读回了原测试条目。 |
| Windows x64、macOS Apple Silicon | Windows 包在 Wine 下验证了组件加载、登录启动和网络收发。macOS arm64 通过编译检查。两者的原生安装和连接仍待验证。 |

实体 USB 板卡与双主机线材、视频帧率、输入延迟和硬件编码效果，仍需在目标机器人与实际负载下测量。[桌面测试记录](crates/session/README.md#验证记录) · [USB 与性能测试方法](benchmarks/README.md)

## 构建与贡献

[本地构建](CONTRIBUTING.md#本地构建) · [组件与源码入口](CONTRIBUTING.md#软件架构) · [集成测试](CONTRIBUTING.md#集成测试) · [各平台打包](packaging/INSTALL.md)

源码采用 **GPL-2.0-only**。[许可证全文](LICENSE)
