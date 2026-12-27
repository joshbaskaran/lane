//! An opt-in StatusNotifierItem. Only GPUI's foreground task touches windows.
use crate::ui::device::{Device, Plans};
use gpui::{prelude::*, *};
use ksni::{
    blocking::{Handle, TrayMethods},
    menu::StandardItem,
};
use std::{cell::RefCell, rc::Rc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Show(usize),
    Quit,
}
struct Item(async_channel::Sender<Action>);

fn icon(size: i32) -> ksni::Icon {
    let mut data = Vec::new();
    for y in 0..size {
        for x in 0..size {
            let u = (x * 32 + 16) / size;
            let v = (y * 32 + 16) / size;
            let dx = (u - u.clamp(7, 24)).abs();
            let dy = (v - v.clamp(7, 24)).abs();
            let stripe = u + (v - 16) / 4;
            let pixel = if dx * dx + dy * dy > 42 {
                [0, 0, 0, 0]
            } else if (6..26).contains(&v)
                && ((8..12).contains(&stripe) || (20..24).contains(&stripe))
            {
                [255, 45, 212, 191]
            } else if (15..17).contains(&stripe) && (v / 4) % 2 == 0 && (5..29).contains(&v) {
                [255, 238, 247, 245]
            } else {
                [255, 22, 39, 41]
            };
            data.extend(pixel);
        }
    }
    ksni::Icon {
        width: size,
        height: size,
        data,
    }
}

impl ksni::Tray for Item {
    fn id(&self) -> String {
        "lane".into()
    }
    fn title(&self) -> String {
        "Lane".into()
    }
    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        [16, 24, 32, 48, 64].into_iter().map(icon).collect()
    }
    fn activate(&mut self, _: i32, _: i32, _: Option<String>) {
        let _ = self.0.try_send(Action::Show(0));
    }
    fn tray_unavailable(&self, reason: ksni::Error) -> bool {
        eprintln!("Lane tray disconnected: {reason}");
        self.0.close();
        false
    }
    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        let entry = |label: &str, action: Action| {
            StandardItem {
                label: label.into(),
                activate: Box::new(move |item: &mut Item, _| {
                    let _ = item.0.try_send(action);
                }),
                ..Default::default()
            }
            .into()
        };
        vec![
            entry("Networks", Action::Show(0)),
            entry("Applications", Action::Show(1)),
            entry("Routing lab", Action::Show(2)),
            entry("Usage", Action::Show(3)),
            entry("Setup", Action::Show(4)),
            entry("Troubleshoot", Action::Show(5)),
            ksni::MenuItem::Separator,
            entry("Quit Lane", Action::Quit),
        ]
    }
}

pub struct Tray {
    handle: Handle<Item>,
    events: async_channel::Receiver<Action>,
}
pub fn connect() -> Option<Tray> {
    let (send, events) = async_channel::bounded(16);
    match Item(send).spawn() {
        Ok(handle) => Some(Tray { handle, events }),
        Err(e) => {
            eprintln!("Lane tray unavailable: {e}. Opening a regular window.");
            None
        }
    }
}
impl Tray {
    pub fn run(self, cx: &mut App) {
        cx.set_quit_mode(QuitMode::Explicit);
        let plans = cx.new(|_| Plans::default());
        cx.spawn(async move |cx| {
            // Preserve launch controls across closes while releasing the history
            // writer and discovery subscription when there is no window.
            let view = Rc::new(RefCell::new(None::<WeakEntity<Device>>));
            let _handle = self.handle;
            let mut next = Ok(Action::Show(0));
            while let Ok(action) = next {
                let Action::Show(tab) = action else {
                    cx.update(|cx| cx.quit());
                    return;
                };
                let raised = cx.update(|cx| {
                    let Some(handle) = cx.windows().first().copied() else {
                        return false;
                    };
                    let Some(device) = view.borrow().as_ref().and_then(|v| v.upgrade()) else {
                        return false;
                    };
                    handle
                        .update(cx, |_, window, cx| {
                            device.update(cx, |s, cx| s.tray_page(Some(tab), cx));
                            window.activate_window();
                        })
                        .is_ok()
                });
                if !raised {
                    let slot = view.clone();
                    let plans = plans.clone();
                    let result = cx
                        .open_window(
                            cx.update(|cx| crate::window_options(true, cx)),
                            move |window, cx| {
                                let device = cx.new(|cx| Device::with_plans(window, cx, plans));
                                device.update(cx, |s, cx| s.tray_page(Some(tab), cx));
                                *slot.borrow_mut() = Some(device.downgrade());
                                cx.new(|cx| gpui_component::Root::new(device, window, cx))
                            },
                        )
                        .await;
                    if let Err(e) = result {
                        eprintln!("Lane window: {e}");
                        cx.update(|cx| cx.quit());
                        return;
                    }
                }
                cx.update(|cx| cx.activate(true));
                next = self.events.recv().await;
            }
            cx.update(|cx| {
                if let Some(device) = view.borrow().as_ref().and_then(|v| v.upgrade()) {
                    device.update(cx, |s, cx| s.tray_page(None, cx));
                }
                cx.set_quit_mode(QuitMode::LastWindowClosed);
                if cx.windows().is_empty() {
                    cx.quit();
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{Action, Item};
    use ksni::Tray as _;
    #[test]
    fn activate_and_menu_dispatch_only_window_actions() {
        let (tx, rx) = async_channel::bounded(8);
        let mut item = Item(tx);
        item.activate(0, 0, None);
        assert_eq!(rx.try_recv(), Ok(Action::Show(0)));
        for entry in item.menu() {
            if let ksni::MenuItem::Standard(button) = entry {
                (button.activate)(&mut item, None);
            }
        }
        for i in 0..6 {
            assert_eq!(rx.try_recv(), Ok(Action::Show(i)));
        }
        assert_eq!(rx.try_recv(), Ok(Action::Quit));
        for image in item.icon_pixmap() {
            assert_eq!(image.data.len(), (image.width * image.height * 4) as usize);
        }
    }
}
