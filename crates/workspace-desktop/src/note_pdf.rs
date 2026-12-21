use std::{io, io::Write, path::Path};

use markdown2pdf::{
    config::{ConfigSource, load_config_from_source},
    fonts::FontConfig,
    markdown::{Lexer, Token},
    render::render_to_bytes,
};
use workspace_protocol::NoteText;

pub(crate) fn export(path: &Path, note: NoteText) -> io::Result<()> {
    if path.try_exists()? {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    let directory = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let mut output = tempfile::NamedTempFile::new_in(directory)?;
    output.write_all(&render(note)?)?;
    output.as_file().sync_all()?;
    output
        .persist_noclobber(path)
        .map_err(|error| error.error)?;
    Ok(())
}

fn render(note: NoteText) -> io::Result<Vec<u8>> {
    let mut tokens = Lexer::new(note.markdown)
        .parse()
        .map_err(|_| io::ErrorKind::InvalidData)?;
    let mut style = load_config_from_source(ConfigSource::Default);
    if !note.title.trim().is_empty() {
        style.metadata.title = Some(note.title.clone());
        tokens.insert(0, Token::Heading(vec![Token::Text(note.title)], 1));
    }
    // Keep PDF export as local and self-contained as the note preview.
    let images = tempfile::tempdir()?;
    style.security.image_root = Some(images.path().to_owned());
    style.security.allow_absolute_image_paths = false;
    style.security.allow_remote_images = false;
    let fonts = FontConfig::default().with_fallback_fonts([
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/System/Library/Fonts/PingFang.ttc",
        "PingFang SC",
        "Microsoft YaHei",
    ]);
    render_to_bytes(tokens, style, Some(&fonts)).map_err(|_| io::ErrorKind::InvalidData.into())
}

#[cfg(test)]
#[test]
fn creates_a_pdf_without_overwriting_an_existing_document() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("笔记.pdf");
    let note = NoteText {
        format: workspace_protocol::NoteFormat::Markdown,
        title: "工作记录".into(),
        markdown: "# 今日\n\n**已完成**、[链接](https://example.com)。".into(),
    };
    export(&path, note.clone())?;
    let bytes = std::fs::read(&path)?;
    assert!(bytes.starts_with(b"%PDF-"));
    assert!(bytes.ends_with(b"%%EOF") || bytes.ends_with(b"%%EOF\n"));
    assert_eq!(
        export(&path, note).unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
    assert_eq!(std::fs::read(&path)?, bytes);
    Ok(())
}
