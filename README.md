# Simba Connect

通过 USB 或局域网，在电脑上登录 Linux 机器人的图形桌面。机器人可以不接显示器，开机后也不用先在本地登录。Rust / Iced 客户端发现机器人后，用内嵌的 FreeRDP 3 查看器显示桌面。画面可用 wgpu 或软件渲染。

![设备窗口发现一台名为 Bench Robot 的局域网机器人，绿色线路指向 LAN，可点 Connect 连接](docs/images/device-browser.png)

## 在两台机器上开始

### 1. 在电脑上安装客户端

本仓库提供源码和打包脚本。按平台准备好构建依赖后，在项目根目录打包。[各平台构建依赖](packaging/INSTALL.md)

| 电脑 | 本地打包后如何启动 |
| --- | --- |
| Linux 桌面 · x86_64 Flatpak | 先安装 Flatpak、`flatpak-builder`、Cargo、Python 3 和 SDK，再运行下方三条命令。[Flatpak 构建环境](packaging/INSTALL.md#flatpak-客户端) |
| Ubuntu 24.04 · AMD64 | `sudo apt install ./dist/deb/simba-client_0.1.0_amd64.deb`，然后运行 `simba-client gui`。包内含 FreeRDP 适配库，登录图形桌面时会自动打开设备窗口。 |
| Windows · x64 | 解压本地构建的 `simba-client-windows-x64-0.1.0.zip`，保留同目录的 DLL，运行 `simba-client.exe gui`。首次打开会为当前用户登记登录启动项。打包脚本也能生成 WinGet 清单。 |
| macOS · Apple Silicon | 可在 macOS 上构建 `.app` 和 Homebrew Cask。客户端已通过 arm64 目标编译检查，`.app` 仍待 macOS 本机验证。 |

```sh
scripts/package-flatpak.sh
flatpak install --user ./dist/flatpak/simba-client-0.1.0-x86_64.flatpak
flatpak run org.simbaconnect.Client
```

Ubuntu 客户端可在项目根目录运行 `scripts/build-presenter.sh target/release` 和 `scripts/package-deb.py --role client` 构建。ARM64 服务端包可在 ARM64 Ubuntu 构建机上用 `scripts/package-deb.py --role server` 生成，产物位于 `dist/deb/`。

### 2. 在机器人上启动服务

下面以全新 Ubuntu 24.04 镜像为例。ARM64 机器人有一个空闲的 USB 设备控制器（UDC），用 Xfce 作为远程桌面。将构建好的服务端包复制到机器人，在包所在目录运行以下命令。

```sh
sudo apt install ./simba-server_0.1.0_arm64.deb
sudo simba-setup --usb auto --apply
```

双 Host 或只走局域网时，第二行改用 `sudo simba-setup --apply`。安装后由 systemd 随开机启动网关。已有 xrdp、GNOME 或 KDE 桌面的机器请按现有环境选择后端。[会话后端配置](crates/session/README.md)

### 3. 连接并登录

- **USB 直连**。打开设备窗口，插入支持的 USB 线。客户端发现唯一一台专用直连设备时，会自动打开系统登录界面。输入机器人的系统账号和密码。
- **局域网**。从列表中选择机器人，或在 **Manual connection** 输入 IP 地址或主机名后按 Enter。首次连接时，在机器人上运行 `sudo journalctl -u simba-server -b`，核对日志里的 SHA-256 指纹后再确认登录。
- **命令行**。用 `simba-client discover` 列出设备，或用 `simba-client connect 地址 --trust 指纹` 连接已核对指纹的机器人。Flatpak 安装可将命令中的 `simba-client` 换成 `flatpak run org.simbaconnect.Client`。

遇到连接故障，可在机器人上运行 `simba doctor` 检查 USB 链路，用 `simba-session doctor` 检查桌面后端。

## 链路与桌面

| 手头的硬件 | 可以用哪种链路 |
| --- | --- |
| 机器人有 USB 设备模式端口 | 服务端创建 CDC-NCM 网卡，两端通过带接口作用域的 IPv6 链路本地地址通信。可以先插线再开机，也可以开机后再插。板级设备树和实际引出的端口都要支持设备模式。 |
| 两端都是 USB Host | 可用支持 USB4NET / Thunderbolt IP 的端口和线材，或在两端都枚举为网卡的主动桥线（如网络固件版 PL27A1）。Linux 还提供实验性的 xHCI DbC + PPP 调试链路。普通 OTG 转接头、被动 A-A 线和信号中继线都不能把固定 Host 变成网络端点。[硬件条件与配置](packaging/INSTALL.md#usb) |
| 两端在同一局域网 | 机器人通过 mDNS/DNS-SD 发布 `_simba-con._udp` 服务，客户端能同时发现多台设备。网络不支持组播时可直接输入地址。网关默认使用 UDP 47918。 |

**保留桌面。** 用完后断开查看器，下次登录可以接着操作原会话。选择桌面里的「注销」会结束会话。Xfce 和 Plasma X11 通过 xrdp/xorgxrdp、sesman 和 PAM 启动独立的 Xorg 桌面。GNOME Wayland 使用 GDM 和 GNOME Remote Desktop。Plasma Wayland 可在独立 Xorg 会话中启动嵌套 KWin，须在目标机验证驱动支持。

**管理机载屏。** 远程桌面默认使用固定分辨率。要调整机器人上的实际显示输出，在同一账号已登录的远程桌面内运行 `simba-seat grant`，点查看器工具栏的显示器图标（**Displays**），填入一次性授权码。可以列出、固定和切换输出，Sway 还支持创建虚拟输出。具体操作取决于合成器。[GNOME 预置虚拟输出、KDE KScreen、X11 RandR 和 EVDI 配置](crates/session/README.md#固定分辨率和热切换)

## 视频和调试操作

| 想做什么 | 操作 |
| --- | --- |
| 远程操作桌面 | 默认 RDP 会话传输画面、键鼠和双向文本剪贴板。播放声音需在远程会话安装对应的音频后端。 |
| 传文件或随窗口调整分辨率 | 连接前打开右上角的 **Session settings**，填入本机共享目录或启用动态分辨率。客户端会启动外部 FreeRDP 查看器。Flatpak 只能共享沙盒有权访问的目录。[允许共享指定目录](packaging/INSTALL.md#flatpak-客户端) |
| 连续查看相机或 RViz 画面 | 在已登录的机器人桌面运行下方命令。点内嵌查看器工具栏的摄像机图标（**Video ticket**），填入命令给出的一次性授权码。 |

```sh
simba-media share --width 1920 --height 1080 --fps 60 --bitrate 12000
```

H.264/RTP 视频沿同一条 QUIC 连接传输。收到第一帧后，查看器切到视频，键鼠仍走 RDP。关闭视频或编码进程退出后，查看器切回 RDP。命令中的分辨率和帧率是编码器的请求值，实际帧率取决于板级 GStreamer 插件、捕获源和客户端解码器。

<details>
<summary>编码器和 Wayland 采集配置</summary>

程序通过试编码选择可用编码器，支持 VA、Rockchip MPP、Jetson、x264 和 OpenH264。X11 默认采集当前显示器。Wayland 会打开桌面自己的屏幕选择器，从用户授权的 PipeWire 文件描述符取流。

机器人上需要 `python3-gi`、`gir1.2-gstreamer-1.0`、`gstreamer1.0-pipewire` 和当前桌面的 `xdg-desktop-portal` 后端。已有授权的 PipeWire 节点可用 `--source pipewire --node 节点号` 指定。

</details>

## 软件架构

```mermaid
flowchart LR
    client[电脑上的 Simba 客户端] <-->|USB 网络或局域网 · QUIC| gateway[机器人上的 Simba 网关]
    gateway -->|本机 RDP| desktop[系统登录与桌面]
    desktop -->|授权屏幕采集| media[H.264 编码]
    media -->|本机 RTP 视频| gateway
```

| 组件 | 职责 |
| --- | --- |
| `simba-link` | 枚举接口，识别专用点对点链路，发布和发现服务。NCM、主动桥和 DbC 的配置独立于桌面协议。 |
| `simba-transport`、`simba-server` | 用 Quinn 和 rustls 建立 TLS 1.3 连接。服务端出示证书，客户端用持久 Ed25519 密钥签署当前连接的挑战。网关按直连或 LAN 策略授权，只向配置的本机 RDP 后端转发桌面流。 |
| `simba-session`、`simba-seat` | 配置登录后端并管理显示输出。机载屏代理用 Unix socket 核验本机账号，在物理座席的环境中执行限定的显示命令。 |
| `simba-client`、`simba-presenter` | Iced 管理设备、连接和输入，FreeRDP SDK 适配器处理桌面协商、绘制和原生通道。查看器保留最新待显示帧，并更新已有的 GPU 纹理。 |
| `simba-media` | 会话内程序发放一次性采集授权，GStreamer 编解码。视频走独立数据报通道，过期帧无需重传。更换编解码器不影响 USB 或登录后端。 |

## 构建与验证

在 Linux 上准备 Rust stable、FreeRDP 3 SDK、`pkg-config` 和 Wayland/X11 开发库，然后运行以下命令。其他打包依赖、APT 仓库签名和跨平台构建步骤见[安装与发行](packaging/INSTALL.md)。

```sh
cargo build --locked --workspace
scripts/build-presenter.sh target/debug
cargo test --locked --workspace
```

<details>
<summary>运行 RDP、座席和视频集成测试</summary>

```sh
scripts/smoke-rdp.py
scripts/smoke-seat.sh
python3 -B crates/media/tests/portal_fixture.py target/debug/simba-media --live-pipewire
cargo test --locked -p simba-media --test stream -- --ignored --nocapture
```

RDP 测试使用 FreeRDP 样例服务器和 OpenSSL。座席测试在私有网络与软件合成器中运行，依赖 Sway、iproute2、util-linux 和已启用的用户命名空间。视频测试需要 GStreamer 的 RTP、H.264 编解码器和 x264 插件。

</details>

| 测试环境 | 已观察到的结果 |
| --- | --- |
| USB · 隔离虚拟机 | 内核 `dummy_hcd` 模拟线缆，两端使用独立网络命名空间。先插线后启动、启动后再拔插两种次序都完成了 CDC-NCM 枚举、直连发现、设备授权和 QUIC 数据往返。[USB 验收脚本](crates/link/tests/ncm-guest.sh) |
| Ubuntu 24.04 · Plasma 5.27 X11 | Ubuntu 虚拟机验证了 PAM 拒绝错误密码。在 Plasma X11 桌面中断开，再用同一账号登录，原来的 KWin、Konsole 和终端内容都还在。[会话验证记录](crates/session/README.md#验证记录) |
| GDM 51 · GNOME Wayland | 独立虚拟机经两次 RDP 重定向进入用户桌面。重新登录后，GNOME Shell 和终端仍是原来的进程。[会话验证记录](crates/session/README.md#验证记录) |
| Plasma 6.8 · 嵌套 Wayland | 软件图形虚拟机缺少 DRM 渲染节点，KWin 未能启动。目标机仍需在 Xorg 会话里验证 DRI3 能力。[KDE 独立登录](crates/session/README.md#kde-独立登录) |
| Ubuntu 客户端 | 独立环境中的 RDP 桌面能响应鼠标操作。内嵌查看器通过 H.264 切换和双向文本剪贴板测试，共享目录通过双向文件读写测试。 |
| Windows 便携包 · Wine | ZIP 在 Wine 下验证了原生组件加载、登录启动项和 IPv4/IPv6 QUIC 收发。 |

板载硬编、双 Host 实体线材及跨平台原生安装仍待真机验收。要比较 Simba 与 NoMachine 的输入到显示延迟，可在相同设备、画质和负载下使用仓库里的测量工具。[性能验收与复现](benchmarks/README.md)

## 许可证

Simba Connect 使用 GNU 通用公共许可证第 2 版（`GPL-2.0-only`）。客户端依赖的 `winit` 采用 Apache-2.0，包含该依赖的客户端仍需解决二进制分发许可问题。[许可证全文](LICENSE)
