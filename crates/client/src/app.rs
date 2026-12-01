use crate::desktop::{self, Screen, Session};
use crate::interface::{self as ui, Icon};
use crate::{
    peers::{self, Approval, Target},
    pins::Pins,
    viewer,
};
use anyhow::{bail, Result};
use clap::{Args, Parser, Subcommand};
use iced::{
    widget::{
        button, checkbox, column, container, responsive, row, rule, scrollable, text, text_input,
        Column, Space,
    },
    Alignment, Element, Font, Length, Subscription, Task,
};
use simba_link::Peer;
use simba_transport::{
    client,
    identity::{state_dir, ClientIdentity},
};
use std::sync::Arc;
use std::{
    fmt,
    net::SocketAddr,
    path::PathBuf,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

#[derive(Parser)]
#[command(
    version,
    about = "Discover and connect to Simba robot desktops. Launch without arguments for the native device browser."
)]
struct CommandLine {
    #[command(subcommand)]
    command: Option<Action>,
}

#[derive(Subcommand)]
enum Action {
    /// Open the native device browser. Watches USB links while open.
    Gui,
    /// Configure the current user's native login item.
    #[cfg(any(windows, target_os = "macos"))]
    Autostart {
        #[arg(value_enum)]
        setting: crate::startup::Setting,
    },
    /// Discover USB and LAN robots.
    #[command(alias = "devices")]
    Discover {
        #[arg(long)]
        json: bool,
        #[arg(long, default_value_t=2, value_parser=clap::value_parser!(u64).range(1..=60))]
        seconds: u64,
    },
    /// Print the local client identity for a robot's allow-client command.
    Identity,
    /// Show local interfaces and direct-link eligibility.
    Doctor,
    /// Inspect a robot's presented TLS SHA-256 fingerprint.
    Fingerprint { target: String },
    /// Remove a verified robot identity and its endpoint associations.
    Forget { fingerprint: String },
    /// Authenticate the robot and open its native desktop viewer.
    Connect {
        #[command(flatten)]
        robot: Robot,
        /// Optional RDP username. The native viewer prompts for the password.
        #[arg(long)]
        user: Option<String>,
        /// Read one line of RDP password from a pipe (requires --user).
        #[arg(long, requires = "user")]
        password_stdin: bool,
        /// Explicitly share one local directory with the logged-in desktop.
        #[arg(long)]
        share: Option<PathBuf>,
        #[arg(long, default_value = "1920x1080")]
        size: String,
        #[arg(long)]
        dynamic_resolution: bool,
        #[arg(long)]
        no_audio: bool,
        #[arg(long)]
        no_clipboard: bool,
    },
    /// Print a localhost RDP endpoint and keep it available until interrupted.
    Tunnel {
        #[command(flatten)]
        robot: Robot,
    },
}

#[derive(Args)]
struct Robot {
    /// IP, host, or host:port (the default UDP port is 47918).
    target: String,
    /// The SHA-256 fingerprint verified on the robot.
    #[arg(long)]
    trust: Option<String>,
}

pub fn run() -> Result<()> {
    let action = CommandLine::parse().command.unwrap_or(Action::Gui);
    if matches!(action, Action::Gui) {
        return iced::application(App::new, App::update, App::view)
            .title("Simba Connect")
            .window(iced::window::Settings {
                size: iced::Size::new(840., 620.),
                min_size: Some(iced::Size::new(390., 340.)),
                #[cfg(target_os = "linux")]
                platform_specific: iced::window::settings::PlatformSpecific {
                    application_id: std::env::var("FLATPAK_ID")
                        .unwrap_or_else(|_| "simba-client".into()),
                    ..Default::default()
                },
                ..Default::default()
            })
            .theme(ui::theme())
            .subscription(App::subscription)
            .run()
            .map_err(|e| anyhow::anyhow!("{e}"));
    }
    tokio::runtime::Runtime::new()?.block_on(cli(action))
}

async fn approved(robot: Robot) -> Result<client::Connection> {
    let target = peers::resolve(&robot.target).await?;
    match peers::prepare(&target, robot.trust.as_deref()).await? {
        Approval::Ready(connection) => Ok(connection),
        Approval::Confirm(pin) => bail!("new LAN robot. Compare its fingerprint with the robot gateway’s startup log. If it matches, retry with --trust {pin}"),
    }
}

async fn cli(action: Action) -> Result<()> {
    match action {
        Action::Gui => unreachable!(),
        #[cfg(any(windows, target_os = "macos"))]
        Action::Autostart { setting } => {
            let on = crate::startup::registration(Some(setting))?;
            println!("{}", if on { "enabled" } else { "disabled" });
        }
        Action::Doctor => {
            for line in simba_link::diagnostics()? {
                println!("{line}");
            }
        }
        Action::Identity => println!("{}", ClientIdentity::load(&state_dir()?)?.fingerprint()),
        Action::Forget { fingerprint } => Pins::open()?.forget(&fingerprint)?,
        Action::Fingerprint { target } => {
            let target = peers::resolve(&target).await?;
            println!(
                "{}",
                client::connect(target.addr, None).await?.fingerprint()
            );
        }
        Action::Discover { json, seconds } => {
            let peers = peers::scan(Duration::from_secs(seconds)).await?;
            if json {
                let rows: Vec<_> = peers.iter().map(|p| serde_json::json!({"name":p.name,"id":p.id,"address":p.addr,"direct":p.direct})).collect();
                println!("{}", serde_json::to_string_pretty(&rows)?);
            } else {
                for p in peers {
                    println!(
                        "{}\t{}\t{}",
                        if p.direct { "USB" } else { "LAN" },
                        p.addr,
                        p.name
                    );
                }
            }
        }
        Action::Tunnel { robot } => viewer::tunnel(approved(robot).await?).await?,
        Action::Connect {
            robot,
            user,
            password_stdin,
            share,
            size,
            dynamic_resolution,
            no_audio,
            no_clipboard,
        } => {
            let options = viewer::Options {
                user: user.unwrap_or_default(),
                share,
                size: Some(viewer::resolution(&size)?),
                dynamic: dynamic_resolution,
                no_audio,
                no_clipboard,
            };
            let connection = approved(robot).await?;
            let mut secret = None;
            if password_stdin {
                use std::io::{BufRead, IsTerminal};
                anyhow::ensure!(!std::io::stdin().is_terminal(), "--password-stdin requires a pipe, so the password is never echoed on the terminal");
                let mut line = Zeroizing::new(String::new());
                std::io::stdin().lock().read_line(&mut line)?;
                while line.ends_with(['\n', '\r']) {
                    line.pop();
                }
                secret = Some(line);
            }
            viewer::run(connection, options, secret).await?;
        }
    }
    Ok(())
}

type UiResult<T> = std::result::Result<T, String>;

#[derive(Clone)]
enum Message {
    Refresh,
    AddressFocus,
    Back,
    FocusField(bool),
    Scanned(UiResult<Vec<Peer>>),
    Manual(String),
    OpenManual,
    Open(Target),
    Resolved(UiResult<Target>),
    Checked(Target, UiResult<Handshake>),
    Approve,
    Cancel,
    User(String),
    Password(Zeroizing<String>),
    Share(String),
    Size(String),
    Dynamic(bool),
    Audio(bool),
    Clipboard(bool),
    ToggleOptions,
    #[cfg(any(windows, target_os = "macos"))]
    LoginStart(bool),
    #[cfg(any(windows, target_os = "macos"))]
    Registered(UiResult<bool>),
    External(bool),
    Renderer(bool),
    Embedded(UiResult<Arc<Session>>),
    VideoStarted(Arc<Session>, UiResult<Arc<simba_media::Receiver>>),
    Desktop(desktop::Action),
    UnitResult(Arc<Session>, u64, crate::units::Action),
    DisplayResult(Arc<Session>, crate::displays::Action),
    LocalClipboard(Arc<Session>, u64, Option<String>),
    SessionEnded(UiResult<()>),
}
impl fmt::Debug for Message {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Iced's diagnostic stream must never contain typed login credentials.
        write!(f, "Message({:?})", std::mem::discriminant(self))
    }
}

#[derive(Clone)]
enum Handshake {
    Ready(client::Connection),
    Review(String),
}

struct App {
    nearby: Vec<Peer>,
    desktop: Option<Screen>,
    external: bool,
    gpu: bool,
    connected_usb: Option<SocketAddr>,
    automatic: bool,
    next_usb_attempt: Option<Instant>,
    missing_scans: u8,
    scan_running: bool,
    in_session: bool,
    reviewing: Option<(Target, String)>,
    manual: String,
    user: String,
    password: Zeroizing<String>,
    share: String,
    size: String,
    dynamic: bool,
    audio: bool,
    clipboard: bool,
    show_options: bool,
    #[cfg(any(windows, target_os = "macos"))]
    login_start: Option<bool>,
    status: Status,
}

#[derive(Default)]
enum Status {
    #[default]
    Idle,
    Info(String),
    DiscoveryError(String),
    Error(String),
}

impl Status {
    fn message(&self) -> &str {
        match self {
            Self::Idle => "",
            Self::Info(s) | Self::DiscoveryError(s) | Self::Error(s) => s,
        }
    }

    fn session_ended(result: UiResult<()>) -> Self {
        match result {
            Ok(()) => Self::Info("Desktop session closed".into()),
            Err(reason) => Self::Error(reason),
        }
    }
}

fn displayed<T>(result: Result<T>) -> UiResult<T> {
    result.map_err(|error| format!("{error:#}"))
}

impl App {
    fn new() -> (Self, Task<Message>) {
        let state = Self {
            nearby: Vec::new(),
            desktop: None,
            external: false,
            gpu: false,
            connected_usb: None,
            automatic: false,
            next_usb_attempt: None,
            missing_scans: 0,
            scan_running: true,
            in_session: false,
            reviewing: None,
            manual: String::new(),
            user: String::new(),
            password: Zeroizing::default(),
            share: String::new(),
            size: "1920x1080".into(),
            dynamic: false,
            audio: true,
            clipboard: true,
            show_options: false,
            #[cfg(any(windows, target_os = "macos"))]
            login_start: None,
            status: Status::Idle,
        };
        (
            state,
            Task::batch([
                Self::scan(),
                #[cfg(any(windows, target_os = "macos"))]
                Self::registration(None),
                iced::system::information()
                    .map(|i| Message::Renderer(i.graphics_backend != "tiny-skia")),
            ]),
        )
    }

    fn subscription(&self) -> Subscription<Message> {
        let scan = iced::time::every(Duration::from_secs(4)).map(|_| Message::Refresh);
        if self.desktop.is_some() {
            return Subscription::batch([scan, Screen::subscription().map(Message::Desktop)]);
        }
        let keys = iced::event::listen_with(|event, _, _| {
            use iced::keyboard::{key::Named, Event, Key};
            let iced::Event::Keyboard(Event::KeyPressed {
                key,
                modifiers,
                repeat: false,
                ..
            }) = event
            else {
                return None;
            };
            match key.as_ref() {
                Key::Character("l") if modifiers.command() => Some(Message::AddressFocus),
                Key::Character(",") if modifiers.command() => Some(Message::ToggleOptions),
                Key::Named(Named::F5) => Some(Message::Refresh),
                Key::Named(Named::Escape) => Some(Message::Back),
                Key::Named(Named::Tab) => Some(Message::FocusField(modifiers.shift())),
                _ => None,
            }
        });
        Subscription::batch([scan, keys])
    }

    fn scan() -> Task<Message> {
        Task::perform(
            async { displayed(peers::scan(Duration::from_millis(1300)).await) },
            Message::Scanned,
        )
    }

    fn begin(&mut self, target: Target, pin: Option<String>) -> Task<Message> {
        self.automatic = self.connected_usb == Some(target.addr);
        self.in_session = true;
        self.status = Status::Info(format!("Connecting to {}…", target.name));
        Task::perform(
            async move {
                let result =
                    peers::prepare(&target, pin.as_deref())
                        .await
                        .map(|result| match result {
                            Approval::Ready(c) => Handshake::Ready(c),
                            Approval::Confirm(pin) => Handshake::Review(pin),
                        });
                (target, displayed(result))
            },
            |(target, result)| Message::Checked(target, result),
        )
    }

    #[cfg(any(windows, target_os = "macos"))]
    fn registration(setting: Option<crate::startup::Setting>) -> Task<Message> {
        Task::perform(
            async move {
                displayed(
                    async {
                        tokio::task::spawn_blocking(move || crate::startup::registration(setting))
                            .await?
                    }
                    .await,
                )
            },
            Message::Registered,
        )
    }

    fn available(&self) -> bool {
        !self.in_session && self.reviewing.is_none()
    }

    fn retry_direct(&mut self) {
        // The USB interface can be ready several seconds before the RDP backend on a cold boot.
        if self.automatic {
            self.connected_usb = None;
            self.next_usb_attempt = Some(Instant::now() + Duration::from_secs(4));
        }
    }

    fn update(&mut self, msg: Message) -> Task<Message> {
        match msg {
            Message::Refresh if !self.scan_running => {
                self.scan_running = true;
                return Self::scan();
            }
            Message::Scanned(result) => {
                self.scan_running = false;
                match result {
                    Ok(peers) => {
                        self.nearby = peers;
                        if let Some(auto) = self.connected_usb {
                            if self.nearby.iter().any(|p| p.direct && p.addr == auto) {
                                self.missing_scans = 0;
                            } else {
                                self.missing_scans += 1;
                                if self.missing_scans >= 2 {
                                    self.connected_usb = None;
                                    self.missing_scans = 0;
                                }
                            }
                        }
                        if self.available()
                            && self.connected_usb.is_none()
                            && self.next_usb_attempt.is_none_or(|at| Instant::now() >= at)
                        {
                            let mut direct = self.nearby.iter().filter(|p| p.direct);
                            if let (Some(peer), None) = (direct.next(), direct.next()) {
                                let target = Target::from(peer);
                                self.connected_usb = Some(target.addr);
                                self.next_usb_attempt = None;
                                return self.begin(target, None);
                            }
                        }
                        if matches!(self.status, Status::DiscoveryError(_)) {
                            self.status = Status::Idle;
                        }
                    }
                    Err(err) => {
                        if self.available() {
                            self.status =
                                Status::DiscoveryError(format!("Discovery unavailable: {err}"));
                        }
                    }
                }
            }
            Message::Manual(value) => self.manual = value,
            Message::AddressFocus if self.reviewing.is_none() => {
                self.show_options = false;
                return iced::widget::operation::focus("robot-address");
            }
            Message::Back if self.reviewing.is_some() => return self.update(Message::Cancel),
            Message::Back => self.show_options = false,
            Message::FocusField(true) => return iced::widget::operation::focus_previous(),
            Message::FocusField(false) => return iced::widget::operation::focus_next(),
            Message::OpenManual if self.available() && !self.manual.trim().is_empty() => {
                self.in_session = true;
                let name = self.manual.clone();
                return Task::perform(
                    async move { displayed(peers::resolve(&name).await) },
                    Message::Resolved,
                );
            }
            Message::Open(target) if self.available() => return self.begin(target, None),
            Message::Resolved(Ok(target)) => return self.begin(target, None),
            Message::Resolved(Err(err)) => {
                self.in_session = false;
                self.status = Status::Error(err);
            }
            Message::Checked(target, Ok(Handshake::Review(pin))) => {
                self.in_session = false;
                self.status = Status::Idle;
                self.reviewing = Some((target, pin));
            }
            Message::Approve => {
                if let Some((target, pin)) = self.reviewing.take() {
                    return self.begin(target, Some(pin));
                }
            }
            Message::Cancel => {
                self.reviewing = None;
                self.status = Status::Info("Connection canceled".into());
            }
            Message::Checked(_, Err(err)) => {
                self.retry_direct();
                self.in_session = false;
                self.status = Status::Error(err);
            }
            Message::Checked(target, Ok(Handshake::Ready(conn))) => {
                self.status = Status::Info(format!("Desktop · {}", target.name));
                let options = viewer::Options {
                    user: self.user.clone(),
                    share: (!self.share.is_empty()).then(|| PathBuf::from(&self.share)),
                    size: Some(self.size.clone()),
                    dynamic: self.dynamic,
                    no_audio: !self.audio,
                    no_clipboard: !self.clipboard,
                };
                let password = std::mem::take(&mut self.password);
                let password = (!password.is_empty()).then_some(password);
                if !self.external
                    && !options.dynamic
                    && options.share.is_none()
                    && simba_presenter::available()
                {
                    return Task::perform(
                        async move {
                            displayed(
                                async {
                                    let mut route =
                                        viewer::Route::new(conn.clone(), options, password).await?;
                                    let desktop = route.start_embedded()?;
                                    Ok(Arc::new(Session {
                                        desktop,
                                        route,
                                        connection: conn,
                                    }))
                                }
                                .await,
                            )
                        },
                        Message::Embedded,
                    );
                }
                return Task::perform(
                    async move { displayed(viewer::run(conn, options, password).await) },
                    Message::SessionEnded,
                );
            }
            Message::SessionEnded(result) => {
                if result.is_err() {
                    self.retry_direct();
                }
                self.in_session = false;
                self.status = Status::session_ended(result);
            }
            Message::Renderer(gpu) => self.gpu = gpu,
            Message::External(value) => self.external = value,
            Message::Embedded(Ok(session)) => {
                self.desktop = Some(Screen::new(session, self.clipboard));
            }
            Message::Embedded(Err(error)) => {
                self.retry_direct();
                self.in_session = false;
                self.status = Status::Error(error);
            }
            Message::Desktop(desktop::Action::ClipboardPoll) => {
                if let Some(screen) = self.desktop.as_mut() {
                    if let Some((text, session, generation)) = screen.sync_clipboard() {
                        if let Some(text) = text {
                            return iced::clipboard::write(text);
                        }
                        return iced::clipboard::read()
                            .map(move |s| Message::LocalClipboard(session.clone(), generation, s));
                    }
                }
            }
            Message::LocalClipboard(session, generation, value) => {
                if let Some(screen) = self.desktop.as_mut() {
                    screen.offer_clipboard(session, generation, value);
                }
            }
            Message::Desktop(desktop::Action::Paste) if self.clipboard => {
                return iced::clipboard::read()
                    .map(|s| Message::Desktop(desktop::Action::PasteText(s)));
            }
            Message::Desktop(desktop::Action::Units(action)) => {
                if let Some(screen) = self.desktop.as_mut() {
                    let session = screen.session().clone();
                    let generation = screen.unit_generation;
                    return screen
                        .units(action)
                        .map(move |a| Message::UnitResult(session.clone(), generation, a));
                }
            }
            Message::UnitResult(session, generation, action) => {
                if let Some(screen) = self.desktop.as_mut().filter(|s| {
                    Arc::ptr_eq(s.session(), &session) && s.unit_generation == generation
                }) {
                    return screen
                        .units(action)
                        .map(move |a| Message::UnitResult(session.clone(), generation, a));
                }
            }
            Message::Desktop(desktop::Action::Display(action)) => {
                if let Some(screen) = self.desktop.as_mut() {
                    let session = screen.session().clone();
                    return screen
                        .displays(action)
                        .map(move |m| Message::DisplayResult(session.clone(), m));
                }
            }
            Message::DisplayResult(session, action) => {
                if let Some(screen) = self
                    .desktop
                    .as_mut()
                    .filter(|d| Arc::ptr_eq(d.session(), &session))
                {
                    return screen
                        .displays(action)
                        .map(move |m| Message::DisplayResult(session.clone(), m));
                }
            }
            Message::Desktop(desktop::Action::StartVideo) => {
                if let Some((session, ticket)) = self.desktop.as_mut().and_then(Screen::begin_video)
                {
                    return Task::perform(
                        async move {
                            let receiver = simba_media::Receiver::start(
                                session.connection.clone(),
                                ticket.trim(),
                            )
                            .await
                            .map(Arc::new);
                            (session, displayed(receiver))
                        },
                        |(s, r)| Message::VideoStarted(s, r),
                    );
                }
            }
            Message::VideoStarted(s, r) => {
                if let Some(screen) = self.desktop.as_mut() {
                    screen.finish_video(&s, r);
                }
            }
            Message::Desktop(action) => {
                if let Some(result) = self.desktop.as_mut().and_then(|d| d.update(action)) {
                    if result.is_err() {
                        self.retry_direct();
                    }
                    self.desktop = None;
                    self.in_session = false;
                    self.status = Status::session_ended(result);
                }
            }
            #[cfg(any(windows, target_os = "macos"))]
            Message::LoginStart(value) => {
                self.login_start = None;
                let setting = if value {
                    crate::startup::Setting::Enable
                } else {
                    crate::startup::Setting::Disable
                };
                return Self::registration(Some(setting));
            }
            #[cfg(any(windows, target_os = "macos"))]
            Message::Registered(result) => match result {
                Ok(on) => self.login_start = Some(on),
                Err(reason) => {
                    self.login_start = Some(false);
                    self.status = Status::Error(format!("Login item: {reason}"));
                }
            },
            Message::ToggleOptions if self.reviewing.is_none() => {
                self.show_options = !self.show_options
            }
            Message::User(s) => self.user = s,
            Message::Password(s) => self.password = s,
            Message::Share(s) => self.share = s,
            Message::Size(s) => self.size = s,
            Message::Dynamic(x) => self.dynamic = x,
            Message::Audio(x) => self.audio = x,
            Message::Clipboard(x) => self.clipboard = x,
            _ => {}
        }
        Task::none()
    }

    fn view(&self) -> Element<'_, Message> {
        if let Some(screen) = &self.desktop {
            return screen
                .view(self.status.message(), self.gpu)
                .map(Message::Desktop);
        }
        responsive(|size| self.browser(size.width < 630.)).into()
    }

    fn browser(&self, compact: bool) -> Element<'_, Message> {
        let brand = row![
            Icon::Mark.view(ui::RED, 27.),
            text("SIMBA").size(20).font(ui::BOLD),
            text("CONNECT")
                .size(15)
                .font(Font::MONOSPACE)
                .color(ui::MUTED),
        ]
        .spacing(7)
        .align_y(Alignment::Center);
        let settings = if self.show_options && self.reviewing.is_none() {
            ui::action(Icon::Back, "Back to devices", Some(Message::ToggleOptions))
        } else {
            ui::action(
                Icon::Settings,
                "Session settings",
                self.reviewing.is_none().then_some(Message::ToggleOptions),
            )
        };
        let header = row![brand, Space::new().width(Length::Fill), settings]
            .spacing(8)
            .align_y(Alignment::Center);

        let mut body = column![header, rule::horizontal(1)].spacing(20);
        if let Some((target, pin)) = &self.reviewing {
            body = body.push(self.review(target, pin));
        } else if self.show_options {
            body = body.push(self.settings());
        } else {
            let usb = self.nearby.iter().filter(|p| p.direct).count();
            let lan = self.nearby.len() - usb;
            let heading = column![
                text("Nearby robots")
                    .font(ui::BOLD)
                    .size(if compact { 32 } else { 46 }),
                row![
                    Icon::Usb.view(ui::MUTED, 18.),
                    ui::label("USB"),
                    text(format!("{usb:02}")).font(Font::MONOSPACE),
                    Space::new().width(14),
                    Icon::Lan.view(ui::MUTED, 18.),
                    ui::label("LAN"),
                    text(format!("{lan:02}")).font(Font::MONOSPACE),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            ]
            .spacing(12);
            let diagram = ui::topology(usb > 0, lan > 0, if compact { 116 } else { 164 });
            let hero: Element<'_, _> = if compact {
                column![heading, diagram].spacing(8).into()
            } else {
                row![container(heading).width(Length::Fill), diagram]
                    .align_y(Alignment::Center)
                    .into()
            };
            body = body
                .push(
                    container(hero)
                        .padding(if compact { 16 } else { 24 })
                        .width(Length::Fill)
                        .style(ui::panel),
                )
                .push(self.devices())
                .push(self.address());
        }

        if !self.status.message().is_empty() {
            let color = match self.status {
                Status::Error(_) | Status::DiscoveryError(_) => ui::RED,
                _ => ui::MUTED,
            };
            body = body.push(
                row![
                    container(Space::new().width(3).height(17))
                        .style(move |_| container::background(color)),
                    text(self.status.message()).size(14),
                ]
                .spacing(9),
            );
        }
        let body = container(body)
            .max_width(1080)
            .padding(if compact { 16 } else { 28 });
        scrollable(container(body).center_x(Length::Fill)).into()
    }

    fn devices(&self) -> Element<'_, Message> {
        let refresh = ui::tool(
            Icon::Refresh,
            "Refresh (F5)",
            (!self.scan_running).then_some(Message::Refresh),
        );
        let mut devices = column![row![
            ui::label(if self.scan_running {
                "SCANNING…"
            } else {
                "AUTO SCAN"
            }),
            Space::new().width(Length::Fill),
            refresh,
        ]
        .spacing(10)
        .align_y(Alignment::Center)]
        .spacing(8);
        if self.nearby.is_empty() {
            devices = devices.push(
                row![
                    Icon::Usb.view(ui::MUTED, 24.),
                    column![
                        text("No robots found").size(18).font(ui::BOLD),
                        text("Connect a USB data cable or enter a LAN address.")
                            .size(14)
                            .color(ui::MUTED),
                    ]
                    .spacing(3),
                ]
                .spacing(14)
                .align_y(Alignment::Center),
            );
        }
        for peer in &self.nearby {
            let (icon, link) = if peer.direct {
                (Icon::Usb, "USB")
            } else {
                (Icon::Lan, "LAN")
            };
            let open = self.available().then(|| Message::Open(Target::from(peer)));
            devices = devices.push(
                container(
                    row![
                        icon.view(ui::GREEN, 22.),
                        column![
                            text(&peer.name).size(17).font(ui::BOLD),
                            text(format!("{link}  ·  {}", peer.addr))
                                .font(Font::MONOSPACE)
                                .size(12)
                                .color(ui::MUTED),
                        ]
                        .spacing(3)
                        .width(Length::Fill),
                        ui::connect(open),
                    ]
                    .spacing(12)
                    .align_y(Alignment::Center),
                )
                .padding(12)
                .style(ui::panel),
            );
        }
        devices.into()
    }

    fn address(&self) -> Element<'_, Message> {
        let connect =
            (self.available() && !self.manual.trim().is_empty()).then_some(Message::OpenManual);
        let input = text_input("IP address or hostname", &self.manual)
            .id("robot-address")
            .on_input(Message::Manual)
            .on_submit_maybe(connect.clone())
            .padding(10)
            .size(16);
        column![
            rule::horizontal(1),
            ui::label("MANUAL CONNECTION"),
            row![input, ui::connect(connect)]
                .spacing(8)
                .align_y(Alignment::Center),
        ]
        .spacing(12)
        .into()
    }

    fn review<'a>(&self, target: &'a Target, pin: &'a str) -> Element<'a, Message> {
        let contents = column![
            ui::label("ROBOT IDENTITY"),
            text(format!("Trust {}?", target.name))
                .font(ui::BOLD)
                .size(28),
            text("Compare this SHA-256 fingerprint with the robot gateway’s startup log.").size(16),
            text(pin)
                .size(16)
                .font(Font::MONOSPACE)
                .wrapping(iced::widget::text::Wrapping::Glyph),
            row![
                button("Trust and connect")
                    .style(ui::primary)
                    .padding([9, 14])
                    .on_press(Message::Approve),
                button("Cancel")
                    .style(ui::secondary)
                    .padding([9, 14])
                    .on_press(Message::Cancel),
            ]
            .spacing(8),
        ]
        .spacing(15);
        container(contents)
            .width(Length::Fill)
            .padding(20)
            .style(ui::panel)
            .into()
    }

    fn settings(&self) -> Element<'_, Message> {
        let mut options = Column::new()
            .spacing(16)
            .push(text("Session settings").size(32).font(ui::BOLD))
            .push(
                checkbox(self.external)
                    .label("External FreeRDP viewer")
                    .on_toggle(Message::External),
            )
            .push(ui::label("OPTIONAL RDP CREDENTIALS"))
            .push(
                row![
                    text_input("Username", &self.user)
                        .on_input(Message::User)
                        .padding(8),
                    text_input("Password · this session", &self.password)
                        .secure(true)
                        .on_input(|s| Message::Password(Zeroizing::new(s)))
                        .padding(8),
                ]
                .spacing(8),
            )
            .push(
                text_input("Shared folder (optional)", &self.share)
                    .on_input(Message::Share)
                    .padding(8),
            )
            .push(
                row![
                    text("Resolution"),
                    text_input("1920x1080", &self.size)
                        .on_input(Message::Size)
                        .width(140)
                ]
                .spacing(12)
                .align_y(Alignment::Center),
            )
            .push(
                row![
                    checkbox(self.dynamic)
                        .label("Resize to window")
                        .on_toggle(Message::Dynamic),
                    checkbox(self.audio)
                        .label("Audio")
                        .on_toggle(Message::Audio),
                    checkbox(self.clipboard)
                        .label("Clipboard")
                        .on_toggle(Message::Clipboard),
                ]
                .spacing(16)
                .wrap(),
            );
        #[cfg(any(windows, target_os = "macos"))]
        if let Some(enabled) = self.login_start {
            options = options.push(
                checkbox(enabled)
                    .label("Start at login")
                    .on_toggle(Message::LoginStart),
            );
        }
        options = options.push(rule::horizontal(1));
        options.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cold_boot_usb_failure_retries_but_closing_the_viewer_does_not() {
        let (mut app, _) = App::new();
        let addr: SocketAddr = "[fe80::1%7]:47918".parse().unwrap();
        let peer = Peer {
            id: String::new(),
            name: "robot".into(),
            addr,
            direct: true,
        };
        let scan = || Message::Scanned(Ok(vec![peer.clone()]));
        let _ = app.update(scan());
        assert!(app.in_session && app.automatic);
        let _ = app.update(Message::Embedded(Err("backend still starting".into())));
        let _ = app.update(scan());
        assert!(!app.in_session);
        app.next_usb_attempt = Some(Instant::now());
        let _ = app.update(scan());
        assert!(app.in_session && app.automatic);
        let _ = app.update(Message::SessionEnded(Ok(())));
        let _ = app.update(scan());
        assert!(!app.in_session);
        for _ in 0..2 {
            let _ = app.update(Message::Scanned(Ok(vec![])));
        }
        let _ = app.update(scan());
        assert!(app.in_session);
    }
}
