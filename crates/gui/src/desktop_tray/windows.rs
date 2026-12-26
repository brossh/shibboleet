//! Notification-area icon. Windows ties an icon to the message loop of the
//! thread that made it, so it lives on a thread of its own.

use crate::i18n::tr;
use super::Snapshot;
use crate::core::{Core, UiEvent};
use platform::shell::ThreadLoop;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

#[derive(Clone, Copy)]
enum Action {
    Show,
    Terminal(u64),
    Sftp(u64),
    Logout(u64),
    Exit,
}

type Actions = Arc<Mutex<HashMap<MenuId, Action>>>;

pub struct TrayController {
    snapshot: Arc<Mutex<Snapshot>>,
    thread: Option<(ThreadLoop, std::thread::JoinHandle<()>)>,
}

impl TrayController {
    pub fn start(core: Arc<Core>) -> Self {
        let snapshot = Arc::new(Mutex::new(Snapshot::default()));
        let thread = if cfg!(test) { None } else { spawn(core, snapshot.clone()) };
        Self { snapshot, thread }
    }

    pub fn refresh(&self, sessions: usize, connecting: usize) {
        let next = Snapshot::from_counts(sessions, connecting);
        let previous = std::mem::replace(&mut *self.snapshot.lock().unwrap_or_else(|p| p.into_inner()), next);
        if previous != next {
            if let Some((thread, _)) = &self.thread {
                thread.wake();
            }
        }
    }
}

impl Drop for TrayController {
    fn drop(&mut self) {
        // Ending the thread removes the icon; otherwise a dead one stays until hovered.
        if let Some((thread, handle)) = self.thread.take() {
            thread.quit();
            let _ = handle.join();
        }
    }
}

fn spawn(core: Arc<Core>, snapshot: Arc<Mutex<Snapshot>>) -> Option<(ThreadLoop, std::thread::JoinHandle<()>)> {
    let (tx, rx) = std::sync::mpsc::channel();
    let worker = move || {
        let _ = tx.send(ThreadLoop::current());
        let actions = Actions::default();
        let tray = match build(&core, &actions) {
            Ok(tray) => tray,
            Err(error) => return core.error(format!("System tray unavailable: {error}")),
        };
        let (menu_core, menu_actions) = (core.clone(), actions.clone());
        MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            let action = menu_actions.lock().unwrap_or_else(|p| p.into_inner()).get(&event.id).copied();
            if let Some(action) = action {
                run(&menu_core, action);
            }
        })));
        let click_core = core.clone();
        TrayIconEvent::set_event_handler(Some(move |event| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                run(&click_core, Action::Show);
            }
        }));
        ThreadLoop::run(|| {
            let title = snapshot.lock().unwrap_or_else(|p| p.into_inner()).title();
            let _ = tray.set_tooltip(Some(title));
            match menu(&core, &actions) {
                Ok(menu) => tray.set_menu(Some(Box::new(menu))),
                Err(error) => log::warn!("tray menu: {error}"),
            }
        });
    };
    match std::thread::Builder::new().name("brossh-tray".into()).spawn(worker) {
        Ok(handle) => rx.recv().ok().map(|thread| (thread, handle)),
        Err(error) => {
            log::warn!("tray thread: {error}");
            None
        }
    }
}

fn build(core: &Arc<Core>, actions: &Actions) -> Result<TrayIcon, String> {
    let image = eframe::icon_data::from_png_bytes(include_bytes!("../../../../assets/brossh-32.png"))
        .map_err(|e| e.to_string())?;
    let icon = Icon::from_rgba(image.rgba, image.width, image.height).map_err(|e| e.to_string())?;
    TrayIconBuilder::new()
        .with_icon(icon)
        .with_tooltip(Snapshot::default().title())
        .with_menu(Box::new(menu(core, actions).map_err(|e| e.to_string())?))
        .with_menu_on_left_click(false)
        .build()
        .map_err(|e| e.to_string())
}

fn menu(core: &Arc<Core>, actions: &Actions) -> Result<Menu, tray_icon::menu::Error> {
    let mut map = HashMap::new();
    let mut item = |text: &str, action| {
        // `&` marks an access key in Windows menus.
        let item = MenuItem::new(text.replace('&', "&&"), true, None);
        map.insert(item.id().clone(), action);
        item
    };
    let sessions: Vec<_> = core.sessions().into_iter().filter(|s| !s.session.is_closed()).collect();
    let mut group = |title: &str, action: fn(u64) -> Action| {
        let submenu = Submenu::new(title, !sessions.is_empty());
        for session in &sessions {
            submenu.append(&item(&session.label().to_string(), action(session.id)))?;
        }
        Ok::<_, tray_icon::menu::Error>(submenu)
    };
    let (terminals, sftp, logout) =
        (group(tr("Open terminal"), Action::Terminal)?, group(tr("Open SFTP"), Action::Sftp)?, group(tr("Log out"), Action::Logout)?);
    let (show, exit) = (item(tr("Show Shibboleet"), Action::Show), item(tr("Exit"), Action::Exit));
    let menu = Menu::new();
    menu.append_items(&[
        &show,
        &PredefinedMenuItem::separator(),
        &terminals,
        &sftp,
        &logout,
        &PredefinedMenuItem::separator(),
        &exit,
    ])?;
    *actions.lock().unwrap_or_else(|p| p.into_inner()) = map;
    Ok(menu)
}

fn run(core: &Arc<Core>, action: Action) {
    match action {
        Action::Show => core.notify(UiEvent::ShowWindow),
        Action::Terminal(session_id) => core.notify(UiEvent::OpenTerminal { session_id }),
        Action::Sftp(session_id) => core.notify(UiEvent::OpenSftp { session_id }),
        Action::Exit => core.notify(UiEvent::Quit),
        Action::Logout(id) => {
            let worker = core.clone();
            core.runtime().spawn(async move {
                if let Err(error) = worker.close_session(id).await {
                    worker.error(format!("Could not log out: {error}"));
                }
            });
        }
    }
}
