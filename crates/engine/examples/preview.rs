//! Shows the camera bubble over the primary display until Enter is pressed and prints every layout
//! the mouse produces: drag it, scroll to resize, double-click to enlarge.

use opr_engine::{
    camera::CameraLayout,
    platform::{Preview, Source, displays, open_camera, source_rect},
};

fn main() -> opr_engine::Result<()> {
    let camera = open_camera("")?;
    let source = Source::Display(displays()?.remove(0).id);
    let area = Box::new(move || source_rect(&source));
    let changed = Box::new(|l: CameraLayout| println!("centre {:.3?}, size {:.3}", l.center, l.size));
    let preview = Preview::open(camera, CameraLayout::default(), area, changed)?;
    println!("Press Enter to close.");
    std::io::stdin().read_line(&mut String::new())?;
    drop(preview);
    Ok(())
}
