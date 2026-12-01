# 安装与发行

Linux 客户端和服务端分别打包，可以仅安装一端。在对应硬件架构的 Ubuntu 24.04 上执行下面的一条命令，APT 会解析桌面运行库。客户端登录后由 XDG Autostart 启动原生设备浏览器。在桌面的“启动应用”设置里可以关闭它。服务端以 systemd 动态用户运行，设备身份和已授权电脑保存在 `/var/lib/simba-connect`。

```sh
sudo apt install ./simba-client_0.1.0_amd64.deb
sudo apt install ./simba-server_0.1.0_arm64.deb
```

在初装的专用 Ubuntu SBC 上，运行 `sudo simba-setup --usb auto --apply` 可一次安装 Xfce、配置 PAM/Xorg 会话、开启开机服务与专用 NCM 网卡。`simba-setup` 默认仅预览；省略 `--usb auto` 可使用局域网、主动桥或 USB4。现有 RDP 部署使用单独后端配置命令。

在 SBC 选择系统远程桌面后端。例如，在专用机器人镜像中安装发行版的 `xrdp`、`xorgxrdp` 及桌面环境，运行 `sudo simba-session setup-xrdp --apply`，按提示重启后端。GNOME 登录、锁屏、显示模式和端口隔离见服务端包自带的 `/usr/share/doc/simba-server/SESSIONS.md`。运行 `simba-session doctor` 和 `systemctl status simba-server` 检查后端及网关。在需要开放系统防火墙的局域网接口上，允许入站 UDP 47918，以及使用 mDNS 时的 UDP 5353。仅发布预计覆盖的本地网络。

## Flatpak 客户端

发行仓库先提供源码。电脑上可以从源码构建 `.flatpak` 并安装到当前账户。机器人仍按上文安装服务端。下面以 x86_64 为例，构建需要 Cargo、Python 3、Flatpak 和 `flatpak-builder`。首次构建会下载 SDK、Rust 工具链和锁定版本的依赖。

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

在目标架构的 Ubuntu 24.04 构建机安装 Rust stable、Python 3.11+、`binutils`、`dpkg`，以及 `pkg-config freerdp3-dev libwayland-dev libxkbcommon-dev libudev-dev`。仓库自带的构建工作流覆盖 AMD64 和 ARM64 原生 runner。单独用 `--role server` 或 `--role client` 可减少构建量。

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

Linux 电脑使用同样的命令，把 `server` 换成 `client`。每次枚举会校验注册的 USB 设备路径、VID/PID 和可用序列号，或校验厂商 gadget 绑定的 UDC 及 Ethernet function，再为当前内核接口索引发放运行时标记。撤销时先 `systemctl disable simba-direct-server@usb0.service`，再运行 `dedicated-link forget server usb0`。在 SBC 上可用 `sudo simba-server --state-dir /var/lib/simba-connect fingerprint` 读取正在使用的设备指纹。
