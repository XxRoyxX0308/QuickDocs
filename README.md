# QuickDocs

A simple program for Windows to view and edit documents, written in Rust.
It opens Word and OpenDocument files, Markdown and plain text, and saves Word files.

Everything happens on your own computer. There is no account, no upload and
nothing to pay.

The interface is in English and Traditional Chinese. Switch with the globe menu
at the top.

## Files

| File | Open | Save |
| --- | --- | --- |
| Word (`.docx`, `.docm`, `.dotx`, `.dotm`) | yes | yes |
| OpenDocument, from LibreOffice and others (`.odt`) | yes | as a new `.docx` |
| Markdown (`.md`) | yes | as a new `.docx`, or export |
| Plain text (`.txt`) | yes | as a new `.docx`, or export |
| PDF | no | export |

A Word file only changes where you change it. Whatever QuickDocs does not know, such
as comments, charts and macros, stays in the file as it was. Files of the other kinds are
never touched: their text goes into a new file.

Pages follow the rules of Word: lines have the same height, and Chinese text stands on the
grid of the page. If the fonts are on the computer, or in the file, pages mostly end in the
same places. In long or unusual documents some lines may still move to another page.

## Google Docs

Google Docs has rules of its own for lines and pages. QuickDocs knows them, so that documents
look the same in both programs.

- From Google Docs: download the document as Word (`.docx`) and open that. The other kinds work
  as well, but `.odt` files from there have lost page breaks and the height of some lines, and
  Markdown and plain text have no pages at all.
- To Google Docs: put the saved `.docx` into Google Drive and open it there.

Google Docs itself shows a Word file a little differently from a document that was made there.
Paragraphs with space above them move up at the top of a page, for example. QuickDocs writes
its files so that as little as possible of this can be seen.

## What it can do

- Write with any input method, on pages that look as they will be printed
- Styles for headings and text, and an outline of all headings to go somewhere else
- Font, size, color, highlight, alignment, lists, line spacing and more
- Copy the look of text to other text
- Add pictures, tables, links, footnotes and a table of contents
- Headers, footers and page numbers, paper sizes, margins and columns
- Find and replace
- Start with one of five designs
- Paste text and pictures from other programs, or drop pictures on a page
- Export as PDF, in which text can be selected, as Markdown or as plain text
- Undo everything

## Using it

| To do this | Do this |
| --- | --- |
| Open a document | Drag it into the window, or `Ctrl+O` |
| Start a new one | `Ctrl+N` |
| Select a word, or a paragraph | Click it twice, or three times |
| Select more | Hold `Shift` and click, or use the arrow keys |
| Change how something looks | Select it, and use the panel on the right |
| Bold, italic, underlined | `Ctrl+B`, `Ctrl+I`, `Ctrl+U` |
| Left, center, right, justified | `Ctrl+L`, `Ctrl+E`, `Ctrl+R`, `Ctrl+J` |
| Turn a line into a heading, or back into text | `Ctrl+Alt+1` to `Ctrl+Alt+3`, or `Ctrl+Alt+0` |
| Give other text the same look | Click the brush, then drag across the other text |
| The same with keys | `Ctrl+Shift+C`, then `Ctrl+Shift+V` |
| Turn text into a link | Select it, and press `Ctrl+K` |
| Open a link | `Ctrl` + click |
| Start a new line, or a new page | `Shift+Enter`, `Ctrl+Enter` |
| Go to the next cell of a table | `Tab`. In the last cell, it adds a row |
| Make a column wider | Drag the line next to it |
| Resize a picture | Click it, and drag its handles |
| Move a picture to another place in the text | Drag it |
| Change the header or footer | Click the top or bottom of a page twice. `Esc` goes back |
| Paste text, pictures and picture files | `Ctrl+V` |
| Find, or replace | `Ctrl+F`, `Ctrl+H` |
| Next or last place that was found | `F3`, `Shift+F3` |
| Zoom | `Ctrl` + mouse wheel |
| Undo or redo | `Ctrl+Z` / `Ctrl+Y` |
| Save, save as | `Ctrl+S`, `Ctrl+Shift+S` |
| Export, also for printing | `Ctrl+P` |

## What it cannot do

- Print by itself. Export a PDF and print that.
- Show comments, or changes that wait for a decision. New text looks like any other text,
  and deleted text is hidden. All of it stays in the file.
- Change the text in text boxes and shapes. They are shown.
- Show charts and SmartArt. A gray box stands in their place.
- Set formulas like a book. They are shown in one line, and stay as they are in the file.
- Text from top to bottom, and frames, which older versions of Word had
- Check the spelling, or break words at the end of a line
- Open files with a password, or files of Word 97 to 2003 (`.doc`)
- Save as `.odt`

Good to know about `.odt` files, which become a new file:

- Shapes, charts and formulas are lost. The text in shapes stays, below the paragraph
  that they belong to.
- Comments are lost, and changes that wait for a decision are kept as they look.

If a font is not on the computer, QuickDocs says so and shows a similar one. Lines may
then break in other places.

## Building

Needs [Rust](https://rustup.rs) with the Visual Studio C++ build tools:

    cargo run --release

A file can be given as well: `quickdocs.exe letter.docx`. This also works for
"Open with" in the Windows Explorer.

## Tests

    cargo test

The tests make their own small documents and drive the real window contents
off screen. Set `QUICKDOCS_SHOTS` to an existing folder to save screenshots.

To look at pages without the window, to turn many files into `pdf`, `md` or `txt` at once, or to
change, save and open many files again and see whether something goes wrong:

    cargo run --release --example render -- <folder> <file>...
    cargo run --release --example convert -- <pdf|md|txt> <folder> <file>...
    cargo run --release --example check -- <file>...

None of them changes the files that it reads.

## Code

The file itself is the document. A change touches only the XML it is about, and
the pages are made from there. This is why nothing gets lost.

| File | Job |
| --- | --- |
| `xml.rs`, `package.rs` | The parts of a file |
| `doc.rs` | A document and its texts, with undo |
| `flow.rs`, `inline.rs` | Finding paragraphs, and the letters in them |
| `typing.rs`, `edit.rs` | Changes to text, and to everything else |
| `styles.rs`, `lists.rs`, `colors.rs`, `fonts.rs`, `embedded.rs` | How text looks, with fonts that are in the file |
| `words.rs`, `table.rs`, `drawing.rs`, `shapes.rs` | Paragraphs, tables and shapes with everything looked up |
| `images.rs`, `metafile.rs` | Pictures, and old Windows drawings |
| `text.rs` | Putting a paragraph into lines |
| `pages.rs` | Putting the lines on pages |
| `render.rs` | Drawing a page |
| `canvas.rs`, `raster.rs`, `pdf.rs`, `flat.rs` | What to draw on: a picture or a PDF, with fonts for it |
| `blank.rs` | New documents |
| `open.rs`, `odt.rs`, `markdown.rs` | Opening files of all kinds |
| `google.rs` | What documents need to look the same in Google Docs |
| `export.rs`, `job.rs` | PDF and text, made in the background |
| `document.rs` | What is open, and everything that can be done with it |
| `app.rs` | The window |
| `outline.rs`, `sheet.rs`, `inspector.rs`, `find.rs` | The headings, the pages, the panel on the right, and the search bar |
| `clipboard.rs` | What other programs have copied |
| `pictures.rs` | Pages as pictures for the window |
| `lang.rs` | All interface text, in every language |
| `theme.rs`, `icon.rs`, `store.rs` | Looks, and what is remembered |

To add a language, add it to `Lang` in `lang.rs` and write one more `Text`. The
compiler lists anything that is missing.

## License

[MIT](LICENSE)

`assets/shapes.xml` describes the shapes that Word knows. It is a part of the
standard ECMA-376, in the version that comes with
[Apache POI](https://poi.apache.org), which is under the Apache 2.0 license.
