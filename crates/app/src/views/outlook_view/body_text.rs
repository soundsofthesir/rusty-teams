//! Mail body as plain text.

use graph::MailMessage;

pub(super) fn mail_body_text(message: &MailMessage) -> String {
    let Some(html) = message.body_html() else {
        return message
            .body_preview
            .clone()
            .unwrap_or_default()
            .replace(['\r', '\n'], " ");
    };
    if message.body_is_plain_text() {
        return html.to_owned();
    }
    html_text(html)
}

pub(super) fn html_text(html: &str) -> String {
    let mut text = String::new();
    let mut chars = html.chars().peekable();
    let mut skip_tag: Option<String> = None;
    while let Some(character) = chars.next() {
        if character == '<' {
            let mut tag = String::new();
            for next in chars.by_ref() {
                if next == '>' {
                    break;
                }
                tag.push(next);
            }
            let trimmed = tag.trim();
            let closing = trimmed.starts_with('/');
            let name = trimmed
                .trim_start_matches('/')
                .split_whitespace()
                .next()
                .unwrap_or("")
                .trim_end_matches('/')
                .to_ascii_lowercase();
            if skip_tag.as_deref() == Some(name.as_str()) {
                if closing {
                    skip_tag = None;
                }
                continue;
            }
            if !closing && matches!(name.as_str(), "script" | "style" | "head" | "title") {
                skip_tag = Some(name);
                continue;
            }
            if skip_tag.is_some() {
                continue;
            }
            if matches!(name.as_str(), "br" | "hr") {
                text.push('\n');
            } else if closing
                && matches!(
                    name.as_str(),
                    "p" | "div" | "li" | "tr" | "h1" | "h2" | "h3" | "h4" | "blockquote" | "pre"
                )
            {
                text.push('\n');
            } else if !closing && name == "li" {
                text.push_str("• ");
            } else if !closing && name == "td" {
                text.push('\t');
            }
        } else if skip_tag.is_none() {
            if character == '\r' {
                continue;
            }
            text.push(character);
        }
    }
    let decoded = text
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'");
    let mut lines: Vec<String> = decoded
        .lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect();
    while lines.first().is_some_and(|line| line.is_empty()) {
        lines.remove(0);
    }
    while lines.last().is_some_and(|line| line.is_empty()) {
        lines.pop();
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use graph::MailBody;

    use super::*;

    #[test]
    fn html_mail_keeps_its_lines_and_drops_tags_and_styles() {
        let message = MailMessage {
            body: Some(MailBody {
                content_type: Some("html".to_owned()),
                content: Some(
                    "<style>p{color:red}</style><p>Hi&nbsp;Dana,<br>one &amp; two</p><p>Mara</p>"
                        .to_owned(),
                ),
            }),
            ..MailMessage::default()
        };
        assert_eq!(mail_body_text(&message), "Hi Dana,\none & two\nMara");
    }
}
