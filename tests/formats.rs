//! Opens one real file of each kind and checks which reader took it.

use std::path::Path;
use std::process::Command;

/// Name, the view it gets, and words its summary holds.
const EXPECT: &[(&str, &str, &str)] = &[
    ("picture.png", "picture", ""),
    ("drawing.svg", "picture", "300"),
    ("notes.txt", "text", ""),
    ("latin1.txt", "text", ""),
    ("code.rs", "text", ""),
    ("data.json", "text", ""),
    ("empty.txt", "text", ""),
    ("table.csv", "tables", ""),
    ("things.sqlite", "tables", ""),
    ("sheet.xlsx", "tables", ""),
    ("readme.md", "document", ""),
    ("page.html", "document", ""),
    ("letter.rtf", "document", ""),
    ("letter.docx", "document", ""),
    ("letter.odt", "document", ""),
    ("talk.pptx", "document", ""),
    ("book.ipynb", "document", ""),
    ("story.epub", "document", "A Story"),
    ("paper.pdf", "pages", "595x842; words: Page 1 Some words to find.; links: https://example.org/, Page 12; contents: Start p1, -The end p12"),
    ("locked.pdf", "locked", ""),
    ("strip.cbz", "pages", "Pages: 3; first page"),
    ("things.zip", "listing", "Files: 3"),
    ("things.tar.gz", "listing", "Files: 2"),
    ("log.txt.gz", "text", ""),
    ("cube.obj", "3d", "Faces: 12"),
    ("cube.stl", "3d", "Faces: 12"),
    ("cube.ply", "3d", "Faces: 12"),
    ("mystery.bin", "bytes", ""),
    // read by what is in it, not by its name
    ("wrongname.txt", "picture", ""),
    // damaged files still open
    ("broken.png", "bytes", ""),
    ("broken.docx", "bytes", ""),
    // these need ImageMagick or ffmpeg, so they are checked only where the sample could be made
    ("picture.jpg", "picture", "640"),
    ("photo.jpg", "picture", "Camera: Acme Snap 5; Taken: 2026-12-31 23:59:00"),
    ("photo.jpg", "picture", "Place: -33.50000, 151.25000"),
    ("picture.webp", "picture", "640"),
    ("picture.gif", "picture", "640"),
    ("picture.bmp", "picture", "640"),
    ("picture.tiff", "picture", "640"),
    ("picture.ico", "picture", "128"),
    ("picture.tga", "picture", "640"),
    ("picture.qoi", "picture", "640"),
    ("picture.ppm", "picture", "640"),
    ("picture.psd", "picture", "640"),
    ("picture.jxl", "picture", "640"),
    ("picture.heic", "picture", "640"),
    ("picture.avif", "picture", "640"),
    ("picture.jp2", "picture", "640"),
    ("picture.xcf", "picture", "640"),
    ("moving.gif", "picture", ""),
    ("clip.mp4", "media", "640 × 360"),
    ("tone.mp3", "media", "Tone"),
];

fn check(path: &Path) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_toren-viewer")).arg("--check").arg(path).output().unwrap();
    assert!(out.status.success(), "{}: {}", path.display(), String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn every_kind_of_file_opens_in_its_view() {
    let dir = tempfile::tempdir().unwrap();
    let made = Command::new("python3").arg("tests/samples.py").arg(dir.path()).status().unwrap();
    assert!(made.success());
    let made_by_tools = EXPECT.iter().position(|e| e.0 == "picture.jpg").unwrap();
    let mut wrong = Vec::new();
    for (i, (name, kind, words)) in EXPECT.iter().enumerate() {
        let path = dir.path().join(name);
        if !path.exists() && i >= made_by_tools {
            eprintln!("skipped {name}: the tool that makes it is missing");
            continue;
        }
        let said = check(&path);
        if !said.starts_with(&format!("{kind}\t")) || !said.contains(words) {
            wrong.push(format!("{name}: wanted {kind} {words:?}, got {said}"));
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
    assert!(check(dir.path()).starts_with("listing\t"));
}

#[test]
fn a_missing_file_is_said_and_does_not_crash() {
    assert!(!check(Path::new("/nonexistent/file.png")).is_empty());
}
