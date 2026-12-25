use gpui::*;
use std::borrow::Cow;

/// Hand-drawn 24 px icon set, compiled into the binary.
pub struct Icons;

const STROKE: &str = r#"fill="none" stroke="black" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round""#;

fn body(name: &str) -> Option<(bool, &'static str)> {
    Some(match name {
        "home" => (false, r#"<path d="M4 11.2 12 4.5l8 6.7V19a1.2 1.2 0 0 1-1.2 1.2H15v-5.4H9v5.4H5.200A1.200 1.200 0 0 1 4 19z"/>"#),
        "search" => (false, r#"<circle cx="10.800" cy="10.800" r="6.300"/><path d="m15.500 15.500 4.500 4.500"/>"#),
        "songs" => (false, r#"<circle cx="7" cy="17.500" r="2.700"/><circle cx="17" cy="15.500" r="2.700"/><path d="M9.700 17.500V6.200l10-2v11.300"/>"#),
        "albums" => (false, r#"<circle cx="12" cy="12" r="8.300"/><circle cx="12" cy="12" r="2.300"/><path d="M12 6.600a5.400 5.400 0 0 1 5.400 5.400"/>"#),
        "artists" => (false, r#"<circle cx="12" cy="8.200" r="3.900"/><path d="M4.800 20c.7-4 3.600-5.900 7.200-5.900s6.500 1.900 7.200 5.900"/>"#),
        "heart" => (false, r#"<path d="M12 19.800C5.600 15.600 3.700 12.400 3.700 9.300a4.300 4.300 0 0 1 8.300-1.600 4.300 4.300 0 0 1 8.300 1.600c0 3.100-1.900 6.300-8.300 10.500z"/>"#),
        "heart-on" => (true, r#"<path d="M12 20.700C5.200 16.300 2.900 12.900 2.900 9.300a5.100 5.100 0 0 1 9.100-3.100 5.100 5.100 0 0 1 9.100 3.100c0 3.600-2.300 7-9.100 11.400z"/>"#),
        "download" => (false, r#"<path d="M12 4v11M7.500 10.800 12 15.300l4.500-4.500M4.800 19.800h14.400"/>"#),
        "sound" => (false, r#"<path d="M6 4v5M6 14v6M12 4v9M12 18v2M18 4v2.500M18 11.500V20"/><circle cx="6" cy="11.500" r="2.200"/><circle cx="12" cy="15.500" r="2.200"/><circle cx="18" cy="9" r="2.200"/>"#),
        "settings" => (false, r#"<path d="M4 7h9M18.500 7H20M4 17h1.500M11 17h9"/><circle cx="15.700" cy="7" r="2.600"/><circle cx="8.300" cy="17" r="2.600"/>"#),
        "play" => (true, r#"<path d="M7.300 4.900c0-1.100 1.200-1.800 2.200-1.200l10 7a1.500 1.500 0 0 1 0 2.600l-10 7c-1 .6-2.200-.1-2.200-1.200z"/>"#),
        "pause" => (true, r#"<rect x="6" y="4" width="4.300" height="16" rx="1.500"/><rect x="13.700" y="4" width="4.300" height="16" rx="1.500"/>"#),
        "next" => (true, r#"<path d="M5 6.300c0-1 1.100-1.600 2-1l7.800 5.500a1.500 1.500 0 0 1 0 2.400L7 18.700c-.9.6-2 0-2-1z"/><rect x="16.700" y="5" width="2.600" height="14" rx="1.300"/>"#),
        "prev" => (true, r#"<path d="M19 6.300c0-1-1.100-1.600-2-1l-7.800 5.500a1.500 1.500 0 0 0 0 2.400l7.800 5.500c.9.6 2 0 2-1z"/><rect x="4.700" y="5" width="2.600" height="14" rx="1.300"/>"#),
        "shuffle" => (false, r#"<path d="M3.800 7h2.700c2 0 3.200.9 4.300 2.500l2.400 5c1.100 1.600 2.300 2.500 4.300 2.500h2.300M3.800 17h2.700c1.300 0 2.300-.4 3.100-1.100M14.400 8.100c.8-.7 1.800-1.100 3.100-1.100h2.300M17.500 4.500 20 7l-2.500 2.500M17.500 14.500 20 17l-2.500 2.500"/>"#),
        "repeat" => (false, r#"<path d="M4.500 11V9.500A3 3 0 0 1 7.500 6.500h11M16 4l2.500 2.500L16 9M19.500 13v1.500a3 3 0 0 1-3 3h-11M8 20l-2.500-2.500L8 15"/>"#),
        "repeat-one" => (false, r#"<path d="M4.500 11V9.500A3 3 0 0 1 7.500 6.500h11M16 4l2.500 2.500L16 9M19.500 13v1.500a3 3 0 0 1-3 3h-11M8 20l-2.500-2.500L8 15M11 10.800l1.300-.8v4.200"/>"#),
        "volume" => (false, r#"<path d="M4 9.700v4.600h3.200L12 18.500v-13L7.200 9.700zM15.500 9.300a4 4 0 0 1 0 5.400M18 6.800a7.500 7.500 0 0 1 0 10.400"/>"#),
        "mute" => (false, r#"<path d="M4 9.700v4.600h3.200L12 18.500v-13L7.200 9.700zM16 9.700l4.600 4.600M20.600 9.700 16 14.300"/>"#),
        "queue" => (false, r#"<path d="M4 6.500h16M4 11.500h9.500M4 16.500h9.500"/><path d="m17 13 3.800 2.500L17 18z" fill="black"/>"#),
        "lyrics" => (false, r#"<path d="M4.500 5h15v11h-8l-4 3.500V16h-3zM8 9h8M8 12h5"/>"#),
        "plus" => (false, r#"<path d="M12 5v14M5 12h14"/>"#),
        "close" => (false, r#"<path d="m6.500 6.500 11 11M17.500 6.500l-11 11"/>"#),
        "min" => (false, r#"<path d="M6 12.500h12"/>"#),
        "max" => (false, r#"<rect x="6.500" y="6.500" width="11" height="11" rx="1.800"/>"#),
        "back" => (false, r#"<path d="M14.500 5.500 8 12l6.500 6.500"/>"#),
        "down" => (false, r#"<path d="M5.500 9.500 12 16l6.500-6.500"/>"#),
        "expand" => (false, r#"<path d="M5.500 14.500 12 8l6.500 6.500"/>"#),
        "dots" => (true, r#"<circle cx="5.500" cy="12" r="1.700"/><circle cx="12" cy="12" r="1.700"/><circle cx="18.500" cy="12" r="1.700"/>"#),
        "check" => (false, r#"<path d="m5 12.800 4.600 4.500L19 7.500"/>"#),
        "folder" => (false, r#"<path d="M3.800 7a1.700 1.700 0 0 1 1.700-1.700h4l2 2.400h7a1.700 1.700 0 0 1 1.700 1.700v7.900a1.700 1.700 0 0 1-1.700 1.700h-13A1.700 1.700 0 0 1 3.800 17.300z"/>"#),
        "trash" => (false, r#"<path d="M5 7h14M9.500 7V4.800h5V7M7 7l.8 12.500h8.400L17 7"/>"#),
        "list" => (false, r#"<path d="M9 6.500h11M9 12h11M9 17.500h11M4.500 6.500h.1M4.500 12h.1M4.500 17.500h.1"/>"#),
        "wave" => (false, r#"<path d="M3 9c3-3.500 6-3.500 9 0s6 3.500 9 0M3 15.500c3-3.500 6-3.500 9 0s6 3.500 9 0"/>"#),
        _ => return None,
    })
}

impl AssetSource for Icons {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        let name = path.trim_start_matches("icons/").trim_end_matches(".svg");
        Ok(body(name).map(|(filled, b)| {
            let attrs = if filled { r#"fill="black""# } else { STROKE };
            format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" {attrs}>{b}</svg>"#).into_bytes().into()
        }))
    }
    fn list(&self, _: &str) -> Result<Vec<SharedString>> {
        Ok(vec![])
    }
}

pub fn icon(name: &str, size: f32, color: Hsla) -> Svg {
    svg().path(format!("icons/{name}.svg")).size(px(size)).flex_none().text_color(color)
}
