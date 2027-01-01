//! Stands in for resvg 0.49, which Slint 1.19 links with a text shaper, a font database and decoders for JPEG, GIF and
//! WebP, all for pictures inside SVG that OPR does not have. This is no copy of resvg: it has the calls that Slint makes, and
//! hands them to the resvg 0.51 that OPR draws camera shapes with. SVG `<text>`, `<image>` and compressed SVG are not drawn.
//! When Slint calls something else, this does not compile; when Slint uses another version, cargo says that the patch is
//! unused. Then delete this folder and its line in the main Cargo.toml, or write the new calls down here.

pub use real::tiny_skia;

pub fn render(tree: &usvg::Tree, transform: tiny_skia::Transform, pixmap: &mut tiny_skia::PixmapMut) {
    real::render(&tree.0, transform, pixmap);
}

pub mod usvg {
    use std::sync::Arc;

    pub use real::usvg::{Error, Size};

    pub struct Tree(pub(crate) real::usvg::Tree);

    impl Tree {
        pub fn from_data(data: &[u8], _: &Options) -> Result<Self, Error> {
            real::usvg::Tree::from_data(data, &Default::default(), &Default::default()).map(Self)
        }

        pub fn size(&self) -> Size {
            self.0.size()
        }
    }

    /// Slint sets only how fonts are found, and there is no text to draw.
    #[derive(Default)]
    pub struct Options<'a> {
        pub font_resolver: FontResolver<'a>,
    }

    type Select<'a> = Box<dyn Fn(&Font, &mut Arc<fontdb::Database>) -> Option<fontdb::ID> + Send + Sync + 'a>;
    type Fallback<'a> =
        Box<dyn Fn(char, &[fontdb::ID], &mut Arc<fontdb::Database>) -> Option<fontdb::ID> + Send + Sync + 'a>;

    pub struct FontResolver<'a> {
        pub select_font: Select<'a>,
        pub select_fallback: Fallback<'a>,
    }

    impl Default for FontResolver<'_> {
        fn default() -> Self {
            Self { select_font: Box::new(|_, _| None), select_fallback: Box::new(|_, _, _| None) }
        }
    }

    /// Never made: only text has a font.
    pub enum Font {}

    impl Font {
        pub fn families(&self) -> &[FontFamily] {
            match *self {}
        }
        pub fn style(&self) -> FontStyle {
            match *self {}
        }
        pub fn stretch(&self) -> FontStretch {
            match *self {}
        }
        pub fn weight(&self) -> u16 {
            match *self {}
        }
    }

    pub enum FontFamily {
        Serif,
        SansSerif,
        Cursive,
        Fantasy,
        Monospace,
        Named(String),
    }

    pub enum FontStyle {
        Normal,
        Italic,
        Oblique,
    }

    pub enum FontStretch {
        UltraCondensed,
        ExtraCondensed,
        Condensed,
        SemiCondensed,
        Normal,
        SemiExpanded,
        Expanded,
        ExtraExpanded,
        UltraExpanded,
    }

    /// A database that stays empty.
    pub mod fontdb {
        use std::sync::Arc;

        #[derive(Clone, Copy, PartialEq)]
        pub enum ID {}

        pub enum Source {
            Binary(Arc<dyn AsRef<[u8]> + Send + Sync>),
        }

        pub struct FaceInfo {
            pub index: u32,
        }

        #[derive(Clone)]
        pub struct Database;

        impl Database {
            pub fn load_font_source(&mut self, _: Source) -> Vec<ID> {
                Vec::new()
            }
            pub fn face(&self, id: ID) -> Option<&FaceInfo> {
                match id {}
            }
        }
    }
}
