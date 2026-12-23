//! Screen capture: the XDamage region says what changed, XShm copies just that from the root
//! window, and the XFixes cursor image is blended into the picture.

use super::{connect, fail, monitors};
use crate::{
    Error, Result,
    frame::{FrameView, PixelFormat, Rect},
    platform::{Source, VideoRequest},
    video::CpuCapture,
};
use rustix::fs::{MemfdFlags, ftruncate, memfd_create};
use std::{fs::File, os::unix::fs::FileExt};
use x11rb::{
    connection::Connection,
    protocol::{
        Event,
        damage::{self, ConnectionExt as _},
        shm::{self, ConnectionExt as _},
        xfixes::{self, ConnectionExt as _},
        xproto::{ConnectionExt as _, ImageFormat, MapState},
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};

const MAX_RECTS: usize = 16;

enum Area {
    /// A display or a region of it.
    Fixed,
    /// The place of a window on the screen, followed while it moves and resizes.
    Window(u32),
}

/// The cursor as last drawn into the picture.
struct Cursor {
    /// Offset of the pointer position inside the sprite.
    hot: (i32, i32),
    /// Top left of the sprite in picture coordinates, which may lie outside.
    at: (i32, i32),
    w: usize,
    /// Premultiplied BGRA, as the picture.
    sprite: Vec<u8>,
    /// The picture rows under the sprite, to put back before the next draw.
    under: Option<(Rect, Vec<u8>)>,
}

pub struct Capture {
    conn: RustConnection,
    root: u32,
    root_size: (u32, u32),
    area: Area,
    /// What is captured, in root coordinates.
    rect: Rect,
    shm: shm::Seg,
    /// The memory behind the XShm segment. Reading it with `read_at` instead of mapping it keeps
    /// this module free of unsafe code, at the price of one copy of the changed rows.
    memory: File,
    damage: damage::Damage,
    /// Receives the damage that `damage_subtract` takes.
    parts: xfixes::Region,
    cursor: Option<Cursor>,
    /// The XFixes cursor image changed since `cursor` was fetched.
    cursor_changed: bool,
    show_cursor: bool,
    /// BGRA, `rect.w * 4` bytes per row.
    frame: Vec<u8>,
    scratch: Vec<u8>,
    /// Damage taken from the server by `damaged`, kept to reuse its memory.
    changed: Vec<Rect>,
    /// Changed since the last lent frame; ignored while `all` is set.
    dirty: Vec<Rect>,
    all: bool,
}

impl Capture {
    pub fn open(request: &VideoRequest) -> Result<Self> {
        let (conn, root) = connect()?;
        let screen = &conn.setup().roots[0];
        let root_size = (screen.width_in_pixels.into(), screen.height_in_pixels.into());
        let format = conn.setup().pixmap_formats.iter().find(|f| f.depth == screen.root_depth);
        if format.is_none_or(|f| f.bits_per_pixel != 32)
            || conn.setup().image_byte_order != x11rb::protocol::xproto::ImageOrder::LSB_FIRST
        {
            return Err(Error::Unsupported("the X screen is not 32 bits per pixel".into()));
        }
        let (area, rect) = match &request.source {
            Source::Display(id) => (Area::Fixed, display(&conn, root, id)?),
            Source::Region(id, r) => {
                let d = display(&conn, root, id)?;
                (Area::Fixed, clip(Rect { x: d.x + r.x, y: d.y + r.y, ..*r }, root_size, Some(d)))
            }
            Source::Window(id) => {
                let id = *id as u32;
                (Area::Window(id), window_rect(&conn, root, root_size, id)?.ok_or(Error::SourceClosed)?)
            }
        };
        if rect.w == 0 || rect.h == 0 {
            return Err(Error::SourceClosed);
        }

        conn.shm_query_version()
            .map_err(fail)?
            .reply()
            .map_err(|_| Error::Unsupported("the X server has no MIT-SHM".into()))?;
        conn.damage_query_version(1, 1)
            .map_err(fail)?
            .reply()
            .map_err(|_| Error::Unsupported("the X server has no DAMAGE".into()))?;
        conn.xfixes_query_version(4, 0)
            .map_err(fail)?
            .reply()
            .map_err(|_| Error::Unsupported("the X server has no XFIXES".into()))?;

        // The segment fits the whole screen, so any rectangle can be read into it.
        let size = u64::from(root_size.0) * u64::from(root_size.1) * 4;
        let memfd = memfd_create("opr-xshm", MemfdFlags::CLOEXEC).map_err(fail)?;
        ftruncate(&memfd, size).map_err(fail)?;
        let shm = conn.generate_id().map_err(fail)?;
        // The server takes the descriptor it is sent.
        conn.shm_attach_fd(shm, memfd.try_clone()?, false).map_err(fail)?;
        let (damage, parts) = (conn.generate_id().map_err(fail)?, conn.generate_id().map_err(fail)?);
        conn.damage_create(damage, root, damage::ReportLevel::NON_EMPTY).map_err(fail)?;
        conn.xfixes_create_region(parts, &[]).map_err(fail)?;
        conn.xfixes_select_cursor_input(root, xfixes::CursorNotifyMask::DISPLAY_CURSOR).map_err(fail)?;
        conn.sync().map_err(fail)?;

        Ok(Self {
            conn,
            root,
            root_size,
            area,
            rect,
            shm,
            memory: memfd.into(),
            damage,
            parts,
            cursor: None,
            cursor_changed: false,
            show_cursor: request.cursor,
            frame: vec![0; rect.w as usize * rect.h as usize * 4],
            scratch: Vec::new(),
            changed: Vec::new(),
            dirty: Vec::new(),
            all: true,
        })
    }

    pub fn size(&self) -> (u32, u32) {
        (self.rect.w, self.rect.h)
    }

    /// Follows a window: a new place or size makes the whole picture stale. `Ok(false)` while no
    /// part of the window is on the screen.
    fn follow(&mut self) -> Result<bool> {
        let Area::Window(id) = self.area else { return Ok(true) };
        let Some(rect) = window_rect(&self.conn, self.root, self.root_size, id)? else { return Ok(false) };
        if rect != self.rect {
            self.frame.resize(rect.w as usize * rect.h as usize * 4, 0);
            self.rect = rect;
            self.all = true;
            if let Some(c) = &mut self.cursor {
                c.under = None;
            }
        }
        Ok(true)
    }

    /// Takes the damage since the last call into `changed`, in picture coordinates, and empties
    /// the event queue.
    fn damaged(&mut self) -> Result<()> {
        self.changed.clear();
        let mut seen = false;
        while let Some(event) = self.conn.poll_for_event().map_err(|_| Error::SourceClosed)? {
            match event {
                Event::DamageNotify(_) => seen = true,
                Event::XfixesCursorNotify(_) => self.cursor_changed = true,
                _ => {}
            }
        }
        if !seen {
            return Ok(());
        }
        self.conn.damage_subtract(self.damage, x11rb::NONE, self.parts).map_err(fail)?;
        let region = self.conn.xfixes_fetch_region(self.parts).map_err(fail)?.reply().map_err(fail)?;
        let picture = self.rect;
        self.changed.extend(region.rectangles.iter().filter_map(|r| {
            to_picture(picture, Rect { x: r.x.into(), y: r.y.into(), w: r.width.into(), h: r.height.into() })
        }));
        limit(&mut self.changed);
        Ok(())
    }

    /// Copies `area` (picture coordinates) from the screen into the picture.
    fn grab(&mut self, area: Rect) -> Result<()> {
        let (x, y) = (self.rect.x + area.x, self.rect.y + area.y);
        let (w, h) = (area.w as usize, area.h as usize);
        let image = ImageFormat::Z_PIXMAP.into();
        let cookie = self.conn.shm_get_image(self.root, x as i16, y as i16, w as u16, h as u16, !0, image, self.shm, 0);
        cookie.map_err(fail)?.reply().map_err(fail)?;
        let stride = self.rect.w as usize * 4;
        let first = area.y as usize * stride;
        if w * 4 == stride {
            self.memory.read_exact_at(&mut self.frame[first..first + h * stride], 0)?;
        } else {
            self.scratch.resize(w * h * 4, 0);
            self.memory.read_exact_at(&mut self.scratch, 0)?;
            for (row, line) in self.scratch.chunks_exact(w * 4).enumerate() {
                let at = first + row * stride + area.x as usize * 4;
                self.frame[at..at + w * 4].copy_from_slice(line);
            }
        }
        self.dirty.push(area);
        Ok(())
    }

    /// The cursor's sprite and position, if either differs from what is drawn. The sprite is
    /// fetched only when the server says it changed; the position is a much smaller request.
    fn cursor_moved(&mut self) -> Result<bool> {
        let fetch = self.cursor.is_none() || self.cursor_changed;
        let (x, y) = if fetch {
            let image = self.conn.xfixes_get_cursor_image().map_err(fail)?.reply().map_err(fail)?;
            let under = self.cursor.take().and_then(|c| c.under);
            let sprite = (image.cursor_image.iter()).flat_map(|px| px.to_le_bytes()).collect();
            let hot = (image.xhot.into(), image.yhot.into());
            self.cursor = Some(Cursor { hot, at: (0, 0), w: image.width.into(), sprite, under });
            self.cursor_changed = false;
            (image.x, image.y)
        } else {
            let pointer = self.conn.query_pointer(self.root).map_err(fail)?.reply().map_err(fail)?;
            (pointer.root_x, pointer.root_y)
        };
        let cursor = self.cursor.as_mut().expect("the cursor was fetched above or before");
        let at = (i32::from(x) - cursor.hot.0 - self.rect.x, i32::from(y) - cursor.hot.1 - self.rect.y);
        if !fetch && cursor.at == at {
            return Ok(false);
        }
        cursor.at = at;
        Ok(true)
    }

    /// Puts back the rows the cursor covers.
    fn erase_cursor(&mut self) {
        let Some((area, rows)) = self.cursor.as_mut().and_then(|c| c.under.take()) else { return };
        let stride = self.rect.w as usize * 4;
        for (i, row) in rows.chunks_exact(area.w as usize * 4).enumerate() {
            let at = (area.y as usize + i) * stride + area.x as usize * 4;
            self.frame[at..at + row.len()].copy_from_slice(row);
        }
        self.dirty.push(area);
    }

    fn draw_cursor(&mut self) {
        let Some(cursor) = &mut self.cursor else { return };
        let (h, stride) = (cursor.sprite.len() / 4 / cursor.w.max(1), self.rect.w as usize * 4);
        let sprite = Rect { x: cursor.at.0, y: cursor.at.1, w: cursor.w as u32, h: h as u32 };
        let Some(area) = to_picture(Rect { x: 0, y: 0, ..self.rect }, sprite) else { return };
        let mut under = Vec::with_capacity(area.w as usize * area.h as usize * 4);
        for y in 0..area.h as usize {
            let at = (area.y as usize + y) * stride + area.x as usize * 4;
            under.extend_from_slice(&self.frame[at..at + area.w as usize * 4]);
            let src = ((area.y - sprite.y) as usize + y) * cursor.w + (area.x - sprite.x) as usize;
            blend(&mut self.frame[at..at + area.w as usize * 4], &cursor.sprite[src * 4..(src + area.w as usize) * 4]);
        }
        cursor.under = Some((area, under));
        self.dirty.push(area);
    }
}

impl CpuCapture for Capture {
    fn latest(&mut self, lend: &mut dyn FnMut(FrameView)) -> Result<bool> {
        if !self.follow()? {
            return Ok(false);
        }
        self.damaged()?;
        // A moved or changed cursor, or damage under it, means drawing it anew after the grab.
        let moved = self.show_cursor && self.cursor_moved()?;
        let covered =
            |c: &Cursor| c.under.as_ref().is_some_and(|(a, _)| self.changed.iter().any(|d| a.intersect(*d).is_some()));
        let redraw = self.show_cursor && (self.all || moved || self.cursor.as_ref().is_some_and(covered));
        if redraw {
            self.erase_cursor();
        }
        if self.all {
            self.dirty.clear();
            self.grab(Rect { x: 0, y: 0, w: self.rect.w, h: self.rect.h })?;
        } else {
            for i in 0..self.changed.len() {
                self.grab(self.changed[i])?;
            }
        }
        if redraw {
            self.draw_cursor();
        }
        if self.dirty.is_empty() {
            return Ok(false);
        }
        let dirty = if self.all { &[][..] } else { &self.dirty };
        let view = FrameView {
            format: PixelFormat::Bgra,
            color: Default::default(),
            w: self.rect.w,
            h: self.rect.h,
            stride: self.rect.w as usize * 4,
            data: &self.frame,
            dirty,
        };
        lend(view);
        self.dirty.clear();
        self.all = false;
        Ok(true)
    }

    fn name(&self) -> String {
        "X11, XShm".into()
    }
}

fn display(conn: &RustConnection, root: u32, id: &str) -> Result<Rect> {
    Ok(monitors(conn, root)?.into_iter().find(|d| d.id == id).ok_or(Error::SourceClosed)?.rect)
}

/// The part of a window on the screen, in root coordinates. A window that is gone, unmapped or
/// asked about on a dead connection ends the recording.
pub(super) fn window_rect(conn: &RustConnection, root: u32, size: (u32, u32), id: u32) -> Result<Option<Rect>> {
    fn closed<E>(_: E) -> Error {
        Error::SourceClosed
    }
    let attributes = conn.get_window_attributes(id).map_err(closed)?;
    let geometry = conn.get_geometry(id).map_err(closed)?;
    let origin = conn.translate_coordinates(id, root, 0, 0).map_err(closed)?;
    let (attributes, geometry, origin) =
        (attributes.reply().map_err(closed)?, geometry.reply().map_err(closed)?, origin.reply().map_err(closed)?);
    if attributes.map_state != MapState::VIEWABLE {
        return Err(Error::SourceClosed);
    }
    let rect =
        Rect { x: origin.dst_x.into(), y: origin.dst_y.into(), w: geometry.width.into(), h: geometry.height.into() };
    let rect = clip(rect, size, None);
    Ok((rect.w > 0 && rect.h > 0).then_some(rect))
}

/// More than `MAX_RECTS` rectangles are read as their bounding box.
fn limit(rects: &mut Vec<Rect>) {
    if rects.len() > MAX_RECTS {
        let all = Rect::bounds(rects);
        rects.clear();
        rects.push(all);
    }
}

/// `r` limited to the screen and to `within`, if any.
fn clip(r: Rect, screen: (u32, u32), within: Option<Rect>) -> Rect {
    let bound = within.unwrap_or(Rect { x: 0, y: 0, w: screen.0, h: screen.1 });
    r.intersect(bound).unwrap_or(Rect { w: 0, h: 0, ..r })
}

/// `r` in the coordinates of the picture that shows `picture`, if it touches it.
fn to_picture(picture: Rect, r: Rect) -> Option<Rect> {
    Rect { x: r.x - picture.x, y: r.y - picture.y, ..r }.intersect(Rect { x: 0, y: 0, ..picture })
}

/// Draws premultiplied BGRA `src` over opaque `dst`.
fn blend(dst: &mut [u8], src: &[u8]) {
    for (d, s) in dst.as_chunks_mut::<4>().0.iter_mut().zip(src.as_chunks::<4>().0) {
        let keep = 255 - u32::from(s[3]);
        for c in 0..3 {
            d[c] = (u32::from(s[c]) + (u32::from(d[c]) * keep + 127) / 255).min(255) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn many_damaged_rectangles_become_their_bounding_box() {
        let one = |i: i32| Rect { x: i * 10, y: i, w: 5, h: 5 };
        let mut few: Vec<Rect> = (0..MAX_RECTS as i32).map(one).collect();
        limit(&mut few);
        assert_eq!(few.len(), MAX_RECTS);
        let mut many: Vec<Rect> = (0..=MAX_RECTS as i32).map(one).collect();
        limit(&mut many);
        assert_eq!(many, [Rect { x: 0, y: 0, w: 165, h: 21 }]);
    }

    #[test]
    fn the_cursor_blend_is_premultiplied_over_the_picture() {
        let mut dst = [100, 100, 100, 255, 10, 20, 30, 255];
        blend(&mut dst, &[60, 60, 60, 128, 0, 0, 0, 0]);
        assert_eq!(dst, [110, 110, 110, 255, 10, 20, 30, 255]);
    }
}
