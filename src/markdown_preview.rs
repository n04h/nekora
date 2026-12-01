use crate::i18n::tr;
use anyhow::{Result, ensure};
use pulldown_cmark::{CowStr, Event, Options, Parser, Tag};
use std::path::Path;

pub const MAX_BYTES: u64 = 1024 * 1024;
const MAX_BLOCK_BYTES: usize = 128 * 1024;
const MAX_EVENTS: usize = 20_000;
const MAX_BLOCK_EVENTS: usize = 4_000;
const MAX_DEPTH: usize = 40;

pub struct MarkdownPreview {
    pub blocks: Vec<Node>,
    pub deleted: bool,
}

#[derive(Debug)]
pub enum Node {
    Element(Tag<'static>, Vec<Node>),
    Text(CowStr<'static>),
    Code(CowStr<'static>),
    Break(bool),
    Rule,
    Task(bool),
}

pub fn supported(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|extension| {
            ["md", "markdown", "mdown", "mkd"]
                .iter()
                .any(|name| extension.eq_ignore_ascii_case(name))
        })
}

impl MarkdownPreview {
    pub fn parse(bytes: &[u8], deleted: bool) -> Result<Self> {
        Self::parse_with_link_limit(bytes, deleted, MAX_BYTES as usize)
    }

    fn parse_with_link_limit(bytes: &[u8], deleted: bool, max_link_bytes: usize) -> Result<Self> {
        ensure!(
            bytes.len() as u64 <= MAX_BYTES,
            tr!(
                "The Markdown file exceeds the preview size limit",
                "Markdown が大きいためプレビューを省略しました"
            )
        );
        let source = std::str::from_utf8(bytes)?;
        ensure!(
            !source.contains('\0'),
            tr!(
                "Markdown preview requires a UTF-8 text file",
                "Markdown は UTF-8 のテキストファイルにしてください"
            )
        );
        let source = source.strip_prefix('\u{feff}').unwrap_or(source);
        let options =
            Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS | Options::ENABLE_STRIKETHROUGH;
        let mut blocks = Vec::new();
        let mut parents: Vec<(Tag<'static>, Vec<Node>)> = Vec::new();
        let mut block_events = 0;
        let mut link_bytes = 0;
        for (index, (event, span)) in Parser::new_ext(source, options)
            .into_offset_iter()
            .enumerate()
        {
            if parents.is_empty() {
                block_events = 0;
            }
            block_events += 1;
            ensure!(
                index < MAX_EVENTS
                    && block_events <= MAX_BLOCK_EVENTS
                    && span.len() <= MAX_BLOCK_BYTES,
                tr!(
                    "The Markdown file exceeds the preview size limit",
                    "Markdown が大きいためプレビューを省略しました"
                )
            );
            let node = match event {
                Event::Start(tag) => {
                    // Reference definitions can supply the same destination or title many times.
                    if let Tag::Link {
                        dest_url,
                        title,
                        id,
                        ..
                    }
                    | Tag::Image {
                        dest_url,
                        title,
                        id,
                        ..
                    } = &tag
                    {
                        link_bytes += dest_url.len() + title.len() + id.len();
                        ensure!(
                            link_bytes <= max_link_bytes,
                            tr!(
                                "Markdown links exceed the preview size limit",
                                "リンクが大きいためMarkdownプレビューを省略しました"
                            )
                        );
                    }
                    ensure!(
                        parents.len() < MAX_DEPTH,
                        tr!(
                            "The Markdown file exceeds the preview nesting limit",
                            "Markdown の入れ子が深いためプレビューを省略しました"
                        )
                    );
                    parents.push((tag.into_static(), Vec::new()));
                    continue;
                }
                Event::End(_) => {
                    let (tag, children) = parents.pop().expect("balanced Markdown events");
                    Node::Element(tag, children)
                }
                // Raw HTML is rendered as text by the native view.
                Event::Text(value) | Event::Html(value) | Event::InlineHtml(value) => {
                    Node::Text(value.into_static())
                }
                Event::Code(value) => Node::Code(value.into_static()),
                Event::SoftBreak => Node::Break(false),
                Event::HardBreak => Node::Break(true),
                Event::Rule => Node::Rule,
                Event::TaskListMarker(checked) => Node::Task(checked),
                _ => continue,
            };
            parents
                .last_mut()
                .map_or(&mut blocks, |(_, children)| children)
                .push(node);
        }
        Ok(Self { blocks, deleted })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_parses_standard_blocks_and_common_extensions() {
        let source = b"# Title\n\nParagraph with **bold**, ~~removed~~ and `code`.\n\n- [x] Done\n\n| Key | Value |\n| --- | --- |\n| One | Two |\n\n```sh\necho test\n```\n";
        let document = MarkdownPreview::parse(source, true).unwrap();
        assert!(document.deleted);
        assert!(matches!(
            document.blocks.as_slice(),
            [
                Node::Element(Tag::Heading { .. }, _),
                Node::Element(Tag::Paragraph, _),
                Node::Element(Tag::List(None), _),
                Node::Element(Tag::Table(_), _),
                Node::Element(Tag::CodeBlock(_), _),
            ]
        ));
        assert!(supported("README.MD") && supported("notes.markdown"));
        assert!(!supported("notes.txt"));
    }

    #[test]
    fn markdown_rejects_invalid_encoding_and_pathological_blocks() {
        assert!(MarkdownPreview::parse(b"\xff", false).is_err());
        assert!(MarkdownPreview::parse(b"text\0binary", false).is_err());
        assert!(MarkdownPreview::parse(&vec![b'a'; MAX_BLOCK_BYTES + 1], false).is_err());
    }

    #[test]
    fn repeated_reference_metadata_counts_towards_the_document_budget() {
        for item in ["[label][ref]", "![label][ref]"] {
            let definition = "[ref]: https://example.com/target\n\n";
            let one = format!("{definition}{item}");
            assert!(MarkdownPreview::parse_with_link_limit(one.as_bytes(), false, 40).is_ok());
            let repeated = format!("{definition}{item} {item}");
            assert!(
                MarkdownPreview::parse_with_link_limit(repeated.as_bytes(), false, 40).is_err()
            );
        }
    }
}
