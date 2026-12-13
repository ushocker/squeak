//! The icon in the notification area, for running without a window in the way.

use std::sync::{Arc, Mutex};

use eframe::egui;
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::app::ACCENT;

#[derive(Clone, Copy)]
pub enum Ask {
    Open,
    Quit,
}

pub struct Tray {
    _icon: TrayIcon,
    asked: Arc<Mutex<Option<Ask>>>,
}

impl Tray {
    /// Has to be called on the window's thread. `ctx` is woken up for clicks.
    pub fn new(ctx: &egui::Context) -> Result<Self, Box<dyn std::error::Error>> {
        let asked = Arc::new(Mutex::new(None));
        let ask = {
            let (asked, ctx) = (asked.clone(), ctx.clone());
            move |what| {
                *asked.lock().unwrap() = Some(what);
                ctx.request_repaint();
            }
        };

        let (open, quit) = (MenuItem::new("Open", true, None), MenuItem::new("Quit", true, None));
        let menu = Menu::with_items(&[&open, &quit])?;
        let (quit, on_menu) = (quit.id().clone(), ask.clone());
        MenuEvent::set_event_handler(Some(Arc::new(move |e: MenuEvent| {
            on_menu(if e.id == quit { Ask::Quit } else { Ask::Open });
        })));
        TrayIconEvent::set_event_handler(Some(move |e| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                ask(Ask::Open);
            }
        }));
        let icon = TrayIconBuilder::new()
            .with_tooltip("squeak")
            .with_icon(picture()?)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()?;
        Ok(Tray { _icon: icon, asked })
    }

    pub fn asked(&self) -> Option<Ask> {
        self.asked.lock().unwrap().take()
    }
}

/// A mouse from above: an oval with a wheel.
fn picture() -> Result<Icon, tray_icon::BadIcon> {
    const SIZE: u32 = 32;
    let pixel = |i: u32| {
        let (x, y) = ((i % SIZE) as f32 - 15.5, (i / SIZE) as f32 - 15.5);
        let edge = 1.0 - ((x / 10.5).powi(2) + (y / 15.5).powi(2)).sqrt();
        let wheel = x.abs() < 2.0 && (-10.0..-3.0).contains(&y);
        let alpha = if wheel { 0.0 } else { (edge * 12.0).clamp(0.0, 1.0) };
        [ACCENT.r(), ACCENT.g(), ACCENT.b(), (alpha * 255.0) as u8]
    };
    Icon::from_rgba((0..SIZE * SIZE).flat_map(pixel).collect(), SIZE, SIZE)
}
