# 安装与发行

## 首次安装

电脑装客户端，机器人装服务端。下面用 Ubuntu 24.04 的 AMD64 电脑和 ARM64 机器人举例。在两台机器上分别运行 `dpkg --print-architecture` 确认架构。打包命令都在项目根目录执行。[Debian 构建依赖](#构建-debian-包与-apt-仓库)

### 电脑端

```sh
scripts/build-presenter.sh target/release
scripts/package-deb.py --role client
sudo apt install ./dist/deb/simba-client_0.1.0_amd64.deb
```

首次可运行 `simba-client gui` 打开设备窗口，之后登录图形桌面时会自动打开。可在系统的「启动应用」设置里关闭。其他 Linux 桌面可选 Flatpak，Windows 和 macOS 可使用各自的原生包。[Flatpak 客户端](#flatpak-客户端) · [macOS 与 Windows](#macos-与-windows)

### 机器人端

在和机器人架构相同的 Ubuntu 24.04 构建机上生成服务端包。将下例中的 `robot@robot.local` 换成机器人的 SSH 用户名和地址。如果直接在机器人上构建，可跳过复制，在 `dist/deb` 中安装。

```sh
scripts/package-deb.py --role server
scp dist/deb/simba-server_0.1.0_arm64.deb robot@robot.local:
```

在机器人上进入安装包所在目录。用 `scp` 复制的包位于 SSH 用户的主目录。

```sh
sudo apt install ./simba-server_0.1.0_arm64.deb
```

在全新的专用 Ubuntu 镜像上，按接线方式选一条命令。`simba-setup` 会安装 Xfce，配置 xrdp/PAM 登录，并启动桌面后端和网关。去掉 `--apply` 可先预览。

| 接线方式 | 在机器人上运行 |
| --- | --- |
| 局域网、USB4 网络或主动桥线 | `sudo simba-setup --apply` |
| USB 设备模式端口，系统只有一个 UDC 且空闲 | `sudo simba-setup --usb auto --apply` |

已有桌面后端的机器人请沿用现有配置。使用 xrdp 时，装好 `xrdp`、`xorgxrdp` 和桌面环境后，运行 `sudo simba-session setup-xrdp --apply`，按提示重启后端。GNOME、KDE、锁屏和端口隔离的配置见服务端包自带的 `/usr/share/doc/simba-server/SESSIONS.md`。[会话后端配置](../crates/session/README.md)

### 首次连接

在机器人上运行 `systemctl is-active simba-server` 和 `simba-session doctor`，确认网关在运行、桌面后端可用。若局域网接口启用了防火墙，允许所用本地网络访问 UDP 47918；自动发现还需要 mDNS 的 UDP 5353。

打开电脑上的 Simba Connect。接入唯一一台受支持的专用 USB 设备时，客户端会自动连接。在局域网中，选择机器人或手动输入它的 IP 地址。局域网首次连接要核对设备指纹。在机器人上运行下面的命令，确认输出与窗口显示的一致。打开登录画面后，用机器人的 Linux 账号和密码进入桌面。

```sh
sudo simba-server --state-dir /var/lib/simba-connect fingerprint
```

服务端由 systemd 以动态用户运行，设备身份和已授权的电脑记录保存在 `/var/lib/simba-connect`。

## Flatpak 客户端

电脑上可以从源码构建 `.flatpak` 并安装到当前账户，机器人仍按[机器人端](#机器人端)安装服务端。下面以 x86_64 为例，构建需要 Cargo、Python 3、Flatpak 和 `flatpak-builder`。首次构建会下载 SDK、Rust 工具链和锁定版本的依赖。

```sh
flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo
flatpak install --user flathub org.freedesktop.Platform//25.08 org.freedesktop.Sdk//25.08 org.freedesktop.Sdk.Extension.rust-stable//25.08
scripts/package-flatpak.sh
flatpak install --user ./dist/flatpak/simba-client-0.1.0-x86_64.flatpak
flatpak run org.simbaconnect.Client
```

包内含 FreeRDP 适配库和 SDL 查看器，桌面菜单中显示 **Simba Connect**。客户端在窗口打开时发现机器人，可运行 `flatpak run org.simbaconnect.Client doctor` 检查网络接口。Flatpak 使用自己的账号密钥和设备指纹记录；从 Debian 包切换时，需要重新核验首次连接的设备。

文件共享仅能选择沙盒可见的目录。要共享已有的本机目录，可用 `flatpak run --filesystem="$HOME/RobotShare" org.simbaconnect.Client` 启动，再在连接选项中填入同一目录的完整路径。DbC 和厂商专用线束依赖宿主系统的 udev、PPP 或管理员登记信息，使用这些功能请安装原生包。Flatpak 客户端从桌面菜单启动。

## USB

- 对于带设备模式数据口的 SBC，运行 `simba doctor` 检查空闲 UDC，在该板开启设备模式后运行 `sudo systemctl enable --now simba-ncm.service`。有多个 UDC 时在 `/etc/default/simba-ncm` 设定 `SIMBA_UDC=控制器名`。该服务仅创建单一 CDC-NCM 功能，在 USB 网卡上配置链路本地地址 `fe80::1`。已有厂商复合设备占用 UDC 时，现有可达网卡使用正常 LAN 发现与手选流程。
- 双主机可以使用 USB4NET/Thunderbolt IP，或带双端网络固件的 PL27A1 主动桥线（VID/PID `067b:27a5`）。Linux 上的 `thunderbolt-net`、`rndis_host` 以及 Windows 上匹配的专用网卡参与自动识别；其他网卡仍可手选。独立 USB 网卡接交换机可能构成共享 LAN。
- Linux xHCI DbC 使用专用无源 SuperSpeed A-A 调试线，线内不接通 VBUS 和 USB 2 的 D+/D−。目标需有支持 DbC 的外露端口与内核配置 `CONFIG_USB_XHCI_DBGCAP`，客户端需 `usb_debug`。在两台 Linux 机器安装支持 `ipv6-up-script` 的 `ppp`（pppd 2.5 及以上），分别把本机角色的 `/usr/share/simba-{server,client}/70-simba-dbc-*.rules` 复制到 `/etc/udev/rules.d/` 并运行 `sudo udevadm control --reload`。机器人用 `simba doctor` 提供的 PCI BDF 运行例如 `sudo systemctl enable --now simba-dbc-enable@0000:00:14.0.service`，重新插线，udev 将启动对应 PPP 服务。客户端通过有作用域的 `[fe80::1%接口索引]:47918` 在无组播的链路发现机器人。这条链路需真机验证吞吐。
- USB 身份判定要求实际 IPv6 link-local、对应接口索引和本机识别的专用物理链路。macOS 的 USB NCM 判定查询 I/O Registry，Windows 查询系统 PnP 设备树，首次配件连接可能受系统权限提示约束。即使当前平台没有识别该硬件，仍能以 LAN 模式输入地址并核验设备指纹。

## 构建 Debian 包与 APT 仓库

在目标架构的 Ubuntu 24.04 构建机安装 Rust stable、Python 3.11+、`build-essential`、`binutils` 和 `dpkg`。构建客户端还需要 `pkg-config freerdp3-dev libwayland-dev libxkbcommon-dev libudev-dev`。仓库自带的构建工作流覆盖 AMD64 和 ARM64 原生 runner。单独用 `--role server` 或 `--role client` 可减少构建量。

```sh
scripts/build-presenter.sh target/release
scripts/package-deb.py
scripts/publish-apt.py --packages dist/deb --out dist/apt-snapshot --key "$SIGNING_KEY_FINGERPRINT"
```

若已交叉编译，可给 `package-deb.py --arch aarch64 --artifacts 目标目录`。打包器会检查每个 ELF 的 CPU 架构和要求的 glibc 版本。签名仓库包括 `Packages`、`Packages.gz`、`Release`、`Release.gpg`、`InRelease` 和导出的公钥。将快照内容发布到运营者控制的 HTTPS 目录，向使用者提供独立可核验的签名公钥。安装公钥到 `/usr/share/keyrings/simba-archive-keyring.gpg`，在 APT 源添加 `deb [signed-by=/usr/share/keyrings/simba-archive-keyring.gpg] 实际仓库URL stable main`。随后运行 `sudo apt update` 与 `sudo apt install simba-client` 或 `simba-server`。

## macOS 与 Windows

`scripts/package-native.py` 从编译好的本机二进制创建 ZIP，根据 ZIP 实际字节计算 SHA-256，并生成 Homebrew Cask 或 WinGet 清单。推送 `v*` 标签或手动运行 GitHub 工作流时，各平台只验证构建。发布者完成二进制分发条件检查，并将 ZIP 发布到清单指定的 HTTPS 地址后，把 `Casks/simba-connect.rb` 放入自己的 Homebrew tap，用户即可运行 `brew install --cask 发布者/tap/simba-connect`。该 cask 同时安装 Homebrew FreeRDP。公开发行前可将 ad-hoc 签名流程换成发布者 Developer ID 签名与 notarization，并对最终 ZIP 重新生成校验值。

Windows 包内含 FreeRDP SDL 程序、DLL 和许可证，WinGet 的 portable 安装保留目录结构。运营者可用 `winget validate --manifest 清单目录` 检查三个 YAML，然后送入自己的 WinGet 源；启用本地清单的用户可直接 `winget install --manifest 清单目录`。macOS 和 Windows 用户安装后先打开一次设备窗口。首次启动会为当前用户写入 LaunchAgent 或 Windows 登录启动项，此后登录桌面会自动发现机器人。可在连接选项中的 **Start at login** 关闭，也可运行 `simba-client autostart disable`，用 `status` 查询，或用 `enable` 恢复。在系统设置中移除启动项后，再次打开设备窗口会保留该选择。

视频加速可安装 GStreamer tools、plugins-good、plugins-bad、plugins-ugly 及 libav。Wayland 用户还需要 python3-gi、gir1.2-gstreamer-1.0、gstreamer1.0-pipewire 及所在桌面的 xdg-desktop-portal 后端，以便从系统选择器授权。服务端包附带 `simba-media`，实际可用编码器取决于 SoC 和板级插件；客户端需对应 H.264 解码器以及 RTP depayloader。

Windows 便携包自带原生 RDP 查看器。使用独立 H.264 视频模式时，请另装 GStreamer x86_64 运行时、RTP 和 H.264 解码插件，并将其 `bin` 目录加入当前用户的 `PATH` 后重新打开客户端。可用 `gst-inspect-1.0 rtpstreamdepay` 和 `gst-inspect-1.0 avdec_h264` 检查插件。

### 注册厂商网卡或封装线束

对于不带 Simba USB 描述符的厂商 gadget，或两只网卡永久封装为点对点连接的专用线束，Linux 管理员可在该接口仍连接时登记本机物理路径。下例里的 `usb0` 应换成实际接口名。必须确认网线不会改接共享交换机；授权依据是这根受控线束的物理所有权。普通随手拿来的 USB 网卡继续按 LAN 处理。

```sh
sudo /usr/lib/simba-server/link/dedicated-link register server usb0
sudo systemctl enable --now simba-direct-server@usb0.service
```

Linux 电脑使用同样的命令，把 `server` 换成 `client`。每次枚举会校验注册的 USB 设备路径、VID/PID 和可用序列号，或校验厂商 gadget 绑定的 UDC 及 Ethernet function，再为当前内核接口索引发放运行时标记。撤销时先 `systemctl disable simba-direct-server@usb0.service`，再运行 `dedicated-link forget server usb0`。
