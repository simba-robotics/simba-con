use crate::interface::{self as ui, Icon};
use crate::viewer::Route;
use iced::{
    keyboard::{
        self,
        key::{Code, Physical},
    },
    mouse::ScrollDelta,
    widget::{button, column, container, image, mouse_area, responsive, row, text, text_input},
    ContentFit, Element, Length, Subscription,
};
use simba_presenter::Desktop;
use std::{collections::HashSet, sync::Arc, time::Duration};

pub struct Session {
    pub desktop: Desktop,
    pub route: Route,
    pub connection: simba_transport::client::Connection,
}

#[derive(Clone)]
pub enum Action {
    Tick,
    Move(u16, u16),
    Button(u16, bool),
    Wheel(ScrollDelta),
    Key(keyboard::Event),
    ReleaseButtons,
    Unfocus,
    Disconnect,
    Panel(Panel),
    Units(crate::units::Action),
    Display(crate::displays::Action),
    Ticket(String),
    StartVideo,
    StopVideo,
    Paste,
    ClipboardPoll,
    PasteText(Option<String>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Panel {
    Video,
    Displays,
    Units,
}

pub struct Screen {
    session: Arc<Session>,
    image: Option<image::Handle>,
    size: (u32, u32),
    pointer: (u16, u16),
    buttons: u16,
    held: HashSet<(u16, bool)>,
    clipboard: bool,
    panel: Option<Panel>,
    pub unit_generation: u64,
    units: crate::units::Panel,
    displays: crate::displays::Controls,
    ticket: zeroize::Zeroizing<String>,
    media: Option<Arc<simba_media::Receiver>>,
    media_status: String,
    media_pending: bool,
    feeding_video: bool,
    clipboard_generation: u64,
    last_clipboard: Option<String>,
    last_rdp: Option<(image::Handle, (u32, u32))>,
}
impl Screen {
    pub fn new(session: Arc<Session>, clipboard: bool) -> Self {
        Self {
            session,
            image: None,
            size: (1, 1),
            pointer: (0, 0),
            buttons: 0,
            held: HashSet::new(),
            clipboard,
            panel: None,
            unit_generation: 0,
            units: Default::default(),
            displays: Default::default(),
            ticket: Default::default(),
            media: None,
            media_status: String::new(),
            media_pending: false,
            feeding_video: false,
            clipboard_generation: 0,
            last_clipboard: None,
            last_rdp: None,
        }
    }
    pub fn sync_clipboard(&mut self) -> Option<(Option<String>, Arc<Session>, u64)> {
        if !self.clipboard {
            return None;
        }
        let remote = if self.panel.is_some() {
            self.session
                .desktop
                .take_clipboard_if(|s| crate::units::shared_ticket(s).is_some())
        } else {
            self.session.desktop.take_clipboard()
        };
        if let Some(ticket) = remote.as_deref().and_then(crate::units::shared_ticket) {
            self.clipboard_generation = self.clipboard_generation.wrapping_add(1);
            self.units.receive_ticket(ticket);
            return None;
        }
        if self.panel.is_some() {
            return None;
        }
        if let Some(text) = &remote {
            self.clipboard_generation = self.clipboard_generation.wrapping_add(1);
            self.last_clipboard = Some(text.clone());
        }
        Some((remote, self.session.clone(), self.clipboard_generation))
    }

    pub fn offer_clipboard(
        &mut self,
        session: Arc<Session>,
        generation: u64,
        value: Option<String>,
    ) {
        if !self.clipboard
            || self.panel.is_some()
            || generation != self.clipboard_generation
            || !Arc::ptr_eq(&self.session, &session)
        {
            return;
        }
        if let Some(text) = value {
            if self.last_clipboard.as_ref() != Some(&text) && text.len() <= 4 * 1024 * 1024 {
                self.session.desktop.offer_clipboard(&text);
                self.last_clipboard = Some(text);
            }
        }
    }

    pub fn session(&self) -> &Arc<Session> {
        &self.session
    }
    pub fn units(&mut self, action: crate::units::Action) -> iced::Task<crate::units::Action> {
        if self.panel == Some(Panel::Units) {
            return self.units.update(action, self.session.connection.clone());
        }
        iced::Task::none()
    }
    pub fn displays(
        &mut self,
        action: crate::displays::Action,
    ) -> iced::Task<crate::displays::Action> {
        self.displays
            .update(action, self.session.connection.clone())
    }

    pub fn begin_video(&mut self) -> Option<(Arc<Session>, zeroize::Zeroizing<String>)> {
        if self.media_pending || self.ticket.trim().is_empty() {
            return None;
        }
        self.media_pending = true;
        self.panel = None;
        self.media_status = "Starting video…".into();
        Some((self.session.clone(), std::mem::take(&mut self.ticket)))
    }
    pub fn finish_video(
        &mut self,
        session: &Arc<Session>,
        result: Result<Arc<simba_media::Receiver>, String>,
    ) {
        if !Arc::ptr_eq(session, &self.session) {
            return;
        }
        self.media_pending = false;
        match result {
            Ok(r) => {
                self.media = Some(r);
                self.media_status = "H.264".into();
            }
            Err(e) => {
                self.stop_video();
                self.media_status = e;
            }
        }
    }
    fn stop_video(&mut self) {
        if self.feeding_video {
            self.session.desktop.video_override(false);
            self.feeding_video = false;
        }
        self.media = None;
        self.media_status.clear();
        if let Some((h, size)) = &self.last_rdp {
            self.image = Some(h.clone());
            self.size = *size;
        }
    }
    pub fn subscription() -> Subscription<Action> {
        Subscription::batch([
            iced::time::every(Duration::from_millis(500)).map(|_| Action::ClipboardPoll),
            iced::time::every(Duration::from_millis(16)).map(|_| Action::Tick),
            iced::event::listen_with(|event, _, _| match event {
                iced::Event::Keyboard(key) => Some(Action::Key(key)),
                iced::Event::Window(iced::window::Event::Unfocused) => Some(Action::Unfocus),
                _ => None,
            }),
        ])
    }
    fn release_buttons(&mut self) {
        for flag in [0x1000, 0x2000, 0x4000] {
            if self.buttons & flag != 0 {
                self.session
                    .desktop
                    .pointer(self.pointer.0, self.pointer.1, flag);
            }
        }
        self.buttons = 0;
    }
    pub fn update(&mut self, action: Action) -> Option<Result<(), String>> {
        let desktop = &self.session.desktop;
        match action {
            Action::Tick => {
                if let Some(reason) = self.session.route.failure() {
                    return Some(Err(reason));
                }
                if let Some(result) = desktop.status() {
                    return Some(result);
                }
                if let Some(f) = desktop.latest_frame() {
                    let size = (f.width, f.height);
                    let h = image::Handle::from_rgba(f.width, f.height, f.rgba);
                    self.last_rdp = Some((h.clone(), size));
                    if self.media.is_none() {
                        self.image = Some(h);
                        self.size = size;
                    }
                }
                if let Some(r) = &self.media {
                    if let Some(reason) = r.status() {
                        self.stop_video();
                        self.media_status = format!("RDP · {reason}");
                    } else if let Some(f) = r.latest_frame() {
                        if !self.feeding_video {
                            desktop.video_override(true);
                            self.feeding_video = true;
                        }
                        self.size = (f.width, f.height);
                        self.image = Some(image::Handle::from_rgba(f.width, f.height, f.rgba));
                    }
                }
            }
            Action::Panel(next) => {
                self.update(Action::Unfocus);
                self.clipboard_generation = self.clipboard_generation.wrapping_add(1);
                self.ticket = Default::default();
                self.displays.clear_ticket();
                if self.panel == Some(Panel::Units) {
                    self.units = Default::default();
                    self.unit_generation = self.unit_generation.wrapping_add(1);
                }
                self.panel = (self.panel != Some(next)).then_some(next);
            }
            Action::Ticket(value) if self.panel == Some(Panel::Video) => {
                self.ticket = zeroize::Zeroizing::new(value)
            }
            Action::StopVideo => self.stop_video(),
            Action::Key(_) if self.panel.is_some() => {}
            Action::Move(x, y) => {
                self.pointer = (x, y);
                desktop.pointer(x, y, 0x0800);
            }
            Action::Button(flag, down) => {
                if down {
                    self.buttons |= flag;
                } else {
                    self.buttons &= !flag;
                }
                desktop.pointer(
                    self.pointer.0,
                    self.pointer.1,
                    flag | if down { 0x8000 } else { 0 },
                );
            }
            Action::Wheel(d) => {
                let (x, y) = match d {
                    ScrollDelta::Lines { x, y } => (x * 120., y * 120.),
                    ScrollDelta::Pixels { x, y } => (x * 3., y * 3.),
                };
                for (flag, v) in [(0x0200, y), (0x0400, x)] {
                    let units = v.round().clamp(-255., 255.) as i16;
                    if units != 0 {
                        desktop.pointer(
                            self.pointer.0,
                            self.pointer.1,
                            flag | (units as u16 & 0x01ff),
                        );
                    }
                }
            }
            Action::Key(event) => {
                let (physical, down, typed) = match event {
                    keyboard::Event::KeyPressed {
                        physical_key, text, ..
                    } => (physical_key, true, text),
                    keyboard::Event::KeyReleased { physical_key, .. } => {
                        (physical_key, false, None)
                    }
                    _ => return None,
                };
                if let Physical::Code(code) = physical {
                    if let Some((key, extended)) = scancode(code) {
                        if down {
                            self.held.insert((key, extended));
                        } else {
                            self.held.remove(&(key, extended));
                        }
                        desktop.key(key, extended, down);
                        return None;
                    }
                }
                if let Some(typed) = typed {
                    for c in typed.chars() {
                        desktop.text(c);
                    }
                }
            }
            Action::ReleaseButtons => self.release_buttons(),
            Action::Unfocus => {
                for (key, extended) in self.held.drain() {
                    desktop.key(key, extended, false);
                }
                self.release_buttons();
            }
            Action::Disconnect => return Some(Ok(())),
            Action::PasteText(Some(s))
                if self.clipboard && self.panel.is_none() && s.len() <= 4 * 1024 * 1024 =>
            {
                desktop.offer_clipboard(&s);
                self.last_clipboard = Some(s);
                desktop.key(0x1d, false, true);
                desktop.key(0x2f, false, true);
                desktop.key(0x2f, false, false);
                desktop.key(0x1d, false, false);
            }
            _ => {}
        }
        None
    }
    pub fn view(&self, name: &str, gpu: bool) -> Element<'_, Action> {
        let (video_hint, video_action) = if self.media.is_some() {
            ("Use RDP", Some(Action::StopVideo))
        } else {
            (
                "Video ticket",
                (!self.media_pending).then_some(Action::Panel(Panel::Video)),
            )
        };
        let toolbar = container(
            row![
                Icon::Mark.view(ui::RED, 22.),
                text(name.to_owned()).size(16).width(Length::Fill),
                ui::tool(
                    Icon::Clipboard,
                    "Paste text",
                    (self.clipboard && self.panel.is_none()).then_some(Action::Paste)
                ),
                ui::tool(Icon::Video, video_hint, video_action),
                ui::tool(
                    Icon::Display,
                    "Displays",
                    Some(Action::Panel(Panel::Displays))
                ),
                ui::tool(
                    Icon::Settings,
                    "Startup units",
                    Some(Action::Panel(Panel::Units))
                ),
                ui::tool(Icon::Disconnect, "Disconnect", Some(Action::Disconnect)),
            ]
            .spacing(8)
            .align_y(iced::Alignment::Center),
        )
        .width(Length::Fill)
        .padding([7, 12])
        .style(ui::panel);
        let picture: Element<'_, Action> = if let Some(handle) = &self.image {
            let handle = handle.clone();
            let (w, h) = self.size;
            let (input_width, input_height) = self
                .last_rdp
                .as_ref()
                .map(|(_, size)| *size)
                .unwrap_or(self.size);
            responsive(move |available| {
                let scale = (available.width / w as f32)
                    .min(available.height / h as f32)
                    .max(0.001);
                let width = w as f32 * scale;
                let height = h as f32 * scale;
                let image: Element<'_, Action> = if gpu {
                    iced::widget::Shader::new(crate::video::Picture(handle.clone()))
                        .width(width)
                        .height(height)
                        .into()
                } else {
                    image(handle.clone())
                        .width(width)
                        .height(height)
                        .content_fit(ContentFit::Fill)
                        .into()
                };
                let area = mouse_area(image)
                    .on_move(move |p| {
                        Action::Move(
                            (p.x / scale * input_width as f32 / w as f32)
                                .clamp(0., input_width.saturating_sub(1) as f32)
                                as u16,
                            (p.y / scale * input_height as f32 / h as f32)
                                .clamp(0., input_height.saturating_sub(1) as f32)
                                as u16,
                        )
                    })
                    .on_press(Action::Button(0x1000, true))
                    .on_release(Action::Button(0x1000, false))
                    .on_right_press(Action::Button(0x2000, true))
                    .on_right_release(Action::Button(0x2000, false))
                    .on_middle_press(Action::Button(0x4000, true))
                    .on_middle_release(Action::Button(0x4000, false))
                    .on_scroll(Action::Wheel)
                    .on_exit(Action::ReleaseButtons);
                container(area).center(Length::Fill).into()
            })
            .into()
        } else {
            container(
                column![
                    Icon::Display.view(ui::MUTED, 28.),
                    text("Waiting for desktop…").size(15).color(ui::MUTED)
                ]
                .spacing(10)
                .align_x(iced::Alignment::Center),
            )
            .center(Length::Fill)
            .into()
        };
        let mut contents = column![toolbar];
        if self.panel == Some(Panel::Displays) {
            contents = contents.push(self.displays.view().map(Action::Display));
        }
        if self.panel == Some(Panel::Units) {
            contents = contents.push(self.units.view().map(Action::Units));
        }
        if self.panel == Some(Panel::Video) {
            contents = contents.push(
                container(
                    column![
                        text("Run simba-media share on the robot desktop for a one-use ticket.")
                            .size(14),
                        row![
                            text_input("Video ticket", &self.ticket)
                                .secure(true)
                                .on_input(Action::Ticket)
                                .on_submit(Action::StartVideo),
                            button("Start video").style(ui::primary).on_press_maybe(
                                (!self.ticket.trim().is_empty()).then_some(Action::StartVideo)
                            ),
                            button("Cancel")
                                .style(ui::secondary)
                                .on_press(Action::Panel(Panel::Video))
                        ]
                        .spacing(8)
                    ]
                    .spacing(8),
                )
                .padding(12)
                .style(ui::panel),
            );
        }
        if !self.media_status.is_empty() {
            contents = contents.push(text(&self.media_status).size(13));
        }
        contents.push(picture).height(Length::Fill).into()
    }
}

// Map physical keys to the RDP Set-1 scan code and the extended (E0) bit.
fn scancode(key: Code) -> Option<(u16, bool)> {
    use Code::*;
    let code = match key {
        Escape => 0x01,
        Digit1 => 0x02,
        Digit2 => 0x03,
        Digit3 => 0x04,
        Digit4 => 0x05,
        Digit5 => 0x06,
        Digit6 => 0x07,
        Digit7 => 0x08,
        Digit8 => 0x09,
        Digit9 => 0x0a,
        Digit0 => 0x0b,
        Minus => 0x0c,
        Equal => 0x0d,
        Backspace => 0x0e,
        Tab => 0x0f,
        KeyQ => 0x10,
        KeyW => 0x11,
        KeyE => 0x12,
        KeyR => 0x13,
        KeyT => 0x14,
        KeyY => 0x15,
        KeyU => 0x16,
        KeyI => 0x17,
        KeyO => 0x18,
        KeyP => 0x19,
        BracketLeft => 0x1a,
        BracketRight => 0x1b,
        Enter => 0x1c,
        ControlLeft => 0x1d,
        KeyA => 0x1e,
        KeyS => 0x1f,
        KeyD => 0x20,
        KeyF => 0x21,
        KeyG => 0x22,
        KeyH => 0x23,
        KeyJ => 0x24,
        KeyK => 0x25,
        KeyL => 0x26,
        Semicolon => 0x27,
        Quote => 0x28,
        Backquote => 0x29,
        ShiftLeft => 0x2a,
        Backslash => 0x2b,
        KeyZ => 0x2c,
        KeyX => 0x2d,
        KeyC => 0x2e,
        KeyV => 0x2f,
        KeyB => 0x30,
        KeyN => 0x31,
        KeyM => 0x32,
        Comma => 0x33,
        Period => 0x34,
        Slash => 0x35,
        ShiftRight => 0x36,
        NumpadMultiply => 0x37,
        AltLeft => 0x38,
        Space => 0x39,
        CapsLock => 0x3a,
        F1 => 0x3b,
        F2 => 0x3c,
        F3 => 0x3d,
        F4 => 0x3e,
        F5 => 0x3f,
        F6 => 0x40,
        F7 => 0x41,
        F8 => 0x42,
        F9 => 0x43,
        F10 => 0x44,
        NumLock => 0x45,
        ScrollLock => 0x46,
        Numpad7 => 0x47,
        Numpad8 => 0x48,
        Numpad9 => 0x49,
        NumpadSubtract => 0x4a,
        Numpad4 => 0x4b,
        Numpad5 => 0x4c,
        Numpad6 => 0x4d,
        NumpadAdd => 0x4e,
        Numpad1 => 0x4f,
        Numpad2 => 0x50,
        Numpad3 => 0x51,
        Numpad0 => 0x52,
        NumpadDecimal => 0x53,
        IntlBackslash => 0x56,
        F11 => 0x57,
        F12 => 0x58,
        ControlRight => 0x11d,
        AltRight => 0x138,
        NumpadEnter => 0x11c,
        NumpadDivide => 0x135,
        PrintScreen => 0x137,
        Home => 0x147,
        ArrowUp => 0x148,
        PageUp => 0x149,
        ArrowLeft => 0x14b,
        ArrowRight => 0x14d,
        End => 0x14f,
        ArrowDown => 0x150,
        PageDown => 0x151,
        Insert => 0x152,
        Delete => 0x153,
        SuperLeft => 0x15b,
        SuperRight => 0x15c,
        ContextMenu => 0x15d,
        _ => return None,
    };
    Some((code & 0xff, code > 0xff))
}
