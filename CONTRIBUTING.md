# Simba Connect 开发指南

更新文档时，README 写使用场景、用户操作和已测范围。实现原理、构建步骤和测试放在本指南或对应的组件文档中。

## 软件架构

```mermaid
flowchart LR
    client[电脑上的客户端] <-->|USB 网络或局域网 · QUIC| gateway[机器人上的网关]
    gateway <-->|本机 RDP| desktop[系统登录与桌面]
    desktop -->|用户授权采集| media[H.264 编码]
    media -->|RTP| gateway
```

| 改动涉及什么 | 代码入口 | 实现要点 |
| --- | --- | --- |
| USB 拓扑、接口识别、局域网发现 | [simba-link](crates/link) | 识别专用点对点接口，通过 mDNS/DNS-SD 发布或发现 `_simba-con._udp` 服务。NCM、主动桥和 DbC 的配置独立于桌面协议。 |
| 设备身份、连接授权、网关转发 | [simba-transport](crates/transport) · [simba-server](crates/server) | Quinn 和 rustls 建立 QUIC/TLS 1.3 连接。服务端出示证书，客户端用持久 Ed25519 密钥签署本次连接的挑战。网关按直连或 LAN 策略授权，桌面流只能转发到配置的本机 RDP 后端。 |
| 系统登录、物理座席和显示切换 | [simba-session](crates/session) · [simba-seat](crates/seat) | 会话后端负责登录和桌面。机载屏代理用 Unix socket 核验本机账号，在物理座席上执行显示命令。 |
| 设备窗口、键鼠、桌面绘制 | [Iced 客户端](crates/client/src) · [FreeRDP 适配器](crates/presenter/native) | `app.rs` 管理发现与连接，`interface.rs` 定义界面外观，`desktop.rs` 处理远程输入和画面。适配器负责 RDP 协商、绘制与原生通道。查看器保留最新待显示帧，GPU 路径复用纹理。 |
| 机器人开机服务、本地桌面设置 | [设置工具与特权入口](tools/server-settings) · [systemd 安装脚本](scripts/install-server-systemd.sh) | Tk 界面用桌面账号运行，systemd 和显示管理器的写操作经 polkit 授权。密钥环改密交给当前账号的桌面服务。 |
| 查看器中的开机开关 | [客户端面板](crates/client/src/units.rs) · [QUIC 协议](crates/transport/src/units.rs) · [服务端授权](crates/server/src/unit_grant.rs) | 本地管理员选定授权范围。内嵌查看器在当前已认证连接上用一次性票据打开控制流，列出状态或切换所选服务的开机开关。 |
| 屏幕采集、视频授权、编解码 | [simba-media](crates/media) · [视频传输](crates/transport/src/media.rs) | 登录会话内的采集程序发放一次性授权码。GStreamer 负责编解码，网关用 QUIC 数据报转发，过期视频无需重传。 |

## 本地构建

在 Linux 开发机准备 Rust stable、C 编译器、FreeRDP 3 SDK、`pkg-config` 和 Wayland/X11 开发库。以下命令从仓库根目录运行，使用默认 `target/` 目录。构建脚本会把 FreeRDP 适配库放在客户端可执行文件旁边。

```sh
cargo build --locked --workspace
scripts/build-presenter.sh target/debug
cargo test --locked --workspace
target/debug/simba-client gui
```

也可以直接用命令行检查发现和连接。首次通过局域网连接时，先在机器人上用 `sudo journalctl -u simba-server -b` 核对 SHA-256 指纹，再把示例中的地址和指纹换成实际值。

```sh
target/debug/simba-client discover
target/debug/simba-client connect 地址 --trust 指纹
```

只改一个组件时，可用 `cargo test --locked -p simba-client` 这样的命令单独运行该 crate 的测试。Debian、Flatpak、Windows 和 macOS 的打包依赖和命令见安装说明。项目源码采用 GPL-2.0-only，客户端链接了采用 Apache-2.0 的 `winit` 等依赖，组合包的分发许可仍待处理。当前工作流仅验证构建。[安装与发行](packaging/INSTALL.md)

## 视频采集

调试相机或 RViz 画面时，先用内嵌查看器登录机器人桌面，再在远程桌面的终端运行以下命令。点工具栏的摄像机图标 **Video ticket**，输入终端给出的一次性授权码。

```sh
simba-media share --width 1920 --height 1080 --fps 60 --bitrate 12000
```

查看器收到第一帧 H.264 视频后切换画面，键鼠仍走 RDP。关掉视频或退出编码进程后，查看器恢复 RDP 画面。分辨率和帧率是编码请求值，实际帧率取决于板级插件、采集源和客户端解码器。

- **采集源**。X11 默认采集当前显示器。Wayland 通过桌面的屏幕选择器取得用户授权的 PipeWire 文件描述符。机器人需要 `python3-gi`、`gir1.2-gstreamer-1.0`、`gstreamer1.0-pipewire` 和当前桌面的 `xdg-desktop-portal` 后端。已有授权的 PipeWire 节点可用 `--source pipewire --node 节点号` 指定。[Wayland 采集实现](crates/media/src/portal.py)
- **编解码**。程序试编码后选择可用的 VA、Rockchip MPP、Jetson、x264 或 OpenH264 编码器。接收端经同一条 QUIC 连接收取 H.264/RTP，用 GStreamer 解码为 RGBA。[编码端](crates/media/src/main.rs) · [接收端](crates/media/src/lib.rs)

## 集成测试

在 Linux 开发机完成上面的调试构建后，按本次改动选择对应的测试。

| 检查内容 | 从仓库根目录运行 | 环境与观察点 |
| --- | --- | --- |
| 本地服务、桌面登录和密钥环 | `python3 -B -m unittest discover -s tools/server-settings/tests` | 安装 Python GI 后可运行密钥环测试。Tk 窗口测试可在 Xvfb 下运行。自动登录用临时文件树验证恢复、漂移和中断重试。服务测试核对登记、权限范围与协议帧，密钥环用例覆盖原生对话框行为。[设置工具测试](tools/server-settings/tests) |
| 远程开机控制授权 | `cargo test --locked -p simba-transport --test unit_grant` | 在 Linux 上经已认证的回环 QUIC 连接发请求，检查一次性授权和控制流。[授权测试](crates/transport/tests/unit_grant.rs) |
| 无人登录时启动网关 | `packaging/systemd/tests/boot-guest.sh 旧版服务端.deb 升级版服务端.deb 客户端可执行文件` | 仅在无登录会话的临时 Debian/Ubuntu 虚拟机中以 root 运行，需 systemd、iproute2 和两个连续版本的原生包。脚本会安装、升级并清理包，检查屏蔽或停用的服务及后上线的局域网。[来宾测试](packaging/systemd/tests/boot-guest.sh) |
| RDP 画面与输入 | `scripts/smoke-rdp.py` | 需要 Python 3、OpenSSL 和 FreeRDP 3 样例服务器 `sfreerdp-server3` 或 `sfreerdp-server`。脚本经本地 Simba 网关验证 RGBA 桌面帧及键鼠输入。 |
| 物理座席显示控制 | `scripts/smoke-seat.sh` | 需要 Sway、iproute2、util-linux，以及已启用的用户命名空间。脚本在私有网络中启动无头 Sway，检查输出操作。 |
| xrdp、KScreen、Mutter 与 EVDI 配置 | `python3 -B -m unittest discover -s crates/session/setup` | 检查配置迁移、KScreen 输出切换、Mutter 虚拟显示配置和预置 EDID。 |
| Wayland 采集授权 | `python3 -B crates/media/tests/portal_fixture.py target/debug/simba-media --live-pipewire` | 需要 Python GI、`dbus-run-session`、PipeWire 工具、GStreamer 的 PipeWire、RTP 与 H.264 编解码插件。在私有 D-Bus 和 PipeWire 实例中测试授权、取消，以及授权视频能否到达客户端。 |
| H.264 经 QUIC 传输 | `cargo test --locked -p simba-media --test stream -- --ignored --nocapture` | 需要 GStreamer 命令行工具、RTP 插件、x264 编码器和 H.264 解码器。用动画源验证授权、传输和解码后的像素。 |

## 真机验收

开机管理已在两种 KVM 来宾中实测。Ubuntu 冷启动后，用普通账号（UID 1001）运行了路径带空格的任务脚本。Arch 通过已认证的 QUIC 控制流连接已安装的特权助手，切换真实 systemd 服务的开机设置，两次操作前后 PID 相同。撤销授权后再发请求，操作被拒绝。

登录后断开再连接，用同一账号核对原来的应用和进程是否保留。会话文档记录了 Ubuntu 24.04 的 PAM 与 Plasma 5.27 X11 验证、GDM 51 / GNOME Wayland 重定向及重连，以及 Plasma 6.8 嵌套 KWin 遇到的 DRI3 限制。[会话复现和验证记录](crates/session/README.md#验证记录) · [嵌套 KDE 的驱动要求](crates/session/README.md#kde-独立登录)

USB 开机与插拔次序可在一次性 Linux 虚拟机中用 `dummy_hcd` 复现。实体线材、板载硬编和实际屏幕呈现仍需用目标硬件测量。[USB 设备模式验收](benchmarks/README.md#usb-设备模式验收) · [开发机视频吞吐测量](benchmarks/README.md#开发机视频吞吐测量) · [与 NoMachine 对照测量输入到显示延迟](benchmarks/README.md#输入到显示)
