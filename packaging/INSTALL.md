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

## 开机服务

安装服务端 Debian 包后，systemd 可在机器人桌面登录前启动 `simba-server.service`。已有的管理员禁用或屏蔽设置会保留。用 `systemctl is-enabled simba-server` 查看开机设置，`systemctl is-active simba-server` 查看当前是否运行。

已有远程桌面后端的 systemd Linux 机器也可从仓库根目录安装网关和设置工具。下面的脚本默认使用为本机编译的 `target/release/simba-server`。首次安装会启用并启动网关，更新正在使用的网关时可能短暂断开客户端。图形工具需要 Python 3.9 或更新版本、Tk 和桌面 polkit 认证代理。密钥环功能另需 PyGObject。

```sh
cargo build --locked --release -p simba-server
sudo scripts/install-server-systemd.sh
```

在机器人桌面以自己的普通账号打开应用菜单中的「Simba 机器人设置」，或在终端运行 `simba-server-settings`。需要系统权限的操作会弹出管理员认证框。

- **已有的服务**。在「开机服务」填入 ROS 或驱动的 `.service` 正式名称，点「启用并启动」或「取消开机启动」。网关默认填入 `simba-server.service`。开机状态和当前运行状态分别显示。
- **自己的脚本**。点「添加启动脚本…」，填写任务名、运行账号和可执行脚本的绝对路径，再点「添加并启用」。把所需的 ROS 环境、工作目录和启动参数写进脚本，并给所选账号读、执行权限。登记后生成 `simba-task-任务名.service`，随系统启动，以该普通账号运行。停用开机启动会保留服务文件。

## 远程管理开机服务

1. 在机器人的远程桌面打开「Simba 机器人设置」，点「授权客户端…」。输入允许管理的服务名称，多个名称用空格分隔。通过管理员认证后点「经桌面剪贴板发送」，保持窗口打开。
2. 在两分钟内打开电脑上**内嵌查看器**工具栏的 **Startup units**，点 **Attach**。开启文本剪贴板共享后，授权码会通过当前 RDP 会话填入。关闭了共享，或在机器人本机操作时，可手动输入 **One-use unit ticket**。如已选共享目录、动态分辨率或外部查看器，先关闭相应选项再连接。
3. 每行显示一个服务及其运行状态。用 **At boot** 开关设置下次开机是否启动。当前运行中的任务会继续执行。配置了 `Also=`、会连带更改其他服务的启动项，须在机器人端操作。点刷新图标可重新读取状态。

这份授权只允许当前这一条已认证的桌面 QUIC 连接管理所选服务的开机开关。点 **End control**、断开查看器或在机器人端点「撤销授权」都能结束控制。每次授权最长 30 分钟，下次连接要重新取码。

## 本地桌面和密钥环

后台 ROS 任务和 Simba 网关可以在桌面登录前运行。需要机器人开机后直接显示本地桌面时，在「Simba 机器人设置」的「桌面登录」页填入专用普通账号，再点「启用自动登录」。设置在图形登录服务下次启动时生效。机器人的系统账号和远程桌面登录仍沿用原有认证。启用后，能接触机载屏幕和键盘的人即可使用该账号。

| 显示管理器 | 配置范围 |
| --- | --- |
| GDM | Ubuntu 通常使用 `/etc/gdm3/custom.conf`。工具保留原配置以便撤销，已有管理员配置的自动或定时登录请在原处维护。[GNOME 配置说明](https://help.gnome.org/system-admin-guide/login-automatic.html) |
| SDDM | 选择已装在系统默认 X11 或 Wayland 会话目录中的桌面。只在启动图形服务时自动登录，主动注销后回到登录界面。[SDDM 配置说明](https://github.com/sddm/sddm/blob/develop/data/man/sddm.conf.rst.in) |
| LightDM | 自动登录仅用于本地 `seat0`。工具通过单独的配置文件设定账号。[LightDM 座席配置](https://github.com/ubuntu/lightdm/blob/main/data/lightdm.conf) |

自动登录仍需通过发行版的本地 PAM 策略。例如 Arch 的 LightDM 要求专用账号属于 `autologin` 组。[Arch 的 LightDM 配置](https://wiki.archlinux.org/title/LightDM#Enabling_autologin)

点「撤销自动登录」可恢复工具写入前的配置。如果管理员后来改过同一文件，工具会保留现场并提示核对。恢复记录保存在 `/var/lib/simba-server-settings/autologin/state.json`，其中 `before` 是写入前的文件内容。已经运行的图形桌面会保留到注销或重启。

自动登录时没有输入账号密码，应用首次访问受保护的密钥环时可能提示解锁。请以需要使用密钥环的账号打开设置工具。如需让专用机器人无人值守地读取 GNOME 登录密钥环，在「密钥环」页点「设置免密…」。如果已有登录密钥环，在系统原生对话框输入旧密码，将新密码留空并确认。当前账号还没有登录密钥环时，确认后会创建一个免密登录密钥环。免密后，已有和新写入的秘密都会以明文保存在该账号的密钥环文件中。要恢复保护，点「设置密码…」并设回非空密码。

使用 KDE 钱包时，工具会打开 KWallet 的原生改密窗口，无法读取钱包是否免密。密码型钱包可在该窗口中留空或设回非空密码，GPG 钱包的解锁由对应密钥的口令控制。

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
