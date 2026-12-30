//! Video played inside the chat: a child web view laid over the message's picture. Attached
//! videos use the web view's own player; for a link to a video site the page (or the site's
//! embed) is loaded and everything but its video is covered.

use wry::{WebContext, WebView, WebViewBuilder};

/// Makes the page's video fill the view and starts it. Sites keep rebuilding their player, so
/// this is repeated for a while.
const VIDEO_ONLY: &str = r#"
(function () {
  if (window.top !== window) return;
  var tries = 0, touched = false;
  // once the viewer has clicked, play and pause are theirs
  addEventListener('pointerdown', function () { touched = true; }, true);
  // Sites pause a video they think nobody is watching (a sign-in prompt, "off screen"); only
  // the viewer, or the app hiding the player, may.
  var pause = HTMLMediaElement.prototype.pause;
  HTMLMediaElement.prototype.pause = function () { if (touched || window.__hidden) pause.call(this); };
  // Everything but the video goes out of sight (menus, sign-in prompts). Done with one style
  // sheet and the browser's top layer, so the site's own layout is left as it is.
  var css = document.createElement('style');
  css.textContent = 'html,body{overflow:hidden!important;background:#000!important}::-webkit-scrollbar{display:none!important}' +
    'body *{visibility:hidden!important}body video:popover-open{visibility:visible!important;opacity:1!important}';
  var v = null;
  function lift() {
    if (!v || !v.isConnected) {
      v = null;
      Array.prototype.forEach.call(document.querySelectorAll('video'), function (other) {
        if (!v || other.offsetWidth * other.offsetHeight > v.offsetWidth * v.offsetHeight) v = other;
      });
    }
    if (v) {
      if (!css.parentNode) document.documentElement.appendChild(css);
      if (!v.matches(':popover-open')) {
        v.setAttribute('popover', 'manual');
        try { v.showPopover(); } catch (e) {}
      }
      v.style.cssText += ';position:fixed!important;inset:0!important;margin:0!important;padding:0!important;border:0!important;width:100vw!important;height:100vh!important;max-width:none!important;max-height:none!important;transform:none!important;object-fit:contain!important;background:#000!important';
      v.controls = true;
      // sites pause videos they think are off screen, so insist for the first seconds
      if (!touched && !window.__hidden && v.paused && !v.ended && tries < 24) {
        v.play().catch(function (e) { if (e.name === 'NotAllowedError') { v.muted = true; v.play().catch(function () {}); } });
      }
    }
    if (++tries < 60) setTimeout(lift, 500);
  }
  document.addEventListener('DOMContentLoaded', lift);
})();
"#;

/// Sites whose videos play here; the player may not navigate anywhere else.
const SITES: [&str; 9] = [
    "facebook.com", "fb.watch", "youtube.com", "youtu.be", "tiktok.com", "instagram.com", "x.com", "twitter.com", "platform.twitter.com",
];

/// For a link whose video can be played here, the address to load.
pub fn video_page(url: &str) -> Option<String> {
    // The browser resolves "..", "\\" and stray control characters after this check, which would
    // turn a "video" link into any other page of the site, opened with the account's session.
    if url.chars().any(|c| c == '\\' || c.is_control() || c.is_whitespace()) {
        return None;
    }
    let rest = url.strip_prefix("https://")?;
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let host = host.strip_prefix("www.").or_else(|| host.strip_prefix("m.")).unwrap_or(host);
    let parts: Vec<&str> = path.split(['?', '#']).next().unwrap_or("").split('/').filter(|p| !p.is_empty()).collect();
    if parts.iter().any(|p| matches!(p.to_ascii_lowercase().replace("%2e", ".").as_str(), "." | "..")) {
        return None;
    }
    let word = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    let number = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit());
    let as_is = || Some(url.to_owned());
    match (host, parts.as_slice()) {
        ("facebook.com" | "web.facebook.com", ["share", "v" | "r", _, ..] | ["reel", _, ..] | ["watch", ..] | [_, "videos", _, ..] | ["groups", _, "videos", ..]) => as_is(),
        ("fb.watch", [_, ..]) => as_is(),
        ("youtube.com", ["watch", ..] | ["shorts" | "live", _, ..]) => as_is(),
        ("youtu.be", [_, ..]) => as_is(),
        ("tiktok.com", [_, "video", id, ..]) if number(id) => as_is(),
        ("vm.tiktok.com" | "vt.tiktok.com", [_, ..]) | ("tiktok.com", ["t", _, ..]) => as_is(),
        ("instagram.com", ["reel" | "reels" | "p" | "tv", code, ..] | [_, "reel" | "p", code, ..]) if word(code) => {
            Some(format!("https://www.instagram.com/p/{code}/embed/"))
        }
        ("x.com" | "twitter.com", [_, "status", id, ..]) if number(id) => Some(format!("https://platform.twitter.com/embed/Tweet.html?id={id}")),
        _ => None,
    }
}

/// The first playable link written in a message.
pub fn video_in(text: &str) -> Option<String> {
    text.split_whitespace().find_map(|word| video_page(word.trim_end_matches(['.', ',', ')', ']', '!', '?'])))
}

/// Where the player may navigate: an attached video stays on its own page, a link on the video
/// sites themselves.
fn allowed(url: &str, attached: bool) -> bool {
    if attached {
        return url.starts_with("file:") || url.starts_with("about:") || url.starts_with("data:");
    }
    if url == "about:blank" {
        return true;
    }
    let host = url.strip_prefix("https://").and_then(|r| r.split(['/', '?', '#']).next()).unwrap_or("");
    SITES.iter().any(|site| host == *site || host.ends_with(&format!(".{site}")))
}

/// A file name may hold characters that mean something else in an address ("#", "?", "%", " ").
fn file_url(path: &str) -> String {
    let mut url = String::from("file:///");
    for b in path.replace('\\', "/").trim_start_matches('/').bytes() {
        if b.is_ascii_alphanumeric() || b"/:-_.~".contains(&b) {
            url.push(b as char);
        } else {
            url.push_str(&format!("%{b:02X}"));
        }
    }
    url
}

#[derive(Clone)]
pub enum Target {
    /// An attached video: a cached file path or its https address, already checked by the caller.
    Media(String),
    /// An address from `video_page`.
    Page(String),
}

pub struct Player {
    webview: WebView,
    _context: Box<WebContext>,
    bounds: Bounds,
    visible: bool,
}

/// Position and size in physical pixels.
pub type Bounds = (i32, i32, u32, u32);

impl Player {
    pub fn new<W: raw_window_handle::HasWindowHandle>(window: &W, target: &Target, bounds: Bounds, cookies: Option<&str>) -> Option<Self> {
        let dir = crate::vault::data_dir().join("webview-inline");
        let _ = std::fs::create_dir_all(&dir);
        let mut context = Box::new(WebContext::new(Some(dir)));
        let attached = matches!(target, Target::Media(_));
        let builder = WebViewBuilder::with_web_context(&mut context)
            .with_bounds(rect(bounds))
            .with_autoplay(true)
            // Facebook's session cookies are put in below: they must not reach the disk, where
            // they would outlive a sign-out or an account switch
            .with_incognito(true)
            .with_navigation_handler(move |url| allowed(&url, attached))
            .with_new_window_req_handler(|_| false);
        let builder = match target {
            Target::Media(src) if src.starts_with("https://") => {
                let src = src.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;");
                builder.with_html(format!(
                    "<body style=\"margin:0;background:#000\"><video src=\"{src}\" controls autoplay style=\"width:100vw;height:100vh;object-fit:contain\"></video>"
                ))
            }
            Target::Media(path) => builder.with_url(file_url(path)),
            // the page is loaded below, once its cookies are in place
            Target::Page(_) => builder.with_initialization_script(VIDEO_ONLY),
        };
        let webview = builder.build_as_child(window).ok()?;
        if let Target::Page(url) = target {
            if let Some(cookies) = cookies.filter(|_| url.starts_with("https://www.facebook.com/") || url.starts_with("https://fb.watch/")) {
                seed_cookies(&webview, cookies);
            }
            webview.load_url(url).ok()?;
        }
        Some(Self { webview, _context: context, bounds, visible: true })
    }

    /// Follows the message as it scrolls; `None` hides and pauses the video.
    pub fn place(&mut self, bounds: Option<Bounds>) {
        if let Some(bounds) = bounds {
            if bounds != self.bounds {
                self.bounds = bounds;
                let _ = self.webview.set_bounds(rect(bounds));
            }
        }
        if bounds.is_some() != self.visible {
            self.visible = bounds.is_some();
            if !self.visible {
                let _ = self.webview.evaluate_script("window.__hidden = true; document.querySelectorAll('video').forEach(function (v) { v.pause(); });");
            }
            if self.visible {
                let _ = self.webview.evaluate_script("window.__hidden = false;");
            }
            let _ = self.webview.set_visible(self.visible);
        }
    }
}

fn rect((x, y, w, h): Bounds) -> wry::Rect {
    wry::Rect {
        position: wry::dpi::PhysicalPosition::new(x, y).into(),
        size: wry::dpi::PhysicalSize::new(w, h).into(),
    }
}

/// The signed-in account's cookies, so a video only its members can see still plays.
#[cfg(windows)]
fn seed_cookies(webview: &WebView, cookies: &str) {
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_2;
    use windows::core::{Interface, PCWSTR};
    use wry::WebViewExtWindows;

    let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let Ok(core) = (unsafe { webview.controller().CoreWebView2() }) else { return };
    let Ok(core2) = core.cast::<ICoreWebView2_2>() else { return };
    let Ok(manager) = (unsafe { core2.CookieManager() }) else { return };
    for part in cookies.split(';') {
        let Some((name, value)) = part.trim().split_once('=') else { continue };
        if name.is_empty() || value.is_empty() {
            continue;
        }
        let (n, v, domain, path) = (wide(name), wide(value), wide(".facebook.com"), wide("/"));
        unsafe {
            if let Ok(cookie) = manager.CreateCookie(PCWSTR(n.as_ptr()), PCWSTR(v.as_ptr()), PCWSTR(domain.as_ptr()), PCWSTR(path.as_ptr())) {
                let _ = cookie.SetIsSecure(true);
                let _ = cookie.SetIsHttpOnly(matches!(name, "xs" | "fr" | "sb" | "datr"));
                let _ = manager.AddOrUpdateCookie(&cookie);
            }
        }
    }
}

/// Elsewhere the link plays as a visitor would see it.
#[cfg(not(windows))]
fn seed_cookies(_: &WebView, _: &str) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_video_links_on_known_sites_play_in_the_chat() {
        for url in [
            "https://www.facebook.com/share/v/1925LvtyhU/",
            "https://www.facebook.com/reel/1",
            "https://www.facebook.com/page/videos/2",
            "https://youtu.be/abc",
            "https://www.youtube.com/watch?v=abc",
            "https://www.tiktok.com/@a/video/123",
            "https://vt.tiktok.com/ZS1/",
            "https://www.instagram.com/reel/Cx1_-a/?igsh=1",
            "https://x.com/a/status/99?s=20",
            "https://twitter.com/a/status/99",
        ] {
            let page = video_page(url).unwrap_or_else(|| panic!("{url}"));
            assert!(allowed(&page, false), "{page}");
        }
        for url in [
            "https://www.facebook.com/share/p/1",
            "https://evil.example/reel/1",
            "https://facebook.com.evil.example/reel/1",
            "http://youtu.be/abc",
            "https://x.com/a",
            "https://notx.com/a/status/1",
            // these leave the video path once the browser resolves them
            "https://www.facebook.com/watch/../settings",
            "https://www.facebook.com/reel/1/../../settings",
            "https://www.facebook.com/watch/%2e%2E/settings",
            "https://www.facebook.com/watch/.%2e/settings",
            "https://www.facebook.com/watch/..\\settings",
            "https://www.facebook.com/watch/.\t./settings",
            "https://www.facebook.com/watch/./x",
        ] {
            assert!(video_page(url).is_none(), "{url}");
        }
        assert!(!allowed("https://facebook.com.evil.example/", false));
        assert!(!allowed("https://notx.com/", false));
        assert!(!allowed("file:///C:/secret.html", false));
        assert!(!allowed("https://www.facebook.com/reel/1", true));
        assert_eq!(file_url("C:\\a b\\100%#é?.mp4"), "file:///C:/a%20b/100%25%23%C3%A9%3F.mp4");
        assert_eq!(file_url("/Users/a/x.mp4"), "file:///Users/a/x.mp4");
        assert_eq!(video_in("xem đi https://youtu.be/abc.").as_deref(), Some("https://youtu.be/abc"));
        assert!(video_in("không có link").is_none());
    }
}
