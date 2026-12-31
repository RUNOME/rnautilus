//! The kinds of documents that can be created without opening a program first.

use std::{
    fs::{self, File, Permissions},
    io::{self, Cursor, Write},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

use crate::{files::if_possible, places::templates_folder};

const PROGRAM_MODE: u32 = 0o755;
/// More templates than this are more than anybody looks through.
const MAX_OWN_TEMPLATES: usize = 200;

/// The files inside an office document with their names.
type Parts = &'static [(&'static str, &'static str)];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Content {
    Text(&'static str),
    /// A text that can be started like a program.
    Script(&'static str),
    Office(Parts),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Origin {
    /// A file in the folder for templates.
    Own(PathBuf),
    Usual(Content),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Template {
    pub label: String,
    /// What a new document is called until the user gives it a name.
    pub file_name: String,
    origin: Origin,
}

const XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#;

/// Makes the files of an empty document in the format of LibreOffice.
macro_rules! open_document {
    ($kind:literal, $body:literal) => {
        &[
            ("mimetype", concat!("application/vnd.oasis.opendocument.", $kind)),
            (
                "META-INF/manifest.xml",
                concat!(
                    r#"<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0" manifest:version="1.3">"#,
                    r#"<manifest:file-entry manifest:full-path="/" manifest:media-type="application/vnd.oasis.opendocument."#,
                    $kind,
                    r#""/><manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/>"#,
                    r#"<manifest:file-entry manifest:full-path="styles.xml" manifest:media-type="text/xml"/>"#,
                    "</manifest:manifest>"
                ),
            ),
            (
                "content.xml",
                concat!(
                    r#"<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" "#,
                    r#"xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" "#,
                    r#"xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" "#,
                    r#"xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0" office:version="1.3"><office:body>"#,
                    $body,
                    "</office:body></office:document-content>"
                ),
            ),
            (
                "styles.xml",
                concat!(
                    r#"<office:document-styles xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" "#,
                    r#"xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" "#,
                    r#"xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0" office:version="1.3">"#,
                    r#"<office:automatic-styles><style:page-layout style:name="Page"><style:page-layout-properties "#,
                    r#"fo:margin="2cm"/></style:page-layout></office:automatic-styles><office:master-styles>"#,
                    r#"<style:master-page style:name="Standard" style:page-layout-name="Page"/></office:master-styles>"#,
                    "</office:document-styles>"
                ),
            ),
        ]
    };
}

const TEXT_DOCUMENT: Parts = open_document!("text", "<office:text><text:p/></office:text>");
const SPREADSHEET: Parts = open_document!(
    "spreadsheet",
    r#"<office:spreadsheet><table:table table:name="Sheet1"><table:table-row><table:table-cell/></table:table-row></table:table></office:spreadsheet>"#
);
const PRESENTATION: Parts = open_document!(
    "presentation",
    r#"<office:presentation><draw:page draw:name="Slide 1" draw:master-page-name="Standard"/></office:presentation>"#
);

const WORD_DOCUMENT: Parts = &[
    (
        "[Content_Types].xml",
        concat!(
            r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">"#,
            r#"<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>"#,
            r#"<Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" "#,
            r#"ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#
        ),
    ),
    (
        "_rels/.rels",
        concat!(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" "#,
            r#"Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" "#,
            r#"Target="word/document.xml"/></Relationships>"#
        ),
    ),
    (
        "word/document.xml",
        concat!(
            r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">"#,
            "<w:body><w:p/></w:body></w:document>"
        ),
    ),
];

const EXCEL_WORKBOOK: Parts = &[
    (
        "[Content_Types].xml",
        concat!(
            r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">"#,
            r#"<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>"#,
            r#"<Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" "#,
            r#"ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>"#,
            r#"<Override PartName="/xl/worksheets/sheet1.xml" "#,
            r#"ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/></Types>"#
        ),
    ),
    (
        "_rels/.rels",
        concat!(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" "#,
            r#"Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" "#,
            r#"Target="xl/workbook.xml"/></Relationships>"#
        ),
    ),
    (
        "xl/workbook.xml",
        concat!(
            r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" "#,
            r#"xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">"#,
            r#"<sheets><sheet name="Sheet1" sheetId="1" r:id="rId1"/></sheets></workbook>"#
        ),
    ),
    (
        "xl/_rels/workbook.xml.rels",
        concat!(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" "#,
            r#"Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" "#,
            r#"Target="worksheets/sheet1.xml"/></Relationships>"#
        ),
    ),
    (
        "xl/worksheets/sheet1.xml",
        r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData/></worksheet>"#,
    ),
];

const WEB_PAGE: &str = "<!DOCTYPE html>
<html lang=\"en\">
<head>
  <meta charset=\"utf-8\">
  <title>Untitled</title>
</head>
<body>
</body>
</html>
";

const USUAL: [(&str, &str, Content); 12] = [
    ("Text File", "Untitled.txt", Content::Text("")),
    ("Document", "Untitled.odt", Content::Office(TEXT_DOCUMENT)),
    ("Spreadsheet", "Untitled.ods", Content::Office(SPREADSHEET)),
    ("Presentation", "Untitled.odp", Content::Office(PRESENTATION)),
    ("Word Document", "Untitled.docx", Content::Office(WORD_DOCUMENT)),
    ("Excel Workbook", "Untitled.xlsx", Content::Office(EXCEL_WORKBOOK)),
    ("Markdown", "Untitled.md", Content::Text("")),
    ("Table (CSV)", "Untitled.csv", Content::Text("")),
    ("Web Page", "Untitled.html", Content::Text(WEB_PAGE)),
    ("Shell Script", "Untitled.sh", Content::Script("#!/bin/sh\n")),
    (
        "Python Script",
        "Untitled.py",
        Content::Script("#!/usr/bin/env python3\n"),
    ),
    ("Empty File", "Untitled", Content::Text("")),
];

/// Lists the files in the folder for templates.
fn own_templates(folder: &Path) -> io::Result<Vec<Template>> {
    let mut templates = Vec::new();
    for entry in fs::read_dir(folder)?.take(MAX_OWN_TEMPLATES) {
        let path = entry?.path();
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        if name.starts_with('.') || !path.is_file() {
            continue;
        }
        templates.push(Template {
            label: path.file_stem().unwrap_or_default().to_string_lossy().into_owned(),
            file_name: name,
            origin: Origin::Own(path),
        });
    }
    templates.sort_by_cached_key(|template| template.label.to_lowercase());
    Ok(templates)
}

/// Returns the user's own templates and then the kinds everybody has.
pub fn all() -> Vec<Template> {
    let own = templates_folder().map(|folder| own_templates(&folder));
    let mut templates = own.unwrap_or_else(|| Ok(Vec::new())).unwrap_or_else(|error| {
        tracing::warn!(%error, "The folder for templates cannot be read");
        Vec::new()
    });
    templates.extend(USUAL.map(|(label, file_name, content)| Template {
        label: label.to_owned(),
        file_name: file_name.to_owned(),
        origin: Origin::Usual(content),
    }));
    templates
}

fn office_file(parts: Parts) -> io::Result<Vec<u8>> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, text) in parts {
        // Programs find out the kind of a document from its first file, which must not be packed.
        let is_kind = *name == "mimetype";
        let method = if is_kind {
            CompressionMethod::Stored
        } else {
            CompressionMethod::Deflated
        };
        let options = SimpleFileOptions::default().compression_method(method);
        writer.start_file(*name, options)?;
        if !is_kind {
            writer.write_all(XML.as_bytes())?;
        }
        writer.write_all(text.as_bytes())?;
    }
    Ok(writer.finish()?.into_inner())
}

impl Template {
    /// Creates a document where no file is yet.
    pub fn create(&self, path: &Path) -> io::Result<()> {
        let bytes = match &self.origin {
            Origin::Own(template) => fs::read(template)?,
            Origin::Usual(Content::Text(text) | Content::Script(text)) => text.as_bytes().to_vec(),
            Origin::Usual(Content::Office(parts)) => office_file(parts)?,
        };
        let mode = match &self.origin {
            Origin::Own(template) => Some(template.metadata()?.permissions()),
            Origin::Usual(Content::Script(_)) => Some(Permissions::from_mode(PROGRAM_MODE)),
            Origin::Usual(_) => None,
        };
        let mut file = File::create_new(path)?;
        file.write_all(&bytes)?;
        mode.map_or(Ok(()), |mode| if_possible(file.set_permissions(mode)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::tests::TestFolder;

    #[test]
    fn every_kind_can_be_created_once() {
        let folder = TestFolder::new("templates");
        for template in all() {
            let path = folder.path().join(&template.file_name);
            template.create(&path).expect("the folder is writable");
            assert!(template.create(&path).is_err(), "nothing is written over");
        }
        let start = |name: &str| fs::read(folder.path().join(name)).expect("the file exists");
        assert!(
            start("Untitled.odt")
                .windows(39)
                .any(|part| part == b"application/vnd.oasis.opendocument.text")
        );
        assert_eq!(start("Untitled.txt"), b"");
        let script = folder.path().join("Untitled.sh").metadata().expect("the file exists");
        assert_eq!(script.permissions().mode() & 0o777, PROGRAM_MODE);
    }

    #[test]
    fn own_templates_are_listed_by_name() {
        let folder = TestFolder::new("templates-own");
        folder.file("letter.txt", "Dear");
        folder.file("Agenda.md", "# Agenda");
        folder.file(".hidden", "");
        let found = own_templates(folder.path()).expect("the folder exists");
        let labels: Vec<&str> = found.iter().map(|template| template.label.as_str()).collect();
        assert_eq!(labels, ["Agenda", "letter"]);
        let copy = folder.path().join("new.txt");
        found[1].create(&copy).expect("the folder is writable");
        assert_eq!(fs::read_to_string(copy).expect("the file exists"), "Dear");
    }
}
