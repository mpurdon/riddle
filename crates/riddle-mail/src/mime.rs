//! Header-level MIME helpers shared by providers: address lists, RFC 2047
//! encoded words, `Authentication-Results`, and building an RFC 5322 message
//! for sending. Hand-written rather than a full parser dependency because
//! the provider (Gmail) already gives structured parts; only headers arrive
//! as raw text.

use base64::Engine;
use riddle_core::{Address, AuthVerdict, AuthenticationResults};

/// Parse `Name <a@b>, "Last, First" <c@d>, e@f` into addresses. Tolerant:
/// anything unparseable is dropped rather than failing the message.
pub fn parse_address_list(raw: &str) -> Vec<Address> {
    let mut out = Vec::new();
    for part in split_outside_quotes(raw, ',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if let Some(a) = parse_address(part) {
            out.push(a);
        }
    }
    out
}

/// Parse a single mailbox.
pub fn parse_address(raw: &str) -> Option<Address> {
    let raw = raw.trim().trim_end_matches(';');
    if let Some(open) = raw.rfind('<') {
        let close = raw[open..].find('>').map(|c| open + c).unwrap_or(raw.len());
        let email = raw[open + 1..close].trim();
        if !looks_like_email(email) {
            return None;
        }
        let name = decode_rfc2047(raw[..open].trim())
            .trim()
            .trim_matches('"')
            .trim()
            .to_string();
        let name = if name.is_empty() { None } else { Some(name) };
        return Some(Address::new(email, name.as_deref()));
    }
    let bare = raw.trim_matches(|c| c == '"' || c == '\'' || c == '<' || c == '>');
    if looks_like_email(bare) {
        return Some(Address::new(bare, None));
    }
    None
}

fn looks_like_email(s: &str) -> bool {
    let Some((local, domain)) = s.rsplit_once('@') else {
        return false;
    };
    !local.is_empty() && domain.contains('.') && !domain.contains(' ') && !local.contains(' ')
}

fn split_outside_quotes(s: &str, sep: char) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut depth = 0i32;
    for c in s.chars() {
        match c {
            '"' => {
                in_quotes = !in_quotes;
                cur.push(c);
            }
            '<' if !in_quotes => {
                depth += 1;
                cur.push(c);
            }
            '>' if !in_quotes => {
                depth -= 1;
                cur.push(c);
            }
            c if c == sep && !in_quotes && depth <= 0 => {
                out.push(std::mem::take(&mut cur));
            }
            _ => cur.push(c),
        }
    }
    if !cur.trim().is_empty() {
        out.push(cur);
    }
    out
}

/// Decode `=?charset?B?...?=` and `=?charset?Q?...?=` words. Only UTF-8 and
/// Latin-1 are honoured; other charsets fall back to lossy UTF-8.
pub fn decode_rfc2047(s: &str) -> String {
    if !s.contains("=?") {
        return s.to_string();
    }
    let mut out = String::new();
    let mut rest = s;
    let mut last_was_word = false;
    while let Some(start) = rest.find("=?") {
        let (before, from_start) = rest.split_at(start);
        if !(last_was_word && before.trim().is_empty()) {
            out.push_str(before);
        }
        let Some(end) = from_start[2..].find("?=").map(|e| e + 2) else {
            out.push_str(from_start);
            return out;
        };
        let word = &from_start[2..end];
        let mut parts = word.splitn(3, '?');
        let charset = parts.next().unwrap_or("").to_ascii_lowercase();
        let enc = parts.next().unwrap_or("").to_ascii_uppercase();
        let payload = parts.next().unwrap_or("");
        let bytes: Vec<u8> = match enc.as_str() {
            "B" => base64::engine::general_purpose::STANDARD
                .decode(payload)
                .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(payload))
                .unwrap_or_default(),
            "Q" => decode_q(payload),
            _ => payload.as_bytes().to_vec(),
        };
        let text = if charset.starts_with("iso-8859-1") || charset == "latin1" {
            bytes.iter().map(|&b| b as char).collect()
        } else {
            String::from_utf8_lossy(&bytes).into_owned()
        };
        out.push_str(&text);
        rest = &from_start[end + 2..];
        last_was_word = true;
    }
    out.push_str(rest);
    out
}

fn decode_q(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'_' => out.push(b' '),
            b'=' => {
                if let (Some(h), Some(l)) = (
                    hex_val(b.get(i + 1).copied()),
                    hex_val(b.get(i + 2).copied()),
                ) {
                    out.push(h << 4 | l);
                    i += 2;
                } else {
                    out.push(b'=');
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    out
}

fn hex_val(c: Option<u8>) -> Option<u8> {
    match c? {
        c @ b'0'..=b'9' => Some(c - b'0'),
        c @ b'a'..=b'f' => Some(c - b'a' + 10),
        c @ b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

/// Encode a header value as an RFC 2047 B word when it is not plain ASCII.
pub fn encode_header_word(s: &str) -> String {
    if s.is_ascii() && !s.contains("=?") {
        s.to_string()
    } else {
        format!(
            "=?UTF-8?B?{}?=",
            base64::engine::general_purpose::STANDARD.encode(s.as_bytes())
        )
    }
}

/// `Authentication-Results: mx.google.com; dkim=pass ...; spf=pass ...; dmarc=fail ...`
pub fn parse_authentication_results(raw: &str) -> AuthenticationResults {
    let lower = raw.to_ascii_lowercase();
    let verdict = |key: &str| -> AuthVerdict {
        let mut best = AuthVerdict::None;
        for seg in lower.split(';') {
            let seg = seg.trim();
            if let Some(rest) = seg.strip_prefix(key) {
                if let Some(v) = rest.strip_prefix('=') {
                    let v = v
                        .split(|c: char| c.is_whitespace() || c == '(')
                        .next()
                        .unwrap_or("");
                    let this = match v {
                        "pass" => AuthVerdict::Pass,
                        "fail" | "softfail" | "hardfail" | "permerror" => AuthVerdict::Fail,
                        _ => AuthVerdict::None,
                    };
                    // Any failing segment counts as a failure.
                    if this == AuthVerdict::Fail || best == AuthVerdict::None {
                        best = this;
                    }
                }
            }
        }
        best
    };
    AuthenticationResults {
        spf: verdict("spf"),
        dkim: verdict("dkim"),
        dmarc: verdict("dmarc"),
    }
}

/// Split a `References:` header into ids.
pub fn parse_message_ids(raw: &str) -> Vec<String> {
    raw.split_whitespace()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

fn format_address(a: &Address) -> String {
    match &a.name {
        Some(n) if !n.is_empty() => format!("{} <{}>", quote_name(n), a.email),
        _ => a.email.clone(),
    }
}

fn quote_name(n: &str) -> String {
    let enc = encode_header_word(n);
    if enc.starts_with("=?")
        || !n
            .chars()
            .any(|c| matches!(c, ',' | '<' | '>' | '"' | ';' | ':'))
    {
        enc
    } else {
        format!("\"{}\"", n.replace('"', "'"))
    }
}

/// Build an RFC 5322 message: a text part with an optional HTML
/// alternative, inline parts the HTML references by `cid:` in a
/// `multipart/related` around that, and files in a `multipart/mixed` around
/// everything (`DAILY_DRIVER_PLAN` §6). The `Message-ID` is generated here
/// so a reply can reference it before the provider echoes it back.
///
/// ```text
/// multipart/mixed
/// ├── multipart/related
/// │   ├── multipart/alternative
/// │   │   ├── text/plain
/// │   │   └── text/html
/// │   └── image/png (inline, Content-ID)
/// └── application/pdf (attachment)
/// ```
///
/// Each level is left out when it has nothing to hold: a text-only
/// message is a single part, as before. Attachment bytes are base64 in
/// 76-column lines; a filename that is not ASCII goes as an RFC 2231
/// `filename*` parameter (and an encoded word in `name`), which Gmail,
/// Apple Mail and Outlook all read.
pub fn build_rfc822(
    m: &crate::provider::OutgoingMessage,
    message_id: &str,
    date: chrono::DateTime<chrono::Utc>,
) -> String {
    let mut s = String::new();
    s.push_str(&format!("From: {}\r\n", format_address(&m.from)));
    if !m.to.is_empty() {
        s.push_str(&format!(
            "To: {}\r\n",
            m.to.iter()
                .map(format_address)
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if !m.cc.is_empty() {
        s.push_str(&format!(
            "Cc: {}\r\n",
            m.cc.iter()
                .map(format_address)
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if !m.bcc.is_empty() {
        s.push_str(&format!(
            "Bcc: {}\r\n",
            m.bcc
                .iter()
                .map(format_address)
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    s.push_str(&format!("Subject: {}\r\n", encode_header_word(&m.subject)));
    s.push_str(&format!("Date: {}\r\n", date.to_rfc2822()));
    s.push_str(&format!("Message-ID: {message_id}\r\n"));
    if let Some(r) = &m.in_reply_to {
        s.push_str(&format!("In-Reply-To: {r}\r\n"));
    }
    if !m.references.is_empty() {
        s.push_str(&format!("References: {}\r\n", m.references.join(" ")));
    }
    s.push_str("MIME-Version: 1.0\r\n");
    let stem = message_id
        .trim_matches(|c| c == '<' || c == '>')
        .replace('@', "_");
    let body = body_part(m, &stem);
    let (inline, files): (Vec<_>, Vec<_>) =
        m.attachments.iter().partition(|a| a.inline_cid.is_some());
    let related = if inline.is_empty() {
        body
    } else {
        let boundary = format!("=_riddle_rel_{stem}");
        let mut parts = vec![body];
        parts.extend(inline.iter().map(|a| attachment_part(a)));
        multipart("related", &boundary, parts)
    };
    let top = if files.is_empty() {
        related
    } else {
        let boundary = format!("=_riddle_mix_{stem}");
        let mut parts = vec![related];
        parts.extend(files.iter().map(|a| attachment_part(a)));
        multipart("mixed", &boundary, parts)
    };
    s.push_str(&top.headers);
    s.push_str("\r\n");
    s.push_str(&top.body);
    s
}

/// One MIME entity: its own headers (`Content-Type`, ...) and its body,
/// both CRLF-terminated.
struct Part {
    headers: String,
    body: String,
}

fn multipart(subtype: &str, boundary: &str, parts: Vec<Part>) -> Part {
    let mut body = String::new();
    for p in parts {
        body.push_str(&format!("--{boundary}\r\n"));
        body.push_str(&p.headers);
        body.push_str("\r\n");
        body.push_str(&p.body);
        if !body.ends_with("\r\n") {
            body.push_str("\r\n");
        }
    }
    body.push_str(&format!("--{boundary}--\r\n"));
    Part {
        headers: format!("Content-Type: multipart/{subtype}; boundary=\"{boundary}\"\r\n"),
        body,
    }
}

fn text_part(mime: &str, text: &str) -> Part {
    Part {
        headers: format!(
            "Content-Type: {mime}; charset=UTF-8\r\nContent-Transfer-Encoding: 8bit\r\n"
        ),
        body: format!("{}\r\n", text.replace('\n', "\r\n")),
    }
}

/// The body: `text/plain` alone, or `multipart/alternative` with the HTML.
fn body_part(m: &crate::provider::OutgoingMessage, stem: &str) -> Part {
    match &m.body_html {
        Some(html) => multipart(
            "alternative",
            &format!("=_riddle_{stem}"),
            vec![
                text_part("text/plain", &m.body_text),
                text_part("text/html", html),
            ],
        ),
        None => text_part("text/plain", &m.body_text),
    }
}

/// Base64 in lines of 76 characters (RFC 2045 §6.8).
pub fn base64_lines(bytes: &[u8]) -> String {
    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    let mut out = String::with_capacity(encoded.len() + encoded.len() / 76 * 2 + 2);
    for chunk in encoded.as_bytes().chunks(76) {
        out.push_str(std::str::from_utf8(chunk).unwrap_or_default());
        out.push_str("\r\n");
    }
    out
}

/// `filename="x.pdf"` for an ASCII name; RFC 2231 `filename*=UTF-8''...`
/// for any other, with an encoded-word `name` on the Content-Type as the
/// fallback older readers use.
fn filename_params(filename: &str) -> (String, String) {
    let safe: String = filename
        .chars()
        .filter(|c| !c.is_control() && *c != '\r' && *c != '\n')
        .collect();
    if safe.is_ascii() {
        let quoted = safe.replace('\\', "_").replace('"', "'");
        (
            format!("name=\"{quoted}\""),
            format!("filename=\"{quoted}\""),
        )
    } else {
        let mut pct = String::new();
        for b in safe.as_bytes() {
            match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'.' | b'-' | b'_' => {
                    pct.push(*b as char)
                }
                _ => pct.push_str(&format!("%{b:02X}")),
            }
        }
        (
            format!("name=\"{}\"", encode_header_word(&safe)),
            format!("filename*=UTF-8''{pct}"),
        )
    }
}

fn attachment_part(a: &crate::provider::OutgoingAttachment) -> Part {
    let (name, filename) = filename_params(&a.filename);
    let mime = if a.mime_type.trim().is_empty() {
        "application/octet-stream"
    } else {
        a.mime_type.trim()
    };
    let mut headers =
        format!("Content-Type: {mime}; {name}\r\nContent-Transfer-Encoding: base64\r\n");
    match &a.inline_cid {
        Some(cid) => {
            let cid = cid.trim_matches(|c| c == '<' || c == '>');
            headers.push_str(&format!(
                "Content-ID: <{cid}>\r\nContent-Disposition: inline; {filename}\r\n"
            ));
        }
        None => headers.push_str(&format!("Content-Disposition: attachment; {filename}\r\n")),
    }
    Part {
        headers,
        body: base64_lines(&a.bytes),
    }
}

/// Deterministic HTML to text, for the plain part of a composed message:
/// block elements and `<br>` become line breaks, `<p>` and headings get a
/// blank line, list items `- ` or `1. `, links `text <url>` (the URL alone
/// when the text is the URL), blockquotes `> ` lines, inline emphasis plain,
/// entities decoded, whitespace collapsed. In Rust so the CLI, the Director
/// and the composer produce the same plain part from the same HTML.
///
/// Built on html5ever's tokenizer (the parser ammonia already brings in)
/// rather than a hand-rolled tag stripper, so entities, quoted attributes
/// and odd markup are the parser's problem, not ours.
pub fn text_of_html(html: &str) -> String {
    use html5ever::tokenizer::{
        BufferQueue, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer, TokenizerOpts,
    };
    use std::cell::RefCell;

    #[derive(Default)]
    struct State {
        out: String,
        /// Pending link targets: the href of each open `<a>` and the text
        /// seen inside it, innermost last.
        links: Vec<(String, String)>,
        /// Open lists: `None` for a bullet list, the next number for an
        /// ordered one.
        lists: Vec<Option<u32>>,
        quote_depth: usize,
        /// Content of these elements is not text (`<style>`, `<script>`).
        skip_depth: usize,
        /// Inside `<pre>`: whitespace is kept as written.
        pre_depth: usize,
    }

    impl State {
        fn at_line_start(&self) -> bool {
            self.out.is_empty() || self.out.ends_with('\n')
        }
        fn newline(&mut self) {
            if !self.at_line_start() {
                self.out.push('\n');
            }
        }
        /// A paragraph break: an empty line, or inside a quote an empty
        /// quoted line (`>`) after quoted text. A `>` line left dangling
        /// at the end of a quote is dropped when the text is finished.
        fn blank_line(&mut self) {
            self.newline();
            if self.out.is_empty() {
                return;
            }
            if self.quote_depth > 0 {
                let marker = "> ".repeat(self.quote_depth).trim_end().to_string();
                let last = self
                    .out
                    .trim_end_matches('\n')
                    .rsplit('\n')
                    .next()
                    .unwrap_or("");
                if last.starts_with('>') && last != marker {
                    self.out.push_str(&marker);
                    self.out.push('\n');
                }
            } else if !self.out.ends_with("\n\n") {
                self.out.push('\n');
            }
        }
        fn prefix(&mut self) {
            if self.at_line_start() && self.quote_depth > 0 {
                for _ in 0..self.quote_depth {
                    self.out.push_str("> ");
                }
            }
        }
        fn text(&mut self, s: &str) {
            if self.skip_depth > 0 {
                return;
            }
            if self.pre_depth > 0 {
                for line in s.split_inclusive('\n') {
                    self.prefix();
                    self.out.push_str(line);
                }
            } else {
                // Collapse runs of whitespace; drop leading space at a line start.
                let mut last_space = self.at_line_start() || self.out.ends_with(' ');
                for c in s.chars() {
                    if c.is_whitespace() {
                        if !last_space {
                            self.out.push(' ');
                            last_space = true;
                        }
                    } else {
                        self.prefix();
                        self.out.push(c);
                        last_space = false;
                    }
                }
            }
            if let Some((_, text)) = self.links.last_mut() {
                text.push_str(s);
            }
        }
    }

    struct Sink(RefCell<State>);

    impl TokenSink for Sink {
        type Handle = ();
        fn process_token(&self, token: Token, _line: u64) -> TokenSinkResult<()> {
            let mut st = self.0.borrow_mut();
            match token {
                Token::CharacterTokens(s) => st.text(&s),
                Token::TagToken(tag) => {
                    let name: &str = &tag.name;
                    let start = tag.kind == TagKind::StartTag;
                    match name {
                        "script" | "style" | "head" | "title" | "template" => {
                            if start {
                                st.skip_depth += 1;
                            } else {
                                st.skip_depth = st.skip_depth.saturating_sub(1);
                            }
                        }
                        "br" => {
                            if start {
                                st.out.push('\n');
                            }
                        }
                        "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => st.blank_line(),
                        "div" | "tr" | "table" | "section" | "article" | "header" | "footer"
                        | "hr" => {
                            st.newline();
                            if name == "hr" && start {
                                st.prefix();
                                st.out.push_str("----------\n");
                            }
                        }
                        "td" | "th" => {
                            if !start && !st.at_line_start() {
                                st.out.push(' ');
                            }
                        }
                        "pre" => {
                            st.newline();
                            if start {
                                st.pre_depth += 1;
                            } else {
                                st.pre_depth = st.pre_depth.saturating_sub(1);
                            }
                        }
                        "ul" | "ol" => {
                            st.newline();
                            if start {
                                if st.lists.is_empty() {
                                    st.blank_line();
                                }
                                let ordered = name == "ol";
                                st.lists.push(if ordered { Some(1) } else { None });
                            } else {
                                st.lists.pop();
                                if st.lists.is_empty() {
                                    st.blank_line();
                                }
                            }
                        }
                        "li" => {
                            st.newline();
                            if start {
                                st.prefix();
                                let depth = st.lists.len().saturating_sub(1);
                                for _ in 0..depth {
                                    st.out.push_str("  ");
                                }
                                match st.lists.last_mut() {
                                    Some(Some(n)) => {
                                        let s = format!("{n}. ");
                                        *n += 1;
                                        st.out.push_str(&s);
                                    }
                                    _ => st.out.push_str("- "),
                                }
                            }
                        }
                        "blockquote" => {
                            st.newline();
                            if start {
                                st.quote_depth += 1;
                            } else {
                                st.quote_depth = st.quote_depth.saturating_sub(1);
                                st.blank_line();
                            }
                        }
                        "a" => {
                            if start {
                                let href = tag
                                    .attrs
                                    .iter()
                                    .find(|a| &*a.name.local == "href")
                                    .map(|a| a.value.trim().to_string())
                                    .unwrap_or_default();
                                st.links.push((href, String::new()));
                            } else if let Some((href, text)) = st.links.pop() {
                                let shown = text.split_whitespace().collect::<Vec<_>>().join(" ");
                                let lower = href.to_ascii_lowercase();
                                let is_link = lower.starts_with("http://")
                                    || lower.starts_with("https://")
                                    || lower.starts_with("mailto:");
                                let same = shown == href
                                    || shown == lower
                                    || href.strip_prefix("mailto:") == Some(shown.as_str());
                                if is_link && !same && !shown.is_empty() {
                                    let suffix = format!(" <{href}>");
                                    st.text(&suffix);
                                }
                            }
                        }
                        "img" if start => {
                            if let Some(alt) = tag
                                .attrs
                                .iter()
                                .find(|a| &*a.name.local == "alt")
                                .map(|a| a.value.trim().to_string())
                                .filter(|a| !a.is_empty())
                            {
                                let shown = format!("[{alt}]");
                                st.text(&shown);
                            }
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
            TokenSinkResult::Continue
        }
    }

    let tokenizer = Tokenizer::new(
        Sink(RefCell::new(State::default())),
        TokenizerOpts::default(),
    );
    let queue = BufferQueue::default();
    queue.push_back(html.into());
    let _ = tokenizer.feed(&queue);
    tokenizer.end();
    let out = tokenizer.sink.0.into_inner().out;
    // Trim trailing spaces on each line and the ends of the text; a `>`
    // line not followed by quoted text is a quote's trailing break.
    let trimmed: Vec<&str> = out.lines().map(|l| l.trim_end()).collect();
    let mut lines: Vec<&str> = Vec::with_capacity(trimmed.len());
    for (i, l) in trimmed.iter().enumerate() {
        let marker_only = !l.is_empty() && l.chars().all(|c| c == '>' || c == ' ');
        if marker_only && !trimmed.get(i + 1).is_some_and(|n| n.starts_with('>')) {
            continue;
        }
        lines.push(l);
    }
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    let mut text = lines.join("\n");
    // At most one blank line between blocks, whatever the markup did.
    while text.contains("\n\n\n") {
        text = text.replace("\n\n\n", "\n\n");
    }
    text.trim_start_matches('\n').to_string()
}

/// Text to HTML, for a draft given only words (the Director, the CLI):
/// escaped, paragraphs on blank lines, `<br>` on single ones.
pub fn html_of_text(text: &str) -> String {
    let mut out = String::new();
    for para in text.replace("\r\n", "\n").split("\n\n") {
        let para = para.trim_matches('\n');
        if para.trim().is_empty() {
            continue;
        }
        out.push_str("<p>");
        let lines: Vec<String> = para.split('\n').map(escape_html).collect();
        out.push_str(&lines.join("<br>"));
        out.push_str("</p>");
    }
    out
}

/// Escape text for an HTML body or attribute.
pub fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// A fresh RFC 5322 Message-ID under the sender's domain.
pub fn new_message_id(from_email: &str) -> String {
    let domain = from_email
        .rsplit_once('@')
        .map(|(_, d)| d)
        .unwrap_or("riddle.local");
    format!("<{}@{}>", uuid::Uuid::now_v7(), domain)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn address_lists_with_quoted_commas_and_encoded_names_parse() {
        let list = parse_address_list("\"Reyes, Sofia\" <sofia@example.com>, dan@example.com, =?UTF-8?B?UHLDrHlh?= <priya@example.com>");
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].name.as_deref(), Some("Reyes, Sofia"));
        assert_eq!(list[0].email, "sofia@example.com");
        assert_eq!(list[1].name, None);
        assert_eq!(list[2].name.as_deref(), Some("Prìya"));
    }

    #[test]
    fn q_encoded_words_decode_underscores_and_hex() {
        assert_eq!(decode_rfc2047("=?UTF-8?Q?Caf=C3=A9_menu?="), "Café menu");
        assert_eq!(decode_rfc2047("plain"), "plain");
    }

    #[test]
    fn authentication_results_take_any_failure_seriously() {
        let a = parse_authentication_results("mx.google.com; dkim=pass header.i=@x; spf=fail (sender ip) smtp.mailfrom=x; dmarc=pass");
        assert_eq!(a.spf, AuthVerdict::Fail);
        assert_eq!(a.dkim, AuthVerdict::Pass);
        assert_eq!(a.dmarc, AuthVerdict::Pass);
    }

    #[test]
    fn html_becomes_readable_text_with_paragraphs_lists_links_and_quotes() {
        let html = r#"<html><head><style>p{color:red}</style><title>t</title></head><body>
            <p>Hello&nbsp;<b>there</b>, &amp; welcome &lt;3</p>
            <div>line one<br>line two</div>
            <ul><li>first</li><li>second <i>item</i></li></ul>
            <ol><li>one</li><li>two</li></ol>
            <p>Read <a href="https://example.com/doc">the doc</a> or <a href="https://example.com/">https://example.com/</a> or <a href="mailto:a@b.example">a@b.example</a>.</p>
            <blockquote><p>quoted words</p><p>more</p></blockquote>
            <p>after   lots    of   space</p><script>alert(1)</script></body></html>"#;
        let text = text_of_html(html);
        assert_eq!(
            text,
            "Hello there, & welcome <3\n\nline one\nline two\n\n- first\n- second item\n\n1. one\n2. two\n\nRead the doc <https://example.com/doc> or https://example.com/ or a@b.example.\n\n> quoted words\n>\n> more\n\nafter lots of space"
        );
    }

    #[test]
    fn text_becomes_paragraphs_with_breaks_and_is_escaped() {
        assert_eq!(
            html_of_text("a < b\nsecond\n\nthird & last\n"),
            "<p>a &lt; b<br>second</p><p>third &amp; last</p>"
        );
        assert_eq!(text_of_html(&html_of_text("x\ny\n\nz")), "x\ny\n\nz");
    }

    #[test]
    fn an_outgoing_message_becomes_a_well_formed_rfc822_text() {
        let m = crate::provider::OutgoingMessage {
            from: Address::new("me@example.com", Some("Matt")),
            to: vec![Address::new("you@example.com", None)],
            subject: "Café ☕".into(),
            body_text: "hello\nworld".into(),
            in_reply_to: Some("<abc@example.com>".into()),
            ..Default::default()
        };
        let raw = build_rfc822(&m, "<id@example.com>", chrono::Utc::now());
        assert!(raw.starts_with("From: Matt <me@example.com>\r\n"));
        assert!(raw.contains("Subject: =?UTF-8?B?"));
        assert!(raw.contains("In-Reply-To: <abc@example.com>"));
        assert!(raw.ends_with("hello\r\nworld\r\n"));
    }

    fn with_parts(attachments: Vec<crate::provider::OutgoingAttachment>) -> String {
        let m = crate::provider::OutgoingMessage {
            from: Address::new("me@example.com", Some("Matt")),
            to: vec![Address::new("you@example.com", None)],
            subject: "Files".into(),
            body_text: "see attached".into(),
            body_html: Some("<p>see <img src=\"cid:logo@riddle\"> attached</p>".into()),
            attachments,
            ..Default::default()
        };
        build_rfc822(&m, "<id@example.com>", chrono::Utc::now())
    }

    #[test]
    fn an_inline_image_is_sent_as_a_related_part_referenced_by_cid() {
        let raw = with_parts(vec![crate::provider::OutgoingAttachment {
            filename: "logo.png".into(),
            mime_type: "image/png".into(),
            bytes: vec![0x89, b'P', b'N', b'G'],
            inline_cid: Some("logo@riddle".into()),
        }]);
        assert!(
            raw.contains(
                "Content-Type: multipart/related; boundary=\"=_riddle_rel_id_example.com\""
            ),
            "{raw}"
        );
        assert!(
            !raw.contains("multipart/mixed"),
            "no files, no mixed: {raw}"
        );
        assert!(raw.contains("Content-Type: multipart/alternative"));
        assert!(raw.contains("Content-ID: <logo@riddle>"), "{raw}");
        assert!(raw.contains("Content-Disposition: inline; filename=\"logo.png\""));
        assert!(raw.contains("cid:logo@riddle"), "the HTML references it");
        // The related part wraps the alternative: the alternative's closing
        // boundary comes before the inline part.
        let alt_end = raw.find("--=_riddle_id_example.com--").unwrap();
        let inline_at = raw.find("Content-ID:").unwrap();
        assert!(alt_end < inline_at, "{raw}");
        assert!(raw.ends_with("--=_riddle_rel_id_example.com--\r\n"));
    }

    #[test]
    fn a_mixed_message_carries_the_body_then_base64_files_in_76_column_lines() {
        let bytes: Vec<u8> = (0..200u8).collect();
        let raw = with_parts(vec![
            crate::provider::OutgoingAttachment {
                filename: "report.pdf".into(),
                mime_type: "application/pdf".into(),
                bytes: bytes.clone(),
                inline_cid: None,
            },
            crate::provider::OutgoingAttachment {
                filename: "résumé \"final\".pdf".into(),
                mime_type: "application/pdf".into(),
                bytes: b"%PDF".to_vec(),
                inline_cid: None,
            },
        ]);
        assert!(
            raw.contains("Content-Type: multipart/mixed; boundary=\"=_riddle_mix_id_example.com\""),
            "{raw}"
        );
        assert!(!raw.contains("multipart/related"), "no inline parts: {raw}");
        assert!(raw.contains("Content-Type: application/pdf; name=\"report.pdf\"\r\nContent-Transfer-Encoding: base64\r\nContent-Disposition: attachment; filename=\"report.pdf\""), "{raw}");
        assert!(
            raw.contains("filename*=UTF-8''r%C3%A9sum%C3%A9%20%22final%22.pdf"),
            "{raw}"
        );
        assert!(raw.contains("name=\"=?UTF-8?B?"), "{raw}");
        let encoded = base64_lines(&bytes);
        let lines: Vec<&str> = encoded.lines().collect();
        assert_eq!(lines.len(), 4, "200 bytes → 268 base64 chars → 4 lines");
        assert!(lines[..3].iter().all(|l| l.len() == 76), "{lines:?}");
        assert!(raw.contains(&encoded));
        // Order: the body first, the files after, boundaries closed.
        let body_at = raw.find("see attached").unwrap();
        let file_at = raw.find("report.pdf").unwrap();
        assert!(body_at < file_at);
        assert_eq!(raw.matches("--=_riddle_mix_id_example.com\r\n").count(), 3);
        assert!(raw.ends_with("--=_riddle_mix_id_example.com--\r\n"));
    }
}
