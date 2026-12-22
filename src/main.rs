#![recursion_limit = "512"]
// Almac Browruster: one window, the pixel UI (ui/) as the chrome, one system WebView (WKWebView) per awake tab.
// Same data files and the same UI <-> main messages as the Electron version (window.almac.cmd / ask / on*).
mod adblock;
mod app;
mod cookie_import;
#[cfg(target_os = "macos")]
mod dl;
mod lookalike;
mod store;
#[cfg(target_os = "macos")]
mod tls;
mod updater;
mod vault;

use app::{App, Ev};
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use std::time::{Duration, Instant};

fn main() {
    let event_loop = EventLoopBuilder::<Ev>::with_user_event().build();
    let mut app = App::new(&event_loop);
    let mut next_tick = Instant::now();
    event_loop.run(move |event, _, flow| {
        match event {
            Event::NewEvents(StartCause::Init) => app.start(),
            Event::UserEvent(ev) => app.handle(ev),
            Event::WindowEvent { event: WindowEvent::Resized(_), .. } => app.layout_and_render(),
            Event::WindowEvent { event: WindowEvent::Focused(true), .. } => app.on_focus(),
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => {
                app.save_all();
                *flow = ControlFlow::Exit;
                return;
            }
            Event::Opened { urls } => urls.iter().for_each(|u| app.open_from_outside(u.as_str())),
            Event::LoopDestroyed => app.save_all(),
            _ => {}
        }
        if Instant::now() >= next_tick {
            app.tick();
            next_tick = Instant::now() + Duration::from_secs(1);
        }
        app.flush_if_dirty();
        *flow = ControlFlow::WaitUntil(if app.render_pending() { Instant::now() + Duration::from_millis(100) } else { next_tick });
    });
}
