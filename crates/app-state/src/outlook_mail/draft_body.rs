//! The body of a draft: what the user typed, on top of the mail it answers.
//!
//! The editor holds plain text. A draft written elsewhere opens in it only when nothing of its
//! formatting would be lost.

use graph::MailBody;
use teams_core::escape_html;

/// Outlook's default font. Without one the receiver's Outlook shows Times New Roman.
const LINE_STYLE: &str = "font-family: Aptos, Aptos_EmbeddedFont, Aptos_MSFontService, Calibri, \
    Helvetica, sans-serif; font-size: 12pt; color: rgb(0, 0, 0);";
const PLAIN_TAGS: [&str; 2] = ["div", "br"];
/// Outlook starts the quoted mail with one of these.
const QUOTE_IDS: [&str; 2] = ["appendonsend", "divRplyFwdMsg"];
/// Outlook's mark for a line that the user typed.
const PLAIN_CLASS: &str = "elementtoproof";
const BLACK: [&str; 5] = ["rgb(0,0,0)", "black", "#000", "#000000", "windowtext"];
const NO_FILL: [&str; 5] = [
    "transparent",
    "white",
    "#fff",
    "#ffffff",
    "rgb(255,255,255)",
];
const ZERO: [&str; 5] = ["0", "0px", "0pt", "0in", "0cm"];

/// `base` with `text` above it.
pub(super) fn with_text(base: &MailBody, text: &str) -> MailBody {
    let rest = base.content.as_deref().unwrap_or_default();
    if base.is_plain_text() {
        let gap = if rest.is_empty() { "" } else { "\r\n\r\n" };
        return MailBody {
            content: Some(format!("{text}{gap}{rest}")),
            ..base.clone()
        };
    }
    let start = body_start(rest);
    MailBody::html(format!(
        "{}{}{}",
        &rest[..start],
        text.lines().map(html_line).collect::<String>(),
        &rest[start..]
    ))
}

/// The typed text of a draft and the body without it. `None` when `with_text` could not put the
/// text back as it was.
pub(super) fn split(body: &MailBody) -> Option<(String, MailBody)> {
    let content = body.content.as_deref().unwrap_or_default();
    if body.is_plain_text() {
        let base = MailBody {
            content: Some(String::new()),
            ..body.clone()
        };
        return Some((content.replace("\r\n", "\n"), base));
    }
    let start = body_start(content);
    let mut lines = Lines::default();
    let mut at = start;
    while let Some(open) = content[at..].find('<').map(|found| at + found) {
        lines.text(&content[at..open])?;
        let tag = Tag::read(&content[open..])?;
        if tag.ends_the_text() {
            at = open;
            return Some((lines.finish(), without(content, start, at)));
        }
        if !tag.is_plain() {
            return None;
        }
        lines.tag(&tag);
        at = open + tag.source.len();
    }
    lines.text(&content[at..])?;
    Some((lines.finish(), without(content, start, content.len())))
}

fn without(content: &str, start: usize, end: usize) -> MailBody {
    MailBody::html(format!("{}{}", &content[..start], &content[end..]))
}

/// Right after `<body ...>`, or the start of a fragment.
fn body_start(html: &str) -> usize {
    let mut at = 0;
    while let Some(open) = html[at..].find('<').map(|found| at + found) {
        let Some(tag) = Tag::read(&html[open..]) else {
            return 0;
        };
        at = open + tag.source.len();
        if tag.name == "body" && !tag.closing {
            return at;
        }
    }
    0
}

fn html_line(line: &str) -> String {
    let text = if line.trim().is_empty() {
        "<br>".to_owned()
    } else {
        keep_spaces(&escape_html(&line.replace('\t', "    ")))
    };
    format!("<div style=\"{LINE_STYLE}\">{text}</div>")
}

/// HTML shows a run of spaces as one, and none at the start of a line.
fn keep_spaces(line: &str) -> String {
    let mut kept = String::with_capacity(line.len());
    let mut characters = line.chars().peekable();
    while let Some(character) = characters.next() {
        if character == ' ' && (kept.is_empty() || characters.peek() == Some(&' ')) {
            kept.push_str("&nbsp;");
        } else {
            kept.push(character);
        }
    }
    kept
}

struct Tag<'a> {
    source: &'a str,
    name: String,
    closing: bool,
}

impl<'a> Tag<'a> {
    /// The tag or comment that `html` starts with. `None` when it has no end.
    fn read(html: &'a str) -> Option<Self> {
        if html.starts_with("<!--") {
            let end = html.find("-->")? + "-->".len();
            return Some(Tag {
                source: &html[..end],
                name: "!--".to_owned(),
                closing: false,
            });
        }
        let mut quote = None;
        let end = html.char_indices().find_map(|(index, character)| {
            match (quote, character) {
                (Some(open), _) if open == character => quote = None,
                (None, '"' | '\'') => quote = Some(character),
                (None, '>') => return Some(index + 1),
                _ => {}
            }
            None
        })?;
        let source = &html[..end];
        let inner = source[1..end - 1].trim();
        Some(Tag {
            source,
            name: inner
                .trim_start_matches('/')
                .split(|character: char| character.is_whitespace() || character == '/')
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase(),
            closing: inner.starts_with('/'),
        })
    }

    fn ends_the_text(&self) -> bool {
        match self.name.as_str() {
            "hr" => true,
            "body" | "html" => self.closing,
            _ => self
                .attributes()
                .iter()
                .any(|(name, value)| name == "id" && QUOTE_IDS.contains(&value.as_str())),
        }
    }

    fn is_plain(&self) -> bool {
        PLAIN_TAGS.contains(&self.name.as_str())
            && self
                .attributes()
                .iter()
                .all(|(name, value)| match name.as_str() {
                    "style" => is_plain_style(value),
                    "dir" => value.eq_ignore_ascii_case("ltr"),
                    "class" => value.eq_ignore_ascii_case(PLAIN_CLASS),
                    _ => false,
                })
    }

    fn attributes(&self) -> Vec<(String, String)> {
        let inner = self.source.trim_matches(['<', '>', '/']).trim_start();
        let mut rest = inner
            .find(char::is_whitespace)
            .map_or("", |end| inner[end..].trim_start());
        let mut attributes = Vec::new();
        while !rest.is_empty() {
            let end = rest
                .find(|character: char| character.is_whitespace() || character == '=')
                .unwrap_or(rest.len());
            let name = rest[..end].to_ascii_lowercase();
            rest = rest[end..].trim_start();
            let mut value = "";
            if let Some(after) = rest.strip_prefix('=') {
                (value, rest) = attribute_value(after.trim_start());
            }
            attributes.push((name, value.to_owned()));
            rest = rest.trim_start();
        }
        attributes
    }
}

/// The value that `rest` starts with, and what follows it.
fn attribute_value(rest: &str) -> (&str, &str) {
    if let Some(quote) = rest
        .chars()
        .next()
        .filter(|first| matches!(first, '"' | '\''))
    {
        let value = &rest[1..];
        return value.split_once(quote).unwrap_or((value, ""));
    }
    let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
    rest.split_at(end)
}

/// Whether the line looks like the ones `with_text` writes.
fn is_plain_style(style: &str) -> bool {
    let style = style.replace("&quot;", "\"").to_ascii_lowercase();
    style
        .split(';')
        .filter(|rule| !rule.trim().is_empty())
        .all(|rule| {
            let Some((property, value)) = rule.split_once(':') else {
                return false;
            };
            let value: String = value.split_whitespace().collect();
            let value = value.as_str();
            match property.trim() {
                "font-family" => value.trim_start_matches(['"', '\'']).starts_with("aptos"),
                "font-size" => value == "12pt",
                "color" => BLACK.contains(&value),
                "background" | "background-color" => NO_FILL.contains(&value),
                "direction" => value == "ltr",
                "text-align" => matches!(value, "left" | "start"),
                property if property.starts_with("margin") || property.starts_with("padding") => {
                    ZERO.contains(&value)
                }
                _ => false,
            }
        })
}

/// Puts text back into lines the way a browser breaks blocks.
#[derive(Default)]
struct Lines {
    done: Vec<String>,
    current: String,
}

impl Lines {
    /// `None` when the text has a character that cannot be read.
    fn text(&mut self, html: &str) -> Option<()> {
        let mut spaced = self.current.is_empty() || self.current.ends_with(' ');
        let mut collapsed = String::new();
        for character in html.chars() {
            let space = matches!(character, ' ' | '\t' | '\r' | '\n');
            if !space {
                collapsed.push(character);
            } else if !spaced {
                collapsed.push(' ');
            }
            spaced = space;
        }
        self.current.push_str(&decode(&collapsed)?);
        Some(())
    }

    fn tag(&mut self, tag: &Tag) {
        match tag.name.as_str() {
            "br" => self.done.push(std::mem::take(&mut self.current)),
            "div" => self.end_block(),
            _ => {}
        }
    }

    fn end_block(&mut self) {
        if !self.current.trim_matches(' ').is_empty() {
            self.done.push(std::mem::take(&mut self.current));
        }
        self.current.clear();
    }

    fn finish(mut self) -> String {
        self.end_block();
        let text = self.done.join("\n").replace('\u{a0}', " ");
        text.trim_end().to_owned()
    }
}

fn decode(html: &str) -> Option<String> {
    let mut text = String::new();
    let mut rest = html;
    while let Some(start) = rest.find('&') {
        text.push_str(&rest[..start]);
        rest = &rest[start + 1..];
        let name_end = rest
            .find(|character: char| !(character.is_ascii_alphanumeric() || character == '#'))
            .unwrap_or(rest.len());
        if name_end == 0 {
            text.push('&');
            continue;
        }
        text.push(entity_character(&rest[..name_end])?);
        rest = &rest[name_end..];
        rest = rest.strip_prefix(';')?;
    }
    text.push_str(rest);
    Some(text)
}

fn entity_character(name: &str) -> Option<char> {
    match name {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        "nbsp" => Some('\u{a0}'),
        _ => {
            let number = name.strip_prefix('#')?;
            let code = match number.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => number.parse().ok()?,
            };
            char::from_u32(code)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPLY: &str = "<html><head>\r\n<meta charset=\"utf-8\"></head><body dir=\"ltr\">\
        <hr tabindex=\"-1\" style=\"display:inline-block; width:98%\">\
        <div id=\"divRplyFwdMsg\" dir=\"ltr\"><b>From:</b> Mara</div><p>Hello</p></body></html>";

    fn plain(content: &str) -> MailBody {
        MailBody {
            content_type: Some("text".to_owned()),
            content: Some(content.to_owned()),
        }
    }

    fn text_of(html: &str) -> Option<String> {
        split(&MailBody::html(html.to_owned())).map(|(text, _)| text)
    }

    #[test]
    fn the_text_goes_above_the_quoted_mail() {
        let body = with_text(&MailBody::html(REPLY.to_owned()), "Hi Mara,\n\n1 < 2 & 3");
        let content = body.content.unwrap();
        let typed = content.find("Hi Mara,").unwrap();
        assert!(content.find("<body dir=\"ltr\">").unwrap() < typed);
        assert!(typed < content.find("<hr").unwrap());
        assert!(content.contains("1 &lt; 2 &amp; 3"));
        assert!(content.ends_with("<p>Hello</p></body></html>"));
    }

    #[test]
    fn a_draft_reads_back_as_it_was_typed() {
        for base in [
            MailBody::html(String::new()),
            MailBody::html(REPLY.to_owned()),
        ] {
            for text in [
                "",
                "One line",
                "Hi Mara,\n\nfirst\n  indented   text\n\n\nlast \"quoted\" <tag> &amp; 'x'",
                "\nstarts with an empty line",
                "Grüße aus Köln, 日本語",
            ] {
                let body = with_text(&base, text);
                let (typed, rest) = split(&body).expect("plain text");
                assert_eq!(typed, text);
                assert_eq!(rest, base);
            }
        }
    }

    #[test]
    fn a_plain_text_mail_stays_plain_text() {
        let body = with_text(&plain("From: Mara\r\nHello"), "Hi");
        assert_eq!(body, plain("Hi\r\n\r\nFrom: Mara\r\nHello"));
        let (text, rest) = split(&plain("Hi\r\nthere")).unwrap();
        assert_eq!(text, "Hi\nthere");
        assert_eq!(with_text(&rest, &text), plain("Hi\nthere"));
    }

    #[test]
    fn drafts_of_outlook_without_formatting_open_as_text() {
        assert_eq!(
            text_of(
                "<html><head><style>p {margin:0}</style></head><body dir=\"ltr\">\r\n\
                 <div class=\"elementToProof\" style=\"font-family:Aptos,sans-serif; \
                 font-size:12pt; color:rgb(0,0,0)\">\r\nFirst&#39;s line</div>\r\n\
                 <div><br>\r\n</div>\r\n<div>Second<br>Third</div>\r\n</body></html>"
            )
            .as_deref(),
            Some("First's line\n\nSecond\nThird")
        );
    }

    #[test]
    fn formatting_is_never_dropped() {
        for html in [
            "<div>Hi <b>there</b></div>",
            "<ul><li>one</li></ul>",
            "<div><img src=\"cid:1\"></div>",
            "<div style=\"font-weight:bold\">Hi</div>",
            "<div style=\"color: rgb(200, 0, 0)\">Hi</div>",
            "<div><a href=\"https://example.com\">link</a></div>",
            "<div>an unfinished <tag",
            "<p>spaced</p><p>apart</p>",
            "<div align=\"center\">Hi</div>",
            "<div dir=rtl>Hi</div>",
            "<div class=\"MsoNormal\">Hi</div>",
            "<div title=\"style=color:black\" style=\"font-weight:bold\">Hi</div>",
            "<div style=\"font:bold 12pt Arial\">Hi</div>",
            "<div style=\"font-size:18pt\">Hi</div>",
            "<div style=\"margin-left:40px\">Hi</div>",
            "<div style=\"text-transform:uppercase\">Hi</div>",
            "<div>Hi<!--[if mso]>there<![endif]--></div>",
            "<div>&copy; 2026</div>",
            "<div>a &lt b</div>",
        ] {
            assert_eq!(text_of(html), None, "{html}");
        }
    }

    #[test]
    fn attributes_are_read_as_a_browser_reads_them() {
        let tag = Tag::read("<div title=\"a > b\" DIR=ltr hidden style='x:1'>Hi</div>").unwrap();
        let attributes = tag.attributes();
        let attributes: Vec<_> = attributes
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect();
        assert_eq!(
            attributes,
            [
                ("title", "a > b"),
                ("dir", "ltr"),
                ("hidden", ""),
                ("style", "x:1")
            ]
        );
        assert_eq!(
            text_of("<div dir=\"ltr\">R&amp;D & more &#8364;<br/></div>").as_deref(),
            Some("R&D & more \u{20ac}")
        );
    }
}
