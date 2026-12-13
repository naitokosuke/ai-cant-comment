use crate::analyze::Finding;
use crate::extract::Kind;
use crate::lang::Lang;

pub fn remove_comments(lang: Lang, src: &str, targets: &[&Finding]) -> String {
    let mut ranges: Vec<(usize, usize, Option<&'static str>)> = Vec::new();
    for f in targets {
        let c = &f.comment;
        if c.end > src.len() || c.start > c.end {
            continue;
        }
        let (mut s, mut e) = (c.start, c.end);
        let mut replacement: Option<&'static str> = None;
        if c.kind == Kind::Docstring && docstring_is_only_statement(lang, src, c.start) {
            replacement = Some("pass");
        }
        if let Some((js, je)) = jsx_wrapper(src, s, e) {
            s = js;
            e = je;
        }
        let line_start = src[..s].rfind('\n').map_or(0, |i| i + 1);
        let line_end = src[e..].find('\n').map_or(src.len(), |i| e + i);
        let before = &src[line_start..s];
        let after = &src[e..line_end];
        if replacement.is_none() && before.trim().is_empty() && after.trim().is_empty() {
            let end_incl = if line_end < src.len() {
                line_end + 1
            } else {
                line_end
            };
            let start_adj = if end_incl == src.len() && line_start > 0 && line_end == src.len() {
                line_start - 1
            } else {
                line_start
            };
            ranges.push((start_adj, end_incl, None));
        } else if replacement.is_none() && after.trim().is_empty() {
            let trimmed = before.trim_end();
            ranges.push((line_start + trimmed.len(), e, None));
        } else if replacement.is_none() && before.trim().is_empty() {
            let rest = after.len() - after.trim_start().len();
            ranges.push((s, e + rest, None));
        } else {
            ranges.push((s, e, replacement));
        }
    }
    ranges.sort_by_key(|r| r.0);
    let mut merged: Vec<(usize, usize, Option<&'static str>)> = Vec::new();
    for r in ranges {
        if let Some(last) = merged.last_mut() {
            if r.0 < last.1 {
                last.1 = last.1.max(r.1);
                continue;
            }
        }
        merged.push(r);
    }
    let mut out = String::with_capacity(src.len());
    let mut pos = 0;
    for (s, e, rep) in merged {
        out.push_str(&src[pos..s]);
        if let Some(r) = rep {
            out.push_str(r);
        }
        pos = e;
    }
    out.push_str(&src[pos..]);
    out
}

fn jsx_wrapper(src: &str, s: usize, e: usize) -> Option<(usize, usize)> {
    let before = src[..s].trim_end();
    let after = src[e..].trim_start();
    if before.ends_with('{') && after.starts_with('}') {
        let bs = before.len() - 1;
        let ae = e + (src[e..].len() - after.len()) + 1;
        if src[..bs].trim_end().ends_with('>') || src[ae..].trim_start().starts_with('<') {
            return Some((bs, ae));
        }
    }
    None
}

fn docstring_is_only_statement(lang: Lang, src: &str, start: usize) -> bool {
    if lang != Lang::Python {
        return false;
    }
    let comments = crate::extract::extract(lang, src);
    let Some(doc) = comments.iter().find(|c| c.start == start) else {
        return false;
    };
    let code_of = |ls: usize, le: usize| -> &str {
        let cut = comments
            .iter()
            .find(|c| c.start >= ls && c.start < le && c.kind != Kind::Docstring)
            .map_or(le, |c| c.start);
        src[ls..cut].trim_end()
    };
    let indent = |l: &str| l.len() - l.trim_start().len();
    let doc_ls = src[..start].rfind('\n').map_or(0, |i| i + 1);
    let before = &src[doc_ls..start];
    let header_indent = if before.trim().is_empty() {
        let mut end = doc_ls;
        loop {
            if end == 0 {
                return false;
            }
            let le = end - 1;
            let ls = src[..le].rfind('\n').map_or(0, |i| i + 1);
            let code = code_of(ls, le);
            end = ls;
            if code.trim().is_empty() {
                continue;
            }
            if !code.ends_with(':') {
                return false;
            }
            break indent(code);
        }
    } else if code_of(doc_ls, start).ends_with(':') {
        indent(before)
    } else {
        return false;
    };
    let mut pos = src[doc.end..]
        .find('\n')
        .map_or(src.len(), |i| doc.end + i + 1);
    if !src[doc.end..pos].trim().is_empty() {
        return false;
    }
    while pos < src.len() {
        let le = src[pos..].find('\n').map_or(src.len(), |i| pos + i);
        let code = code_of(pos, le);
        if !code.trim().is_empty() {
            return indent(code) <= header_indent;
        }
        pos = le + 1;
    }
    true
}
