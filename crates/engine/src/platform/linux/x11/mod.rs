//! X11: monitors from RandR, windows from the window manager's client list, screen content
//! through XShm, XDamage and XFixes.

mod capture;
mod clipboard;
#[cfg(test)]
pub(super) mod tests;

pub use capture::Capture;
pub use clipboard::copy_file;

use crate::{
    Error, Result,
    frame::{Image, Rect},
    platform::{Display, Source, Window, guard, locate},
    pointer::{LEFT, RIGHT},
};
use std::cell::RefCell;
use x11rb::{
    atom_manager,
    connection::Connection,
    protocol::{
        composite::ConnectionExt as _,
        randr::ConnectionExt as _,
        xproto::{AtomEnum, ConnectionExt as _, ImageFormat, KeyButMask, MapState},
    },
    rust_connection::RustConnection,
};

atom_manager! {
    Atoms: AtomsCookie {
        _NET_CLIENT_LIST,
        _NET_WM_CM_S0,
        _NET_WM_ICON,
        _NET_WM_NAME,
        _NET_WM_PID,
        _NET_WM_WINDOW_TYPE,
        _NET_WM_WINDOW_TYPE_DESKTOP,
        _NET_WM_WINDOW_TYPE_DOCK,
        UTF8_STRING,
    }
}

pub(super) fn fail(e: impl std::fmt::Display) -> Error {
    Error::platform("Reading the screen", e)
}

/// The connection and the root window of the default screen.
fn connect() -> Result<(RustConnection, u32)> {
    let (conn, screen) = x11rb::connect(None).map_err(|e| Error::Unsupported(format!("no X11 display: {e}")))?;
    let root = conn.setup().roots[screen].root;
    Ok((conn, root))
}

pub fn displays() -> Result<Vec<Display>> {
    let (conn, root) = connect()?;
    monitors(&conn, root)
}

fn monitors(conn: &RustConnection, root: u32) -> Result<Vec<Display>> {
    let scale = scale(conn, root);
    let found = conn.randr_query_version(1, 5).map_err(fail)?.reply().map_err(fail)?;
    let mut list = Vec::new();
    if (found.major_version, found.minor_version) >= (1, 5) {
        let reply = conn.randr_get_monitors(root, true).map_err(fail)?.reply().map_err(fail)?;
        for m in reply.monitors {
            let name = conn.get_atom_name(m.name).map_err(fail)?.reply().map_err(fail)?.name;
            let name = String::from_utf8_lossy(&name).into_owned();
            let rect = Rect { x: m.x.into(), y: m.y.into(), w: m.width.into(), h: m.height.into() };
            list.push(Display { id: name.clone(), name, rect, scale, primary: m.primary });
        }
    }
    if list.is_empty() {
        // No RandR: the screen is the only display.
        let g = conn.get_geometry(root).map_err(fail)?.reply().map_err(fail)?;
        let rect = Rect { x: 0, y: 0, w: g.width.into(), h: g.height.into() };
        list.push(Display { id: "screen".into(), name: "Screen".into(), rect, scale, primary: true });
    }
    list.sort_by_key(|d| !d.primary);
    list[0].primary = true;
    Ok(list)
}

/// The pointer in root coordinates and the buttons held; `None` without a server. The connection is kept, since this
/// is read many times a second.
pub fn pointer() -> Option<(i32, i32, u8)> {
    thread_local!(static CONNECTION: RefCell<Option<(RustConnection, u32)>> = const { RefCell::new(None) });
    if !guard::screen() {
        return None;
    }
    CONNECTION.with_borrow_mut(|cached| {
        let (conn, root) = match cached {
            Some(c) => c,
            None => cached.insert(connect().ok()?),
        };
        let Some(at) = conn.query_pointer(*root).ok().and_then(|c| c.reply().ok()) else {
            *cached = None; // connect again next time
            return None;
        };
        let held = |button| at.mask.contains(button);
        let buttons =
            if held(KeyButMask::BUTTON1) { LEFT } else { 0 } | if held(KeyButMask::BUTTON3) { RIGHT } else { 0 };
        Some((at.root_x.into(), at.root_y.into(), buttons))
    })
}

/// Where the source is on the screen; `None` when a window is closed or off screen, or without a server.
pub fn source_rect(source: &Source) -> Option<Rect> {
    let (conn, root) = connect().ok()?;
    let display = |id: &str| monitors(&conn, root).ok()?.into_iter().find(|d| d.id == id).map(|d| d.rect);
    let screen = &conn.setup().roots[0];
    let size = (screen.width_in_pixels.into(), screen.height_in_pixels.into());
    locate(source, display, |id| capture::window_rect(&conn, root, size, id as u32).ok().flatten())
}

/// The desktop's text scaling: Xft.dpi from the resource database, relative to 96 dpi.
fn scale(conn: &RustConnection, root: u32) -> f32 {
    let resources = conn
        .get_property(false, root, AtomEnum::RESOURCE_MANAGER, AtomEnum::STRING, 0, 1 << 16)
        .ok()
        .and_then(|c| c.reply().ok())
        .map(|r| String::from_utf8_lossy(&r.value).into_owned())
        .unwrap_or_default();
    let dpi = resources.lines().find_map(|l| l.strip_prefix("Xft.dpi:")?.trim().parse::<f32>().ok());
    dpi.map_or(1.0, |d| d / 96.0)
}

/// The visible, titled windows of other applications, from `_NET_CLIENT_LIST`.
pub fn windows() -> Result<Vec<Window>> {
    let (conn, root) = connect()?;
    let atoms = Atoms::new(&conn).map_err(fail)?.reply().map_err(fail)?;
    let list = conn
        .get_property(false, root, atoms._NET_CLIENT_LIST, AtomEnum::WINDOW, 0, 1 << 16)
        .map_err(fail)?
        .reply()
        .map_err(fail)?;
    let mut windows = Vec::new();
    for id in list.value32().into_iter().flatten() {
        let Ok(attributes) = conn.get_window_attributes(id).map_err(fail)?.reply() else { continue };
        let pid = conn.get_property(false, id, atoms._NET_WM_PID, AtomEnum::CARDINAL, 0, 1).map_err(fail)?;
        let pid = pid.reply().ok().and_then(|r| r.value32()?.next());
        let own = pid == Some(std::process::id());
        // WM_CLASS holds the instance and the class name.
        let class = text(&conn, id, AtomEnum::WM_CLASS.into(), AtomEnum::STRING.into())?.unwrap_or_default();
        if !may_see_class(pid, &class) {
            continue; // before its title is read
        }
        let title = text(&conn, id, atoms._NET_WM_NAME, atoms.UTF8_STRING)?
            .or(text(&conn, id, AtomEnum::WM_NAME.into(), AtomEnum::STRING.into())?)
            .unwrap_or_default();
        // The desktop with its icons and the panels are windows too, but nobody wants to record them.
        let kind = conn.get_property(false, id, atoms._NET_WM_WINDOW_TYPE, AtomEnum::ATOM, 0, 8).map_err(fail)?.reply();
        let part_of_desktop = kind.is_ok_and(|r| {
            let shell = [atoms._NET_WM_WINDOW_TYPE_DESKTOP, atoms._NET_WM_WINDOW_TYPE_DOCK];
            r.value32().into_iter().flatten().any(|t| shell.contains(&t))
        });
        if attributes.map_state != MapState::VIEWABLE || own || part_of_desktop || title.is_empty() {
            continue;
        }
        // Of the two names the class is the one people know.
        let app = class.split('\0').rfind(|s| !s.is_empty()).unwrap_or_default().to_owned();
        windows.push(Window { id: id.into(), title, app });
    }
    Ok(windows)
}

fn may_see_class(pid: Option<u32>, class: &str) -> bool {
    class.split('\0').any(|name| guard::window(pid.unwrap_or(0), || name.to_owned()))
}

/// Whether this build may look at the window (platform/guard.rs).
fn may_see(conn: &RustConnection, window: u32) -> bool {
    let value = |name: &[u8]| conn.intern_atom(false, name).ok()?.reply().ok();
    let pid = value(b"_NET_WM_PID").and_then(|a| {
        conn.get_property(false, window, a.atom, AtomEnum::CARDINAL, 0, 1).ok()?.reply().ok()?.value32()?.next()
    });
    let class = text(conn, window, AtomEnum::WM_CLASS.into(), AtomEnum::STRING.into());
    may_see_class(pid, &class.ok().flatten().unwrap_or_default())
}

fn text(conn: &RustConnection, window: u32, property: u32, kind: u32) -> Result<Option<String>> {
    let reply = conn.get_property(false, window, property, kind, 0, 1 << 10).map_err(fail)?;
    Ok(reply.reply().ok().filter(|r| !r.value.is_empty()).map(|r| String::from_utf8_lossy(&r.value).into_owned()))
}

/// One picture of the window alone, whatever covers it. Only under a compositing manager, which every current desktop
/// has: without one the server keeps no picture of a window, and asking for one makes the window draw itself anew.
pub fn window_picture(id: u32) -> Result<Image> {
    let (conn, root) = connect()?;
    if !may_see(&conn, id) {
        return Err(guard::refused());
    }
    let manager = Atoms::new(&conn).map_err(fail)?.reply().map_err(fail)?._NET_WM_CM_S0;
    if conn.get_selection_owner(manager).map_err(fail)?.reply().map_err(fail)?.owner == x11rb::NONE {
        return Err(Error::Unsupported("there is no compositing manager".into()));
    }
    let closed = |_| Error::SourceClosed;
    conn.composite_query_version(0, 4).map_err(fail)?.reply().map_err(fail)?;
    // The window manager puts a window into a frame, and it is the frame that has the picture.
    let mut frame = id;
    loop {
        let parent = conn.query_tree(frame).map_err(fail)?.reply().map_err(closed)?.parent;
        if parent == root || parent == x11rb::NONE {
            break;
        }
        frame = parent;
    }
    let window = conn.get_geometry(id).map_err(fail)?.reply().map_err(closed)?;
    let at = conn.translate_coordinates(id, frame, 0, 0).map_err(fail)?.reply().map_err(closed)?;
    let border = conn.get_geometry(frame).map_err(fail)?.reply().map_err(closed)?.border_width as i16;
    let pixmap = conn.generate_id().map_err(fail)?;
    conn.composite_name_window_pixmap(frame, pixmap).map_err(fail)?.check().map_err(closed)?;
    let (x, y, w, h) = (at.dst_x + border, at.dst_y + border, window.width, window.height);
    // The connection ends here, and the pixmap with it.
    let picture = conn.get_image(ImageFormat::Z_PIXMAP, pixmap, x, y, w, h, !0).map_err(fail)?.reply();
    opaque(picture.map_err(closed)?.data, w.into(), h.into())
}

/// The window's icon as premultiplied BGRA: the smallest that is at least 32 pixels wide, else the largest.
pub fn window_icon(id: u32) -> Option<Image> {
    let (conn, _) = connect().ok()?;
    if !may_see(&conn, id) {
        return None;
    }
    let atoms = Atoms::new(&conn).ok()?.reply().ok()?;
    let sizes = conn.get_property(false, id, atoms._NET_WM_ICON, AtomEnum::CARDINAL, 0, 1 << 20).ok()?.reply().ok()?;
    best_icon(&sizes.value32()?.collect::<Vec<_>>())
}

/// `_NET_WM_ICON`: width, height and that many ARGB pixels, then the next size.
fn best_icon(mut sizes: &[u32]) -> Option<Image> {
    let mut best: Option<(u32, u32, &[u32])> = None;
    while let &[w, h, ref rest @ ..] = sizes {
        let len = (w as usize).checked_mul(h as usize).filter(|&n| n > 0 && n <= rest.len());
        let Some(len) = len else { break }; // cut off, or not an icon
        let better = |b: u32| if b < 32 { w > b } else { (32..b).contains(&w) };
        if best.is_none_or(|(b, ..)| better(b)) {
            best = Some((w, h, &rest[..len]));
        }
        sizes = &rest[len..];
    }
    let (w, h, pixels) = best?;
    let premultiplied = |p: &u32| {
        let [b, g, r, a] = p.to_le_bytes();
        let times = |c: u8| (u32::from(c) * u32::from(a) / 255) as u8;
        [times(b), times(g), times(r), a]
    };
    Some(Image { w, h, data: pixels.iter().flat_map(premultiplied).collect() })
}

/// What the server sent for a picture of 32 bits a pixel, with its unused byte as full opacity.
fn opaque(mut data: Vec<u8>, w: u32, h: u32) -> Result<Image> {
    if data.len() != w as usize * h as usize * 4 {
        return Err(Error::Unsupported("the X screen is not 32 bits per pixel".into()));
    }
    data.iter_mut().skip(3).step_by(4).for_each(|a| *a = 255);
    Ok(Image { w, h, data })
}

/// An opaque copy of a display, for the region selector.
pub fn screenshot(display: &str) -> Result<Image> {
    if !guard::screen() {
        return Err(guard::refused());
    }
    let (conn, root) = connect()?;
    let rect = monitors(&conn, root)?.into_iter().find(|d| d.id == display).ok_or(Error::SourceClosed)?.rect;
    let (w, h) = (rect.w as u16, rect.h as u16);
    let reply = conn
        .get_image(ImageFormat::Z_PIXMAP, root, rect.x as i16, rect.y as i16, w, h, !0)
        .map_err(fail)?
        .reply()
        .map_err(fail)?;
    opaque(reply.data, rect.w, rect.h)
}
