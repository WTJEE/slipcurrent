#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod downloads;
mod glass;
mod library;
mod model;
mod net;
mod paths;
mod sight;
mod single;
mod soloist;
mod sources;
mod spotify;
mod ui;

use gpui::*;

actions!(slipcurrent, [Quit, Hide]);

/// The menu at the top of the screen, which a Mac expects.
fn menu(cx: &mut App) {
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.bind_keys([KeyBinding::new("cmd-q", Quit, None), KeyBinding::new("cmd-w", Quit, None), KeyBinding::new("cmd-h", Hide, None)]);
    cx.set_menus([Menu::new("Slipcurrent").items([MenuItem::action("Hide Slipcurrent", Hide), MenuItem::separator(), MenuItem::action("Quit Slipcurrent", Quit)])]);
}

/// Static weights cut from Inter (SIL Open Font License).
const INTER: [&[u8]; 4] = [
    include_bytes!("../assets/fonts/Inter-Regular.ttf"),
    include_bytes!("../assets/fonts/Inter-Medium.ttf"),
    include_bytes!("../assets/fonts/Inter-SemiBold.ttf"),
    include_bytes!("../assets/fonts/Inter-Bold.ttf"),
];

fn main() {
    if !single::settle() {
        return;
    }
    gpui_platform::application().with_assets(ui::icons::Icons).run(|cx: &mut App| {
        if cfg!(target_os = "macos") {
            menu(cx);
        }
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        if let Err(e) = cx.text_system().add_fonts(INTER.iter().map(|f| (*f).into()).collect()) {
            eprintln!("Inter could not be loaded, using the system font: {e}");
        }
        let bounds = Bounds::centered(None, size(px(1320.), px(840.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(980.), px(640.))),
            titlebar: Some(TitlebarOptions {
                title: Some("Slipcurrent".into()),
                appears_transparent: true,
                traffic_light_position: Some(point(px(24.), px(28.))),
            }),
            app_owns_titlebar_drag: true,
            app_id: Some("Slipcurrent".into()),
            ..Default::default()
        };
        cx.open_window(options, |window, cx| cx.new(|cx| ui::Frame::new(window, cx))).detach_and_log_err(cx);
        cx.activate(true);
    });
}
