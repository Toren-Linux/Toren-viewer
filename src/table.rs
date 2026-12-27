//! Spreadsheets, delimited files and databases.

use std::path::Path;

use anyhow::{Result, bail};
use calamine::Reader;
use rusqlite::types::ValueRef;
use rusqlite::{Connection, OpenFlags};

use crate::doc::{self, Doc, Loaded, human};
use crate::text;

const MAX_ROWS: usize = 50_000;
const MAX_COLUMNS: usize = 256;

pub struct Sheet {
    pub name: String,
    pub rows: Vec<Vec<String>>,
    /// The first row names the columns.
    pub head: bool,
    pub cut: bool,
}

fn tables(sheets: Vec<Sheet>) -> Loaded {
    let cut = sheets.iter().any(|s| s.cut);
    let rows = sheets.first().map_or(0, |s| s.rows.len() - (s.head && !s.rows.is_empty()) as usize);
    let count = sheets.len();
    let mut loaded = Loaded::new(Doc::Tables(sheets));
    if count > 1 {
        loaded = loaded.fact("Sheets", count);
    } else {
        loaded = loaded.fact("Rows", rows);
    }
    if cut { loaded.note(format!("Only the first {MAX_ROWS} rows are shown")) } else { loaded }
}

pub fn workbook(path: &Path) -> Result<Loaded> {
    // by content: a wrong extension is common
    let mut book = calamine::open_workbook_auto_from_rs(std::io::Cursor::new(doc::read(path)?))?;
    let mut sheets = Vec::new();
    for name in book.sheet_names() {
        let Ok(range) = book.worksheet_range(&name) else { continue };
        let rows = range.rows().take(MAX_ROWS).map(|r| r.iter().take(MAX_COLUMNS).map(|c| c.to_string()).collect());
        sheets.push(Sheet { name, rows: rows.collect(), head: false, cut: range.height() > MAX_ROWS });
    }
    if sheets.is_empty() {
        bail!("it has no sheets");
    }
    Ok(tables(sheets))
}

pub fn delimited(path: &Path) -> Result<Loaded> {
    let s = text::decode(&doc::read(path)?);
    let first = s.lines().next().unwrap_or("");
    let by = |d: char| first.matches(d).count();
    let delimiter = [',', ';', '\t', '|'].into_iter().max_by_key(|d| (by(*d), *d == ',')).unwrap_or(',');
    let mut reader =
        csv::ReaderBuilder::new().has_headers(false).flexible(true).delimiter(delimiter as u8).from_reader(s.as_bytes());
    let mut rows = Vec::new();
    let mut cut = false;
    for record in reader.records() {
        if rows.len() > MAX_ROWS {
            cut = true;
            break;
        }
        rows.push(record?.iter().take(MAX_COLUMNS).map(|c| c.to_string()).collect());
    }
    Ok(tables(vec![Sheet { name: String::new(), rows, head: true, cut }]))
}

pub fn sqlite(path: &Path) -> Result<Loaded> {
    // immutable: SQLite would otherwise make its own files beside the database
    let mut uri = String::from("file:");
    for b in path.as_os_str().as_encoded_bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b'.' | b'-' | b'_' => uri.push(*b as char),
            _ => uri += &format!("%{b:02x}"),
        }
    }
    uri += "?mode=ro&immutable=1";
    let db = Connection::open_with_flags(uri, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI)?;
    let names: Vec<String> = db
        .prepare("select name from sqlite_master where type in ('table','view') and name not like 'sqlite_%' order by name")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut sheets = Vec::new();
    for name in names {
        let quoted = name.replace('"', "\"\"");
        let Ok(mut q) = db.prepare(&format!("select * from \"{quoted}\" limit 2001")) else { continue };
        let columns = q.column_count().min(MAX_COLUMNS);
        let mut rows = vec![q.column_names().take(columns).map(|c| c.to_string()).collect::<Vec<_>>()];
        let mut found = q.query([])?;
        while let Ok(Some(row)) = found.next() {
            rows.push((0..columns).map(|i| match row.get_ref(i) {
                Ok(ValueRef::Null) | Err(_) => String::new(),
                Ok(ValueRef::Integer(v)) => v.to_string(),
                Ok(ValueRef::Real(v)) => v.to_string(),
                Ok(ValueRef::Text(t)) => String::from_utf8_lossy(&t[..t.len().min(2000)]).into_owned(),
                Ok(ValueRef::Blob(b)) => format!("({} of data)", human(b.len() as u64)),
            }).collect());
        }
        let cut = rows.len() > 2001;
        rows.truncate(2001);
        sheets.push(Sheet { name, rows, head: true, cut });
    }
    let cut = sheets.iter().any(|s| s.cut);
    let count = sheets.len();
    let mut loaded = Loaded::new(Doc::Tables(sheets)).fact("Tables", count);
    if cut {
        loaded = loaded.note("Only the first 2000 rows of each table are shown");
    }
    Ok(loaded)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sqlite_keeps_column_names_and_rows() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let db = Connection::open(file.path()).unwrap();
        db.execute_batch("CREATE TABLE items (id INTEGER, label TEXT); INSERT INTO items VALUES (1, 'one');").unwrap();
        drop(db);

        let loaded = sqlite(file.path()).unwrap();
        let Doc::Tables(sheets) = loaded.doc else { panic!("expected tables") };
        assert_eq!(sheets.len(), 1);
        assert_eq!(sheets[0].name, "items");
        assert!(sheets[0].head);
        assert_eq!(sheets[0].rows.len(), 2);
        assert_eq!(sheets[0].rows[0], ["id", "label"]);
        assert_eq!(sheets[0].rows[1], ["1", "one"]);
    }
}
