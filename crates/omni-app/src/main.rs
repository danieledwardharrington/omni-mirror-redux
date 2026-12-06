//! Omni Mirror desktop application entry point.

use std::collections::BTreeMap;

use iced::widget::{button, column, container, row, text};
use iced::{Background, Border, Element, Length, Subscription, Task, Theme, window};
use omni_scrcpy::SCRCPY_SERVER_VERSION;
use omni_ui::{LayoutMode, MaterialPalette, ThemeMode};

fn main() -> iced::Result {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();

    if let Err(err) = omni_media::init_media_backend() {
        tracing::warn!(error = %err, "media backend initialization skipped");
    }

    iced::daemon(AppState::new, AppState::update, AppState::view)
        .title(AppState::title)
        .theme(AppState::theme)
        .subscription(AppState::subscription)
        .run()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WindowKind {
    Hub,
    PopoutPreview,
}

#[derive(Debug)]
struct WindowEntry {
    kind: WindowKind,
    title: String,
}

struct AppState {
    theme_mode: ThemeMode,
    layout_mode: LayoutMode,
    windows: BTreeMap<window::Id, WindowEntry>,
    popout_counter: usize,
}

#[derive(Debug, Clone)]
enum Message {
    WindowOpened(window::Id, WindowKind),
    WindowClosed(window::Id),
    ToggleTheme,
    ToggleLayout,
    OpenPopoutPreview,
}

impl AppState {
    fn new() -> (Self, Task<Message>) {
        let (_, open_task) = window::open(window::Settings::default());
        (
            Self {
                theme_mode: ThemeMode::default(),
                layout_mode: LayoutMode::default(),
                windows: BTreeMap::new(),
                popout_counter: 0,
            },
            open_task.map(|id| Message::WindowOpened(id, WindowKind::Hub)),
        )
    }

    fn title(&self, window_id: window::Id) -> String {
        self.windows
            .get(&window_id)
            .map(|entry| entry.title.clone())
            .unwrap_or_else(|| String::from("Omni Mirror"))
    }

    fn theme(&self, _window_id: window::Id) -> Theme {
        MaterialPalette::for_mode(self.theme_mode).into_iced_theme(self.theme_mode)
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::WindowOpened(id, kind) => {
                let title = match kind {
                    WindowKind::Hub => String::from("Omni Mirror"),
                    WindowKind::PopoutPreview => {
                        self.popout_counter += 1;
                        format!("Device Window {}", self.popout_counter)
                    }
                };
                self.windows.insert(id, WindowEntry { kind, title });
                Task::none()
            }
            Message::WindowClosed(id) => {
                self.windows.remove(&id);
                if self.windows.is_empty() {
                    return iced::exit();
                }
                Task::none()
            }
            Message::ToggleTheme => {
                self.theme_mode = match self.theme_mode {
                    ThemeMode::Dark => ThemeMode::Light,
                    ThemeMode::Light => ThemeMode::Dark,
                };
                Task::none()
            }
            Message::ToggleLayout => {
                self.layout_mode = match self.layout_mode {
                    LayoutMode::Studio => LayoutMode::Lean,
                    LayoutMode::Lean => LayoutMode::Studio,
                };
                Task::none()
            }
            Message::OpenPopoutPreview => {
                let (_, open_task) = window::open(window::Settings::default());
                open_task.map(|id| Message::WindowOpened(id, WindowKind::PopoutPreview))
            }
        }
    }

    fn view(&self, window_id: window::Id) -> Element<'_, Message> {
        let palette = MaterialPalette::for_mode(self.theme_mode);
        let kind = self
            .windows
            .get(&window_id)
            .map(|entry| entry.kind)
            .unwrap_or(WindowKind::Hub);

        match kind {
            WindowKind::Hub => self.view_hub(palette),
            WindowKind::PopoutPreview => self.view_popout(palette, window_id),
        }
    }

    fn view_hub(&self, palette: MaterialPalette) -> Element<'_, Message> {
        let theme_label = match self.theme_mode {
            ThemeMode::Dark => "Switch to Light Theme",
            ThemeMode::Light => "Switch to Dark Theme",
        };
        let layout_label = match self.layout_mode {
            LayoutMode::Studio => "Switch to Lean Mode",
            LayoutMode::Lean => "Switch to Studio Mode",
        };

        let header = row![
            text("Omni Mirror").size(20),
            text(format!("scrcpy-server {}", SCRCPY_SERVER_VERSION)).size(13),
        ]
        .spacing(16);

        let controls = row![
            button(text(theme_label)).on_press(Message::ToggleTheme),
            button(text(layout_label)).on_press(Message::ToggleLayout),
            button(text("Open Device Window")).on_press(Message::OpenPopoutPreview),
        ]
        .spacing(12);

        let summary = container(
            column![
                text("Native Rust Workspace Initialized").size(16),
                text(format!(
                    "Theme: {:?} | Layout: {:?}",
                    self.theme_mode, self.layout_mode
                ))
                .size(13),
                text("Phase 0 shell ready for Phase 1 ADB tracking and Phase 2 scrcpy streaming.")
                    .size(13),
            ]
            .spacing(8),
        )
        .padding(20)
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.surface_container)),
            border: Border {
                color: palette.outline_variant,
                width: 1.0,
                radius: 12.0.into(),
            },
            ..Default::default()
        });

        container(column![header, controls, summary].spacing(20).padding(24))
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    fn view_popout(&self, palette: MaterialPalette, window_id: window::Id) -> Element<'_, Message> {
        let title = self.title(window_id);
        let body = container(
            column![
                text(title).size(18),
                text("Pop-out mirror viewport container").size(13),
            ]
            .spacing(8),
        )
        .padding(24)
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.surface_container)),
            border: Border {
                color: palette.outline_variant,
                width: 1.0,
                radius: 12.0.into(),
            },
            ..Default::default()
        });

        container(body)
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .into()
    }

    fn subscription(&self) -> Subscription<Message> {
        window::close_events().map(Message::WindowClosed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggles_theme_and_layout_modes() {
        let mut state = AppState {
            theme_mode: ThemeMode::Dark,
            layout_mode: LayoutMode::Studio,
            windows: BTreeMap::new(),
            popout_counter: 0,
        };

        let _ = state.update(Message::ToggleTheme);
        assert_eq!(state.theme_mode, ThemeMode::Light);

        let _ = state.update(Message::ToggleLayout);
        assert_eq!(state.layout_mode, LayoutMode::Lean);
    }
}
