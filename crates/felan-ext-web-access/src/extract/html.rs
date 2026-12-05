use std::sync::LazyLock;

use dom_smoothie::dom_query::{Document, NodeRef};
use dom_smoothie::{Config, Readability};
use htmd::HtmlToMarkdown;
use htmd::element_handler::{Element, HandlerResult, Handlers};
use url::Url;

use super::{Page, file_title, hostname, utf16_prefix};

const MAX_DOM_DEPTH: usize = 96;

static MARKDOWN: LazyLock<HtmlToMarkdown> = LazyLock::new(|| {
    HtmlToMarkdown::builder()
        .scripting_enabled(false)
        .skip_tags(vec!["script", "style"])
        .add_handler(
            vec![
                "table", "thead", "tbody", "tfoot", "tr", "td", "th", "caption",
            ],
            |handlers: &dyn Handlers, element: &Element<'_>| {
                let content = handlers.walk_children_content(element.node, element.context);
                Some(HandlerResult {
                    content: format!("\n\n{}\n\n", content.trim_matches('\n')),
                    markdown_translated: true,
                })
            },
        )
        .build()
});

pub(super) fn is_html(content_type: &str, text: &str) -> bool {
    if content_type.contains("html") {
        return true;
    }
    let prefix = utf16_prefix(text, 2_000).to_ascii_lowercase();
    prefix.contains("<!doctype html")
        || ["<html", "<body"].iter().any(|tag| {
            prefix.match_indices(tag).any(|(start, tag)| {
                prefix[start + tag.len()..].starts_with(|c| c == '>' || crate::js_space(c))
            })
        })
}

pub(super) fn extract(html: &str, url: &Url, content_type: String) -> Result<Page, String> {
    let document = Document::from(html);
    if !depth_is_bounded(document.root(), 0) {
        return Err("HTML document nesting exceeds the extraction limit".into());
    }
    let title = document.select_single("title").text();
    let reader = Readability::with_document(
        document,
        None,
        Some(Config {
            char_threshold: 20,
            ..Config::default()
        }),
    )
    .map_err(|_| "HTML extraction failed")?;
    let article = reader.extract().ok();
    let article_title = article
        .as_ref()
        .map(|article| crate::js_trim(&article.metadata.title));
    let title = if let Some(title) = article_title.filter(|title| !title.is_empty()) {
        title.to_owned()
    } else if !crate::js_trim(&title).is_empty() {
        crate::js_trim(&title).to_owned()
    } else {
        file_title(url, hostname(url))?
    };
    let content = match article {
        Some(article) => article.root().html(),
        None => Document::from(html)
            .body()
            .map_or_else(|| html.into(), |body| body.inner_html()),
    };
    let markdown = MARKDOWN
        .convert(&*content)
        .map_err(|_| "HTML conversion failed")?;
    Ok(Page::new(
        url,
        title,
        crate::js_trim(&markdown).to_owned(),
        content_type,
    ))
}

fn depth_is_bounded(node: NodeRef<'_>, depth: usize) -> bool {
    // Both article cleanup and Markdown conversion recurse through nested HTML.
    depth < MAX_DOM_DEPTH
        && node
            .children_it(false)
            .all(|child| depth_is_bounded(child, depth + 1))
}
