//! Manage the robot administrator's selected services on the active desktop connection.
use crate::interface as ui;
use iced::{
    widget::{button, column, container, row, scrollable, text, text_input, toggler, Space},
    Alignment, Element, Length, Task,
};
use simba_transport::{
    client::Connection,
    units::{Request, Service, UnitControl},
};
use zeroize::Zeroizing;

#[derive(Clone)]
pub enum Action {
    Ticket(Zeroizing<String>),
    Attach,
    Attached(Result<UnitControl, String>),
    Refresh,
    Toggle(String, bool),
    Loaded(Result<Vec<Service>, String>),
    Detach,
}

#[derive(Default)]
pub struct Panel {
    ticket: Zeroizing<String>,
    control: Option<UnitControl>,
    services: Vec<Service>,
    error: String,
    busy: bool,
}

// The operator sends this explicit invitation from the remote settings window.
pub fn shared_ticket(text: &str) -> Option<&str> {
    let ticket = text.strip_prefix("simba-unit-grant:")?;
    (ticket.len() == 64 && ticket.bytes().all(|b| b.is_ascii_hexdigit())).then_some(ticket)
}

impl Panel {
    pub fn receive_ticket(&mut self, ticket: &str) {
        if self.control.is_none() && !self.busy {
            self.ticket = Zeroizing::new(ticket.to_owned());
            self.error.clear();
        }
    }

    pub fn update(&mut self, action: Action, connection: Connection) -> Task<Action> {
        let request = match action {
            Action::Ticket(value) => {
                self.ticket = value;
                return Task::none();
            }
            Action::Attach if !self.busy => {
                self.busy = true;
                self.error.clear();
                let ticket = std::mem::take(&mut self.ticket);
                return Task::perform(
                    async move {
                        UnitControl::attach(&connection, &ticket)
                            .await
                            .map_err(|e| e.to_string())
                    },
                    Action::Attached,
                );
            }
            Action::Attached(Ok(channel)) => {
                self.control = Some(channel);
                Request::List
            }
            Action::Attached(Err(msg)) | Action::Loaded(Err(msg)) => {
                self.busy = false;
                self.error = msg;
                return Task::none();
            }
            Action::Loaded(Ok(services)) => {
                self.busy = false;
                self.services = services;
                return Task::none();
            }
            Action::Refresh if !self.busy => Request::List,
            Action::Toggle(name, enabled) if !self.busy => Request::SetBoot { name, enabled },
            Action::Detach if !self.busy => {
                *self = Self::default();
                return Task::none();
            }
            _ => return Task::none(),
        };
        let Some(control) = self.control.clone() else {
            return Task::none();
        };
        self.error.clear();
        self.busy = true;
        Task::perform(
            async move { control.request(&request).await.map_err(|e| e.to_string()) },
            Action::Loaded,
        )
    }

    pub fn view(&self) -> Element<'_, Action> {
        let mut body = column![text("Startup units").size(19).font(ui::BOLD)].spacing(8);
        if self.control.is_some() {
            body = body.push(row![
                text("Service")
                    .size(13)
                    .color(ui::MUTED)
                    .width(Length::Fill),
                text("At boot").size(13).color(ui::MUTED),
            ]);
            let mut rows = column![].spacing(6);
            for service in &self.services {
                let enabled = service.boot == "enabled";
                let boot: Element<'_, _> = if enabled || service.boot == "disabled" {
                    let switch = toggler(enabled).size(20);
                    if self.busy {
                        switch.into()
                    } else {
                        switch
                            .on_toggle(|on| Action::Toggle(service.name.clone(), on))
                            .into()
                    }
                } else {
                    text(&service.boot).size(13).color(ui::MUTED).into()
                };
                let indicator = match service.active.as_str() {
                    "active" => ui::GREEN,
                    "failed" => ui::RED,
                    _ => ui::MUTED,
                };
                rows = rows.push(
                    row![
                        column![
                            text(&service.name).size(15),
                            row![
                                text("●").size(11).color(indicator),
                                text(&service.active).size(13)
                            ]
                            .align_y(Alignment::Center)
                            .spacing(5),
                        ]
                        .width(Length::Fill),
                        boot,
                    ]
                    .align_y(Alignment::Center)
                    .spacing(8),
                );
            }
            body = body.push(scrollable(rows).height(110)).push(row![
                ui::tool(
                    ui::Icon::Refresh,
                    "Refresh",
                    (!self.busy).then_some(Action::Refresh)
                ),
                Space::new().width(Length::Fill),
                button("End control").on_press_maybe((!self.busy).then_some(Action::Detach)),
            ]);
        } else {
            let attach = (!self.busy && self.ticket.trim().len() == 64).then_some(Action::Attach);
            body = body
                .push(text("Send a ticket from Simba Robot Settings, or paste it here.").size(14))
                .push(
                    row![
                        text_input("One-use unit ticket", &self.ticket)
                            .secure(true)
                            .on_input(|s| Action::Ticket(Zeroizing::new(s)))
                            .on_submit_maybe(attach.clone()),
                        button("Attach").style(ui::primary).on_press_maybe(attach)
                    ]
                    .spacing(8),
                );
        }
        if !self.error.is_empty() {
            body = body.push(text(&self.error).color(ui::RED).size(13));
        }
        container(body)
            .width(Length::Fill)
            .padding(12)
            .style(ui::panel)
            .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_explicit_unit_invitations_fill_the_ticket() {
        let code = "af".repeat(32);
        let shared = format!("simba-unit-grant:{code}");
        assert_eq!(shared_ticket(&shared), Some(code.as_str()));
        for ordinary in [
            &code,
            &format!("{shared}\nother text"),
            &"simba-unit-grant:z".repeat(4),
        ] {
            assert!(shared_ticket(ordinary).is_none());
        }
        let mut panel = Panel::default();
        panel.receive_ticket(&code);
        assert_eq!(panel.ticket.as_str(), code);
        panel.busy = true;
        panel.receive_ticket(&"00".repeat(32));
        assert_eq!(panel.ticket.as_str(), code);
    }
}
