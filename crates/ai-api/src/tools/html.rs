//! A web page's HTML as plain text for a model: its title, its words, a
//! line for each block, and each link as `[text](address)` so the model can
//! ask for the next page.
//!
//! It is a reader, not a browser: it runs no script and loads nothing, and
//! a page that builds its text with JavaScript gives little or nothing.
//! The text inside `script`, `style`, `template`, `svg` and the like is
//! dropped, and so are comments and the head, the title aside.

/// Elements whose content is never text for the reader.
const SKIPPED: [&str; 11] =
    ["script", "style", "noscript", "template", "svg", "math", "iframe", "object", "canvas", "select", "head"];

/// Elements that start and end a line of their own.
const BLOCKS: [&str; 34] = [
    "p",
    "div",
    "br",
    "hr",
    "li",
    "ul",
    "ol",
    "dl",
    "dt",
    "dd",
    "tr",
    "table",
    "thead",
    "tbody",
    "section",
    "article",
    "header",
    "footer",
    "nav",
    "main",
    "aside",
    "blockquote",
    "pre",
    "form",
    "figure",
    "figcaption",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "address",
    "details",
];

/// What the reader made of a page.
#[derive(Debug, PartialEq, Eq)]
pub struct PageText {
    pub title: Option<String>,
    pub text: String,
}

/// The text of `html`. `base` resolves relative links; links that resolve
/// to anything but http or https stay as their text alone.
pub fn to_text(html: &str, base: Option<&reqwest::Url>) -> PageText {
    let mut r = Reader { out: String::new(), skip: Vec::new(), pre: 0, title: None, in_title: false, link: None };
    let bytes = html.as_bytes();
    let mut i = 0;
    let mut text_from = 0;
    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        let rest = &html[i..];
        let tag_like = rest[1..].starts_with(|c: char| c.is_ascii_alphabetic() || c == '/' || c == '!' || c == '?');
        if !tag_like {
            i += 1;
            continue;
        }
        r.text(&html[text_from..i]);
        if rest.starts_with("<!--") {
            i += rest.find("-->").map_or(rest.len(), |e| e + 3);
        } else if rest.starts_with("<!") || rest.starts_with("<?") {
            i += rest.find('>').map_or(rest.len(), |e| e + 1);
        } else {
            let end = tag_end(rest);
            r.tag(&rest[1..end.saturating_sub(1).max(1)], base);
            i += end;
            // A skipped element's content runs to its own end tag, whatever
            // it holds: a script's "<" and ">" are not tags.
            if let Some(name) = r.skip.last().cloned() {
                if name != "head" {
                    i += find_close(&html[i..], &name);
                }
            }
        }
        text_from = i;
    }
    r.text(&html[text_from.min(html.len())..]);
    PageText { title: r.title.map(|t| collapse(&decode(&t))).filter(|t| !t.is_empty()), text: tidy(&r.out) }
}

/// Where `</name` first starts in `s`, in any case, or the end of `s`.
fn find_close(s: &str, name: &str) -> usize {
    let b = s.as_bytes();
    let n = name.as_bytes();
    let mut from = 0;
    while let Some(at) = s[from..].find("</") {
        let start = from + at;
        let after = &b[start + 2..];
        if after.len() >= n.len() && after[..n.len()].eq_ignore_ascii_case(n) {
            return start;
        }
        from = start + 2;
    }
    s.len()
}

/// Where the tag at the start of `s` ends, after its `>`, skipping a `>`
/// inside a quoted attribute.
fn tag_end(s: &str) -> usize {
    let mut quote: Option<u8> = None;
    for (i, &b) in s.as_bytes().iter().enumerate().skip(1) {
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if b == b'"' || b == b'\'' => quote = Some(b),
            None if b == b'>' => return i + 1,
            None => {}
        }
    }
    s.len()
}

struct Reader {
    out: String,
    /// The skipped elements open now, innermost last.
    skip: Vec<String>,
    /// How many `pre` elements are open: inside one, spaces and line
    /// breaks stay.
    pre: usize,
    title: Option<String>,
    in_title: bool,
    /// The address of the link open now, and where its text starts.
    link: Option<(String, usize)>,
}

impl Reader {
    fn text(&mut self, raw: &str) {
        if raw.is_empty() {
            return;
        }
        if self.in_title {
            self.title.get_or_insert_with(String::new).push_str(raw);
            return;
        }
        if !self.skip.is_empty() {
            return;
        }
        let text = decode(raw);
        if self.pre > 0 {
            self.out.push_str(&text);
        } else {
            for c in text.chars() {
                if c.is_whitespace() {
                    if !self.out.ends_with([' ', '\n']) && !self.out.is_empty() {
                        self.out.push(' ');
                    }
                } else {
                    self.out.push(c);
                }
            }
        }
    }

    fn tag(&mut self, inner: &str, base: Option<&reqwest::Url>) {
        let closing = inner.starts_with('/');
        let inner = inner.trim_start_matches('/');
        let name_end = inner.find(|c: char| c.is_whitespace() || c == '/' || c == '>').unwrap_or(inner.len());
        let name = inner[..name_end].to_ascii_lowercase();
        let attrs = &inner[name_end..];
        if name == "body" {
            // A page may leave out </head>.
            self.skip.retain(|n| n != "head");
        }
        if name == "title" {
            self.in_title = !closing && self.title.is_none();
            return;
        }
        if SKIPPED.contains(&name.as_str()) {
            if closing {
                if let Some(at) = self.skip.iter().rposition(|n| *n == name) {
                    self.skip.truncate(at);
                }
            } else if !inner.trim_end().ends_with('/') {
                self.skip.push(name);
            }
            return;
        }
        if !self.skip.is_empty() {
            return;
        }
        match name.as_str() {
            "pre" if closing => self.pre = self.pre.saturating_sub(1),
            "pre" => self.pre += 1,
            "a" if closing => self.end_link(),
            "a" => {
                self.end_link();
                let href = attr(attrs, "href").and_then(|h| resolve(&h, base));
                if let Some(h) = href {
                    self.link = Some((h, self.out.len()));
                }
            }
            "img" if !closing => {
                if let Some(alt) = attr(attrs, "alt").map(|a| collapse(&a)).filter(|a| !a.is_empty()) {
                    self.text(&format!(" [image: {alt}] "));
                }
            }
            "td" | "th" if !closing => self.text(" "),
            _ => {}
        }
        if BLOCKS.contains(&name.as_str()) {
            self.line();
            if !closing {
                match name.as_str() {
                    "li" => self.out.push_str("- "),
                    "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                        let level = usize::from(name.as_bytes()[1] - b'0');
                        self.out.push_str(&"#".repeat(level));
                        self.out.push(' ');
                    }
                    _ => {}
                }
            }
        }
    }

    fn line(&mut self) {
        while self.out.ends_with(' ') {
            self.out.pop();
        }
        if !self.out.is_empty() && !self.out.ends_with('\n') {
            self.out.push('\n');
        }
    }

    fn end_link(&mut self) {
        let Some((href, from)) = self.link.take() else { return };
        let from = from.min(self.out.len());
        let text = self.out[from..].trim().to_string();
        if text.is_empty() || text == href {
            return;
        }
        self.out.truncate(from);
        let lead = if self.out.ends_with([' ', '\n']) || self.out.is_empty() { "" } else { " " };
        self.out.push_str(&format!("{lead}[{text}]({href})"));
    }
}

/// An attribute's value, entities decoded.
fn attr(attrs: &str, want: &str) -> Option<String> {
    let b = attrs.as_bytes();
    let mut i = 0;
    while i < b.len() {
        while i < b.len() && (b[i].is_ascii_whitespace() || b[i] == b'/') {
            i += 1;
        }
        let start = i;
        while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'=' && b[i] != b'/' {
            i += 1;
        }
        let name = attrs[start..i].to_ascii_lowercase();
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut value = String::new();
        if i < b.len() && b[i] == b'=' {
            i += 1;
            while i < b.len() && b[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < b.len() && (b[i] == b'"' || b[i] == b'\'') {
                let q = b[i];
                i += 1;
                let vs = i;
                while i < b.len() && b[i] != q {
                    i += 1;
                }
                value = attrs[vs..i].to_string();
                i += 1;
            } else {
                let vs = i;
                while i < b.len() && !b[i].is_ascii_whitespace() {
                    i += 1;
                }
                value = attrs[vs..i].to_string();
            }
        }
        if name == want {
            return Some(decode(&value));
        }
        if name.is_empty() {
            i += 1;
        }
    }
    None
}

/// A link's address made absolute, when it is http or https.
fn resolve(href: &str, base: Option<&reqwest::Url>) -> Option<String> {
    let href = href.trim();
    if href.is_empty() || href.starts_with('#') {
        return None;
    }
    let url = match base {
        Some(b) => b.join(href).ok()?,
        None => reqwest::Url::parse(href).ok()?,
    };
    matches!(url.scheme(), "http" | "https").then(|| url.to_string())
}

/// Whitespace runs as one space.
fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Lines trimmed at the end, and no more than one empty line in a row.
fn tidy(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut blank = 0;
    for line in s.lines() {
        let line = line.trim_end();
        if line.trim().is_empty() {
            blank += 1;
            if blank > 1 || out.is_empty() {
                continue;
            }
        } else {
            blank = 0;
        }
        out.push_str(line);
        out.push('\n');
    }
    out.trim_end().to_string()
}

/// HTML's character references: numbers, and the names pages use most.
pub fn decode(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let end = rest[1..].find(|c: char| !(c.is_ascii_alphanumeric() || c == '#')).map(|e| e + 1);
        let (name, len) = match end {
            Some(e) => (&rest[1..e], e + usize::from(rest[e..].starts_with(';'))),
            None => (&rest[1..], rest.len()),
        };
        match entity(name) {
            Some(c) if !name.is_empty() => {
                out.push(c);
                rest = &rest[len..];
            }
            _ => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn entity(name: &str) -> Option<char> {
    if let Some(num) = name.strip_prefix('#') {
        let n = match num.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16).ok()?,
            None => num.parse().ok()?,
        };
        return char::from_u32(n).filter(|c| *c != '\0');
    }
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => ' ',
        "ndash" => '-',
        "mdash" => '-',
        "hellip" => '.',
        "lsquo" | "rsquo" => '\'',
        "ldquo" | "rdquo" => '"',
        "copy" => '©',
        "reg" => '®',
        "trade" => '™',
        "bull" | "middot" => '·',
        "laquo" => '«',
        "raquo" => '»',
        "euro" => '€',
        "pound" => '£',
        "times" => '×',
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(html: &str) -> String {
        to_text(html, reqwest::Url::parse("https://example.com/docs/a.html").ok().as_ref()).text
    }

    #[test]
    fn a_page_becomes_its_title_and_lines_of_text() {
        let page = to_text(
            "<!doctype html><html><head><title> The  Title </title><style>p{color:red}</style>\
             <script>var x = '<p>not text</p>';</script></head>\
             <body><h1>Heading</h1><p>One   two\nthree.</p><ul><li>First</li><li>Second</li></ul>\
             <!-- a comment --><p>Caf&eacute; &amp; t&#233;a &#x2014; done&nbsp;now</p></body></html>",
            None,
        );
        assert_eq!(page.title.as_deref(), Some("The Title"));
        assert_eq!(page.text, "# Heading\nOne two three.\n- First\n- Second\nCaf&eacute; & téa \u{2014} done now");
    }

    #[test]
    fn links_keep_their_address_so_the_model_can_follow_them() {
        assert_eq!(
            text("<p>See <a href=\"/b.html\">the next page</a> and <a href='https://other.example/'>another</a>.</p>"),
            "See [the next page](https://example.com/b.html) and [another](https://other.example/)."
        );
        // A link to an anchor, to javascript: or with no text is its text alone.
        assert_eq!(
            text("<a href=\"#top\">Top</a> <a href=\"javascript:alert(1)\">Run</a> <a href=\"/x\"></a>"),
            "Top Run"
        );
        // An attribute's ">" doesn't end the tag.
        assert_eq!(text("<a title=\"a > b\" href=\"c\">C</a>"), "[C](https://example.com/docs/c)");
    }

    #[test]
    fn scripts_styles_and_markup_inside_them_never_become_text() {
        assert_eq!(text("<p>a</p><script>if (a < b && c > d) { document.write('<p>x</p>') }</script><p>b</p>"), "a\nb");
        assert_eq!(text("<svg><text>drawn</text></svg>kept<noscript>no</noscript>"), "kept");
        assert_eq!(text("<template><p>later</p></template><p>now</p>"), "now");
        assert_eq!(text("<SCRIPT>x</Script><p>after</p>"), "after");
        // A head left open ends where the body starts.
        assert_eq!(to_text("<head><title>T</title><body><p>b</p>", None).text, "b");
        // A stray "<" is text.
        assert_eq!(text("<p>1 < 2 and 3 <4</p>"), "1 < 2 and 3 <4");
    }

    #[test]
    fn pre_keeps_its_spacing_and_images_their_alt_text() {
        assert_eq!(text("<pre>a  b\n  c</pre><p>x</p>"), "a  b\n  c\nx");
        assert_eq!(text("<p>A <img src=x alt=\"a red door\"> here</p>"), "A [image: a red door] here");
    }

    #[test]
    fn character_references_decode_and_unknown_ones_stay() {
        assert_eq!(
            decode("&lt;b&gt; &quot;q&quot; &#39;s&#39; &unknown; & alone &#0;"),
            "<b> \"q\" 's' &unknown; & alone &#0;"
        );
        assert_eq!(decode("AT&T"), "AT&T");
    }
}
