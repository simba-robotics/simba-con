//! Colors, controls and connection diagrams shared by the native client.
use iced::{
    mouse,
    widget::{
        button, canvas,
        canvas::{Frame, Geometry, Path, Stroke},
        container, row, text, tooltip,
    },
    Alignment, Border, Color, Element, Font, Length, Point, Rectangle, Renderer, Size, Theme,
    Vector,
};

pub const BACKGROUND: Color = iced::color!(0x090a0c);
pub const SURFACE: Color = iced::color!(0x121418);
pub const TEXT: Color = iced::color!(0xf4f1ea);
pub const MUTED: Color = iced::color!(0xa5a6aa);
pub const LINE: Color = iced::color!(0x383b40);
pub const RED: Color = iced::color!(0xff3047);
pub const GREEN: Color = iced::color!(0x66e6a4);
pub const BOLD: Font = Font {
    weight: iced::font::Weight::Bold,
    ..Font::DEFAULT
};

pub fn theme() -> Theme {
    Theme::custom(
        "Simba Robotics",
        iced::theme::Palette {
            background: BACKGROUND,
            text: TEXT,
            primary: RED,
            success: GREEN,
            danger: RED,
            warning: iced::color!(0xffbf78),
        },
    )
}

pub fn panel(_: &Theme) -> container::Style {
    container::Style::default()
        .background(SURFACE)
        .border(Border::default().width(1).color(LINE))
}

pub fn secondary(_: &Theme, status: button::Status) -> button::Style {
    let (background, border, color) = match status {
        button::Status::Disabled => (SURFACE, LINE, MUTED),
        button::Status::Hovered | button::Status::Pressed => (iced::color!(0x272a30), MUTED, TEXT),
        button::Status::Active => (SURFACE, LINE, TEXT),
    };
    button::Style {
        background: Some(background.into()),
        text_color: color,
        border: Border::default().width(1).color(border),
        ..Default::default()
    }
}

pub fn primary(theme: &Theme, status: button::Status) -> button::Style {
    if status == button::Status::Disabled {
        return secondary(theme, status);
    }
    let fill = match status {
        button::Status::Hovered | button::Status::Pressed => iced::color!(0xff697a),
        _ => RED,
    };
    button::Style {
        background: Some(fill.into()),
        text_color: BACKGROUND,
        ..Default::default()
    }
}

pub fn label<'a>(s: &'a str) -> iced::widget::Text<'a> {
    text(s).font(Font::MONOSPACE).size(12).color(MUTED)
}

#[derive(Clone, Copy)]
pub enum Icon {
    Mark,
    Settings,
    Refresh,
    Arrow,
    Back,
    Usb,
    Lan,
    Clipboard,
    Video,
    Display,
    Disconnect,
}

impl Icon {
    pub fn view<'a, M: 'a>(self, color: Color, size: f32) -> Element<'a, M> {
        canvas(Glyph(self, color)).width(size).height(size).into()
    }
}

pub fn action<'a, M: Clone + 'a>(
    icon: Icon,
    label: &'static str,
    message: Option<M>,
) -> iced::widget::Button<'a, M> {
    button(
        row![
            icon.view(if message.is_some() { TEXT } else { MUTED }, 16.),
            text(label).size(14)
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    )
    .padding([8, 12])
    .style(secondary)
    .on_press_maybe(message)
}

pub fn connect<'a, M: Clone + 'a>(connect: Option<M>) -> iced::widget::Button<'a, M> {
    let color = if connect.is_some() { BACKGROUND } else { MUTED };
    button(
        row![text("Connect").size(15), Icon::Arrow.view(color, 17.)]
            .spacing(8)
            .align_y(Alignment::Center),
    )
    .on_press_maybe(connect)
    .padding([10, 14])
    .style(primary)
}

pub fn tool<'a, M: Clone + 'a>(
    icon: Icon,
    name: &'static str,
    message: Option<M>,
) -> Element<'a, M> {
    let color = if message.is_some() { TEXT } else { MUTED };
    let control = button(icon.view(color, 18.))
        .padding(9)
        .style(secondary)
        .on_press_maybe(message);
    tooltip(
        control,
        container(text(name).size(13)).padding(7).style(panel),
        tooltip::Position::Bottom,
    )
    .gap(5)
    .into()
}

struct Glyph(Icon, Color);

fn line(frame: &mut Frame, points: &[(f32, f32)], color: Color, width: f32) {
    let path = Path::new(|p| {
        p.move_to(Point::from(points[0]));
        for point in &points[1..] {
            p.line_to(Point::from(*point));
        }
    });
    frame.stroke(&path, Stroke::default().with_width(width).with_color(color));
}

fn polygon(frame: &mut Frame, points: &[(f32, f32)], color: Color) {
    let path = Path::new(|p| {
        p.move_to(Point::from(points[0]));
        for point in &points[1..] {
            p.line_to(Point::from(*point));
        }
        p.close();
    });
    frame.fill(&path, color);
}

impl<M> canvas::Program<M> for Glyph {
    type State = ();
    fn draw(
        &self,
        _: &(),
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut f = Frame::new(renderer, bounds.size());
        f.scale(bounds.width.min(bounds.height) / 24.);
        let c = self.1;
        let mut path = |points: &[(f32, f32)]| line(&mut f, points, c, 1.8);
        match self.0 {
            Icon::Mark => {
                polygon(&mut f, &[(1., 18.), (10., 3.), (17., 3.), (8., 18.)], c);
                polygon(&mut f, &[(10., 21.), (19., 6.), (23., 10.), (16., 21.)], c);
            }
            Icon::Settings => {
                for (y, x) in [(5., 8.), (12., 16.), (19., 10.)] {
                    path(&[(2., y), (x - 2., y)]);
                    path(&[(x + 2., y), (22., y)]);
                    path(&[
                        (x - 2., y - 2.),
                        (x + 2., y - 2.),
                        (x + 2., y + 2.),
                        (x - 2., y + 2.),
                        (x - 2., y - 2.),
                    ]);
                }
            }
            Icon::Refresh => {
                path(&[
                    (20., 10.),
                    (17., 6.),
                    (13., 4.),
                    (8., 5.),
                    (5., 8.),
                    (4., 13.),
                    (6., 17.),
                    (10., 20.),
                    (15., 20.),
                    (19., 17.),
                ]);
                path(&[(20., 4.), (20., 10.), (14., 10.)]);
            }
            Icon::Arrow => {
                path(&[(3., 12.), (20., 12.)]);
                path(&[(14., 6.), (20., 12.), (14., 18.)]);
            }
            Icon::Back => {
                path(&[(3., 12.), (20., 12.)]);
                path(&[(9., 6.), (3., 12.), (9., 18.)]);
            }
            Icon::Usb => {
                path(&[(12., 21.), (12., 3.)]);
                path(&[(9., 6.), (12., 3.), (15., 6.)]);
                path(&[(12., 16.), (6., 11.), (6., 8.)]);
                path(&[(12., 13.), (18., 9.), (18., 6.)]);
                f.fill(&Path::circle(Point::new(12., 20.), 2.), c);
            }
            Icon::Lan => {
                path(&[
                    (5., 4.),
                    (19., 4.),
                    (19., 16.),
                    (15., 16.),
                    (15., 20.),
                    (9., 20.),
                    (9., 16.),
                    (5., 16.),
                    (5., 4.),
                ]);
                for x in [8., 12., 16.] {
                    path(&[(x, 5.), (x, 10.)]);
                }
            }
            Icon::Clipboard => {
                path(&[
                    (8., 5.),
                    (4., 5.),
                    (4., 21.),
                    (20., 21.),
                    (20., 5.),
                    (16., 5.),
                ]);
                path(&[(8., 3.), (16., 3.), (16., 7.), (8., 7.), (8., 3.)]);
            }
            Icon::Video => {
                path(&[(2., 6.), (15., 6.), (15., 18.), (2., 18.), (2., 6.)]);
                path(&[(15., 10.), (22., 6.), (22., 18.), (15., 14.)]);
            }
            Icon::Display => {
                path(&[(2., 4.), (22., 4.), (22., 17.), (2., 17.), (2., 4.)]);
                path(&[(12., 17.), (12., 21.)]);
                path(&[(7., 21.), (17., 21.)]);
            }
            Icon::Disconnect => {
                path(&[(10., 3.), (4., 3.), (4., 21.), (10., 21.)]);
                path(&[(9., 12.), (21., 12.)]);
                path(&[(16., 7.), (21., 12.), (16., 17.)]);
            }
        }
        vec![f.into_geometry()]
    }
}

/// A local terminal with separate USB and LAN routes. A filled node means that
/// discovery found at least one device using that transport.
pub struct Topology {
    pub usb: bool,
    pub lan: bool,
}

impl<M> canvas::Program<M> for Topology {
    type State = ();
    fn draw(
        &self,
        _: &(),
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut f = Frame::new(renderer, bounds.size());
        let grid = iced::color!(0x272a2f);
        for x in (12..bounds.width as u32).step_by(16) {
            for y in (8..bounds.height as u32).step_by(16) {
                f.fill_rectangle(Point::new(x as f32, y as f32), Size::new(1.5, 1.5), grid);
            }
        }
        let scale = (bounds.width / 310.).min(bounds.height / 164.);
        f.translate(Vector::new(
            (bounds.width - 310. * scale) / 2.,
            (bounds.height - 164. * scale) / 2.,
        ));
        f.scale(scale);
        // Isometric view of the client terminal.
        let screen = [(48., 36.), (115., 53.), (108., 108.), (41., 90.)];
        polygon(&mut f, &screen, BACKGROUND);
        line(
            &mut f,
            &[screen[0], screen[1], screen[2], screen[3], screen[0]],
            TEXT,
            2.,
        );
        line(
            &mut f,
            &[(55., 44.), (108., 58.), (102., 98.), (49., 85.), (55., 44.)],
            LINE,
            1.,
        );
        line(&mut f, &[(59., 58.), (64., 63.), (58., 65.)], RED, 2.);
        line(&mut f, &[(67., 67.), (79., 70.)], RED, 2.);
        let base = [(41., 90.), (108., 108.), (84., 127.), (16., 108.)];
        polygon(&mut f, &base, iced::color!(0x202329));
        line(
            &mut f,
            &[base[0], base[1], base[2], base[3], base[0]],
            TEXT,
            1.7,
        );
        line(
            &mut f,
            &[
                (16., 108.),
                (17., 112.),
                (84., 131.),
                (108., 112.),
                (108., 108.),
            ],
            MUTED,
            1.2,
        );
        for k in 0..3 {
            let d = k as f32 * 3.;
            line(
                &mut f,
                &[(45. - d, 97. + d), (88. - d, 108. + d)],
                LINE,
                1.3,
            );
        }
        for (y, active, name) in [(44., self.usb, "USB"), (119., self.lan, "LAN")] {
            let route = if active { GREEN } else { MUTED };
            line(
                &mut f,
                &[(119., 82.), (152., 82.), (182., y), (210., y)],
                route,
                1.4,
            );
            f.fill(&Path::circle(Point::new(119., 82.), 3.), RED);
            let rect = Path::rectangle(Point::new(210., y - 14.), Size::new(58., 28.));
            f.fill(&rect, BACKGROUND);
            f.stroke(&rect, Stroke::default().with_color(route).with_width(1.));
            let lamp = Path::circle(Point::new(221., y), 3.);
            if active {
                f.fill(&lamp, route);
            } else {
                f.stroke(&lamp, Stroke::default().with_color(route));
            }
            f.fill_text(canvas::Text {
                content: name.into(),
                position: Point::new(231., y - 7.),
                color: TEXT,
                size: 11.into(),
                font: Font::MONOSPACE,
                ..Default::default()
            });
        }
        vec![f.into_geometry()]
    }
}

pub fn topology<'a, M: 'a>(usb: bool, lan: bool, height: u32) -> Element<'a, M> {
    canvas(Topology { usb, lan })
        .width(Length::Fill)
        .height(height)
        .into()
}
