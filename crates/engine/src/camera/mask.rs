//! Alpha masks of the camera shapes, and the border ring derived from them.

use super::{MAX_USE, bad};
use crate::{Result, camera::Shape};
use resvg::{
    tiny_skia::{FillRule, Mask, PathBuilder, Pixmap, Transform},
    usvg::{self, ImageHrefResolver},
};
use std::collections::{HashMap, HashSet};

/// Most elements inside one another, different `url()` targets, and `href` steps in a row.
const MAX_LINKS: usize = 64;

/// An A8 mask of `w` x `h` pixels; `Error` if the shape cannot be drawn or paints nothing.
pub fn build(shape: &Shape, w: usize, h: usize) -> Result<Vec<u8>> {
    let mask = match shape {
        Shape::Ellipse => analytic(w, h, |x, y, rx, ry| {
            let (k0, k1) = ((x / rx).hypot(y / ry), (x / (rx * rx)).hypot(y / (ry * ry)));
            // First-order distance to the ellipse; exact enough for one pixel of antialiasing.
            if k1 > 0.0 { k0 * (k0 - 1.0) / k1 } else { -rx.min(ry) }
        }),
        Shape::Rect { radius } => {
            let r = radius * w.min(h) as f32;
            analytic(w, h, |x, y, rx, ry| {
                let (qx, qy) = (x.abs() - (rx - r), y.abs() - (ry - r));
                qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
            })
        }
        Shape::Outline(points) => outline(points, w, h)?,
        Shape::Svg(src) => svg(src, w, h)?,
    };
    if mask.iter().all(|&a| a == 0) {
        return Err(bad("the shape is empty at this size"));
    }
    Ok(mask)
}

/// Coverage from a signed distance (negative inside) at each pixel centre, relative to the middle.
fn analytic(w: usize, h: usize, distance: impl Fn(f32, f32, f32, f32) -> f32) -> Vec<u8> {
    let (rx, ry) = (w as f32 / 2.0, h as f32 / 2.0);
    (0..w * h)
        .map(|i| {
            let (x, y) = ((i % w) as f32 + 0.5 - rx, (i / w) as f32 + 0.5 - ry);
            ((0.5 - distance(x, y, rx, ry)).clamp(0.0, 1.0) * 255.0).round() as u8
        })
        .collect()
}

fn outline(points: &[(f32, f32)], w: usize, h: usize) -> Result<Vec<u8>> {
    let mut path = PathBuilder::new();
    for (i, &(x, y)) in points.iter().enumerate() {
        let (x, y) = (x * w as f32, y * h as f32);
        if i == 0 { path.move_to(x, y) } else { path.line_to(x, y) }
    }
    path.close();
    let path = path.finish().ok_or_else(|| bad("the outline has no area"))?;
    let mut mask = Mask::new(w as u32, h as u32).ok_or_else(|| bad("the outline size is invalid"))?;
    mask.fill_path(&path, FillRule::Winding, true, Transform::identity());
    Ok(mask.take())
}

/// The painted alpha of the drawing, stretched to `w` x `h`. Text, images and other files are
/// not available, so a hostile drawing can only paint shapes.
fn svg(src: &str, w: usize, h: usize) -> Result<Vec<u8>> {
    // usvg and resvg recurse over the drawing: the most that check_structure lets through needs
    // more stack than a thread has by default. Only what is used of it is committed.
    std::thread::scope(|scope| {
        let thread = std::thread::Builder::new().stack_size(64 << 20).spawn_scoped(scope, || paint(src, w, h));
        let thread = thread.map_err(|e| bad(format!("the SVG cannot be drawn: {e}")))?;
        thread.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}

fn paint(src: &str, w: usize, h: usize) -> Result<Vec<u8>> {
    // Entities and chains of <use> are the ways a small file expands into a huge one.
    if src.contains("<!ENTITY") || src.matches("<use").count() > MAX_USE {
        return Err(bad("the SVG declares entities or reuses too many elements"));
    }
    let parsing = usvg::roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() };
    let invalid = |e: &dyn std::fmt::Display| bad(format!("the SVG is invalid: {e}"));
    let doc = usvg::roxmltree::Document::parse_with_options(src, parsing).map_err(|e| invalid(&e))?;
    check_structure(src, &doc)?;
    let options = usvg::Options {
        image_href_resolver: ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(|_, _| None),
        },
        ..Default::default()
    };
    let tree = usvg::Tree::from_xmltree(&doc, &options).map_err(|e| invalid(&e))?;
    // They can take minutes at the size of the recording, and a shape needs neither.
    if !tree.filters().is_empty() || !tree.patterns().is_empty() {
        return Err(bad("the SVG uses filters or patterns"));
    }
    let mut pixmap = Pixmap::new(w as u32, h as u32).ok_or_else(|| bad("the SVG size is invalid"))?;
    let scale = Transform::from_scale(w as f32 / tree.size().width(), h as f32 / tree.size().height());
    resvg::render(&tree, scale, &mut pixmap.as_mut());
    Ok(pixmap.data().as_chunks::<4>().0.iter().map(|p| p[3]).collect())
}

/// usvg recurses over nesting and `url()` references until the stack ends, and follows a looping
/// `href` chain for ever.
fn check_structure(src: &str, doc: &usvg::roxmltree::Document) -> Result<()> {
    // Counted by target: one gradient used on many shapes is one.
    let targets: HashSet<_> = src.split("url(").skip(1).filter_map(|rest| rest.split(')').next()).collect();
    if targets.len() > MAX_LINKS || doc.descendants().any(|n| n.ancestors().nth(MAX_LINKS).is_some()) {
        return Err(bad("the SVG nests or refers too deeply"));
    }
    let ids: HashMap<_, _> = doc.descendants().filter_map(|n| Some((n.attribute("id")?, n))).collect();
    let next = |n: &usvg::roxmltree::Node| {
        let href = n.attributes().find(|a| a.name() == "href")?.value().trim().strip_prefix('#')?;
        ids.get(href).copied()
    };
    for node in doc.descendants() {
        if std::iter::successors(Some(node), next).nth(MAX_LINKS).is_some() {
            return Err(bad("the SVG has a looping or very long chain of references"));
        }
    }
    Ok(())
}

/// Room around a shape with a shadow, as a fraction of the sprite's shorter side.
const SHADOW_ROOM: f32 = 0.06;
/// Opacity of the shadow right at the edge of the shape.
const SHADOW: f32 = 0.5;

/// The shape drawn a little smaller, so that a soft shadow, falling slightly downwards, has room around it within the
/// same `w` x `h`: the mask of the shape and the opacity of the black under it.
pub fn with_shadow(shape: &Shape, w: usize, h: usize) -> Result<(Vec<u8>, Vec<u8>)> {
    let room = (SHADOW_ROOM * w.min(h) as f32).round() as usize;
    if room < 2 {
        return Ok((build(shape, w, h)?, Vec::new())); // a few pixels across: nothing would be seen of it
    }
    let (iw, ih) = (w - 2 * room, h - 2 * room);
    let mut mask = vec![0; w * h];
    for (y, row) in build(shape, iw, ih)?.chunks_exact(iw).enumerate() {
        mask[(y + room) * w + room..][..iw].copy_from_slice(row);
    }
    let drop = room / 4;
    let reach = (room - drop) as f32;
    let dist = distance(w, h, FAR, |i| i >= drop * w && mask[i - drop * w] >= 128);
    let shade = dist.into_iter().map(|d| (255.0 * SHADOW * (1.0 - d / reach).max(0.0).powi(2)).round() as u8).collect();
    Ok((mask, shade))
}

/// Coverage of a border `width` pixels wide along the inside of the mask's edge.
pub fn ring(mask: &[u8], w: usize, h: usize, width: f32) -> Vec<u8> {
    // Everything beyond the picture counts as transparent.
    let dist = distance(w, h, 0, |i| mask[i] < 128);
    mask.iter().zip(dist).map(|(&m, d)| (m as f32 * (width - d + 1.0).clamp(0.0, 1.0)).round() as u8).collect()
}

const FAR: i32 = 1 << 26;

/// Euclidean distance from each pixel centre to the nearest pixel that is a `target`. `beyond` is the squared distance
/// of the pixels around the picture: 0 makes them targets, `FAR` does not.
fn distance(w: usize, h: usize, beyond: i32, target: impl Fn(usize) -> bool) -> Vec<f32> {
    let (pw, ph) = (w + 2, h + 2);
    let mut grid = vec![beyond; pw * ph];
    for y in 0..h {
        for x in 0..w {
            grid[(y + 1) * pw + x + 1] = if target(y * w + x) { 0 } else { FAR };
        }
    }
    let mut line = Line::default();
    let mut col = vec![0; ph];
    for x in 0..pw {
        for y in 0..ph {
            col[y] = grid[y * pw + x];
        }
        line.squared(&mut col);
        for y in 0..ph {
            grid[y * pw + x] = col[y];
        }
    }
    for row in grid.chunks_exact_mut(pw) {
        line.squared(row);
    }
    (0..w * h).map(|i| (grid[(i / w + 1) * pw + i % w + 1] as f32).sqrt()).collect()
}

/// One-dimensional squared distance transform by lower envelope of parabolas (Felzenszwalb).
#[derive(Default)]
struct Line {
    v: Vec<usize>,
    z: Vec<f64>,
}

impl Line {
    fn squared(&mut self, f: &mut [i32]) {
        let n = f.len();
        let at = |q: usize| f[q] as i64 + (q * q) as i64;
        let (v, z) = (&mut self.v, &mut self.z);
        v.clear();
        z.clear();
        v.push(0);
        z.push(f64::NEG_INFINITY);
        for q in 1..n {
            let s = loop {
                let p = v[v.len() - 1];
                let s = (at(q) - at(p)) as f64 / (2 * (q - p)) as f64;
                if s > z[z.len() - 1] {
                    break s;
                }
                v.pop();
                z.pop();
            };
            v.push(q);
            z.push(s);
        }
        z.push(f64::INFINITY);
        let mut k = 0;
        let out: Vec<i32> = (0..n)
            .map(|q| {
                while z[k + 1] < q as f64 {
                    k += 1;
                }
                (((q as i64 - v[k] as i64).pow(2) + f[v[k]] as i64) as i32).min(1 << 26)
            })
            .collect();
        f.copy_from_slice(&out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(mask: &[u8]) -> f64 {
        mask.iter().map(|&a| a as f64 / 255.0).sum()
    }

    #[test]
    fn shapes_have_the_right_area_centre_and_corners() {
        let pi = std::f64::consts::PI;
        let round = Shape::Rect { radius: 0.25 };
        let triangle = Shape::Outline(vec![(0.0, 1.0), (0.5, 0.0), (1.0, 1.0)]);
        let svg = Shape::Svg(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><circle cx="5" cy="5" r="5"/></svg>"#.into(),
        );
        let cases = [
            (Shape::Ellipse, 300, 200, pi * 150.0 * 100.0),
            (round, 300, 200, 300.0 * 200.0 - (4.0 - pi) * 50.0 * 50.0),
            (triangle, 300, 200, 300.0 * 200.0 / 2.0),
            (svg, 300, 200, pi * 150.0 * 100.0),
        ];
        for (shape, w, h, want) in cases {
            let mask = build(&shape, w, h).unwrap();
            assert_eq!(mask[h / 2 * w + w / 2 + 1], 255, "{shape:?} centre");
            assert_eq!(mask[0], 0, "{shape:?} corner");
            assert!((area(&mask) / want - 1.0).abs() < 0.01, "{shape:?}: {} vs {want}", area(&mask));
        }
    }

    // usvg 0.49 follows such a chain for ever (resvg issue 1218).
    #[test]
    fn svg_with_looping_references_is_refused_not_hung() {
        let src = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><linearGradient id="a" href="#b"/><linearGradient id="b" href="#c"/><linearGradient id="c" href="#b"/><rect width="10" height="10" fill="url(#a)"/></svg>"##;
        let (done, result) = std::sync::mpsc::channel();
        std::thread::spawn(move || done.send(build(&Shape::Svg(src.into()), 20, 20).is_err()));
        assert_eq!(result.recv_timeout(std::time::Duration::from_secs(10)), Ok(true));
    }

    // Both ran out of stack in usvg, which ends the program.
    #[test]
    fn deeply_nested_svg_is_refused() {
        let svg = |body: String| {
            Shape::Svg(format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10">{body}</svg>"#))
        };
        let groups = format!("{}<rect width=\"9\" height=\"9\"/>{}", "<g>".repeat(1000), "</g>".repeat(1000));
        assert!(build(&svg(groups), 20, 20).is_err());
        let clips: String = (0..1000)
            .map(|i| {
                format!(r##"<clipPath id="c{i}" clip-path="url(#c{})"><rect width="9" height="9"/></clipPath>"##, i + 1)
            })
            .collect();
        let chain = clips + r##"<rect width="9" height="9" clip-path="url(#c0)"/>"##;
        assert!(build(&svg(chain), 20, 20).is_err());
        // The most both limits allow together must still fit on the stack.
        let deep: String = (0..60)
            .map(|i| {
                let (open, close) = ("<g>".repeat(60), "</g>".repeat(60));
                format!(r##"<mask id="m{i}">{open}<rect width="9" height="9" mask="url(#m{})"/>{close}</mask>"##, i + 1)
            })
            .collect();
        let _ = build(&svg(deep + r##"<rect width="9" height="9" mask="url(#m0)"/>"##), 20, 20);
    }

    #[test]
    fn ring_is_as_wide_as_asked_and_follows_the_edge() {
        let mask = build(&Shape::Ellipse, 200, 200).unwrap();
        let ring = ring(&mask, 200, 200, 10.0);
        let row = &ring[100 * 200..101 * 200];
        let solid = row.iter().filter(|&&a| a == 255).count();
        assert!((18..=21).contains(&solid), "left and right band, {solid} solid pixels");
        assert_eq!(ring[100 * 200 + 100], 0);
        assert_eq!(ring[0], 0);
    }
}
