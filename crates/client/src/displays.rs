//! A physical-seat grant is issued by the logged-in robot user.
//! The controller and ticket live only for the current authenticated desktop.
use crate::interface as ui;
use crate::viewer::resolution;
use iced::{
    widget::{button, column, container, row, scrollable, text, text_input},
    Element, Length, Task,
};
use simba_transport::{
    client::Connection,
    display::{self, Command, DisplayControl},
};
use zeroize::Zeroizing;

#[derive(Clone)]
pub enum Action {
    Ticket(Zeroizing<String>),
    Attach,
    Attached(Result<DisplayControl, String>),
    Output(String),
    Destination(String),
    Size(String),
    List,
    Create,
    Fixed,
    Switch,
    Completed(Result<String, String>),
}

pub struct Controls {
    ticket: Zeroizing<String>,
    control: Option<DisplayControl>,
    output: String,
    destination: String,
    size: String,
    report: String,
    busy: bool,
}

impl Default for Controls {
    fn default() -> Self {
        Self {
            ticket: Default::default(),
            control: None,
            output: String::new(),
            destination: String::new(),
            size: "1920x1080".into(),
            report: String::new(),
            busy: false,
        }
    }
}

impl Controls {
    pub fn clear_ticket(&mut self) {
        self.ticket = Default::default();
    }
    pub fn update(&mut self, action: Action, connection: Connection) -> Task<Action> {
        let command = match action {
            Action::Ticket(value) => {
                self.ticket = value;
                None
            }
            Action::Output(value) => {
                self.output = value;
                None
            }
            Action::Destination(value) => {
                self.destination = value;
                None
            }
            Action::Size(value) => {
                self.size = value;
                None
            }
            Action::Attach if !self.busy && !self.ticket.trim().is_empty() => {
                self.busy = true;
                let ticket = std::mem::take(&mut self.ticket);
                return Task::perform(
                    async move {
                        display::attach(&connection, ticket.trim())
                            .await
                            .map_err(|e| format!("{e:#}"))
                    },
                    Action::Attached,
                );
            }
            Action::Attached(Ok(control)) => {
                self.control = Some(control);
                self.busy = false;
                Some(Command::List)
            }
            Action::Attached(Err(err)) | Action::Completed(Err(err)) => {
                self.report = err;
                self.busy = false;
                None
            }
            Action::Completed(Ok(report)) => {
                self.report = report;
                self.busy = false;
                None
            }
            Action::List => Some(Command::List),
            Action::Create => Some(Command::Create),
            Action::Fixed | Action::Switch if !self.busy => {
                let size = match resolution(self.size.trim()) {
                    Ok(s) => s,
                    Err(e) => {
                        self.report = e.to_string();
                        return Task::none();
                    }
                };
                let from = self.output.trim().to_owned();
                let to = self.destination.trim().to_owned();
                if from.is_empty() {
                    self.report = "Enter the output name from the display list.".into();
                    return Task::none();
                }
                if matches!(action, Action::Switch) {
                    if to.is_empty() || to == from {
                        self.report =
                            "Enter a different destination output from the display list.".into();
                        return Task::none();
                    }
                    Some(Command::Switch { from, to, size })
                } else {
                    Some(Command::Fixed { output: from, size })
                }
            }
            _ => None,
        };
        if let (false, Some(control), Some(cmd)) = (self.busy, &self.control, command) {
            self.busy = true;
            let control = control.clone();
            let refresh = !matches!(cmd, Command::List);
            return Task::perform(
                async move {
                    let result = control.request(cmd).await.map_err(|e| format!("{e:#}"))?;
                    if refresh {
                        match control.request(Command::List).await {
                            Ok(outputs) => Ok(format!("{result}\n{outputs}")),
                            Err(e) => Ok(format!("{result}\nCould not refresh displays: {e:#}")),
                        }
                    } else {
                        Ok(result)
                    }
                },
                Action::Completed,
            );
        }
        Task::none()
    }

    pub fn view(&self) -> Element<'_, Action> {
        let mut panel = column![text("Robot displays").size(19).font(ui::BOLD)].spacing(8);
        if self.control.is_none() {
            panel = panel
                .push(
                    text("Run simba-seat grant on the robot desktop for a one-use ticket.")
                        .size(14),
                )
                .push(
                    row![
                        text_input("Display ticket", &self.ticket)
                            .secure(true)
                            .on_input(|s| Action::Ticket(Zeroizing::new(s)))
                            .on_submit(Action::Attach),
                        button("Attach").style(ui::primary).on_press_maybe(
                            (!self.busy && !self.ticket.is_empty()).then_some(Action::Attach)
                        )
                    ]
                    .spacing(8),
                );
        } else {
            let available = !self.busy;
            panel = panel
                .push(
                    row![
                        button("List outputs")
                            .style(ui::secondary)
                            .on_press_maybe(available.then_some(Action::List)),
                        button("Create virtual output")
                            .style(ui::secondary)
                            .on_press_maybe(available.then_some(Action::Create))
                    ]
                    .spacing(8),
                )
                .push(
                    row![
                        text_input("Output / switch from", &self.output).on_input(Action::Output),
                        text_input("Switch to", &self.destination).on_input(Action::Destination),
                        text_input("1920x1080", &self.size)
                            .on_input(Action::Size)
                            .width(110)
                    ]
                    .spacing(8),
                )
                .push(
                    row![
                        button("Set fixed mode")
                            .style(ui::secondary)
                            .on_press_maybe(
                                (available && !self.output.is_empty()).then_some(Action::Fixed)
                            ),
                        button("Switch outputs")
                            .style(ui::secondary)
                            .on_press_maybe(
                                (available
                                    && !self.output.is_empty()
                                    && !self.destination.is_empty())
                                .then_some(Action::Switch)
                            )
                    ]
                    .spacing(8),
                );
        }
        if !self.report.is_empty() {
            panel = panel.push(
                scrollable(text(&self.report).font(iced::Font::MONOSPACE).size(13)).height(96),
            );
        }
        container(panel)
            .width(Length::Fill)
            .padding(12)
            .style(ui::panel)
            .into()
    }
}
