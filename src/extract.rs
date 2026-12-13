use crate::lang::Lang;
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Line,
    Block,
    Doc,
    Docstring,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Line => "line comment",
            Kind::Block => "block comment",
            Kind::Doc => "doc comment",
            Kind::Docstring => "docstring",
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Comment {
    pub start: usize,
    pub end: usize,
    pub line: usize,
    pub col: usize,
    pub end_line: usize,
    pub kind: Kind,
    pub text: String,
}

impl Comment {
    pub fn normalized(&self) -> String {
        normalize(&self.text)
    }

    pub fn body(&self) -> String {
        strip_delimiters(&self.text)
    }
}

pub fn normalize(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn strip_delimiters(text: &str) -> String {
    let t = text.trim();
    let mut s: &str = t;
    for (open, close) in [
        ("<!--", "-->"),
        ("{-", "-}"),
        ("--[[", "]]"),
        ("=begin", "=end"),
        ("\"\"\"", "\"\"\""),
        ("'''", "'''"),
    ] {
        if let Some(rest) = s.strip_prefix(open) {
            s = rest.strip_suffix(close).unwrap_or(rest);
            return clean_block_lines(s);
        }
    }
    if let Some(rest) = s.strip_prefix("/*") {
        let rest = rest.strip_suffix("*/").unwrap_or(rest);
        let rest = rest.trim_start_matches('*').trim_start_matches('!');
        return clean_block_lines(rest);
    }
    let mut out = Vec::new();
    for line in t.lines() {
        let l = line.trim_start();
        let l = if let Some(r) = l.strip_prefix("//") {
            r.trim_start_matches('/').trim_start_matches('!')
        } else if l.starts_with('#') {
            l.trim_start_matches('#')
        } else if let Some(r) = l.strip_prefix("--") {
            r.trim_start_matches('-')
        } else if l.starts_with(';') {
            l.trim_start_matches(';')
        } else {
            l
        };
        out.push(l.trim());
    }
    out.join("\n").trim().to_owned()
}

fn clean_block_lines(s: &str) -> String {
    s.lines()
        .map(|l| {
            let l = l.trim();
            l.strip_prefix('*').map_or(l, str::trim)
        })
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_owned()
}

fn classify(text: &str) -> Kind {
    let t = text.trim_start();
    let is_doc = (t.starts_with("///") && !t.starts_with("////"))
        || t.starts_with("//!")
        || (t.starts_with("/**") && !t.starts_with("/**/") && !t.starts_with("/***"))
        || t.starts_with("/*!");
    if is_doc {
        return Kind::Doc;
    }
    if t.starts_with("/*")
        || t.starts_with("<!--")
        || t.starts_with("--[[")
        || t.starts_with("=begin")
        || t.starts_with("{-")
    {
        Kind::Block
    } else {
        Kind::Line
    }
}

pub fn extract(lang: Lang, src: &str) -> Vec<Comment> {
    let mut out = Vec::new();
    let bytes = src.as_bytes();
    let (mut pos, mut line, mut line_start) = (0usize, 1usize, 0usize);
    for r in crate::lex::scan(lang, src) {
        if r.end <= r.start || !src.is_char_boundary(r.start) || !src.is_char_boundary(r.end) {
            continue;
        }
        for (k, b) in bytes[pos..r.start].iter().enumerate() {
            if *b == b'\n' {
                line += 1;
                line_start = pos + k + 1;
            }
        }
        pos = r.start;
        let text = src[r.start..r.end].to_string();
        let kind = if r.docstring {
            Kind::Docstring
        } else {
            classify(&text)
        };
        let end_line = line + text.bytes().filter(|b| *b == b'\n').count();
        out.push(Comment {
            start: r.start,
            end: r.end,
            line,
            col: r.start - line_start + 1,
            end_line,
            kind,
            text,
        });
    }
    dedupe(out)
}

fn dedupe(mut v: Vec<Comment>) -> Vec<Comment> {
    v.sort_by_key(|c| (c.start, std::cmp::Reverse(c.end)));
    let mut out: Vec<Comment> = Vec::with_capacity(v.len());
    for c in v {
        if let Some(last) = out.last() {
            if c.start < last.end {
                continue;
            }
        }
        out.push(c);
    }
    out
}
