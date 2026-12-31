//! QuickDocs, a simple program to view and edit documents.
//!
//! The file itself is the document: a change touches only the XML it is about, and everything
//! QuickDocs does not know stays as it was.
//!
//! - `xml`, `package`: the parts of a file
//! - `doc`: a document and its texts, with undo
//! - `flow`, `inline`: finding paragraphs, and the letters in them
//! - `typing`, `edit`: changes to text, and to everything else
//! - `styles`, `lists`: how text looks, with `colors` and `fonts`, which can be `embedded`
//! - `words`, `table`, `drawing`: paragraphs, tables and drawings with everything looked up, made
//!   of `shapes` and `images` (with `metafile`)
//! - `text`, `pages`: putting paragraphs into lines, and lines on pages
//! - `render`: drawing a page on a `canvas`, which is a picture (`raster`) or a `pdf` (with `flat`)
//! - `blank`: new documents
//! - `open`: files of all kinds. `odt` and `markdown` make new documents of them
//! - `google`: what documents need to look the same in Google Docs
//! - `export`, `job`: PDF, Markdown and text, made in the background
//! - `document`: what is open right now, and everything the window can do with it
//! - `app`: the window, made of the headings at the left (`outline`), the pages (`sheet`), the panel
//!   at the right (`inspector`), and the search bar (`find`)
//! - `clipboard`: what other programs have copied
//! - `pictures`: pages as pictures for the window, drawn in the background
//! - `lang`, `theme`, `icon`, `store`: words, colors, the icon, and what is remembered

pub mod app;
pub mod blank;
pub mod canvas;
pub mod clipboard;
pub mod colors;
pub mod doc;
pub mod document;
pub mod drawing;
pub mod edit;
pub mod embedded;
pub mod export;
pub mod find;
pub mod flat;
pub mod flow;
pub mod fonts;
pub mod google;
pub mod icon;
pub mod images;
pub mod inline;
pub mod inspector;
pub mod job;
pub mod lang;
pub mod lists;
pub mod markdown;
pub mod metafile;
pub mod odt;
pub mod open;
pub mod outline;
pub mod package;
pub mod pages;
pub mod pdf;
pub mod pictures;
pub mod raster;
pub mod render;
pub mod shapes;
pub mod sheet;
pub mod store;
pub mod styles;
pub mod table;
pub mod text;
pub mod theme;
pub mod typing;
pub mod words;
pub mod xml;
