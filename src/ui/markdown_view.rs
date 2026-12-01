use super::{CONTROL, LINE, MINT, Nekora, PANEL, SECOND, Tab, column, muted, row};
use crate::i18n::{tr, tr_format};
use crate::markdown_preview::Node;
use gpui::{prelude::*, *};
use pulldown_cmark::{Alignment, CodeBlockKind, HeadingLevel, Tag};
use std::{ops::Range, sync::Arc};

impl Nekora {
    pub(super) fn markdown_preview(&self, tab: &Tab, cx: &mut Context<Self>) -> AnyElement {
        let preview = &tab.patch.preview.markdown;
        let document = match preview {
            Some(Ok(document)) if !document.blocks.is_empty() => document,
            _ => {
                let message = match preview {
                    Some(Ok(_)) => tr!(
                        "This Markdown file has no content to display",
                        "このMarkdownには表示する内容がありません"
                    ),
                    Some(Err(error)) => error,
                    _ if tab.patch.loading => tr!("Loading Markdown…", "Markdown を読み込み中…"),
                    _ => tr!(
                        "There are no changes to show in this view",
                        "この表示対象に差分はありません"
                    ),
                };
                return column()
                    .debug_selector(|| "markdown-preview-message".to_owned())
                    .flex_1()
                    .justify_center()
                    .items_center()
                    .px(px(20.))
                    .child(muted(message.to_owned()).text_center())
                    .into_any_element();
            }
        };

        column()
            .debug_selector(|| "markdown-preview".to_owned())
            .flex_1()
            .min_h_0()
            .when(document.deleted, |s| {
                s.child(
                    muted(tr!("Content Before Deletion", "削除前の内容"))
                        .px(rems(20. / 16.))
                        .py(rems(8. / 16.)),
                )
            })
            .child(
                list(
                    tab.split_scroll.clone(),
                    cx.processor(|this, index, _, _| {
                        let tab = this.current().unwrap();
                        let Some(Ok(document)) = &tab.patch.preview.markdown else {
                            return div().into_any_element();
                        };
                        div()
                            .id(("markdown-block", index))
                            .debug_selector(|| format!("markdown-block-{index}"))
                            .w_full()
                            .px(rems(20. / 16.))
                            .pt(rems(if index == 0 { 24. / 16. } else { 0. }))
                            .pb(rems(if index + 1 == document.blocks.len() {
                                32. / 16.
                            } else {
                                14. / 16.
                            }))
                            .child(
                                div()
                                    .w_full()
                                    .max_w(rems(720. / 16.))
                                    .mx_auto()
                                    .text_size(rems(14. / 16.))
                                    .line_height(rems(23. / 16.))
                                    .child(block(&document.blocks[index], &mut 0)),
                            )
                            .into_any_element()
                    }),
                )
                .flex_1()
                .min_h_0(),
            )
            .into_any_element()
    }
}

fn is_block(node: &Node) -> bool {
    matches!(
        node,
        Node::Rule
            | Node::Element(
                Tag::Paragraph
                    | Tag::Heading { .. }
                    | Tag::BlockQuote(_)
                    | Tag::List(_)
                    | Tag::CodeBlock(_)
                    | Tag::Table(_)
                    | Tag::HtmlBlock,
                _
            )
    )
}

// CommonMark omits paragraph nodes in tight list items.
fn content(nodes: &[Node], ids: &mut usize) -> Vec<AnyElement> {
    let mut result = Vec::new();
    let mut nodes = nodes;
    while let Some((first, rest)) = nodes.split_first() {
        if is_block(first) {
            result.push(block(first, ids).into_any_element());
            nodes = rest;
        } else {
            let end = rest
                .iter()
                .position(is_block)
                .map_or(nodes.len(), |i| i + 1);
            result.push(inline(&nodes[..end], ids));
            nodes = &nodes[end..];
        }
    }
    result
}

fn block(node: &Node, ids: &mut usize) -> Div {
    let (tag, children) = match node {
        Node::Rule => return div().h(px(1.)).my(rems(6. / 16.)).bg(rgb(LINE)),
        Node::Element(tag, children) => (tag, children),
        _ => return div().child(inline(std::slice::from_ref(node), ids)),
    };
    match tag {
        Tag::Heading { level, .. } => {
            let size = match level {
                HeadingLevel::H1 => 28.,
                HeadingLevel::H2 => 22.,
                HeadingLevel::H3 => 18.,
                _ => 15.,
            };
            div()
                .min_w_0()
                .text_size(rems(size / 16.))
                .line_height(rems(size * 1.25 / 16.))
                .font_weight(FontWeight::SEMIBOLD)
                .when(matches!(level, HeadingLevel::H1 | HeadingLevel::H2), |s| {
                    s.pb(rems(7. / 16.)).border_b_1().border_color(rgb(LINE))
                })
                .child(inline(children, ids))
        }
        Tag::BlockQuote(_) => column()
            .min_w_0()
            .gap(rems(7. / 16.))
            .pl(rems(14. / 16.))
            .border_l_2()
            .border_color(rgb(LINE))
            .text_color(rgb(SECOND))
            .children(content(children, ids)),
        Tag::List(start) => {
            column()
                .min_w_0()
                .gap(rems(4. / 16.))
                .children(children.iter().enumerate().filter_map(|(index, item)| {
                    let Node::Element(Tag::Item, children) = item else {
                        return None;
                    };
                    let marker = if task_item(children) {
                        String::new()
                    } else {
                        start.map_or_else(
                            || "•".into(),
                            |start| format!("{}.", start.saturating_add(index as u64)),
                        )
                    };
                    Some(
                        row()
                            .items_start()
                            .gap(rems(8. / 16.))
                            .child(
                                div()
                                    .min_w(rems(18. / 16.))
                                    .flex_none()
                                    .text_right()
                                    .text_color(rgb(SECOND))
                                    .child(marker),
                            )
                            .child(
                                column()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(rems(6. / 16.))
                                    .children(content(children, ids)),
                            ),
                    )
                }))
        }
        Tag::CodeBlock(kind) => {
            let language = match kind {
                CodeBlockKind::Fenced(info) => info.split_whitespace().next(),
                CodeBlockKind::Indented => None,
            };
            code_block(children, language, ids)
        }
        Tag::HtmlBlock => code_block(children, None, ids),
        Tag::Table(alignments) => table(children, alignments, ids),
        _ => div().min_w_0().child(inline(children, ids)),
    }
}

fn task_item(nodes: &[Node]) -> bool {
    match nodes.first() {
        Some(Node::Task(_)) => true,
        Some(Node::Element(Tag::Paragraph, children)) => {
            matches!(children.first(), Some(Node::Task(_)))
        }
        _ => false,
    }
}

fn code_block(nodes: &[Node], language: Option<&str>, ids: &mut usize) -> Div {
    let mut text = InlineText::default();
    text.collect(nodes, HighlightStyle::default(), None);
    let id = *ids;
    *ids += 1;
    column()
        .min_w_0()
        .bg(rgb(PANEL))
        .border_1()
        .border_color(rgb(LINE))
        .rounded(px(6.))
        .when_some(language, |s, language| {
            s.child(
                muted(language.to_owned())
                    .px(rems(12. / 16.))
                    .pt(rems(8. / 16.)),
            )
        })
        .child(
            div()
                .id(("markdown-code", id))
                .overflow_x_scroll()
                .px(rems(12. / 16.))
                .py(rems(10. / 16.))
                .whitespace_nowrap()
                .font_family("Menlo")
                .text_size(rems(12. / 16.))
                .line_height(rems(19. / 16.))
                .child(text.text.trim_end_matches('\n').to_owned()),
        )
}

fn table(nodes: &[Node], alignments: &[Alignment], ids: &mut usize) -> Div {
    let id = *ids;
    *ids += 1;
    div().min_w_0().child(
        div().id(("markdown-table", id)).overflow_x_scroll().child(
            column()
                .w_full()
                .min_w(rems(92. * alignments.len() as f32 / 16.))
                .border_1()
                .border_color(rgb(LINE))
                .rounded(px(6.))
                .children(nodes.iter().filter_map(|node| {
                    let Node::Element(tag @ (Tag::TableHead | Tag::TableRow), cells) = node else {
                        return None;
                    };
                    let is_header = matches!(tag, Tag::TableHead);
                    Some(
                        row()
                            .items_start()
                            .border_b_1()
                            .border_color(rgb(LINE))
                            .when(is_header, |s| {
                                s.bg(rgb(PANEL)).font_weight(FontWeight::SEMIBOLD)
                            })
                            .children(cells.iter().zip(alignments).filter_map(
                                |(node, alignment)| {
                                    let Node::Element(Tag::TableCell, children) = node else {
                                        return None;
                                    };
                                    Some(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .px(rems(9. / 16.))
                                            .py(rems(5. / 16.))
                                            .text_align(match alignment {
                                                Alignment::Center => TextAlign::Center,
                                                Alignment::Right => TextAlign::Right,
                                                _ => TextAlign::Left,
                                            })
                                            .child(inline(children, ids)),
                                    )
                                },
                            )),
                    )
                })),
        ),
    )
}

#[derive(Default)]
struct InlineText {
    text: String,
    highlights: Vec<(Range<usize>, HighlightStyle)>,
    links: Vec<(Range<usize>, Arc<str>)>,
}

impl InlineText {
    fn append(&mut self, text: &str, style: HighlightStyle, link: Option<&Arc<str>>) {
        if text.is_empty() {
            return;
        }
        let start = self.text.len();
        self.text.push_str(text);
        let range = start..self.text.len();
        if style != HighlightStyle::default() {
            self.highlights.push((range.clone(), style));
        }
        if let Some(link) = link {
            self.links.push((range, Arc::clone(link)));
        }
    }

    fn collect(&mut self, nodes: &[Node], style: HighlightStyle, link: Option<&Arc<str>>) {
        for node in nodes {
            match node {
                Node::Text(value) => self.append(value, style, link),
                Node::Code(value) => self.append(
                    value,
                    HighlightStyle {
                        background_color: Some(rgb(CONTROL).into()),
                        ..style
                    },
                    link,
                ),
                Node::Break(hard) => self.append(if *hard { "\n" } else { " " }, style, None),
                Node::Task(checked) => self.append(if *checked { "☑ " } else { "☐ " }, style, None),
                Node::Rule => {}
                Node::Element(tag, children) => {
                    let mut style = style;
                    let mut link = link;
                    let destination;
                    match tag {
                        Tag::Strong => style.font_weight = Some(FontWeight::BOLD),
                        Tag::Emphasis => style.font_style = Some(FontStyle::Italic),
                        Tag::Strikethrough => {
                            style.strikethrough = Some(StrikethroughStyle {
                                thickness: px(1.),
                                color: None,
                            })
                        }
                        Tag::Link { dest_url, .. } => {
                            destination = web_link(dest_url).map(Arc::from);
                            link = destination.as_ref();
                            if link.is_some() {
                                style.color = Some(rgb(MINT).into());
                                style.underline = Some(UnderlineStyle {
                                    thickness: px(1.),
                                    ..Default::default()
                                });
                            }
                        }
                        Tag::Image { dest_url, .. } => {
                            let mut alt = Self::default();
                            alt.collect(children, HighlightStyle::default(), None);
                            let label = if alt.text.is_empty() {
                                tr!("[Image]", "[画像]").to_owned()
                            } else {
                                tr_format!("[Image: {}]", "[画像: {}]", alt.text)
                            };
                            self.append(
                                &label,
                                HighlightStyle {
                                    color: Some(rgb(SECOND).into()),
                                    ..style
                                },
                                web_link(dest_url).map(Arc::from).as_ref(),
                            );
                            continue;
                        }
                        _ => {}
                    }
                    self.collect(children, style, link);
                }
            }
        }
    }
}

fn web_link(url: &str) -> Option<&str> {
    let (scheme, target) = url.split_once("://")?;
    ((scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http"))
        && target
            .split(['/', '?', '#'])
            .next()
            .is_some_and(|host| !host.is_empty())
        && !url.chars().any(|ch| ch.is_whitespace() || ch.is_control()))
    .then_some(url)
}

fn inline(nodes: &[Node], ids: &mut usize) -> AnyElement {
    let mut text = InlineText::default();
    text.collect(nodes, HighlightStyle::default(), None);
    let styled = StyledText::new(text.text).with_highlights(text.highlights);
    if text.links.is_empty() {
        return styled.into_any_element();
    }
    let id = *ids;
    *ids += 1;
    let (ranges, urls): (Vec<_>, Vec<_>) = text.links.into_iter().unzip();
    InteractiveText::new(("markdown-link", id), styled)
        .on_click(ranges, move |index, _, cx| cx.open_url(&urls[index]))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{Arc, HighlightStyle, InlineText, web_link};

    #[test]
    fn styled_link_fragments_share_one_destination() {
        let preview = crate::markdown_preview::MarkdownPreview::parse(
            b"[normal **bold** and `code`](https://example.com/target)",
            false,
        )
        .unwrap();
        let mut text = InlineText::default();
        text.collect(&preview.blocks, HighlightStyle::default(), None);
        assert_eq!(text.text, "normal bold and code");
        let (_, first) = &text.links[0];
        assert_eq!(first.as_ref(), "https://example.com/target");
        assert!(text.links.len() > 1);
        assert!(text.links.iter().all(|(_, link)| Arc::ptr_eq(first, link)));
    }

    #[test]
    fn only_web_links_are_openable() {
        assert_eq!(
            web_link("https://example.com/path"),
            Some("https://example.com/path")
        );
        for target in [
            "file:///tmp/file",
            "javascript:alert(0)",
            "//example.com",
            "#heading",
            "https:///path",
        ] {
            assert!(web_link(target).is_none(), "{target}");
        }
    }
}
