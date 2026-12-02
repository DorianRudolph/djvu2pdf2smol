//! Cover printed page titles through conversion and PDF outline serialization.

use djvu_rs::bzz_encode::bzz_encode;
use djvu2pdf::convert::{Options, convert};
use miniz_oxide::inflate::decompress_to_vec_zlib;

fn chunk(id: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut chunk = id.to_vec();
    chunk.extend_from_slice(&(data.len() as u32).to_be_bytes());
    chunk.extend_from_slice(data);
    if data.len() % 2 != 0 {
        chunk.push(0);
    }
    chunk
}

fn titled_book(bookmarks: &[(&str, &str)]) -> Vec<u8> {
    // Three blank scans with IDs a/b/c.djvu and printed titles i/ii/1.
    let info = [0, 64, 0, 48, 24, 0, 100, 0, 22, 0];
    let page = chunk(
        b"FORM",
        &[b"DJVU".as_slice(), &chunk(b"INFO", &info)].concat(),
    );

    // DIRM metadata: three 24-bit sizes, three flags (page with title), then IDs/titles.
    let size = (page.len() as u32).to_be_bytes();
    let meta = [
        &size[1..],
        &size[1..],
        &size[1..],
        &[0x41; 3],
        b"a.djvu\0i\0b.djvu\0ii\0c.djvu\0",
        b"1\0",
    ]
    .concat();
    let mut dirm = vec![0x81, 0, 3]; // bundled, version 1, three components
    dirm.extend_from_slice(&[0; 12]); // offsets, filled in below
    dirm.extend(bzz_encode(&meta));

    let mut navm = (bookmarks.len() as u16).to_be_bytes().to_vec();
    for (label, url) in bookmarks {
        navm.push(0); // no children
        for field in [label, url] {
            navm.extend_from_slice(&(field.len() as u32).to_be_bytes()[1..]);
            navm.extend_from_slice(field.as_bytes());
        }
    }
    let navm = chunk(b"NAVM", &bzz_encode(&navm));

    let first_page = 16 + chunk(b"DIRM", &dirm).len() + navm.len();
    for i in 0..3 {
        let offset = (first_page + i * page.len()) as u32;
        dirm[3 + 4 * i..7 + 4 * i].copy_from_slice(&offset.to_be_bytes());
    }
    let mut doc = b"AT&T".to_vec();
    let mut form = b"DJVM".to_vec();
    form.extend(chunk(b"DIRM", &dirm));
    form.extend(navm);
    form.extend(page.repeat(3));
    doc.extend(chunk(b"FORM", &form));
    doc
}

// The writer packs PDF dictionaries into Flate-compressed object streams.
// Recover their text so we can compare outline destinations with the page tree.
fn object_streams(pdf: &[u8]) -> String {
    let mut result = String::new();
    for (header_end, _) in pdf
        .windows(b"stream\n".len())
        .enumerate()
        .filter(|(i, bytes)| *bytes == b"stream\n" && *i > 0 && pdf[*i - 1] == b'\n')
    {
        let before = &pdf[..header_end];
        let start = before
            .windows(b" obj\n".len())
            .rposition(|w| w == b" obj\n")
            .unwrap();
        let header = String::from_utf8_lossy(&before[start..]);
        if !header.contains("/ObjStm") {
            continue;
        }
        let length: usize = header
            .split_once("/Length")
            .unwrap()
            .1
            .trim_start()
            .split(|c: char| !c.is_ascii_digit())
            .next()
            .unwrap()
            .parse()
            .unwrap();
        let data = header_end + b"stream\n".len();
        let decoded = decompress_to_vec_zlib(&pdf[data..data + length]).unwrap();
        result.push_str(&String::from_utf8_lossy(&decoded));
    }
    result
}

#[test]
fn pdf_bookmarks_resolve_printed_titles_before_page_numbers() {
    let book = titled_book(&[
        ("Chapter", "#1"),
        ("Preface", "#ii"),
        ("ById", "#a.djvu"),
        ("ByNumber", "#2"),
        ("Relative", "#+1"),
    ]);
    let (pdf, stats) = convert(&book, Vec::new(), &Options::default()).unwrap();
    assert_eq!((stats.pages, stats.bookmarks), (3, 5));

    let objects = object_streams(&pdf);
    let kids = objects
        .split_once("/Kids")
        .unwrap()
        .1
        .trim_start()
        .strip_prefix('[')
        .unwrap()
        .split_once(']')
        .unwrap()
        .0;
    let kids: Vec<_> = kids.split_whitespace().collect();
    for (title, page) in [
        ("Chapter", 2),
        ("Preface", 1),
        ("ById", 0),
        ("ByNumber", 1),
        ("Relative", 1),
    ] {
        let object = objects
            .lines()
            .find(|line| line.contains(&format!("({title})")))
            .unwrap();
        let dest = object
            .split_once("/Dest")
            .unwrap()
            .1
            .trim_start()
            .strip_prefix('[')
            .unwrap()
            .split_once(']')
            .unwrap()
            .0;
        let dest: Vec<_> = dest
            .split(|c: char| c.is_whitespace() || c == '/')
            .filter(|token| !token.is_empty())
            .collect();
        assert_eq!(
            &dest[..3],
            &kids[3 * page..3 * page + 3],
            "{title}: {object}"
        );
    }
}
