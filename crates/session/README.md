# 机器人上的图形会话

`simba-session` 管理 SBC 本机的远程桌面后端和显示输出。一个 SBC 同时选用一个 RDP 后端，broker 始终转发到 `127.0.0.1:3389`。设备配对完成后，后端仍使用自己的账户验证。下列配置面向专用机器人或独立 xrdp 实例。

## Xorg 虚拟桌面

在 Debian/Ubuntu 上安装发行版的 `xrdp`、`xorgxrdp` 和一个支持 X11 的桌面，例如 `xfce4`。部分发行版在安装软件包时会立即启动服务。先在网络边界封闭外部 RDP 3389，或在制作离线镜像时配置好后端再启动。首次配置一个新的后端时执行：

```sh
simba-session setup-xrdp
sudo simba-session setup-xrdp --apply
sudo systemctl enable --now xrdp-sesman.service xrdp.service
simba-session doctor
```

已经运行的实例需要在维护窗口重启两个服务并再次检查监听地址。配置工具保留原有 TLS 证书路径、PAM 与 Xorg 启动参数，保存原文件到 `/etc/xrdp/simba-backup-*`。它将桌面限定为本机 xorgxrdp，移除发行版示例中的通用 RDP/VNC 转发入口。xrdp 服务用户须能读取已配置的 TLS 私钥。用 `ss -lnt` 确认 3389 仅由 `127.0.0.1` 监听，老版本 sesman 的 TCP 3350 也须绑定回环。更换后端前停用旧服务。

登录界面由 xrdp 提供。sesman 经 PAM 创建独立 Xorg 桌面，注销会退出桌面，断开客户端则保留应用。在同一账户、相同色深下重连，检查原先打开的应用和显示号。安装发行版 Xfce 会话后可使用 `sudo simba-session setup-xrdp --desktop xfce --apply` 选定 `startxfce4`。系统配置器验证会话入口，sesman 在经系统账户认证后启动它。

xrdp 的音频通过原生 RDP 音频通道传输。在目标镜像安装发行版的 `pipewire-module-xrdp` 或其同名源项目的拆分包，检查用户桌面执行了 `pipewire-xrdp.desktop` 的 XDG 自动启动项。需要协商客户端播放或采集，且桌面会话中能看到 xrdp 的音频节点。应以远端播放测试音和按需录音实测通道方向。[xrdp](https://github.com/neutrinolabs/xrdp) · [PipeWire xrdp 模块](https://github.com/neutrinolabs/pipewire-module-xrdp)

## KDE 独立登录

KDE 沿用 xrdp 登录与 sesman 的系统 PAM 栈。为远程桌面准备单独的系统账户，安装与该账户匹配的完整 Plasma 桌面及屏幕锁组件。选定后端时执行以下一项，再按上一节应用服务配置。

- `sudo simba-session setup-xrdp --desktop plasma-x11 --apply` 选择原生 Plasma X11。配置器检查已安装的 Xsession 文件及 `startplasma-x11` 可执行文件。sesman 使用发行版入口启动桌面。
- `sudo simba-session setup-xrdp --desktop plasma-wayland-nested --apply` 选择嵌套 Plasma Wayland。需要安装完整的 `startplasma-wayland`、带有 X11 窗口后端的 KWin、systemd 用户管理器，以及注册 logind 会话的 PAM 模块。sesman 创建 Xorg 虚拟显示器，KWin 在这个显示器中渲染；新应用可以连接 KWin 的原生 Wayland socket。远程账户已存在其他图形会话时，启动器会报告冲突。桌面生命周期由 Plasma 的登录入口和 sesman 管理。[KWin 后端选择](https://github.com/KDE/kwin/blob/master/src/main_wayland.cpp) · [Plasma 会话启动](https://github.com/KDE/plasma-workspace/tree/master/startkde)

嵌套方案的键鼠、锁屏、桌面注销和断线重连仍需用目标镜像验收。这条路径提供独立的 KDE 桌面；机载屏上运行的 SDDM greeter 属于另一个座席。

Ubuntu 24.04 Noble 的原生 Plasma X11 桌面已通过独立登录与断线恢复验收。来宾安装了 `plasma-desktop`、`plasma-workspace`、`kwin-x11`、`konsole`、`xrdp` 和 `xorgxrdp`。使用 `simba-session setup-xrdp --desktop plasma-x11 --apply` 后，在已验证身份的 Simba 网关上运行原生 FreeRDP 客户端。系统 PAM 登录成功，logind 会话类型为 `x11`。远程键盘启动 Konsole 并写入标记；关闭网络连接后重新登录，可看到原标记和 Plasma 面板，Xorg、KWin、Konsole 和终端 shell 的 PID 保持一致。实测为 Plasma Workspace 5.27.12、KWin 5.27.11、xrdp 0.9.24、xorgxrdp 0.9.19。

在 Arch 的 KVM 来宾中，xrdp/xorgxrdp 0.10.4 经已验证的 Simba 隧道完成 PAM 登录，启动虚拟 Xorg 并进入 Plasma 6.8.3 的嵌套启动器。该版 KWin 要求父 X server 提供 DRI3 1.2 或更新版本。来宾采用 bochs-drm 软件显示，缺少 DRM render 节点，KWin 在启动时退出。采用此路径的板卡需要在实际的 xorgxrdp 会话中验证 DRI3，以及 KWin 启动、锁屏和重连。可检查用户的 `.xorgxrdp.*.log` 和本次登录的 KWin 日志。已停止随发行版提供 Plasma X11 会话的版本也不能选用 `plasma-x11`。

## GNOME Wayland 独立登录

依赖 GDM、GNOME Remote Desktop 47 或更新版、兼容的 Mutter，以及支持 RDP Server Redirection 的原生客户端。GNOME 47 引入远程登录会话持久化。该路径提供无头 GDM 登录和独立用户桌面。GNOME 在物理座席上提供的桌面共享具有单独的锁屏行为。[GNOME 配置](https://github.com/GNOME/gnome-remote-desktop/blob/main/docs/configuration.md) · [版本记录](https://github.com/GNOME/gnome-remote-desktop/blob/main/NEWS)

1. 安装并启用 GDM，在更新到发行版的安全修订版本后选用 GNOME 桌面。按照上游指引生成 GDM 远程登录服务可读取的证书与私钥。[GNOME TLS 配置](https://github.com/GNOME/gnome-remote-desktop/blob/main/docs/configuration.md)
2. 让系统防火墙持久包含 `simba-session rdp-firewall` 输出的 nftables 表，并在启动 RDP 前加载规则。系统服务可能监听通配地址，需要过滤来自非回环接口的 IPv4 和 IPv6 3389 访问。标准 nftables 系统可将输出放在管理员的 include 文件中，再通过现有防火墙流程加载。确保 nftables 单元先于 `gnome-remote-desktop.service` 生效，并在网络策略重载时保留此表。broker 和 GNOME 需要位于相同网络命名空间。
3. 执行 `sudo simba-session setup-gnome /absolute/cert.pem /absolute/key.pem`。它检查已生效的过滤规则，锁定后端端口，通过系统级 `grdctl` 注册专用服务身份 `simba-gdm-gate`。随机密钥仅允许 root 读取，systemd 的 `LoadCredential` 将其提供给网关。客户端验证机器人身份并获准访问后，通过加密连接取得该服务凭据以打开登录屏幕，用户在 GDM 输入自己的系统账户密码。切回 xrdp 时移除 `/etc/systemd/system/simba-server.service.d/gdm-gate.conf`，运行 `systemctl daemon-reload` 并重启网关。
4. 从另一台设备验证 3389 无法直接连通，经 broker 登录、启动应用、断开、重连并确认回到原会话。RDP 的登录重定向需要仍通过原设备的受认证隧道。这个组合需要按目标 GNOME 和客户端版本验收。

## 固定分辨率和热切换

在具体目标桌面的终端中运行下列命令。会话上下文由当前 UID、`DISPLAY` 或 `SWAYSOCK` 决定。每项操作向 SBC 的显示系统提交配置。客户端窗口大小另行设置。

```sh
simba-session display list
simba-session display create
simba-session display switch HDMI-A-1 HEADLESS-2 1920x1080
simba-session display fixed HEADLESS-2 1280x720
simba-session display switch HEADLESS-2 HDMI-A-1 1920x1080
```

以本机列出的输出名代入示例。Sway 的 `create` 需要能创建虚拟输出的后端；在受管镜像中可给运行 Sway 的会话配置合适的 headless backend。Xorg 需要驱动已提供的连接器和模式，例如 xorgxrdp 的虚拟输出或板卡支持的虚拟连接器。已运行的 Xwayland 不能代替 Wayland 合成器管理系统输出。GNOME Wayland 的 `list/fixed/switch` 使用 Mutter DisplayConfig 的事务 API，支持一个源输出及一个已暴露的目标连接器。需要发行版的 Python GObject 绑定。两侧输出由合成器以一次配置切换，优先选择接近 60 Hz 的已公布模式。受管的无头 GNOME/Mutter 可在合成器启动时提供 `--virtual-monitor=1920x1080`。KWin Wayland 使用 kscreen-doctor 读取连接器、固定模式以及在一笔事务中切换输出，可切换合成器已经提供的虚拟连接器或可用的 EVDI 连接器。[KScreen 命令接口](https://github.com/KDE/libkscreen/blob/master/src/doctor/main.cpp) 客户端可在发起 RDP 连接时请求固定桌面尺寸，禁止动态缩放请求可避免窗口拖动改变该尺寸。

`switch` 先配置目的输出，回读确认实际分辨率，随后关闭指定的源输出。操作失败会尝试还原受影响的输出。恢复源输出失败时会保留已启动的目标。切换由会话内文件锁串行化；合成器或系统重启后，需要在桌面的显示配置中保存首选输出模式。物理 HDMI 拔插、显示驱动硬编码、合成器崩溃和多种旋转/缩放拓扑需要在目标板卡单独验证。


### GNOME 用户的固定虚拟输出

在受管 GNOME Shell 的桌面终端运行 `simba-session display provision 1920x1080`。它检查正在使用的 systemd 用户单元、原有启动命令及 Shell 的参数支持，写入该实例的 drop-in。最多可指定四个尺寸，每个尺寸创建一个独立的 `Meta-*` 输出。重新登录后由 Mutter 原生提供这些输出，通过 `display list` 确认具体名称，再运行 `display switch`。使用 `simba-session display unprovision` 并重新登录可撤销配置。当前支持常见 GNOME/Ubuntu 单元；定制 Shell 命令需由镜像维护者在原配置中添加上游参数。独立测试中，Mutter 51.1 对基于屏幕录制接口的临时输出切换出现异常退出，交付版本只使用预置的 Mutter 虚拟输出。

### EVDI 外接显示适配

对于预装 EVDI 的镜像，`simba-session evdi /dev/dri/cardN 1920x1080` 在前台保持一个指定的虚拟连接器，并支持 `1280x720` 或 `1920x1080` 两种 60 Hz EDID。由镜像维护者预建独立 EVDI 设备，安装匹配的内核模块与 libevdi 1.14/1.15，为运行用户分配该设备权限。N 取机器人自己的专用卡编号。程序检查驱动、连接状态并锁定节点，然后调用 libevdi，在 sysfs 回读正确的 EDID 后打印连接器。桌面是否选用这个 DRM 设备需要在该板卡组合上确认。[EVDI](https://github.com/DisplayLink/evdi)

保持该进程运行，在另一个终端用 `display list` 确认合成器使用的输出名称，再用 `display switch` 切换。切回物理输出后才结束保持进程。可用 `systemd-run --user --unit=simba-evdi --collect /usr/bin/simba-session evdi /dev/dri/cardN 1920x1080` 将保持进程与终端生命周期分离。用户会话之前就需要输出时，应在选定镜像中用独立服务账户及最低设备权限启动该命令。该程序只为显示子系统提供输出，不通过网络导出原始显存。

## 验证记录

隔离的 Sway 1.12 实例已实测创建虚拟输出，从 1280×720 切至 1920×1080 并回读活动输出；Mutter 51.1 的两个合成器虚拟输出已通过独立会话总线验证来回切换；Xvfb 已验证 RandR 模式发现和固定。在隔离 KVM 来宾中加载上游 EVDI 1.15.1 内核模块并使用对应 libevdi，两种固定输出均已完成连接、内核 EDID/模式回读和释放后断开状态校验。两份 EDID 也通过 edid-decode 校验。相同来宾中，Xorg modesetting 将 EVDI 连接器枚举为活动的 `DVI-I-1`，在该桌面调用 `display fixed` 实测得到 1920×1080。可在专用测试机上以 `tests/evdi-connector.sh /dev/dri/cardN` 复验连接器生命周期。目标板卡的 BSP 和显示合成器组合仍需现场验收。xrdp 配置迁移在上游 v0.9.24、v0.10.4 和开发版模板上验证了幂等性。上述测试未接管宿主桌面。单元测试覆盖部分失败回滚、错误模式、锁定 xrdp 目的地址和保留发行版 sesman 配置。板上实测仍需覆盖独立 PAM 登录、断线后的原应用进程、物理 HDMI 热插拔、音频及跨平台客户端重定向。

Ubuntu 24.04 Noble x86_64 的隔离 KVM 验收还覆盖了完整的 PAM 生命周期。通过实际的 `simba-server` 和已钉住设备指纹的 `simba-client tunnel` 连接发行版 xrdp 0.9.24 / xorgxrdp 0.9.19。第一次错误密码被 PAM 拒绝，随后正确登录产生 Xorg 桌面及 xterm。关闭原生 FreeRDP 3 查看器后，两个进程都继续运行。重新连接保留了同一个 sesman 会话、Xorg、xterm 和实际桌面画面。本次来宾使用 xterm 作为桌面测试程序。Xfce 全套桌面、板上负载及音频需要分别验收。

在另一台隔离 KVM 来宾中实测了 Arch Linux 的 GDM 51.2、GNOME Remote Desktop 51.1、Shell 51.1 和 FreeRDP 3.33.1。通过 `simba-client connect` 连接已验证的 Simba 网关，使用系统服务凭据打开可交互的 GDM 选择账户画面，输入测试用户密码后，GDM 的 PAM 打开普通用户会话。服务端执行两次 RDP 重定向，客户端经同一网关显示 Wayland 桌面。在桌面通过键盘启动 GNOME Console 并写入标记。关闭查看器，重新启动客户端并在新的 GDM 登录画面验证同一账户，原标记仍显示；logind 会话、GNOME Shell、终端及其 shell 的 PID 均保持一致。本次使用软件图形渲染，分辨率为 1280×720，关闭了音频和剪贴板。这个结果覆盖远程独立登录和断线恢复，硬件编码与本地座席接管仍需分别验收。

复现时，在一次性 Ubuntu 来宾安装上述 xrdp 后端和 `xterm`，准备全新的普通账户 `simbarobot`。使用默认 `simba-session setup-xrdp --apply` 配置并启动后端。以 root 在来宾运行 `tests/observe-guest.sh`，将其输出流保存为测试主机可读的日志文件。启动指向来宾后端的 Simba 网关，使用该设备指纹及一次性密码文件执行：

```sh
python3 tests/pam-reconnect.py --gateway ROBOT:47918 --fingerprint VERIFIED_FINGERPRINT \
  --guest-log /path/to/guest.log --password-file /path/to/disposable-password
```

测试主机需要 FreeRDP 3 和 Xvfb。测试通过私有 X server 显示桌面，在已验证的 Simba 隧道内接受测试后端的自签名证书。

在私有 KWin Wayland 6.8.3 中，用 KScreen 6.8.3 验证了两个虚拟输出。先将 Virtual-0 固定为 1024×768，再切至 Virtual-1 的 1280×720，最后切回。每一步都独立通过 kscreen-doctor 的 JSON 回读确认目标活动、源已关闭。
